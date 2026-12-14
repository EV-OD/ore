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
	"strings"
	"sync"
	"time"

	"github.com/EV-OD/ore/hub/internal/agent"
	"github.com/coder/websocket"
	"github.com/hashicorp/yamux"
)

// Agents reach databases the Hub can't: `orehub agent` runs next to them and
// connects out to the Hub (see internal/agent). A connection with an agent_id
// is dialed through that agent's socket instead of from the Hub's machine.

type agentLink struct {
	id, orgID, name   string
	hostname, version string
	allow             []string
	since             int64
	sess              *yamux.Session
}

type agentLinks struct {
	mu sync.Mutex
	m  map[string]*agentLink // by agent id
}

func (a *agentLinks) get(id string) *agentLink {
	a.mu.Lock()
	defer a.mu.Unlock()
	return a.m[id]
}

// put makes l the agent's live link and closes any older one (the same agent started twice).
func (a *agentLinks) put(l *agentLink) {
	a.mu.Lock()
	old := a.m[l.id]
	a.m[l.id] = l
	a.mu.Unlock()
	if old != nil {
		old.sess.Close()
	}
}

func (a *agentLinks) remove(l *agentLink) {
	a.mu.Lock()
	if a.m[l.id] == l {
		delete(a.m, l.id)
	}
	a.mu.Unlock()
}

// kick closes an agent's link: after its token is replaced or it is deleted.
func (a *agentLinks) kick(id string) {
	a.mu.Lock()
	l := a.m[id]
	delete(a.m, id)
	a.mu.Unlock()
	if l != nil {
		l.sess.Close()
	}
}

func clip(s string, n int) string {
	if len(s) > n {
		return s[:n]
	}
	return s
}

// GET /api/agent/connect: an agent's WebSocket, authenticated by its token.
func (s *Server) handleAgentConnect(w http.ResponseWriter, r *http.Request) {
	tok, _ := strings.CutPrefix(r.Header.Get("Authorization"), "Bearer ")
	l := &agentLink{}
	if tok == "" || s.db.QueryRowContext(r.Context(), "SELECT id, organization_id, name FROM agent WHERE hash=?", sha256hex(tok)).Scan(&l.id, &l.orgID, &l.name) != nil {
		http.Error(w, "unknown agent token", http.StatusUnauthorized)
		return
	}
	if p := r.Header.Get("X-Ore-Agent-Proto"); p != agent.Proto {
		http.Error(w, fmt.Sprintf("this Hub speaks agent protocol %s, the agent %q: update orehub", agent.Proto, p), http.StatusBadRequest)
		return
	}
	l.hostname = clip(r.Header.Get("X-Ore-Agent-Host"), 100)
	l.version = clip(r.Header.Get("X-Ore-Agent-Version"), 40)
	for _, a := range strings.Split(clip(r.Header.Get("X-Ore-Agent-Allow"), 1000), ",") {
		if a = strings.TrimSpace(a); a != "" {
			l.allow = append(l.allow, a)
		}
	}
	w.Header().Set("X-Ore-Agent-Name", l.name)
	ws, err := websocket.Accept(w, r, nil)
	if err != nil {
		return
	}
	ws.SetReadLimit(4 << 20)
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	nc := websocket.NetConn(ctx, ws, websocket.MessageBinary)
	cfg := yamux.DefaultConfig()
	cfg.LogOutput = io.Discard
	cfg.KeepAliveInterval = 20 * time.Second
	l.sess, err = yamux.Client(nc, cfg)
	if err != nil {
		nc.Close()
		return
	}
	l.since = nowMs()
	s.agents.put(l)
	_, _ = s.db.Exec("UPDATE agent SET hostname=?, version=?, last_seen_at=? WHERE id=?", l.hostname, l.version, l.since, l.id)
	log.Printf("agent %s (%s) connected from %s", l.name, l.id, l.hostname)
	<-l.sess.CloseChan()
	s.agents.remove(l)
	_, _ = s.db.Exec("UPDATE agent SET last_seen_at=? WHERE id=?", nowMs(), l.id)
	log.Printf("agent %s (%s) disconnected", l.name, l.id)
}

// agentConn is a stream to a database through an agent. RemoteAddr is the
// database's address as the agent sees it: pgx dials it again for cancel requests.
type agentConn struct {
	net.Conn
	addr agentAddr
}

type agentAddr string

func (agentAddr) Network() string  { return "tcp" }
func (a agentAddr) String() string { return string(a) }

func (c *agentConn) RemoteAddr() net.Addr { return c.addr }

// agentDialer dials host:port from the agent's machine. It never falls back to
// dialing from the Hub: "localhost" there is the Hub itself.
func (s *Server) agentDialer(orgID, agentID string) func(ctx context.Context, network, addr string) (net.Conn, error) {
	return func(ctx context.Context, _, addr string) (net.Conn, error) {
		l := s.agents.get(agentID)
		if l == nil || l.orgID != orgID {
			return nil, errors.New("the agent for this connection is offline, start orehub agent on its machine")
		}
		st, err := l.sess.OpenStream()
		if err != nil {
			return nil, errors.New("the agent for this connection just disconnected")
		}
		dl := time.Now().Add(20 * time.Second)
		if d, ok := ctx.Deadline(); ok && d.Before(dl) {
			dl = d
		}
		_ = st.SetDeadline(dl)
		req, _ := json.Marshal(map[string]string{"addr": addr})
		var line string
		if _, err = st.Write(append(req, '\n')); err == nil {
			line, err = agent.ReadLine(st)
		}
		if err != nil {
			st.Close()
			return nil, errors.New("the agent did not answer")
		}
		if line != "ok" {
			st.Close()
			msg, _ := strings.CutPrefix(line, "error ")
			return nil, errors.New("agent " + l.name + " says " + strings.ReplaceAll(msg, ": ", ", "))
		}
		_ = st.SetDeadline(time.Time{})
		return &agentConn{Conn: st, addr: agentAddr(addr)}, nil
	}
}

