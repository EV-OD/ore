package hub

import (
	"context"
	"crypto/rand"
	"database/sql"
	"encoding/hex"
	"errors"
	"fmt"
	"strings"
	"time"

	_ "modernc.org/sqlite"
)

// The Hub's own data: users, organizations, connections, activity. One
// SQLite file; the databases people connect to are elsewhere.
const schema = `
CREATE TABLE IF NOT EXISTS user (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  email TEXT NOT NULL UNIQUE,
  password TEXT NOT NULL DEFAULT '',
  role TEXT NOT NULL DEFAULT 'user',          -- user | superadmin
  banned INTEGER NOT NULL DEFAULT 0,
  ban_reason TEXT,
  created_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS session (
  hash TEXT PRIMARY KEY,                       -- sha256 of the cookie token
  user_id TEXT NOT NULL REFERENCES user(id) ON DELETE CASCADE,
  expires_at INTEGER NOT NULL,
  created_at INTEGER NOT NULL,
  ip TEXT, user_agent TEXT
);
CREATE INDEX IF NOT EXISTS session_user ON session(user_id);
CREATE TABLE IF NOT EXISTS organization (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  slug TEXT NOT NULL UNIQUE,
  created_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS org_role (
  id TEXT PRIMARY KEY,
  organization_id TEXT NOT NULL REFERENCES organization(id) ON DELETE CASCADE,
  role TEXT NOT NULL,
  permission TEXT NOT NULL,                    -- JSON {resource: [actions]}
  created_at INTEGER NOT NULL,
  UNIQUE (organization_id, role)
);
CREATE TABLE IF NOT EXISTS member (
  id TEXT PRIMARY KEY,
  organization_id TEXT NOT NULL REFERENCES organization(id) ON DELETE CASCADE,
  user_id TEXT NOT NULL REFERENCES user(id) ON DELETE CASCADE,
  role TEXT NOT NULL DEFAULT 'member',         -- comma-separated role names
  created_at INTEGER NOT NULL,
  UNIQUE (organization_id, user_id)
);
CREATE TABLE IF NOT EXISTS environment (
  id TEXT PRIMARY KEY,
  organization_id TEXT NOT NULL REFERENCES organization(id) ON DELETE CASCADE,
  name TEXT NOT NULL,
  description TEXT,
  created_by TEXT REFERENCES user(id) ON DELETE SET NULL,
  created_at INTEGER NOT NULL,
  UNIQUE (organization_id, name)
);
CREATE TABLE IF NOT EXISTS connection (
  id TEXT PRIMARY KEY,
  organization_id TEXT NOT NULL REFERENCES organization(id) ON DELETE CASCADE,
  environment_id TEXT NOT NULL REFERENCES environment(id) ON DELETE CASCADE,
  name TEXT NOT NULL,
  host TEXT NOT NULL,
  port INTEGER NOT NULL DEFAULT 5432,
  database TEXT NOT NULL,
  username TEXT NOT NULL,
  password_enc TEXT,
  sslmode TEXT NOT NULL DEFAULT 'prefer',
  replication INTEGER NOT NULL DEFAULT 0,
  read_only INTEGER NOT NULL DEFAULT 1,
  capture_tables TEXT,                         -- comma-separated schema.table; NULL = off
  capture_snapshot INTEGER NOT NULL DEFAULT 0,
  created_by TEXT REFERENCES user(id) ON DELETE SET NULL,
  created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS connection_env ON connection(environment_id);
CREATE TABLE IF NOT EXISTS agent (           -- orehub agent: reaches databases the Hub can't
  id TEXT PRIMARY KEY,
  organization_id TEXT NOT NULL REFERENCES organization(id) ON DELETE CASCADE,
  name TEXT NOT NULL,
  prefix TEXT NOT NULL,
  hash TEXT NOT NULL UNIQUE,                   -- sha256 of the token
  hostname TEXT, version TEXT,                 -- as the agent last reported them
  last_seen_at INTEGER,
  created_by TEXT REFERENCES user(id) ON DELETE SET NULL,
  created_at INTEGER NOT NULL,
  UNIQUE (organization_id, name)
);
CREATE TABLE IF NOT EXISTS activity (
  id TEXT PRIMARY KEY,
  organization_id TEXT NOT NULL REFERENCES organization(id) ON DELETE CASCADE,
  user_id TEXT REFERENCES user(id) ON DELETE SET NULL,
  kind TEXT NOT NULL,                          -- sql | oredb | ore | logs | admin
  connection_id TEXT REFERENCES connection(id) ON DELETE SET NULL,
  text TEXT NOT NULL,
  ok INTEGER NOT NULL,
  rows INTEGER, ms INTEGER, error TEXT,
  created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS activity_org_time ON activity(organization_id, created_at);
CREATE TABLE IF NOT EXISTS ingest_key (
  id TEXT PRIMARY KEY,
  organization_id TEXT NOT NULL REFERENCES organization(id) ON DELETE CASCADE,
  name TEXT NOT NULL,
  prefix TEXT NOT NULL,
  hash TEXT NOT NULL UNIQUE,
  created_by TEXT REFERENCES user(id) ON DELETE SET NULL,
  last_used_at INTEGER,
  created_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS saved_search (
  id TEXT PRIMARY KEY,
  organization_id TEXT NOT NULL REFERENCES organization(id) ON DELETE CASCADE,
  name TEXT NOT NULL,
  query TEXT NOT NULL,                         -- JSON
  created_by TEXT REFERENCES user(id) ON DELETE SET NULL,
  created_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS log_settings (
  organization_id TEXT PRIMARY KEY REFERENCES organization(id) ON DELETE CASCADE,
  retention_days INTEGER
);
CREATE TABLE IF NOT EXISTS ore_file (
  id TEXT PRIMARY KEY,
  organization_id TEXT NOT NULL REFERENCES organization(id) ON DELETE CASCADE,
  path TEXT NOT NULL,
  content TEXT NOT NULL DEFAULT '',
  updated_by TEXT REFERENCES user(id) ON DELETE SET NULL,
  updated_at INTEGER NOT NULL,
  UNIQUE (organization_id, path)
);
`

