package hub

import (
	"context"
	"encoding/json"
	"net/http/httptest"
	"os"
	"strings"
	"testing"
	"time"
	"unicode/utf8"

	"github.com/jackc/pgx/v5"
)

func TestSplitSQL(t *testing.T) {
	cases := []struct {
		src  string
		want []string
	}{
		{"select 1; select 2;", []string{"select 1", "select 2"}},
		{"  -- note\n select ';' as a; /* x; /* nested; */ y */ select 2", []string{"select ';' as a", "select 2"}},
		{`select "a;b" from t; select E'it\'s; here'`, []string{`select "a;b" from t`, `select E'it\'s; here'`}},
		{"do $$ begin perform 1; end $$; select $tag$ ; $$ ; $tag$", []string{"do $$ begin perform 1; end $$", "select $tag$ ; $$ ; $tag$"}},
		{"select $1; select a$b from t", []string{"select $1", "select a$b from t"}},
		{"create function f() returns int language sql begin atomic select 1; select case when true then 2 end; end; select 3",
			[]string{"create function f() returns int language sql begin atomic select 1; select case when true then 2 end; end", "select 3"}},
		{";;  ; -- only a comment\n", nil},
		{"select 'it''s;'", []string{"select 'it''s;'"}},
	}
	for _, c := range cases {
		var got []string
		for _, st := range splitSQL(c.src) {
			got = append(got, st.Text)
			if c.src[st.Start:st.Start+len(st.Text)] != st.Text {
				t.Errorf("%q: Start %d does not point at %q", c.src, st.Start, st.Text)
			}
		}
		if strings.Join(got, "|") != strings.Join(c.want, "|") {
			t.Errorf("splitSQL(%q)\n got %q\nwant %q", c.src, got, c.want)
		}
	}
	ends := map[string]bool{
		"begin": true, "START TRANSACTION read write": true, "commit": true, "end": true, "abort": true,
		"rollback": true, "rollback to savepoint a": false, "rollback work to a": false, "prepare transaction 'x'": true,
		"prepare q as select 1": false, "savepoint a": false, "select 1": false, "commit prepared 'x'": true,
	}
	for src, want := range ends {
		if got := splitSQL(src)[0].endsTransaction(); got != want {
			t.Errorf("endsTransaction(%q) = %v", src, got)
		}
	}
	for src, want := range map[string]bool{
		"select * from t": true, "with x as (select 1) select * from x": true, "values (1)": true, "table t": true,
		"select 1 into t2": false, "with d as (delete from t returning *) select * from d": false, "insert into t values (1)": false,
		"explain select 1": false, "show all": false,
	} {
		if got := splitSQL(src)[0].cursorable(); got != want {
			t.Errorf("cursorable(%q) = %v", src, got)
		}
	}
}

// Tests below need a PostgreSQL where the user may create tables, e.g.
// OREHUB_TEST_PG="host=127.0.0.1 port=54321 user=oredb password=oredb dbname=oredb"
// (the oredb test cluster from oredb/testenv/pg.sh).
func testPG(t *testing.T) string {
	dsn := os.Getenv("OREHUB_TEST_PG")
	if dsn == "" {
		t.Skip("set OREHUB_TEST_PG to run tests against PostgreSQL")
	}
	return dsn
}

func testSession(t *testing.T, readOnly bool) *sqlSession {
	dsn := testPG(t)
	cfg, err := pgx.ParseConfig(dsn)
	if err != nil {
		t.Fatal(err)
	}
	c := &Conn{Host: cfg.Host, Port: int(cfg.Port), Database: cfg.Database, Username: cfg.User, SSLMode: "disable"}
	ss := &sqlSession{ID: "t", ReadOnly: readOnly, used: time.Now()}
	if err := ss.connect(context.Background(), c, cfg.Password); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = ss.db.Close(context.Background()) })
	return ss
}

func exists(t *testing.T, table string) bool {
	db, err := pgx.Connect(context.Background(), testPG(t))
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close(context.Background())
	var ok bool
	if err := db.QueryRow(context.Background(), "SELECT to_regclass($1) IS NOT NULL", table).Scan(&ok); err != nil {
		t.Fatal(err)
	}
	return ok
}

func dropTable(t *testing.T, table string) {
	db, err := pgx.Connect(context.Background(), testPG(t))
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close(context.Background())
	if _, err := db.Exec(context.Background(), "DROP TABLE IF EXISTS "+table); err != nil {
		t.Fatal(err)
	}
}