// ---- the agents page

func (s *Server) handleAgents(r *http.Request, c *OrgCtx) (any, error) {
	if !c.Can("agent", "create") && !c.Can("agent", "delete") && !c.Can("connection", "create") && !c.Can("connection", "update") {
		return nil, forbidden("You need permission to manage agents or connections.")
	}
	rows, err := s.db.rows(r.Context(), `SELECT a.id, a.name, a.prefix, a.hostname, a.version, a.last_seen_at AS lastSeenAt, a.created_at AS createdAt,
		u.name AS createdBy, (SELECT count(*) FROM connection x WHERE x.agent_id=a.id) AS connections
		FROM agent a LEFT JOIN user u ON u.id=a.created_by WHERE a.organization_id=? ORDER BY a.name`, c.Org.ID)
	if err != nil {
		return nil, err
	}
	for _, row := range rows {
		row["online"], row["allow"] = false, []string{}
		if l := s.agents.get(row["id"].(string)); l != nil && l.orgID == c.Org.ID {
			row["online"], row["onlineSince"], row["allow"] = true, l.since, orEmpty(l.allow)
			row["hostname"], row["version"] = l.hostname, l.version
		}
	}
	return map[string]any{"agents": rows, "canCreate": c.Can("agent", "create"), "canDelete": c.Can("agent", "delete")}, nil
}

func newAgentToken() string { return "oat_" + token(24) }

func (s *Server) handleCreateAgent(r *http.Request, c *OrgCtx) (any, error) {
	in, err := decode[struct{ Name string }](r)
	if err != nil {
		return nil, err
	}
	n := strings.TrimSpace(in.Name)
	if n == "" || len(n) > 60 {
		return nil, userErr("name: use 1 to 60 characters")
	}
	var dup int
	_ = s.db.QueryRowContext(r.Context(), "SELECT count(*) FROM agent WHERE organization_id=? AND name=?", c.Org.ID, n).Scan(&dup)
	if dup > 0 {
		return nil, userErr("There is already an agent called %s.", n)
	}
	id, tok := newID(), newAgentToken()
	if _, err := s.db.ExecContext(r.Context(), "INSERT INTO agent (id, organization_id, name, prefix, hash, created_by, created_at) VALUES (?,?,?,?,?,?,?)",
		id, c.Org.ID, n, tok[:10], sha256hex(tok), c.User.ID, nowMs()); err != nil {
		return nil, err
	}
	s.record(r.Context(), activity{OrgID: c.Org.ID, UserID: c.User.ID, Kind: "admin", Text: "created agent " + n, OK: true})
	return map[string]string{"id": id, "name": n, "token": tok}, nil
}

// POST agents/{id}/token: a new token; the old one stops working at once.
func (s *Server) handleAgentToken(r *http.Request, c *OrgCtx) (any, error) {
	id, tok := r.PathValue("id"), newAgentToken()
	res, err := s.db.ExecContext(r.Context(), "UPDATE agent SET prefix=?, hash=? WHERE id=? AND organization_id=?", tok[:10], sha256hex(tok), id, c.Org.ID)
	if err != nil {
		return nil, err
	}
	if n, _ := res.RowsAffected(); n == 0 {
		return nil, notFound("Agent")
	}
	s.agents.kick(id)
	var name string
	_ = s.db.QueryRowContext(r.Context(), "SELECT name FROM agent WHERE id=?", id).Scan(&name)
	s.record(r.Context(), activity{OrgID: c.Org.ID, UserID: c.User.ID, Kind: "admin", Text: "replaced the token of agent " + name, OK: true})
	return map[string]string{"id": id, "name": name, "token": tok}, nil
}

func (s *Server) handleDeleteAgent(r *http.Request, c *OrgCtx) (any, error) {
	id := r.PathValue("id")
	var name string
	var used int
	if s.db.QueryRowContext(r.Context(), "SELECT name, (SELECT count(*) FROM connection WHERE agent_id=agent.id) FROM agent WHERE id=? AND organization_id=?", id, c.Org.ID).Scan(&name, &used) != nil {
		return nil, notFound("Agent")
	}
	if used > 0 {
		return nil, userErr("%d connection(s) go through %s. Delete them or move them to another agent first.", used, name)
	}
	if _, err := s.db.ExecContext(r.Context(), "DELETE FROM agent WHERE id=? AND organization_id=?", id, c.Org.ID); err != nil {
		return nil, err
	}
	s.agents.kick(id)
	s.record(r.Context(), activity{OrgID: c.Org.ID, UserID: c.User.ID, Kind: "admin", Text: "deleted agent " + name, OK: true})
	return nil, nil
}
