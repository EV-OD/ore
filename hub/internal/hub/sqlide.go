package hub

// The SQL IDE's server side: sessions that keep one PostgreSQL connection
// per editor tab (so BEGIN ... COMMIT, SET and temp tables work across runs,
// like psql), scripts split into statements and run one at a time, cancel,
// notices, and a schema listing for the browser and autocompletion.
//
// Read-only sessions (the connection is marked read-only, or the member
// lacks query:write) run every script inside BEGIN READ ONLY, start it with
// a query so the transaction can no longer be switched to read write, refuse
// statements that would end that transaction, and always ROLLBACK. Nothing a
// read-only script does can be committed, SET included.

import (
	"context"
	"errors"
	"fmt"
	"log"
	"net/http"
	"sort"
	"strings"
	"sync"
	"time"
	"unicode/utf8"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgconn"
	"github.com/jackc/pgx/v5/pgconn/ctxwatch"
)

const (
	defaultMaxRows   = 2000
	maxMaxRows       = 10000
	maxCellBytes     = 256 << 10
	sqlRunLimit      = 5 * time.Minute  // a run is cancelled after this, whatever statement_timeout says
	sqlIdleTimeout   = 15 * time.Minute // idle sessions are closed (an open transaction is rolled back)
	sqlPerUser       = 5                // a user's least recently used session is closed past this
	sqlMaxSessions   = 200
	statementTimeout = "30000" // ms; writers may change it with SET, the run limit still applies
)

// ---------------------------------------------------------------- splitting

// sqlStmt is one statement of a script.
type sqlStmt struct {
	Text  string   // without the closing ';', whitespace trimmed
	Start int      // byte offset of Text in the script
	Words []string // lowercase bare words outside strings and comments, in order
}

func (s sqlStmt) word(i int) string {
	if i < len(s.Words) {
		return s.Words[i]
	}
	return ""
}

func (s sqlStmt) has(words ...string) bool {
	for _, w := range s.Words {
		for _, x := range words {
			if w == x {
				return true
			}
		}
	}
	return false
}

func isIdentByte(c byte, first bool) bool {
	return c == '_' || c >= 0x80 || (c|0x20 >= 'a' && c|0x20 <= 'z') || (!first && (c >= '0' && c <= '9' || c == '$'))
}

// skipQuoted returns the index after the quoted text starting at src[i].
func skipQuoted(src string, i int, q byte, backslash bool) int {
	for j := i + 1; j < len(src); j++ {
		switch {
		case backslash && src[j] == '\\':
			j++
		case src[j] == q:
			if j+1 < len(src) && src[j+1] == q {
				j++
				continue
			}
			return j + 1
		}
	}
	return len(src)
}

// dollarTag returns "$tag$" or "$$" when a dollar-quoted string starts at src[i].
func dollarTag(src string, i int) string {
	j := i + 1
	if j < len(src) && src[j] == '$' {
		return "$$"
	}
	if j >= len(src) || !isIdentByte(src[j], true) {
		return ""
	}
	for j < len(src) && isIdentByte(src[j], false) && src[j] != '$' {
		j++
	}
	if j < len(src) && src[j] == '$' {
		return src[i : j+1]
	}
	return ""
}

