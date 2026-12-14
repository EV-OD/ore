package hub

import (
	"context"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/EV-OD/ore/hub/internal/engine"
	"github.com/jackc/pgx/v5"
)

// Change capture of a database behind an agent: oredb on the engine reaches
// it through the engine's tunnel to the Hub, then the agent. Run with the
// engine in the Hub's process and with a separate engine over HTTP.
func TestCaptureThroughAgent(t *testing.T) {
	cfg, err := pgx.ParseConfig(testPG(t))
	if err != nil {
		t.Fatal(err)
	}
	oreHome, _ := filepath.Abs("../../..")
	if _, err := os.Stat(filepath.Join(oreHome, "oredb/target/release/oredb")); err != nil {
		t.Skip("needs oredb built: cargo build --release in oredb/")
	}
	for _, mode := range []string{"in-process", "remote"} {
		t.Run(mode, func(t *testing.T) {
			local := engine.NewLocal(oreHome, t.TempDir())
			var eng engine.Client = local
			if mode == "remote" {
				srv := httptest.NewServer(engine.Handler(local, "engine-token-1234567890"))
				defer srv.Close()
				eng = engine.NewRemote(srv.URL, "engine-token-1234567890")
			}
			defer local.SetCaptures(context.Background(), nil)
			h := newTestHubWith(t, eng)
			ctx, cancel := context.WithCancel(context.Background())
			defer cancel()
			go h.s.TunnelLoop(ctx)

			table := "hub_cap_agent_t"
			dropTable(t, table)
			defer dropTable(t, table)
			pg, err := pgx.Connect(context.Background(), testPG(t))
			if err != nil {
				t.Fatal(err)
			}
			defer pg.Close(context.Background())
			if _, err := pg.Exec(context.Background(), "create table "+table+" (id int primary key, v text)"); err != nil {
				t.Fatal(err)
			}

			_, out := h.call(t, "alice", "POST", "/agents", map[string]string{"name": "office"})
			agentID := out["id"].(string)
			stop := h.startAgent(t, agentID, out["token"].(string))
			defer stop(true)
			conn := map[string]any{"environmentId": "e1", "agentId": agentID, "name": "via agent", "host": "localhost", "port": cfg.Port,
				"database": cfg.Database, "username": cfg.User, "password": cfg.Password, "sslmode": "disable", "replication": true}
			if code, out := h.call(t, "alice", "POST", "/connections", conn); code != 200 {
				t.Fatalf("save: %d %v", code, out)
			}
			var connID string
			if err := h.s.db.QueryRow("SELECT id FROM connection WHERE agent_id=?", agentID).Scan(&connID); err != nil {
				t.Fatal(err)
			}
			if code, out := h.call(t, "alice", "PUT", "/connections/"+connID+"/capture", map[string]any{"tables": []string{"public." + table}}); code != 200 {
				t.Fatalf("capture: %d %v", code, out)
			}
			status := func() engine.CaptureStatus {
				st, _ := eng.Captures(context.Background())
				for _, x := range st {
					if x.ID == connID {
						return x
					}
				}
				return engine.CaptureStatus{}
			}
			waitFor := func(what string, ok func(engine.CaptureStatus) bool) engine.CaptureStatus {
				t.Helper()
				deadline := time.Now().Add(40 * time.Second)
				for {
					st := status()
					if ok(st) {
						return st
					}
					if time.Now().After(deadline) {
						e := ""
						if st.Error != nil {
							e = *st.Error
						}
						t.Fatalf("%s: state %q, stored %d, error %q", what, st.State, st.Stored, e)
					}
					time.Sleep(200 * time.Millisecond)
				}
			}
			waitFor("capture running", func(s engine.CaptureStatus) bool { return s.State == "running" })
			// a row changed again before oredb read it shows up once, in its final
			// state: let the inserts arrive before the update
			if _, err := pg.Exec(context.Background(), "insert into "+table+" values (1, 'a'), (2, 'b')"); err != nil {
				t.Fatal(err)
			}
			waitFor("inserts stored", func(s engine.CaptureStatus) bool { return s.Stored >= 3 }) // start + 2 inserts
			if _, err := pg.Exec(context.Background(), "update "+table+" set v = 'c' where id = 1"); err != nil {
				t.Fatal(err)
			}
			st := waitFor("update stored", func(s engine.CaptureStatus) bool { return s.Stored >= 4 && s.LastCommit != nil })
			t.Logf("%s: %d events stored through the agent", mode, st.Stored)

			// a one-off oredb job (the console's wal-dump) through the same tunnel
			j := engine.Job{Tool: "oredb", Args: []string{"wal-dump", "--conn", "{tunnel} user=" + cfg.User + " dbname=" + cfg.Database, "--limit", "1"}, Tunnel: connID, TimeoutMs: 30_000}
			j.Env.PGPASSWORD = cfg.Password
			lines := 0
			d, err := eng.Run(context.Background(), j, func(e engine.Event) {
				if e.T == "out" {
					lines++
				}
			})
			if err != nil || !d.OK() || lines == 0 {
				t.Fatalf("wal-dump through the agent: %v %+v, %d lines", err, d, lines)
			}

			// with the agent gone, capture says why instead of reaching the database another way
			if err := stop(true); err != nil {
				t.Fatal(err)
			}
			h.s.agents.kick(agentID)
			if _, err := pg.Exec(context.Background(), "insert into "+table+" values (3, 'd')"); err != nil {
				t.Fatal(err)
			}
			waitFor("offline error", func(s engine.CaptureStatus) bool {
				return s.Error != nil && strings.Contains(*s.Error, "offline")
			})
		})
	}
}