type DB struct{ *sql.DB }

func OpenDB(path string) (*DB, error) {
	dsn := fmt.Sprintf("file:%s?_pragma=journal_mode(WAL)&_pragma=foreign_keys(1)&_pragma=busy_timeout(5000)&_pragma=synchronous(NORMAL)", path)
	d, err := sql.Open("sqlite", dsn)
	if err != nil {
		return nil, err
	}
	// one writer at a time is SQLite's rule; a small pool keeps reads concurrent
	d.SetMaxOpenConns(4)
	if _, err := d.Exec(schema); err != nil {
		return nil, fmt.Errorf("creating tables: %w", err)
	}
	db := &DB{d}
	// columns added after the first release
	if err := db.addColumn("connection", "agent_id", "TEXT REFERENCES agent(id)"); err != nil {
		return nil, err
	}
	return db, nil
}

func (d *DB) addColumn(table, col, def string) error {
	var n int
	if err := d.QueryRow("SELECT count(*) FROM pragma_table_info(?) WHERE name=?", table, col).Scan(&n); err != nil || n > 0 {
		return err
	}
	_, err := d.Exec(fmt.Sprintf("ALTER TABLE %s ADD COLUMN %s %s", table, col, def))
	return err
}

func newID() string {
	b := make([]byte, 16)
	_, _ = rand.Read(b)
	return hex.EncodeToString(b)
}

func nowMs() int64 { return time.Now().UnixMilli() }

// INTEGER columns that hold a yes/no
var boolCols = map[string]bool{"banned": true, "replication": true, "read_only": true, "capture_snapshot": true, "ok": true}

var errNotFound = errors.New("not found")

// one row into a struct-free map: handy for JSON responses
func (d *DB) rows(ctx context.Context, q string, args ...any) ([]map[string]any, error) {
	r, err := d.QueryContext(ctx, q, args...)
	if err != nil {
		return nil, err
	}
	defer r.Close()
	cols, _ := r.Columns()
	out := []map[string]any{}
	for r.Next() {
		vals := make([]any, len(cols))
		ptrs := make([]any, len(cols))
		for i := range vals {
			ptrs[i] = &vals[i]
		}
		if err := r.Scan(ptrs...); err != nil {
			return nil, err
		}
		m := make(map[string]any, len(cols))
		for i, c := range cols {
			v := vals[i]
			if b, ok := v.([]byte); ok {
				v = string(b)
			}
			if boolCols[c] {
				n, _ := v.(int64)
				v = n != 0
			}
			m[snakeToCamel(c)] = v
		}
		out = append(out, m)
	}
	return out, r.Err()
}

func snakeToCamel(s string) string {
	parts := strings.Split(s, "_")
	for i := 1; i < len(parts); i++ {
		if parts[i] != "" {
			parts[i] = strings.ToUpper(parts[i][:1]) + parts[i][1:]
		}
	}
	return strings.Join(parts, "")
}
