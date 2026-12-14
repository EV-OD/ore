package hub

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"log"
	"math"
	"net"
	"net/http"
	"regexp"
	"strconv"
	"strings"
	"time"

	"github.com/EV-OD/ore/hub/internal/engine"
	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgconn"
)

// ---- environments

func (s *Server) handleCreateEnv(r *http.Request, c *OrgCtx) (any, error) {
	in, err := decode[struct{ Name, Description string }](r)
	if err != nil {
		return nil, err
	}
	n := strings.TrimSpace(in.Name)
	if n == "" || len(n) > 60 {
		return nil, userErr("name: use 1 to 60 characters")
	}
	id := newID()
	_, err = s.db.ExecContext(r.Context(), "INSERT INTO environment (id, organization_id, name, description, created_by, created_at) VALUES (?,?,?,?,?,?)",
		id, c.Org.ID, n, nilIfEmpty(strings.TrimSpace(in.Description)), c.User.ID, nowMs())
	return map[string]string{"id": id}, err
}

func (s *Server) handleDeleteEnv(r *http.Request, c *OrgCtx) (any, error) {
	_, err := s.db.ExecContext(r.Context(), "DELETE FROM environment WHERE id=? AND organization_id=?", r.PathValue("id"), c.Org.ID)
	go s.syncCaptures()
	return nil, err
}

// ---- connections

type Conn struct {
	ID, OrgID, EnvID, Name, Host, Database, Username, SSLMode string
	Port                                                      int
	PasswordEnc                                               sql.NullString
	Replication, ReadOnly                                     bool
	CaptureTables                                             sql.NullString
	CaptureSnapshot                                           bool
	AgentID                                                   sql.NullString // dialed through this agent
	dial                                                      func(ctx context.Context, network, addr string) (net.Conn, error)
}

const connCols = "id, organization_id, environment_id, name, host, port, database, username, password_enc, sslmode, replication, read_only, capture_tables, capture_snapshot, agent_id"

func scanConn(row interface{ Scan(...any) error }) (*Conn, error) {
	var c Conn
	err := row.Scan(&c.ID, &c.OrgID, &c.EnvID, &c.Name, &c.Host, &c.Port, &c.Database, &c.Username, &c.PasswordEnc, &c.SSLMode, &c.Replication, &c.ReadOnly, &c.CaptureTables, &c.CaptureSnapshot, &c.AgentID)
	return &c, err
}

func (s *Server) getConn(ctx context.Context, orgID, id string) (*Conn, error) {
	c, err := scanConn(s.db.QueryRowContext(ctx, "SELECT "+connCols+" FROM connection WHERE id=? AND organization_id=?", id, orgID))
	if err != nil {
		return nil, notFound("Connection")
	}
	s.attachAgent(c)
	return c, nil
}

// attachAgent makes a connection with an agent dial through it.
func (s *Server) attachAgent(c *Conn) {
	if c.AgentID.Valid && c.AgentID.String != "" {
		c.dial = s.agentDialer(c.OrgID, c.AgentID.String)
	}
}

// tunnelDial answers the engine's tunnel: oredb (capture, wal-dump, mirror)
// wants the database of connection connID, which is behind an agent. Only
// replication connections with an agent are reachable this way.
func (s *Server) tunnelDial(ctx context.Context, connID string) (net.Conn, error) {
	var org string
	if s.db.QueryRowContext(ctx, "SELECT organization_id FROM connection WHERE id=? AND agent_id IS NOT NULL AND replication=1", connID).Scan(&org) != nil {
		return nil, errors.New("no replication connection through an agent with that id")
	}
	c, err := s.getConn(ctx, org, connID)
	if err != nil {
		return nil, err
	}
	return c.dial(ctx, "tcp", net.JoinHostPort(c.Host, strconv.Itoa(c.Port)))
}

// TunnelLoop keeps the engine's tunnel to agents open (see engine/tunnel.go).
func (s *Server) TunnelLoop(ctx context.Context) { s.engine.ServeTunnel(ctx, s.tunnelDial) }

func (c *Conn) Tables() []string {
	if !c.CaptureTables.Valid {
		return nil
	}
	return splitRoles(c.CaptureTables.String)
}

func (s *Server) password(c *Conn) (string, error) {
	if !c.PasswordEnc.Valid || c.PasswordEnc.String == "" {
		return "", nil
	}
	return s.sealer.Open(c.PasswordEnc.String)
}