// splitSQL splits a script at semicolons outside strings, quoted names,
// comments, dollar quotes and BEGIN ATOMIC ... END function bodies.
// Statements with nothing but whitespace and comments are dropped.
func splitSQL(src string) []sqlStmt {
	var out []sqlStmt
	codeAt := -1 // codeAt: first byte of code in the current statement
	var words []string
	atomic := 0
	flush := func(end int) {
		if codeAt >= 0 {
			// keep comments before the code out, comments inside it in
			text := strings.TrimRightFunc(src[codeAt:end], func(r rune) bool { return r == ' ' || r == '\t' || r == '\n' || r == '\r' })
			out = append(out, sqlStmt{Text: text, Start: codeAt, Words: words})
		}
		codeAt, words, atomic = -1, nil, 0
	}
	code := func(i int) {
		if codeAt < 0 {
			codeAt = i
		}
	}
	i := 0
	for i < len(src) {
		c := src[i]
		switch {
		case c == '-' && i+1 < len(src) && src[i+1] == '-':
			for i < len(src) && src[i] != '\n' {
				i++
			}
		case c == '/' && i+1 < len(src) && src[i+1] == '*':
			depth := 0
			for i < len(src) {
				if src[i] == '/' && i+1 < len(src) && src[i+1] == '*' {
					depth++
					i += 2
				} else if src[i] == '*' && i+1 < len(src) && src[i+1] == '/' {
					depth--
					i += 2
					if depth == 0 {
						break
					}
				} else {
					i++
				}
			}
		case c == '\'':
			code(i)
			i = skipQuoted(src, i, '\'', false)
		case c == '"':
			code(i)
			i = skipQuoted(src, i, '"', false)
		case c == '$':
			code(i)
			if tag := dollarTag(src, i); tag != "" {
				if end := strings.Index(src[i+len(tag):], tag); end >= 0 {
					i += len(tag) + end + len(tag)
				} else {
					i = len(src)
				}
			} else {
				i++
			}
		case isIdentByte(c, true):
			code(i)
			j := i + 1
			for j < len(src) && isIdentByte(src[j], false) {
				j++
			}
			w := strings.ToLower(src[i:j])
			if w == "e" && j < len(src) && src[j] == '\'' { // E'...' allows backslash escapes
				i = skipQuoted(src, j, '\'', true)
				continue
			}
			switch {
			case w == "atomic" && len(words) > 0 && words[len(words)-1] == "begin":
				atomic++
			case atomic > 0 && w == "case":
				atomic++
			case atomic > 0 && w == "end":
				atomic--
			}
			if len(words) < 4096 {
				words = append(words, w)
			}
			i = j
		case c == ';' && atomic == 0:
			flush(i)
			i++
		case c == ' ' || c == '\t' || c == '\n' || c == '\r':
			i++
		default:
			code(i)
			i++
		}
	}
	flush(len(src))
	return out
}

// endsTransaction: statements a read-only run refuses because they would end
// (or start) the transaction it runs in.
func (s sqlStmt) endsTransaction() bool {
	switch s.word(0) {
	case "begin", "start", "commit", "end", "abort":
		return true
	case "rollback": // ROLLBACK [WORK|TRANSACTION] TO [SAVEPOINT] x stays inside
		for _, w := range s.Words[1:min(len(s.Words), 4)] {
			if w == "to" {
				return false
			}
		}
		return true
	case "prepare":
		return s.word(1) == "transaction"
	}
	return false
}

// cursorable: a plain query whose rows can be read through a cursor, so a
// huge result is never read past maxRows.
func (s sqlStmt) cursorable() bool {
	switch s.word(0) {
	case "select", "values", "table", "with":
		return !s.has("insert", "update", "delete", "merge", "into")
	}
	return false
}

// ---------------------------------------------------------------- sessions

type sqlNotice struct {
	Severity string `json:"severity"`
	Message  string `json:"message"`
	Detail   string `json:"detail,omitempty"`
	Hint     string `json:"hint,omitempty"`
}

type sqlSession struct {
	ID, UserID, OrgID, ConnID string
	ReadOnly                  bool
	created                   time.Time

	run     sync.Mutex // held while a script runs
	db      *pgx.Conn
	mu      sync.Mutex // guards the fields below
	cancel  context.CancelFunc
	used    time.Time
	notices []sqlNotice
	closed  bool
}

type sqlSessions struct {
	mu sync.Mutex
	m  map[string]*sqlSession
}

func (ss *sqlSession) touch() {
	ss.mu.Lock()
	ss.used = time.Now()
	ss.mu.Unlock()
}

func (ss *sqlSession) busy() bool {
	ss.mu.Lock()
	defer ss.mu.Unlock()
	return ss.cancel != nil
}

func (ss *sqlSession) close() {
	ss.mu.Lock()
	if ss.closed {
		ss.mu.Unlock()
		return
	}
	ss.closed = true
	if ss.cancel != nil {
		ss.cancel()
	}
	ss.mu.Unlock()
	go func() {
		ss.run.Lock() // after a running script has stopped
		defer ss.run.Unlock()
		ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
		defer cancel()
		_ = ss.db.Close(ctx)
	}()
}

func (m *sqlSessions) get(id, userID, orgID string) (*sqlSession, error) {
	m.mu.Lock()
	defer m.mu.Unlock()
	ss := m.m[id]
	if ss == nil || ss.UserID != userID || ss.OrgID != orgID {
		return nil, &userError{404, "This SQL session has ended. Open a new one."}
	}
	return ss, nil
}