func TestReadOnlyCannotWrite(t *testing.T) {
	ss := testSession(t, true)
	ctx := context.Background()
	dropTable(t, "hub_ro_t")
	defer dropTable(t, "hub_ro_t")
	attempts := [][]string{
		{"set default_transaction_read_only = off; commit; create table hub_ro_t(x int)"},
		{"select set_config('default_transaction_read_only', 'off', false)", "create table hub_ro_t(x int)"},
		{"set session characteristics as transaction read write", "create table hub_ro_t(x int)"},
		{"set transaction read write; create table hub_ro_t(x int)"},
		{"select set_config('transaction_read_only', 'off', false); create table hub_ro_t(x int)"},
		{"rollback; create table hub_ro_t(x int)"},
		{"end; create table hub_ro_t(x int)"},
		{"do $$ begin commit; end $$; create table hub_ro_t(x int)"},
		{"create table hub_ro_t(x int)"},
		{"reset all", "create table hub_ro_t(x int)"},
	}
	for _, runs := range attempts {
		for _, script := range runs {
			_ = ss.runScript(ctx, script, 10)
		}
		if exists(t, "hub_ro_t") {
			t.Fatalf("read-only session created a table with %q", runs)
		}
	}
	out := ss.runScript(ctx, "select 1 as one; select 2 as two", 10)
	if out.Error != nil || len(out.Results) != 2 || out.TxStatus != "idle" || !out.ReadOnly {
		t.Fatalf("plain reads: %+v", out)
	}
}

func TestWriterTransactionsAcrossRuns(t *testing.T) {
	ss := testSession(t, false)
	ctx := context.Background()
	dropTable(t, "hub_ide_t")
	defer dropTable(t, "hub_ide_t")
	steps := []struct{ sql, tx string }{
		{"create table hub_ide_t(x int)", "idle"},
		{"begin", "transaction"},
		{"insert into hub_ide_t values (1), (2)", "transaction"},
		{"select nosuch", "failed"},
		{"rollback", "idle"},
	}
	for _, s := range steps {
		out := ss.runScript(ctx, s.sql, 10)
		if out.TxStatus != s.tx {
			t.Fatalf("%q: txStatus %s, want %s (%+v)", s.sql, out.TxStatus, s.tx, out.Error)
		}
	}
	out := ss.runScript(ctx, "select count(*) from hub_ide_t", 10)
	if out.Error != nil || out.Results[0].Rows[0][0] != "0" {
		t.Fatalf("rolled-back rows are visible: %+v %+v", out.Results, out.Error)
	}
	out = ss.runScript(ctx, "insert into hub_ide_t values (3) returning x", 10)
	if out.Error != nil || *out.Results[0].RowCount != 1 || out.Results[0].Command != "INSERT" {
		t.Fatalf("insert returning: %+v %+v", out.Results, out.Error)
	}
}

// jsonb values must survive pgx reusing its buffer for the next row
func TestJSONValuesAcrossRows(t *testing.T) {
	ss := testSession(t, false)
	out := ss.runScript(context.Background(), `select jsonb_build_object('n', g, 'pad', repeat('x', g % 50)) as j, now() as t from generate_series(1, 300) g`, 1000)
	if out.Error != nil {
		t.Fatal(out.Error)
	}
	if _, err := json.Marshal(out); err != nil {
		t.Fatalf("results don't encode: %v", err)
	}
	for i, row := range out.Results[0].Rows {
		var v struct{ N int }
		if err := json.Unmarshal(row[0].(json.RawMessage), &v); err != nil || v.N != i+1 {
			t.Fatalf("row %d holds %s", i+1, row[0])
		}
	}
}

func TestCursorLimitsRows(t *testing.T) {
	ss := testSession(t, false)
	ctx := context.Background()
	t0 := time.Now()
	out := ss.runScript(ctx, "select g, md5(g::text) from generate_series(1, 20000000) g", 100)
	if out.Error != nil || len(out.Results[0].Rows) != 100 || !out.Results[0].Truncated || out.Results[0].RowCount != nil {
		t.Fatalf("cursor: %+v", out.Error)
	}
	if d := time.Since(t0); d > 3*time.Second {
		t.Fatalf("reading 100 rows of 20M took %v: the cursor did not stop early", d)
	}
	if out.TxStatus != "idle" {
		t.Fatalf("the cursor's own transaction was left open: %s", out.TxStatus)
	}
	// inside a user's transaction the cursor must not end it
	ss.runScript(ctx, "begin", 0)
	out = ss.runScript(ctx, "with x as (select 1 as a) select * from x", 10)
	if out.TxStatus != "transaction" || *out.Results[0].RowCount != 1 || out.Results[0].Command != "SELECT" {
		t.Fatalf("cursor inside a transaction: %+v %s", out.Results, out.TxStatus)
	}
	ss.runScript(ctx, "rollback", 0)
}

