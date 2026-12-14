package hub

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log"
	"net"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/EV-OD/ore/hub/internal/agent"
	"github.com/jackc/pgx/v5"
)

type testHub struct {
	s       *Server
	srv     *httptest.Server
	cookies map[string]string
}

// newTestHub: org "acme" (o1) with alice (admin) and bob (member), environment e1, served over HTTP.
func newTestHub(t *testing.T) *testHub {
	t.Helper()
	db, err := OpenDB(t.TempDir() + "/hub.db")
	if err != nil {
		t.Fatal(err)
	}
	sealer, err := NewSealer(nodeKey)
	if err != nil {
		t.Fatal(err)
	}
	h := &testHub{s: New(Config{DB: db, Sealer: sealer}), cookies: map[string]string{}}
	now := nowMs()
	h.must(t, "INSERT INTO organization (id, name, slug, created_at) VALUES ('o1', 'Acme', 'acme', ?)", now)
	for _, u := range []struct{ id, role string }{{"alice", "admin"}, {"bob", "member"}} {
		h.must(t, "INSERT INTO user (id, name, email, role, created_at) VALUES (?, ?, ?, 'user', ?)", u.id, u.id, u.id+"@x.test", now)
		h.must(t, "INSERT INTO member (id, organization_id, user_id, role, created_at) VALUES (?, 'o1', ?, ?, ?)", "m-"+u.id, u.id, u.role, now)
		tok := token(16)
		h.must(t, "INSERT INTO session (hash, user_id, expires_at, created_at) VALUES (?, ?, ?, ?)", sha256hex(tok), u.id, now+3600_000, now)
		h.cookies[u.id] = tok
	}
	h.must(t, "INSERT INTO environment (id, organization_id, name, created_at) VALUES ('e1', 'o1', 'dev', ?)", now)
	h.srv = httptest.NewServer(h.s)
	t.Cleanup(h.srv.Close)
	return h
}

func (h *testHub) must(t *testing.T, q string, args ...any) {
	t.Helper()
	if _, err := h.s.db.Exec(q, args...); err != nil {
		t.Fatalf("%s: %v", q, err)
	}
}

func (h *testHub) call(t *testing.T, user, method, path string, body any) (int, map[string]any) {
	t.Helper()
	b, _ := json.Marshal(body)
	req, _ := http.NewRequest(method, h.srv.URL+"/api/o/acme"+path, strings.NewReader(string(b)))
	req.Header.Set("Cookie", cookieName+"="+h.cookies[user])
	res, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	defer res.Body.Close()
	var out map[string]any
	_ = json.NewDecoder(res.Body).Decode(&out)
	return res.StatusCode, out
}

// startAgent runs `orehub agent` in this process and waits until the Hub sees it.
// stop(true) cancels it; stop(false) waits for it to end by itself.
func (h *testHub) startAgent(t *testing.T, id, tok string, allow ...string) (stop func(cancel bool) error) {
	t.Helper()
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan error, 1)
	go func() {
		done <- agent.Run(ctx, agent.Config{Hub: h.srv.URL, Token: tok, Allow: allow, Version: "test", Log: log.New(io.Discard, "", 0)})
	}()
	for i := 0; h.s.agents.get(id) == nil; i++ {
		select {
		case err := <-done:
			t.Fatalf("agent stopped: %v", err)
		case <-time.After(20 * time.Millisecond):
		}
		if i > 250 {
			t.Fatal("the agent never connected")
		}
	}
	var once sync.Once
	var result error
	return func(c bool) error {
		once.Do(func() {
			if c {
				cancel()
			}
			defer cancel()
			select {
			case result = <-done:
			case <-time.After(5 * time.Second):
				result = errors.New("the agent did not stop")
			}
		})
		return result
	}
}

func echoServer(t *testing.T) string {
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { ln.Close() })
	go func() {
		for {
			c, err := ln.Accept()
			if err != nil {
				return
			}
			go func() { _, _ = io.Copy(c, c); c.Close() }()
		}
	}()
	return ln.Addr().String()
}