func (m *sqlSessions) drop(ss *sqlSession) {
	m.mu.Lock()
	if m.m[ss.ID] == ss {
		delete(m.m, ss.ID)
	}
	m.mu.Unlock()
	ss.close()
}

// sweep closes idle sessions; with a user, also that user's oldest idle
// sessions past the per-user limit.
func (m *sqlSessions) sweep(userID string) {
	m.mu.Lock()
	var gone, mine []*sqlSession
	now := time.Now()
	for _, ss := range m.m {
		ss.mu.Lock()
		idle := ss.cancel == nil && now.Sub(ss.used) > sqlIdleTimeout
		ss.mu.Unlock()
		if idle {
			gone = append(gone, ss)
			delete(m.m, ss.ID)
		} else if ss.UserID == userID {
			mine = append(mine, ss)
		}
	}
	if len(mine) >= sqlPerUser {
		sort.Slice(mine, func(i, j int) bool { return mine[i].used.Before(mine[j].used) })
		for _, ss := range mine[:len(mine)-sqlPerUser+1] {
			if !ss.busy() {
				gone = append(gone, ss)
				delete(m.m, ss.ID)
			}
		}
	}
	m.mu.Unlock()
	for _, ss := range gone {
		ss.close()
	}
}

// SQLSessionLoop closes idle SQL sessions until ctx ends.
func (s *Server) SQLSessionLoop(ctx context.Context) {
	t := time.NewTicker(time.Minute)
	defer t.Stop()
	for {
		select {
		case <-ctx.Done():
			s.sql.mu.Lock()
			all := s.sql.m
			s.sql.m = map[string]*sqlSession{}
			s.sql.mu.Unlock()
			for _, ss := range all {
				ss.close()
			}
			return
		case <-t.C:
			s.sql.sweep("")
		}
	}
}

// sqlAccess checks the permissions for SQL on a connection and says whether
// the member may write.
func (s *Server) sqlAccess(r *http.Request, c *OrgCtx, connID string) (*Conn, bool, error) {
	if err := c.Need("connection", "use"); err != nil {
		return nil, false, err
	}
	if err := c.Need("query", "run"); err != nil {
		return nil, false, err
	}
	conn, err := s.getConn(r.Context(), c.Org.ID, connID)
	if err != nil {
		return nil, false, err
	}
	return conn, !conn.ReadOnly && c.Can("query", "write"), nil
}

func (s *Server) openSQLSession(ctx context.Context, c *OrgCtx, conn *Conn, writable bool) (*sqlSession, error) {
	s.sql.sweep(c.User.ID)
	s.sql.mu.Lock()
	n := len(s.sql.m)
	s.sql.mu.Unlock()
	if n >= sqlMaxSessions {
		return nil, &userError{503, "Too many open SQL sessions on this Hub. Try again in a few minutes."}
	}
	pw, err := s.password(conn)
	if err != nil {
		return nil, userErr("%v", err)
	}
	ss := &sqlSession{ID: token(16), UserID: c.User.ID, OrgID: c.Org.ID, ConnID: conn.ID, ReadOnly: !writable, created: time.Now(), used: time.Now()}
	if err := ss.connect(ctx, conn, pw); err != nil {
		return nil, err
	}
	s.sql.mu.Lock()
	s.sql.m[ss.ID] = ss
	s.sql.mu.Unlock()
	return ss, nil
}

func (ss *sqlSession) connect(ctx context.Context, conn *Conn, pw string) error {
	db, err := pgConnectWith(ctx, conn, pw, ss.ReadOnly, func(cfg *pgx.ConnConfig) {
		cfg.OnNotice = func(_ *pgconn.PgConn, n *pgconn.Notice) {
			ss.mu.Lock()
			if len(ss.notices) < 1000 {
				ss.notices = append(ss.notices, sqlNotice{n.Severity, n.Message, n.Detail, n.Hint})
			}
			ss.mu.Unlock()
		}
	})
	ss.db = db
	return err
}

// ---------------------------------------------------------------- running

type sqlField struct {
	Name     string `json:"name"`
	Type     uint32 `json:"type"`
	TypeName string `json:"typeName"`
}

type stmtResult struct {
	Statement int        `json:"statement"` // index in the script
	Command   string     `json:"command"`
	RowCount  *int64     `json:"rowCount"` // nil when only the first rows were read
	Fields    []sqlField `json:"fields"`
	Rows      [][]any    `json:"rows"`
	Truncated bool       `json:"truncated"`
	Ms        int64      `json:"ms"`
}