// oredbConn is the connection string for oredb; the password goes in PGPASSWORD, never on the command line.
// Behind an agent it has no host or port: the engine adds its tunnel's (see tunnel).
func (c *Conn) oredbConn() string {
	if c.tunnel() {
		return fmt.Sprintf("user=%s dbname=%s", c.Username, c.Database)
	}
	return fmt.Sprintf("host=%s port=%d user=%s dbname=%s", c.Host, c.Port, c.Username, c.Database)
}

// tunnel: oredb on the engine reaches this database through the Hub and the connection's agent.
func (c *Conn) tunnel() bool { return c.AgentID.Valid && c.AgentID.String != "" }

// public is what the browser may see: no password, and host details only for people who can edit.
func (c *Conn) public(canEdit bool) map[string]any {
	m := map[string]any{
		"id": c.ID, "environmentId": c.EnvID, "name": c.Name, "database": c.Database,
		"replication": c.Replication, "readOnly": c.ReadOnly, "hasPassword": c.PasswordEnc.Valid && c.PasswordEnc.String != "",
		"captureTables": orEmpty(c.Tables()), "captureSnapshot": c.CaptureSnapshot, "agentId": c.AgentID.String,
	}
	if canEdit {
		m["host"], m["port"], m["username"], m["sslmode"] = c.Host, c.Port, c.Username, c.SSLMode
	}
	return m
}

func orEmpty(x []string) []string {
	if x == nil {
		return []string{}
	}
	return x
}

func (s *Server) listConns(ctx context.Context, orgID string) ([]*Conn, error) {
	rows, err := s.db.QueryContext(ctx, "SELECT "+connCols+" FROM connection WHERE organization_id=? ORDER BY name", orgID)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var out []*Conn
	for rows.Next() {
		c, err := scanConn(rows)
		if err != nil {
			return nil, err
		}
		out = append(out, c)
	}
	return out, rows.Err()
}

// GET connections: environments, connections, and capture status from the engine.
func (s *Server) handleConnections(r *http.Request, c *OrgCtx) (any, error) {
	envs, err := s.db.rows(r.Context(), "SELECT id, name, description FROM environment WHERE organization_id=? ORDER BY name", c.Org.ID)
	if err != nil {
		return nil, err
	}
	conns, err := s.listConns(r.Context(), c.Org.ID)
	if err != nil {
		return nil, err
	}
	canEdit := c.Can("connection", "update") || c.Can("connection", "create")
	pub := []map[string]any{}
	capturing := false
	for _, x := range conns {
		pub = append(pub, x.public(canEdit))
		capturing = capturing || len(x.Tables()) > 0
	}
	status := map[string]engine.CaptureStatus{}
	if capturing {
		ctx, cancel := context.WithTimeout(r.Context(), 3*time.Second)
		if st, err := s.engine.Captures(ctx); err == nil {
			for _, x := range st {
				status[x.ID] = x
			}
		}
		cancel()
	}
	return map[string]any{"environments": envs, "connections": pub, "capture": status}, nil
}

type connInput struct {
	EnvironmentID string `json:"environmentId"`
	AgentID       string `json:"agentId"` // empty: the Hub dials the host itself
	Name, Host    string
	Port          json.Number
	Database      string
	Username      string
	Password      string
	SSLMode       string `json:"sslmode"`
	Replication   bool
	ReadOnly      bool `json:"readOnly"`
}

var (
	hostRe  = regexp.MustCompile(`^[A-Za-z0-9.\-:_\[\]]+$`)
	identRe = regexp.MustCompile(`^[^\s'"\\]+$`)
)

func (in *connInput) check() (int, error) {
	in.Name, in.Host, in.Database, in.Username = strings.TrimSpace(in.Name), strings.TrimSpace(in.Host), strings.TrimSpace(in.Database), strings.TrimSpace(in.Username)
	switch {
	case in.EnvironmentID == "":
		return 0, userErr("environment: required")
	case in.Name == "" || len(in.Name) > 60:
		return 0, userErr("name: use 1 to 60 characters")
	case in.Host == "" || len(in.Host) > 255 || !hostRe.MatchString(in.Host):
		return 0, userErr("host: letters, digits, dots, dashes and colons")
	case in.Database == "" || len(in.Database) > 63 || !identRe.MatchString(in.Database):
		return 0, userErr("database: no spaces or quotes")
	case in.Username == "" || len(in.Username) > 63 || !identRe.MatchString(in.Username):
		return 0, userErr("user: no spaces or quotes")
	case len(in.Password) > 500:
		return 0, userErr("password: at most 500 characters")
	case !contains([]string{"disable", "prefer", "require", "verify-full"}, in.SSLMode):
		return 0, userErr("sslmode: disable, prefer, require or verify-full")
	}
	port, err := strconv.Atoi(string(in.Port))
	if err != nil || port < 1 || port > 65535 {
		return 0, userErr("port: 1 to 65535")
	}
	return port, nil
}