func TestAgentAllowList(t *testing.T) {
	for _, c := range []struct {
		allow []string
		addr  string
		ok    bool
	}{
		{agent.DefaultAllow, "localhost:5432", true},
		{agent.DefaultAllow, "127.0.0.1:6543", true},
		{agent.DefaultAllow, "[::1]:5432", true},
		{agent.DefaultAllow, "db.internal:5432", false},
		{agent.DefaultAllow, "10.0.0.5:5432", false},
		{[]string{"db.internal:5432"}, "DB.internal:5432", true},
		{[]string{"db.internal:5432"}, "db.internal:5433", false},
		{[]string{"db.internal"}, "db.internal:5433", true},
		{[]string{"*:5432"}, "anything:5432", true},
		{[]string{"*:5432"}, "anything:22", false},
		{[]string{"*"}, "anything:22", true},
		{agent.DefaultAllow, "localhost", false},
	} {
		if got := agent.Allowed(c.allow, c.addr); got != c.ok {
			t.Errorf("Allowed(%v, %q) = %v", c.allow, c.addr, got)
		}
	}
}

func TestAgentTunnel(t *testing.T) {
	h := newTestHub(t)
	echo := echoServer(t)

	// bob (member) can't create agents; alice (admin) can, and gets the token once
	if code, _ := h.call(t, "bob", "POST", "/agents", map[string]string{"name": "laptop"}); code != 403 {
		t.Fatalf("member created an agent: %d", code)
	}
	code, out := h.call(t, "alice", "POST", "/agents", map[string]string{"name": "laptop"})
	if code != 200 || !strings.HasPrefix(fmt.Sprint(out["token"]), "oat_") {
		t.Fatalf("create: %d %v", code, out)
	}
	id, tok := out["id"].(string), out["token"].(string)
	if code, _ := h.call(t, "alice", "POST", "/agents", map[string]string{"name": "laptop"}); code != 400 {
		t.Fatal("a second agent with the same name")
	}

	dial := h.s.agentDialer("o1", id)
	if _, err := dial(context.Background(), "tcp", echo); err == nil || !strings.Contains(err.Error(), "offline") {
		t.Fatalf("dial with the agent offline: %v", err)
	}
	// a wrong token is refused and the agent gives up rather than retrying
	err := agent.Run(context.Background(), agent.Config{Hub: h.srv.URL, Token: "oat_nope", Log: log.New(io.Discard, "", 0)})
	if !errors.Is(err, agent.ErrRejected) {
		t.Fatalf("wrong token: %v", err)
	}

	stop := h.startAgent(t, id, tok, echo)
	_, list := h.call(t, "alice", "GET", "/agents", nil)
	a := list["agents"].([]any)[0].(map[string]any)
	if a["online"] != true || a["version"] != "test" || fmt.Sprint(a["allow"]) != "["+echo+"]" {
		t.Fatalf("agent list: %v", a)
	}
	if _, ok := a["hash"]; ok {
		t.Fatal("the list shows the token hash")
	}

	// bytes go through, and the stream reports the database's address for pgx's cancel requests
	c, err := dial(context.Background(), "tcp", echo)
	if err != nil {
		t.Fatal(err)
	}
	if c.RemoteAddr().String() != echo {
		t.Fatalf("RemoteAddr %s", c.RemoteAddr())
	}
	msg := strings.Repeat("hello through the agent ", 20000) // larger than one yamux window
	go func() { _, _ = io.WriteString(c, msg) }()
	got := make([]byte, len(msg))
	if _, err := io.ReadFull(c, got); err != nil || string(got) != msg {
		t.Fatalf("echo: %v", err)
	}
	c.Close()

	// the agent refuses anything outside its allow list, even its own machine's other ports
	_, port, _ := net.SplitHostPort(echo)
	other := "127.0.0.1:1"
	if port == "1" {
		other = "127.0.0.1:2"
	}
	if _, err := dial(context.Background(), "tcp", other); err == nil || !strings.Contains(err.Error(), "--allow") {
		t.Fatalf("dial outside the allow list: %v", err)
	}
	// another organization can't use this agent
	if _, err := h.s.agentDialer("o2", id)(context.Background(), "tcp", echo); err == nil {
		t.Fatal("another organization dialed through the agent")
	}

	// a new token disconnects the agent, and the old token stops working
	if code, out := h.call(t, "alice", "POST", "/agents/"+id+"/token", nil); code != 200 || out["token"] == tok {
		t.Fatalf("new token: %d %v", code, out)
	}
	if err := stop(false); !errors.Is(err, agent.ErrRejected) {
		t.Fatalf("after the token was replaced the agent should stop with ErrRejected, got %v", err)
	}
	if code, _ := h.call(t, "alice", "DELETE", "/agents/"+id, nil); code != 200 {
		t.Fatal("delete")
	}
}