type sqlRunError struct {
	Message   string `json:"message"`
	Code      string `json:"code,omitempty"`
	Detail    string `json:"detail,omitempty"`
	Hint      string `json:"hint,omitempty"`
	Position  int    `json:"position,omitempty"` // 1-based, in characters of the whole script
	Statement int    `json:"statement"`
}

type sqlRunOutput struct {
	Results    []stmtResult `json:"results"`
	Error      *sqlRunError `json:"error"`
	Notices    []sqlNotice  `json:"notices"`
	Statements int          `json:"statements"`
	Ms         int64        `json:"ms"`
	TxStatus   string       `json:"txStatus"` // idle, transaction, failed
	ReadOnly   bool         `json:"readOnly"`
	Closed     bool         `json:"closed,omitempty"` // the connection broke; open a new session
}

func txStatus(db *pgx.Conn) string {
	switch db.PgConn().TxStatus() {
	case 'T':
		return "transaction"
	case 'E':
		return "failed"
	}
	return "idle"
}

func (ss *sqlSession) typeName(oid uint32) string {
	if t, ok := ss.db.TypeMap().TypeForOID(oid); ok {
		return t.Name
	}
	return fmt.Sprint(oid)
}

// readResult reads one result, keeping at most maxRows rows.
func (ss *sqlSession) readResult(rr *pgconn.ResultReader, maxRows int, counted bool) (stmtResult, error) {
	fds := rr.FieldDescriptions()
	res := stmtResult{Fields: []sqlField{}, Rows: [][]any{}}
	for _, f := range fds {
		res.Fields = append(res.Fields, sqlField{f.Name, f.DataTypeOID, ss.typeName(f.DataTypeOID)})
	}
	for rr.NextRow() {
		if len(res.Rows) >= maxRows {
			res.Truncated = true
			continue
		}
		vals := rr.Values()
		row := make([]any, len(vals))
		for i, v := range vals {
			if len(v) > maxCellBytes {
				cut := maxCellBytes
				for cut > 0 && !utf8.RuneStart(v[cut]) {
					cut--
				}
				row[i] = string(v[:cut]) + "… (cut at 256 KB)"
				continue
			}
			row[i] = textValue(fds[i].DataTypeOID, v)
		}
		res.Rows = append(res.Rows, row)
	}
	tag, err := rr.Close()
	if err != nil {
		return res, err
	}
	res.Command = strings.Fields(tag.String() + " ")[0]
	if counted {
		// tags like EXPLAIN, SHOW and FETCH carry no count: count the rows
		n := tag.RowsAffected()
		switch {
		case n == 0 && len(fds) > 0 && res.Truncated:
			return res, nil // more than we read
		case n == 0 && len(fds) > 0:
			n = int64(len(res.Rows))
		}
		res.RowCount = &n
	}
	return res, nil
}

// exec runs SQL text that is one statement (or our own fixed commands) and
// returns its last result.
func (ss *sqlSession) exec(ctx context.Context, text string, maxRows int) (stmtResult, error) {
	mr := ss.db.PgConn().Exec(ctx, text)
	var last stmtResult
	var err error
	for mr.NextResult() {
		last, err = ss.readResult(mr.ResultReader(), maxRows, true)
		if err != nil {
			break
		}
	}
	if cerr := mr.Close(); err == nil {
		err = cerr
	}
	return last, err
}

const cursorPrefix = "DECLARE ore_hub_rows NO SCROLL CURSOR FOR "

// runStmt runs one statement; plain queries go through a cursor so only
// maxRows+1 rows are ever read. posShift says how many characters our own
// text adds before the statement (for error positions).
func (ss *sqlSession) runStmt(ctx context.Context, st sqlStmt, maxRows int) (res stmtResult, posShift int, err error) {
	if !st.cursorable() {
		res, err = ss.exec(ctx, st.Text, maxRows)
		return res, 0, err
	}
	own := ss.db.PgConn().TxStatus() == 'I' // outside a transaction a cursor needs one
	if own {
		if _, err = ss.exec(ctx, "BEGIN", 0); err != nil {
			return res, 0, err
		}
	}
	finish := func(err error) error {
		if own {
			end := "COMMIT"
			if err != nil || ss.db.PgConn().TxStatus() == 'E' {
				end = "ROLLBACK"
			}
			if _, e := ss.exec(context.WithoutCancel(ctx), end, 0); err == nil {
				err = e
			}
		}
		return err
	}
	if _, err = ss.exec(ctx, cursorPrefix+st.Text, 0); err != nil {
		return res, utf8.RuneCountInString(cursorPrefix), finish(err)
	}
	res, err = ss.exec(ctx, fmt.Sprintf("FETCH FORWARD %d FROM ore_hub_rows", maxRows+1), maxRows)
	if err == nil {
		res.Command = strings.ToUpper(st.word(0))
		if res.Command == "WITH" || res.Command == "VALUES" || res.Command == "TABLE" {
			res.Command = "SELECT"
		}
		res.RowCount = nil
		if !res.Truncated {
			n := int64(len(res.Rows))
			res.RowCount = &n
		}
		_, err = ss.exec(ctx, "CLOSE ore_hub_rows", 0)
	}
	return res, 0, finish(err)
}