// POST connections (create) and PUT connections/{id} (update).
func (s *Server) handleSaveConn(r *http.Request, c *OrgCtx) (any, error) {
	id := r.PathValue("id")
	if err := c.Need("connection", map[bool]string{true: "update", false: "create"}[id != ""]); err != nil {
		return nil, err
	}
	in, err := decode[connInput](r)
	if err != nil {
		return nil, err
	}
	port, err := in.check()
	if err != nil {
		return nil, err
	}
	var n int
	_ = s.db.QueryRowContext(r.Context(), "SELECT count(*) FROM environment WHERE id=? AND organization_id=?", in.EnvironmentID, c.Org.ID).Scan(&n)
	if n == 0 {
		return nil, notFound("Environment")
	}
	agentID, err := s.checkAgent(r.Context(), c.Org.ID, in.AgentID)
	if err != nil {
		return nil, err
	}
	if id == "" {
		var pw any
		if in.Password != "" {
			pw = s.sealer.Seal(in.Password)
		}
		_, err = s.db.ExecContext(r.Context(), `INSERT INTO connection (id, organization_id, environment_id, name, host, port, database, username, password_enc, sslmode, replication, read_only, agent_id, created_by, created_at)
			VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)`, newID(), c.Org.ID, in.EnvironmentID, in.Name, in.Host, port, in.Database, in.Username, pw, in.SSLMode, in.Replication, in.ReadOnly, agentID, c.User.ID, nowMs())
		return nil, err
	}
	q := "UPDATE connection SET environment_id=?, name=?, host=?, port=?, database=?, username=?, sslmode=?, replication=?, read_only=?, agent_id=?"
	args := []any{in.EnvironmentID, in.Name, in.Host, port, in.Database, in.Username, in.SSLMode, in.Replication, in.ReadOnly, agentID}
	if in.Password != "" { // an empty password field keeps the stored one
		q += ", password_enc=?"
		args = append(args, s.sealer.Seal(in.Password))
	}
	res, err := s.db.ExecContext(r.Context(), q+" WHERE id=? AND organization_id=?", append(args, id, c.Org.ID)...)
	if err != nil {
		return nil, err
	}
	if n, _ := res.RowsAffected(); n == 0 {
		return nil, notFound("Connection")
	}
	go s.syncCaptures() // a new password, host or table list restarts its capture
	return nil, nil
}

// checkAgent checks an agent id from a form belongs to the organization; "" is no agent.
func (s *Server) checkAgent(ctx context.Context, orgID, id string) (sql.NullString, error) {
	if id == "" {
		return sql.NullString{}, nil
	}
	var n int
	_ = s.db.QueryRowContext(ctx, "SELECT count(*) FROM agent WHERE id=? AND organization_id=?", id, orgID).Scan(&n)
	if n == 0 {
		return sql.NullString{}, notFound("Agent")
	}
	return sql.NullString{String: id, Valid: true}, nil
}

func (s *Server) handleDeleteConn(r *http.Request, c *OrgCtx) (any, error) {
	_, err := s.db.ExecContext(r.Context(), "DELETE FROM connection WHERE id=? AND organization_id=?", r.PathValue("id"), c.Org.ID)
	go s.syncCaptures()
	return nil, err
}