// A connection through an agent, used from the SQL IDE, against the test PostgreSQL.
func TestAgentPostgres(t *testing.T) {
	cfg, err := pgx.ParseConfig(testPG(t))
	if err != nil {
		t.Fatal(err)
	}
	h := newTestHub(t)
	_, out := h.call(t, "alice", "POST", "/agents", map[string]string{"name": "office"})
	id, tok := out["id"].(string), out["token"].(string)
	stop := h.startAgent(t, id, tok) // the default: this machine only
	defer stop(true)

	// "localhost" in a connection is the agent's machine
	conn := map[string]any{"environmentId": "e1", "agentId": id, "name": "via agent", "host": "localhost", "port": cfg.Port,
		"database": cfg.Database, "username": cfg.User, "password": cfg.Password, "sslmode": "prefer", "readOnly": false}
	if code, out := h.call(t, "alice", "POST", "/connections/test", map[string]any{"input": conn}); code != 200 {
		t.Fatalf("test connection: %d %v", code, out)
	}
	if code, out := h.call(t, "alice", "POST", "/connections", conn); code != 200 {
		t.Fatalf("save: %d %v", code, out)
	}
	var connID string
	if err := h.s.db.QueryRow("SELECT id FROM connection WHERE agent_id=?", id).Scan(&connID); err != nil {
		t.Fatal(err)
	}
	code, sess := h.call(t, "alice", "POST", "/sql/sessions", map[string]string{"connectionId": connID})
	if code != 200 {
		t.Fatalf("open: %d %v", code, sess)
	}
	sid := sess["id"].(string)
	_, res := h.call(t, "alice", "POST", "/sql/sessions/"+sid+"/run", map[string]any{"sql": "begin; select inet_client_addr() is null or host(inet_client_addr()) in ('127.0.0.1','::1') as local"})
	if res["error"] != nil || res["txStatus"] != "transaction" {
		t.Fatalf("run: %v", res)
	}
	// Stop works through the agent: pgx's cancel request dials the database again, through the agent
	go func() {
		time.Sleep(300 * time.Millisecond)
		h.call(t, "alice", "POST", "/sql/sessions/"+sid+"/cancel", nil)
	}()
	t0 := time.Now()
	_, res = h.call(t, "alice", "POST", "/sql/sessions/"+sid+"/run", map[string]any{"sql": "rollback; select pg_sleep(20)"})
	if res["error"] == nil || time.Since(t0) > 3*time.Second {
		t.Fatalf("cancel through the agent: %v after %s", res, time.Since(t0))
	}

	// the oredb tools run in the engine and can't use the agent: refused, not dialed from the Hub
	if code, out := h.call(t, "alice", "PUT", "/connections/"+connID+"/capture", map[string]any{"tables": []string{"public.t"}}); code != 400 || !strings.Contains(fmt.Sprint(out["error"]), "agent") {
		t.Fatalf("capture through an agent: %d %v", code, out)
	}
	// an agent with connections can't be deleted
	if code, _ := h.call(t, "alice", "DELETE", "/agents/"+id, nil); code != 400 {
		t.Fatal("deleted an agent that connections use")
	}
	// with the agent stopped, the connection fails with a clear message (and never dials the Hub's own localhost)
	h.call(t, "alice", "DELETE", "/sql/sessions/"+sid, nil)
	if err := stop(true); err != nil {
		t.Fatal(err)
	}
	code, out = h.call(t, "alice", "POST", "/connections/test", map[string]any{"id": connID})
	if code != 400 || !strings.Contains(fmt.Sprint(out["error"]), "offline") {
		t.Fatalf("agent offline: %d %v", code, out)
	}
}