func runError(err error, script string, st sqlStmt, idx, posShift int) *sqlRunError {
	e := &sqlRunError{Message: pgMessage(err), Statement: idx}
	var pe *pgconn.PgError
	if errors.As(err, &pe) {
		e.Code, e.Detail, e.Hint = pe.Code, pe.Detail, pe.Hint
		if p := int(pe.Position) - posShift; pe.Position > 0 && p > 0 {
			e.Position = utf8.RuneCountInString(script[:st.Start]) + p
		}
		if pe.Code == "57014" && strings.Contains(pe.Message, "user request") {
			e.Message = "Stopped: the query was cancelled."
		}
	}
	return e
}

// runScript runs every statement of a script in order and stops at the first error.
func (ss *sqlSession) runScript(ctx context.Context, script string, maxRows int) sqlRunOutput {
	t0 := time.Now()
	stmts := splitSQL(script)
	out := sqlRunOutput{Results: []stmtResult{}, Notices: []sqlNotice{}, Statements: len(stmts), ReadOnly: ss.ReadOnly}
	ss.mu.Lock()
	ss.notices = nil
	ss.mu.Unlock()

	if ss.ReadOnly {
		for i, st := range stmts {
			if st.endsTransaction() {
				out.Error = &sqlRunError{Statement: i, Position: utf8.RuneCountInString(script[:st.Start]) + 1,
					Message: "This session is read-only, so transaction commands (BEGIN, COMMIT, ROLLBACK …) can't be used: every run is one read-only transaction that is rolled back."}
				out.TxStatus = txStatus(ss.db)
				return out
			}
		}
		// after a query the transaction can no longer be switched to READ WRITE
		if _, err := ss.exec(ctx, "BEGIN TRANSACTION READ ONLY; SELECT 1", 0); err != nil {
			out.Error = &sqlRunError{Message: pgMessage(err)}
			_, _ = ss.exec(context.WithoutCancel(ctx), "ROLLBACK", 0)
			out.Closed = ss.db.IsClosed()
			return out
		}
	}
	for i, st := range stmts {
		s0 := time.Now()
		res, shift, err := ss.runStmt(ctx, st, maxRows)
		if err != nil {
			out.Error = runError(err, script, st, i, shift)
			break
		}
		res.Statement, res.Ms = i, time.Since(s0).Milliseconds()
		out.Results = append(out.Results, res)
	}
	if ss.ReadOnly && !ss.db.IsClosed() {
		_, _ = ss.exec(context.WithoutCancel(ctx), "ROLLBACK", 0)
	}
	out.Ms = time.Since(t0).Milliseconds()
	out.Closed = ss.db.IsClosed()
	if !out.Closed {
		out.TxStatus = txStatus(ss.db)
	}
	ss.mu.Lock()
	out.Notices = append(out.Notices, ss.notices...)
	ss.notices = nil
	ss.mu.Unlock()
	return out
}

// run takes the session for one script, with cancel and the run limit.
func (ss *sqlSession) start(r *http.Request) (context.Context, func(), error) {
	if !ss.run.TryLock() {
		return nil, nil, &userError{409, "A query is still running in this session. Stop it or wait."}
	}
	ctx, cancel := context.WithTimeout(r.Context(), sqlRunLimit)
	ss.mu.Lock()
	if ss.closed {
		ss.mu.Unlock()
		cancel()
		ss.run.Unlock()
		return nil, nil, &userError{404, "This SQL session has ended. Open a new one."}
	}
	ss.cancel, ss.used = cancel, time.Now()
	ss.mu.Unlock()
	return ctx, func() {
		ss.mu.Lock()
		ss.cancel, ss.used = nil, time.Now()
		ss.mu.Unlock()
		cancel()
		ss.run.Unlock()
	}, nil
}