func quoteDSN(v string) string {
	return "'" + strings.NewReplacer(`\`, `\\`, `'`, `\'`).Replace(v) + "'"
}

// pgConnect opens a session on a member's database with the Hub's limits.
func pgConnect(ctx context.Context, c *Conn, pw string, readOnly bool) (*pgx.Conn, error) {
	return pgConnectCfg(ctx, c, pw, readOnly, nil)
}

func pgConnectCfg(ctx context.Context, c *Conn, pw string, readOnly bool, tweak func(*pgx.ConnConfig)) (*pgx.Conn, error) {
	dsn := fmt.Sprintf("host=%s port=%d dbname=%s user=%s sslmode=%s connect_timeout=8 application_name=ore-hub",
		quoteDSN(c.Host), c.Port, quoteDSN(c.Database), quoteDSN(c.Username), c.SSLMode)
	if pw != "" {
		dsn += " password=" + quoteDSN(pw)
	}
	cfg, err := pgx.ParseConfig(dsn)
	if err != nil {
		return nil, userErr("%v", err)
	}
	if c.AgentID.Valid && c.AgentID.String != "" {
		if c.dial == nil { // never dial an agent's "localhost" from the Hub's machine
			return nil, userErr("internal error: no route to this connection's agent")
		}
		cfg.DialFunc = c.dial
		// the agent resolves names: its "localhost" and private DNS are not the Hub's
		cfg.LookupFunc = func(_ context.Context, host string) ([]string, error) { return []string{host}, nil }
	}
	cfg.RuntimeParams["statement_timeout"] = statementTimeout
	if readOnly {
		cfg.RuntimeParams["default_transaction_read_only"] = "on"
	}
	if tweak != nil {
		tweak(cfg)
	}
	conn, err := pgx.ConnectConfig(ctx, cfg)
	if err != nil {
		return nil, userErr("%s", pgMessage(err))
	}
	return conn, nil
}

func pgMessage(err error) string {
	var pe *pgconn.PgError
	if errors.As(err, &pe) {
		return pe.Message
	}
	msg := err.Error()
	// "failed to connect to `user=x database=y`: 127.0.0.1:5432 (h): dial error: ..." -> the useful tail
	if i := strings.LastIndex(msg, ": "); strings.HasPrefix(msg, "failed to connect") && i > 0 {
		return "Could not connect: " + msg[i+2:]
	}
	return msg
}

// POST connections/test: with a saved connection ({id}) or the form's values before saving.
func (s *Server) handleTestConn(r *http.Request, c *OrgCtx) (any, error) {
	in, err := decode[struct {
		ID    string     `json:"id"`
		Input *connInput `json:"input"`
	}](r)
	if err != nil {
		return nil, err
	}
	var conn *Conn
	pw := ""
	if in.Input == nil {
		if err := c.Need("connection", "use"); err != nil {
			return nil, err
		}
		if conn, err = s.getConn(r.Context(), c.Org.ID, in.ID); err != nil {
			return nil, err
		}
		if pw, err = s.password(conn); err != nil {
			return nil, userErr("%v", err)
		}
	} else {
		if err := c.Need("connection", "create"); err != nil {
			if err2 := c.Need("connection", "update"); err2 != nil {
				return nil, err
			}
		}
		port, err := in.Input.check()
		if err != nil {
			return nil, err
		}
		agentID, err := s.checkAgent(r.Context(), c.Org.ID, in.Input.AgentID)
		if err != nil {
			return nil, err
		}
		conn = &Conn{OrgID: c.Org.ID, Host: in.Input.Host, Port: port, Database: in.Input.Database, Username: in.Input.Username, SSLMode: in.Input.SSLMode, AgentID: agentID}
		s.attachAgent(conn)
		pw = in.Input.Password
		if pw == "" && in.ID != "" { // the saved password, when the form leaves it empty
			if saved, err := s.getConn(r.Context(), c.Org.ID, in.ID); err == nil {
				pw, _ = s.password(saved)
			}
		}
	}
	t0 := time.Now()
	ctx, cancel := context.WithTimeout(r.Context(), 15*time.Second)
	defer cancel()
	db, err := pgConnect(ctx, conn, pw, true)
	if err != nil {
		return nil, err
	}
	defer db.Close(context.Background())
	var version, wal string
	var standby bool
	if err := db.QueryRow(ctx, "select version(), pg_is_in_recovery(), current_setting('wal_level')").Scan(&version, &standby, &wal); err != nil {
		return nil, userErr("%s", pgMessage(err))
	}
	version, _, _ = strings.Cut(version, " on ")
	return map[string]any{"version": version, "standby": standby, "walLevel": wal, "ms": time.Since(t0).Milliseconds()}, nil
}

// PUT connections/{id}/capture: turn change capture on (with tables) or off (no tables).
// Checks the tables exist and the user may stream WAL before saving.
func (s *Server) handleSetCapture(r *http.Request, c *OrgCtx) (any, error) {
	in, err := decode[struct {
		Tables   []string
		Snapshot bool
	}](r)
	if err != nil {
		return nil, err
	}
	conn, err := s.getConn(r.Context(), c.Org.ID, r.PathValue("id"))
	if err != nil {
		return nil, err
	}
	tables := []string{}
	for _, t := range in.Tables {
		t = strings.TrimSpace(t)
		if t == "" || contains(tables, t) {
			continue
		}
		if !tableRe.MatchString(t) {
			return nil, userErr("Tables look like schema.table, for example public.orders (got %s).", t)
		}
		tables = append(tables, t)
	}
	if len(tables) > 50 {
		return nil, userErr("At most 50 tables.")
	}
	if len(tables) > 0 {
		if !conn.Replication {
			return nil, userErr("Turn on Replication for this connection first: capture streams WAL from it.")
		}
		pw, err := s.password(conn)
		if err != nil {
			return nil, userErr("%v", err)
		}
		ctx, cancel := context.WithTimeout(r.Context(), 15*time.Second)
		defer cancel()
		db, err := pgConnect(ctx, conn, pw, true)
		if err != nil {
			return nil, err
		}
		defer db.Close(context.Background())
		var ok bool
		if err := db.QueryRow(ctx, "select rolreplication or rolsuper from pg_roles where rolname = current_user").Scan(&ok); err != nil || !ok {
			return nil, userErr("%s needs the REPLICATION attribute (ALTER ROLE %s REPLICATION).", conn.Username, conn.Username)
		}
		for _, t := range tables {
			var found bool
			var can *bool
			err := db.QueryRow(ctx, "select to_regclass($1) is not null, has_table_privilege(to_regclass($1), 'select')", t).Scan(&found, &can)
			if err != nil || !found {
				return nil, userErr("Table %s doesn't exist in %s.", t, conn.Database)
			}
			if can == nil || !*can {
				return nil, userErr("%s can't read %s (GRANT SELECT ON %s TO %s).", conn.Username, t, t, conn.Username)
			}
		}
	}
	var tv any
	if len(tables) > 0 {
		tv = strings.Join(tables, ",")
	}
	if _, err := s.db.ExecContext(r.Context(), "UPDATE connection SET capture_tables=?, capture_snapshot=? WHERE id=?", tv, in.Snapshot, conn.ID); err != nil {
		return nil, err
	}
	if err := s.syncCaptures(); err != nil {
		return nil, userErr("Saved, but the engine didn't take it: %v", err)
	}
	return nil, nil
}

var tableRe = regexp.MustCompile(`^[A-Za-z_][A-Za-z0-9_$]*\.[A-Za-z_][A-Za-z0-9_$]*$`)

// syncCaptures sends the engine every enabled capture. The engine starts,
// restarts or stops processes to match, so this is safe to call any time.
func (s *Server) syncCaptures() error {
	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()
	rows, err := s.db.QueryContext(ctx, "SELECT "+connCols+" FROM connection WHERE capture_tables IS NOT NULL AND replication=1")
	if err != nil {
		return err
	}
	var conns []*Conn
	for rows.Next() {
		if c, err := scanConn(rows); err == nil {
			conns = append(conns, c)
		}
	}
	rows.Close()
	specs := []engine.CaptureSpec{}
	for _, c := range conns {
		pw, err := s.password(c)
		if err != nil || len(c.Tables()) == 0 {
			continue // a password sealed with another key: the connection needs saving again
		}
		specs = append(specs, engine.CaptureSpec{ID: c.ID, Store: c.OrgID, Conn: c.oredbConn(), Password: pw, Tables: c.Tables(), Snapshot: c.CaptureSnapshot, Tunnel: c.tunnel()})
	}
	_, err = s.engine.SetCaptures(ctx, specs)
	return err
}

// CaptureLoop keeps the engine's captures in step with the database, so an
// engine restart picks them up again.
func (s *Server) CaptureLoop(ctx context.Context) {
	t := time.NewTicker(30 * time.Second)
	defer t.Stop()
	time.Sleep(2 * time.Second)
	for {
		if err := s.syncCaptures(); err != nil {
			log.Printf("capture sync: %v", err)
		}
		select {
		case <-ctx.Done():
			return
		case <-t.C:
		}
	}
}

// textValue turns a text-format value into JSON: numbers and booleans as such,
// json as JSON, the rest as text.
func textValue(oid uint32, v []byte) any {
	if v == nil {
		return nil
	}
	s := string(v)
	switch oid {
	case 16: // bool
		return s == "t"
	case 21, 23, 26: // int2 int4 oid
		if n, err := strconv.ParseInt(s, 10, 64); err == nil {
			return n
		}
	case 700, 701: // float4 float8
		if f, err := strconv.ParseFloat(s, 64); err == nil && !math.IsNaN(f) && !math.IsInf(f, 0) {
			return f
		}
	case 114, 3802: // json jsonb
		if json.Valid(v) {
			// copy: v is pgx's read buffer, reused for the next row
			return json.RawMessage(append([]byte(nil), v...))
		}
	}
	return s
}