func TestCancelAndErrors(t *testing.T) {
	ss := testSession(t, false)
	ctx, cancel := context.WithCancel(context.Background())
	go func() {
		time.Sleep(300 * time.Millisecond)
		cancel()
	}()
	t0 := time.Now()
	out := ss.runScript(ctx, "select pg_sleep(60)", 10)
	if out.Error == nil || !strings.Contains(out.Error.Message, "cancel") || time.Since(t0) > 5*time.Second {
		t.Fatalf("cancel: %+v after %v", out.Error, time.Since(t0))
	}
	if out.Closed {
		t.Fatal("cancel broke the connection")
	}
	again := ss.runScript(context.Background(), "select 1", 10)
	if again.Error != nil {
		t.Fatalf("session unusable after cancel: %+v", again.Error)
	}

	for _, script := range []string{"select 1;\n-- é\nselect nosuchcol from (select 1) x", "select 'ü';\ninsert into nosuchtable values (1)"} {
		out = ss.runScript(context.Background(), script, 10)
		word := "nosuchcol"
		if strings.Contains(script, "insert") {
			word = "nosuchtable"
		}
		want := utf8.RuneCountInString(script[:strings.Index(script, word)]) + 1
		if out.Error == nil || out.Error.Position != want || out.Error.Statement != 1 || len(out.Results) != 1 {
			t.Fatalf("%q: error %+v, want position %d", script, out.Error, want)
		}
	}

	out = ss.runScript(context.Background(), "explain select 1; show search_path", 10)
	if out.Error != nil || *out.Results[0].RowCount != 1 || out.Results[0].Command != "EXPLAIN" || *out.Results[1].RowCount != 1 {
		t.Fatalf("row counts of EXPLAIN and SHOW: %+v %+v", out.Results, out.Error)
	}

	out = ss.runScript(context.Background(), "do $$ begin raise notice 'hello %', 42; end $$; select 1", 10)
	if out.Error != nil || len(out.Notices) != 1 || out.Notices[0].Message != "hello 42" || out.Notices[0].Severity != "NOTICE" {
		t.Fatalf("notices: %+v %+v", out.Notices, out.Error)
	}
}