func clampRows(n int) int {
	if n <= 0 {
		return defaultMaxRows
	}
	return min(n, maxMaxRows)
}

func (s *Server) recordRun(r *http.Request, c *OrgCtx, connID, script string, out sqlRunOutput) {
	act := activity{OrgID: c.Org.ID, UserID: c.User.ID, Kind: "sql", ConnectionID: connID, Text: script, Ms: out.Ms}
	if out.Error != nil {
		act.Error = out.Error.Message
	} else {
		var n int64
		for _, x := range out.Results {
			if x.RowCount != nil {
				n += *x.RowCount
			} else {
				n += int64(len(x.Rows))
			}
		}
		act.OK, act.Rows = true, &n
	}
	s.record(r.Context(), act)
}

// ---------------------------------------------------------------- handlers

// POST sql/sessions {connectionId}
func (s *Server) handleOpenSQLSession(r *http.Request, c *OrgCtx) (any, error) {
	in, err := decode[struct {
		ConnectionID string `json:"connectionId"`
	}](r)
	if err != nil {
		return nil, err
	}
	conn, writable, err := s.sqlAccess(r, c, in.ConnectionID)
	if err != nil {
		return nil, err
	}
	ss, err := s.openSQLSession(r.Context(), c, conn, writable)
	if err != nil {
		return nil, err
	}
	var server, db, user string
	_ = ss.db.QueryRow(r.Context(), "SELECT current_setting('server_version'), current_database(), current_user").Scan(&server, &db, &user)
	return map[string]any{"id": ss.ID, "readOnly": ss.ReadOnly, "txStatus": txStatus(ss.db), "server": server, "database": db, "user": user,
		"idleTimeoutSec": int(sqlIdleTimeout.Seconds()), "maxRows": maxMaxRows}, nil
}

// sessionFor finds the caller's session and checks that their access still allows it.
func (s *Server) sessionFor(r *http.Request, c *OrgCtx) (*sqlSession, error) {
	ss, err := s.sql.get(r.PathValue("id"), c.User.ID, c.Org.ID)
	if err != nil {
		return nil, err
	}
	_, writable, err := s.sqlAccess(r, c, ss.ConnID)
	if err == nil && !ss.ReadOnly && !writable {
		err = forbidden("Your access to this connection is now read-only. Open a new session.")
	}
	if err != nil {
		s.sql.drop(ss)
		return nil, err
	}
	return ss, nil
}

// POST sql/sessions/{id}/run {sql, maxRows}
func (s *Server) handleRunSQLSession(r *http.Request, c *OrgCtx) (any, error) {
	in, err := decode[struct {
		SQL     string `json:"sql"`
		MaxRows int    `json:"maxRows"`
	}](r)
	if err == nil && (strings.TrimSpace(in.SQL) == "" || len(in.SQL) > 1_000_000) {
		err = userErr("Send {sql} with up to 1 MB of SQL.")
	}
	if err != nil {
		return nil, err
	}
	ss, err := s.sessionFor(r, c)
	if err != nil {
		return nil, err
	}
	ctx, done, err := ss.start(r)
	if err != nil {
		return nil, err
	}
	out := ss.runScript(ctx, in.SQL, clampRows(in.MaxRows))
	done()
	if out.Closed {
		s.sql.drop(ss)
	}
	s.recordRun(r, c, ss.ConnID, in.SQL, out)
	return out, nil
}

// POST sql/sessions/{id}/cancel: stops the running script (PostgreSQL cancel request).
func (s *Server) handleCancelSQLSession(r *http.Request, c *OrgCtx) (any, error) {
	ss, err := s.sql.get(r.PathValue("id"), c.User.ID, c.Org.ID)
	if err != nil {
		return nil, err
	}
	ss.mu.Lock()
	cancel := ss.cancel
	ss.mu.Unlock()
	if cancel != nil {
		cancel()
	}
	return map[string]bool{"running": cancel != nil}, nil
}

// DELETE sql/sessions/{id}: closes it; an open transaction is rolled back.
func (s *Server) handleCloseSQLSession(r *http.Request, c *OrgCtx) (any, error) {
	if ss, err := s.sql.get(r.PathValue("id"), c.User.ID, c.Org.ID); err == nil {
		s.sql.drop(ss)
	}
	return nil, nil
}

