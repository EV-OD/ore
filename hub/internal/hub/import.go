package hub

import (
	"context"
	"encoding/json"
	"fmt"
	"io"
	"strings"
	"time"

	"github.com/jackc/pgx/v5"
)

// CreateAdmin makes a super admin with a generated password (or makes an
// existing account a super admin and gives it a new password).
func CreateAdmin(db *DB, name, email string) (string, error) {
	email, err := cleanEmail(email)
	if err != nil {
		return "", err
	}
	if name == "" {
		name = strings.Split(email, "@")[0]
	}
	pw := token(12)
	_, err = db.Exec(`INSERT INTO user (id, name, email, password, role, created_at) VALUES (?,?,?,?,?,?)
		ON CONFLICT(email) DO UPDATE SET password=excluded.password, role='superadmin', banned=0`, newID(), name, email, hashPassword(pw), "superadmin", nowMs())
	return pw, err
}

// ImportPG copies the data of the old Next.js Hub (PostgreSQL, better-auth
// tables) into this database. Rows that exist already (same id) are kept.
// Passwords stay valid: better-auth's scrypt hashes are checked at sign-in and
// replaced then.
func ImportPG(ctx context.Context, db *DB, url string, out io.Writer) error {
	pg, err := pgx.Connect(ctx, url)
	if err != nil {
		return err
	}
	defer pg.Close(ctx)

	// each source row as JSON, so columns added later (or missing) don't matter
	read := func(q string) ([]map[string]any, error) {
		rows, err := pg.Query(ctx, q)
		if err != nil {
			return nil, err
		}
		defer rows.Close()
		var out []map[string]any
		for rows.Next() {
			var b []byte
			if err := rows.Scan(&b); err != nil {
				return nil, err
			}
			var m map[string]any
			if err := json.Unmarshal(b, &m); err != nil {
				return nil, err
			}
			out = append(out, m)
		}
		return out, rows.Err()
	}
	ms := func(v any) any {
		s, ok := v.(string)
		if !ok {
			return nil
		}
		for _, layout := range []string{time.RFC3339Nano, "2006-01-02T15:04:05.999999", "2006-01-02T15:04:05"} {
			if t, err := time.Parse(layout, s); err == nil {
				return t.UnixMilli()
			}
		}
		return nil
	}
	msNow := func(v any) any {
		if x := ms(v); x != nil {
			return x
		}
		return nowMs()
	}
	b := func(v any) any {
		if x, ok := v.(bool); ok && x {
			return 1
		}
		return 0
	}
	str := func(v any) any {
		switch x := v.(type) {
		case nil:
			return nil
		case string:
			return x
		default:
			j, _ := json.Marshal(x)
			return string(j)
		}
	}

	tx, err := db.BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer tx.Rollback()
	copyTable := func(name, src, insert string, row func(m map[string]any) []any) error {
		rows, err := read(src)
		if err != nil {
			if strings.Contains(err.Error(), "does not exist") {
				fmt.Fprintf(out, "%-14s not in the old database, skipped\n", name)
				return nil
			}
			return fmt.Errorf("%s: %w", name, err)
		}
		n := 0
		for _, m := range rows {
			res, err := tx.Exec(insert, row(m)...)
			if err != nil {
				return fmt.Errorf("%s %v: %w", name, m["id"], err)
			}
			if k, _ := res.RowsAffected(); k > 0 {
				n++
			}
		}
		fmt.Fprintf(out, "%-14s %d of %d rows imported\n", name, n, len(rows))
		return nil
	}
	steps := []struct {
		name, src, insert string
		row               func(m map[string]any) []any
	}{
		{"user", `SELECT jsonb_build_object('u', to_jsonb(u), 'pw', (SELECT password FROM account a WHERE a.user_id=u.id AND a.provider_id='credential' LIMIT 1)) FROM "user" u`,
			`INSERT OR IGNORE INTO user (id, name, email, password, role, banned, ban_reason, created_at) VALUES (?,?,?,?,?,?,?,?)`,
			func(m map[string]any) []any {
				u := m["u"].(map[string]any)
				pw, _ := m["pw"].(string)
				role, _ := u["role"].(string)
				if role != "superadmin" {
					role = "user"
				}
				return []any{u["id"], u["name"], strings.ToLower(u["email"].(string)), pw, role, b(u["banned"]), u["ban_reason"], msNow(u["created_at"])}
			}},
		{"organization", `SELECT to_jsonb(t) FROM organization t`,
			`INSERT OR IGNORE INTO organization (id, name, slug, created_at) VALUES (?,?,?,?)`,
			func(m map[string]any) []any { return []any{m["id"], m["name"], m["slug"], msNow(m["created_at"])} }},
		{"org_role", `SELECT to_jsonb(t) FROM organization_role t`,
			`INSERT OR IGNORE INTO org_role (id, organization_id, role, permission, created_at) VALUES (?,?,?,?,?)`,
			func(m map[string]any) []any {
				return []any{m["id"], m["organization_id"], m["role"], str(m["permission"]), msNow(m["created_at"])}
			}},
		{"member", `SELECT to_jsonb(t) FROM member t`,
			`INSERT OR IGNORE INTO member (id, organization_id, user_id, role, created_at) VALUES (?,?,?,?,?)`,
			func(m map[string]any) []any {
				return []any{m["id"], m["organization_id"], m["user_id"], m["role"], msNow(m["created_at"])}
			}},
		{"environment", `SELECT to_jsonb(t) FROM environment t`,
			`INSERT OR IGNORE INTO environment (id, organization_id, name, description, created_by, created_at) VALUES (?,?,?,?,?,?)`,
			func(m map[string]any) []any {
				return []any{m["id"], m["organization_id"], m["name"], m["description"], m["created_by"], msNow(m["created_at"])}
			}},
		{"connection", `SELECT to_jsonb(t) FROM connection t`,
			`INSERT OR IGNORE INTO connection (id, organization_id, environment_id, name, host, port, database, username, password_enc, sslmode, replication, read_only, capture_tables, capture_snapshot, created_by, created_at)
			 VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)`,
			func(m map[string]any) []any {
				return []any{m["id"], m["organization_id"], m["environment_id"], m["name"], m["host"], m["port"], m["database"], m["username"], m["password_enc"],
					m["sslmode"], b(m["replication"]), b(m["read_only"]), m["capture_tables"], b(m["capture_snapshot"]), m["created_by"], msNow(m["created_at"])}
			}},
		{"activity", `SELECT to_jsonb(t) FROM activity t`,
			`INSERT OR IGNORE INTO activity (id, organization_id, user_id, kind, connection_id, text, ok, rows, ms, error, created_at) VALUES (?,?,?,?,?,?,?,?,?,?,?)`,
			func(m map[string]any) []any {
				return []any{m["id"], m["organization_id"], m["user_id"], m["kind"], m["connection_id"], m["text"], b(m["ok"]), m["rows"], m["ms"], m["error"], msNow(m["created_at"])}
			}},
		{"ingest_key", `SELECT to_jsonb(t) FROM ingest_key t`,
			`INSERT OR IGNORE INTO ingest_key (id, organization_id, name, prefix, hash, created_by, last_used_at, created_at) VALUES (?,?,?,?,?,?,?,?)`,
			func(m map[string]any) []any {
				return []any{m["id"], m["organization_id"], m["name"], m["prefix"], m["hash"], m["created_by"], ms(m["last_used_at"]), msNow(m["created_at"])}
			}},
		{"saved_search", `SELECT to_jsonb(t) FROM saved_search t`,
			`INSERT OR IGNORE INTO saved_search (id, organization_id, name, query, created_by, created_at) VALUES (?,?,?,?,?,?)`,
			func(m map[string]any) []any {
				return []any{m["id"], m["organization_id"], m["name"], str(m["query"]), m["created_by"], msNow(m["created_at"])}
			}},
		{"log_settings", `SELECT to_jsonb(t) FROM log_settings t`,
			`INSERT OR IGNORE INTO log_settings (organization_id, retention_days) VALUES (?,?)`,
			func(m map[string]any) []any { return []any{m["organization_id"], m["retention_days"]} }},
		{"ore_file", `SELECT to_jsonb(t) FROM ore_file t`,
			`INSERT OR IGNORE INTO ore_file (id, organization_id, path, content, updated_by, updated_at) VALUES (?,?,?,?,?,?)`,
			func(m map[string]any) []any {
				return []any{m["id"], m["organization_id"], m["path"], m["content"], m["updated_by"], msNow(m["updated_at"])}
			}},
	}
	for _, s := range steps {
		if err := copyTable(s.name, s.src, s.insert, s.row); err != nil {
			return err
		}
	}
	return tx.Commit()
}