// TestSQLSessionsHTTP drives the routes as the browser does, with a Hub
// database in a temp folder and members with different roles.
func TestSQLSessionsHTTP(t *testing.T) {
	cfg, err := pgx.ParseConfig(testPG(t))
	if err != nil {
		t.Fatal(err)
	}
	db, err := OpenDB(t.TempDir() + "/hub.db")
	if err != nil {
		t.Fatal(err)
	}
	sealer, err := NewSealer(nodeKey)
	if err != nil {
		t.Fatal(err)
	}
	s := New(Config{DB: db, Sealer: sealer})
	must := func(q string, args ...any) {
		t.Helper()
		if _, err := db.Exec(q, args...); err != nil {
			t.Fatalf("%s: %v", q, err)
		}
	}
	now := nowMs()
	must("INSERT INTO organization (id, name, slug, created_at) VALUES ('o1', 'Acme', 'acme', ?)", now)
	cookies := map[string]string{}
	for _, u := range []struct{ id, role string }{{"alice", "admin"}, {"bob", "member"}, {"carol", "admin"}, {"vic", "viewer"}} {
		must("INSERT INTO user (id, name, email, role, created_at) VALUES (?, ?, ?, 'user', ?)", u.id, u.id, u.id+"@x.test", now)
		must("INSERT INTO member (id, organization_id, user_id, role, created_at) VALUES (?, 'o1', ?, ?, ?)", "m-"+u.id, u.id, u.role, now)
		tok := token(16)
		must("INSERT INTO session (hash, user_id, expires_at, created_at) VALUES (?, ?, ?, ?)", sha256hex(tok), u.id, now+3600_000, now)
		cookies[u.id] = tok
	}
	must("INSERT INTO environment (id, organization_id, name, created_at) VALUES ('e1', 'o1', 'dev', ?)", now)
	must(`INSERT INTO connection (id, organization_id, environment_id, name, host, port, database, username, password_enc, sslmode, read_only, created_at)
		VALUES ('c1', 'o1', 'e1', 'test', ?, ?, ?, ?, ?, 'disable', 0, ?)`, cfg.Host, cfg.Port, cfg.Database, cfg.User, sealer.Seal(cfg.Password), now)

	call := func(user, method, path string, body any) (int, map[string]any) {
		t.Helper()
		var rd *strings.Reader
		if body != nil {
			b, _ := json.Marshal(body)
			rd = strings.NewReader(string(b))
		} else {
			rd = strings.NewReader("")
		}
		req := httptest.NewRequest(method, "/api/o/acme"+path, rd)
		req.Header.Set("Cookie", cookieName+"="+cookies[user])
		w := httptest.NewRecorder()
		s.ServeHTTP(w, req)
		var out map[string]any
		_ = json.Unmarshal(w.Body.Bytes(), &out)
		return w.Code, out
	}
	open := func(user string) (string, map[string]any) {
		t.Helper()
		code, out := call(user, "POST", "/sql/sessions", map[string]string{"connectionId": "c1"})
		if code != 200 {
			t.Fatalf("%s open: %d %v", user, code, out)
		}
		return out["id"].(string), out
	}
	run := func(user, id, sql string) (int, map[string]any) {
		return call(user, "POST", "/sql/sessions/"+id+"/run", map[string]any{"sql": sql})
	}
	dropTable(t, "hub_http_t")
	defer dropTable(t, "hub_http_t")

	// a member without query:write gets a read-only session that can't be escaped
	bob, info := open("bob")
	if info["readOnly"] != true {
		t.Fatalf("bob's session should be read-only: %v", info)
	}
	_, out := run("bob", bob, "set default_transaction_read_only = off; commit; create table hub_http_t(x int)")
	if out["error"] == nil || exists(t, "hub_http_t") {
		t.Fatalf("read-only member wrote: %v", out)
	}

	// a writer's session keeps its transaction and temp tables across runs
	alice, info := open("alice")
	if info["readOnly"] != false {
		t.Fatalf("alice's session should be writable: %v", info)
	}
	_, out = run("alice", alice, "create temp table t(x int); begin; insert into t values (1), (2)")
	if out["txStatus"] != "transaction" || out["error"] != nil {
		t.Fatalf("begin: %v", out)
	}
	_, out = run("alice", alice, "select count(*) from t")
	rows := out["results"].([]any)[0].(map[string]any)["rows"].([]any)
	if rows[0].([]any)[0] != "2" {
		t.Fatalf("the transaction did not carry over: %v", out)
	}

	// someone else can't use, cancel or close it
	if code, _ := run("carol", alice, "select 1"); code != 404 {
		t.Fatalf("carol ran alice's session: %d", code)
	}
	if code, _ := call("carol", "POST", "/sql/sessions/"+alice+"/cancel", nil); code != 404 {
		t.Fatalf("carol cancelled alice's session: %d", code)
	}
	call("carol", "DELETE", "/sql/sessions/"+alice, nil)
	if _, out = run("alice", alice, "rollback"); out["txStatus"] != "idle" {
		t.Fatalf("alice's session was disturbed: %v", out)
	}

	// losing query:write closes a writable session
	must("UPDATE member SET role='member' WHERE id='m-alice'")
	if code, _ := run("alice", alice, "select 1"); code != 403 {
		t.Fatalf("downgraded member kept a writable session: %d", code)
	}
	if code, _ := run("alice", alice, "select 1"); code != 404 {
		t.Fatalf("the session should be closed: %d", code)
	}

	// viewers have no query:run
	if code, _ := call("vic", "POST", "/sql/sessions", map[string]string{"connectionId": "c1"}); code != 403 {
		t.Fatalf("viewer opened a session: %d", code)
	}

	// schema listing and the one-shot route
	code, sch := call("bob", "GET", "/sql/schema?connection=c1", nil)
	if code != 200 || sch["relations"] == nil || len(sch["searchPath"].([]any)) == 0 {
		t.Fatalf("schema: %d %v", code, sch)
	}
	code, out = call("bob", "POST", "/sql", map[string]string{"connectionId": "c1", "sql": "select 1 as one; select 2 as two"})
	if code != 200 || len(out["results"].([]any)) != 2 || out["readOnly"] != true {
		t.Fatalf("one-shot: %d %v", code, out)
	}
	var n int
	if err := db.QueryRow("SELECT count(*) FROM activity WHERE kind='sql'").Scan(&n); err != nil || n < 5 {
		t.Fatalf("runs are not recorded in activity: %d %v", n, err)
	}
}