// handleSQL (POST sql {connectionId, sql}) is the one-shot form: a session
// for one script, with the same rules. Kept for the API's existing callers.
func (s *Server) handleSQL(w http.ResponseWriter, r *http.Request) {
	s.org("", func(r *http.Request, c *OrgCtx) (any, error) {
		in, err := decode[struct {
			ConnectionID string `json:"connectionId"`
			SQL          string `json:"sql"`
			MaxRows      int    `json:"maxRows"`
		}](r)
		if err == nil && (strings.TrimSpace(in.SQL) == "" || len(in.SQL) > 1_000_000) {
			err = userErr("Send {connectionId, sql}.")
		}
		if err != nil {
			return nil, err
		}
		conn, writable, err := s.sqlAccess(r, c, in.ConnectionID)
		if err != nil {
			return nil, err
		}
		ss, err := s.openSQLSession(r.Context(), c, conn, writable)
		if err != nil {
			return nil, err
		}
		defer s.sql.drop(ss)
		ctx, done, err := ss.start(r)
		if err != nil {
			return nil, err
		}
		out := ss.runScript(ctx, in.SQL, clampRows(in.MaxRows))
		done()
		s.recordRun(r, c, conn.ID, in.SQL, out)
		return out, nil
	})(w, r)
}

// ---------------------------------------------------------------- schema

type schemaColumn struct {
	Name    string `json:"name"`
	Type    string `json:"type"`
	NotNull bool   `json:"notNull"`
	Default string `json:"default,omitempty"`
	PK      bool   `json:"pk,omitempty"`
}

type schemaRelation struct {
	Schema  string         `json:"schema"`
	Name    string         `json:"name"`
	Kind    string         `json:"kind"` // table, view, matview, foreign, partitioned
	Rows    int64          `json:"rows"` // planner estimate, -1 if never analyzed
	Bytes   int64          `json:"bytes"`
	Comment string         `json:"comment,omitempty"`
	Columns []schemaColumn `json:"columns"`
	Indexes []string       `json:"indexes"`
	oid     uint32
}

type schemaFunction struct {
	Schema string `json:"schema"`
	Name   string `json:"name"`
	Args   string `json:"args"`
	Result string `json:"result"`
	Kind   string `json:"kind"` // function, procedure, aggregate, window
}

const maxSchemaRelations = 5000

// GET sql/schema?connection=ID: what the schema tree and autocompletion show.
func (s *Server) handleSQLSchema(r *http.Request, c *OrgCtx) (any, error) {
	conn, _, err := s.sqlAccess(r, c, r.URL.Query().Get("connection"))
	if err != nil {
		return nil, err
	}
	pw, err := s.password(conn)
	if err != nil {
		return nil, userErr("%v", err)
	}
	ctx, cancel := context.WithTimeout(r.Context(), 30*time.Second)
	defer cancel()
	db, err := pgConnect(ctx, conn, pw, true)
	if err != nil {
		return nil, err
	}
	defer db.Close(context.Background())

	const userNs = `n.nspname NOT IN ('pg_catalog','information_schema') AND n.nspname !~ '^pg_toast' AND n.nspname !~ '^pg_temp'`
	var schemas, path []string
	if err := db.QueryRow(ctx, `SELECT coalesce(array_agg(nspname::text ORDER BY nspname), '{}'), current_schemas(false)::text[]
		FROM pg_namespace n WHERE `+userNs).Scan(&schemas, &path); err != nil {
		return nil, userErr("%s", pgMessage(err))
	}

	rows, err := db.Query(ctx, `SELECT c.oid, n.nspname, c.relname, c.relkind::text, c.reltuples::bigint,
		CASE WHEN c.relkind IN ('r','m','p') THEN pg_total_relation_size(c.oid) ELSE 0 END, coalesce(obj_description(c.oid, 'pg_class'), '')
		FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
		WHERE c.relkind IN ('r','p','v','m','f') AND `+userNs+` ORDER BY 2, 3 LIMIT $1`, maxSchemaRelations+1)
	if err != nil {
		return nil, userErr("%s", pgMessage(err))
	}
	kinds := map[string]string{"r": "table", "p": "partitioned", "v": "view", "m": "matview", "f": "foreign"}
	rels := []*schemaRelation{}
	byOID := map[uint32]*schemaRelation{}
	for rows.Next() {
		x := &schemaRelation{Columns: []schemaColumn{}, Indexes: []string{}}
		var kind string
		if err := rows.Scan(&x.oid, &x.Schema, &x.Name, &kind, &x.Rows, &x.Bytes, &x.Comment); err != nil {
			rows.Close()
			return nil, err
		}
		x.Kind = kinds[kind]
		rels = append(rels, x)
		byOID[x.oid] = x
	}
	rows.Close()
	truncated := len(rels) > maxSchemaRelations
	if truncated {
		delete(byOID, rels[maxSchemaRelations].oid)
		rels = rels[:maxSchemaRelations]
	}
	oids := make([]uint32, 0, len(rels))
	for _, x := range rels {
		oids = append(oids, x.oid)
	}

	rows, err = db.Query(ctx, `SELECT a.attrelid, a.attname, format_type(a.atttypid, a.atttypmod), a.attnotnull,
		coalesce(pg_get_expr(d.adbin, d.adrelid), ''),
		EXISTS (SELECT 1 FROM pg_index i WHERE i.indrelid = a.attrelid AND i.indisprimary AND a.attnum = ANY(i.indkey))
		FROM pg_attribute a LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum
		WHERE a.attrelid = ANY($1::oid[]) AND a.attnum > 0 AND NOT a.attisdropped ORDER BY a.attrelid, a.attnum`, oids)
	if err != nil {
		return nil, userErr("%s", pgMessage(err))
	}
	for rows.Next() {
		var oid uint32
		var col schemaColumn
		if err := rows.Scan(&oid, &col.Name, &col.Type, &col.NotNull, &col.Default, &col.PK); err != nil {
			rows.Close()
			return nil, err
		}
		if x := byOID[oid]; x != nil {
			x.Columns = append(x.Columns, col)
		}
	}
	rows.Close()

	rows, err = db.Query(ctx, `SELECT i.indrelid, pg_get_indexdef(i.indexrelid) FROM pg_index i
		WHERE i.indrelid = ANY($1::oid[]) ORDER BY i.indrelid, i.indisprimary DESC, i.indexrelid`, oids)
	if err != nil {
		return nil, userErr("%s", pgMessage(err))
	}
	for rows.Next() {
		var oid uint32
		var def string
		if err := rows.Scan(&oid, &def); err != nil {
			rows.Close()
			return nil, err
		}
		if x := byOID[oid]; x != nil {
			x.Indexes = append(x.Indexes, def)
		}
	}
	rows.Close()

	funcs := []schemaFunction{}
	rows, err = db.Query(ctx, `SELECT n.nspname, p.proname, pg_get_function_identity_arguments(p.oid), coalesce(pg_get_function_result(p.oid), ''), p.prokind::text
		FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace
		WHERE `+userNs+` AND NOT EXISTS (SELECT 1 FROM pg_depend d WHERE d.objid = p.oid AND d.deptype = 'e')
		ORDER BY 1, 2 LIMIT 2000`)
	if err != nil {
		return nil, userErr("%s", pgMessage(err))
	}
	fkinds := map[string]string{"f": "function", "p": "procedure", "a": "aggregate", "w": "window"}
	for rows.Next() {
		var f schemaFunction
		var k string
		if err := rows.Scan(&f.Schema, &f.Name, &f.Args, &f.Result, &k); err != nil {
			rows.Close()
			return nil, err
		}
		f.Kind = fkinds[k]
		funcs = append(funcs, f)
	}
	rows.Close()
	if err := rows.Err(); err != nil {
		log.Printf("schema: %v", err)
	}
	return map[string]any{"schemas": schemas, "searchPath": path, "relations": rels, "functions": funcs, "truncated": truncated}, nil
}

// pgConnectWith is pgConnect with extra settings; cancelling the context
// sends PostgreSQL a cancel request instead of breaking the connection.
func pgConnectWith(ctx context.Context, c *Conn, pw string, readOnly bool, tweak func(*pgx.ConnConfig)) (*pgx.Conn, error) {
	return pgConnectCfg(ctx, c, pw, readOnly, func(cfg *pgx.ConnConfig) {
		cfg.BuildContextWatcherHandler = func(pc *pgconn.PgConn) ctxwatch.Handler {
			return &pgconn.CancelRequestContextWatcherHandler{Conn: pc, CancelRequestDelay: 0, DeadlineDelay: 5 * time.Second}
		}
		if tweak != nil {
			tweak(cfg)
		}
	})
}
