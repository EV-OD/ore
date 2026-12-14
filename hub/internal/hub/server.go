package hub

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"log"
	"net/http"
	"strings"
	"time"

	"github.com/EV-OD/ore/hub/internal/engine"
)

type Config struct {
	DB            *DB
	Sealer        *Sealer
	Engine        engine.Client
	UI            fs.FS // the built SPA; index.html serves every non-API path
	SecureCookies bool
	OreHome       string // std/ and examples/ for the IDE
}

type Server struct {
	db     *DB
	sealer *Sealer
	engine engine.Client
	ui     fs.FS
	secure bool
	mux    *http.ServeMux

	oreHome string
	sql     *sqlSessions
	agents  *agentLinks
}

func New(c Config) *Server {
	s := &Server{db: c.DB, sealer: c.Sealer, engine: c.Engine, ui: c.UI, secure: c.SecureCookies, mux: http.NewServeMux(), oreHome: c.OreHome, sql: &sqlSessions{m: map[string]*sqlSession{}}, agents: &agentLinks{m: map[string]*agentLink{}}}
	s.routes()
	return s
}

func (s *Server) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	defer func() {
		if e := recover(); e != nil {
			log.Printf("panic in %s %s: %v", r.Method, r.URL.Path, e)
			writeJSON(w, 500, map[string]string{"error": "internal error"})
		}
	}()
	s.mux.ServeHTTP(w, r)
}

// ---- errors

// userError is shown to the user as it is.
type userError struct {
	status int
	msg    string
}

func (e *userError) Error() string { return e.msg }

func userErr(format string, a ...any) error { return &userError{400, fmt.Sprintf(format, a...)} }
func forbidden(format string, a ...any) error {
	return &userError{403, fmt.Sprintf(format, a...)}
}
func notFound(what string) error { return &userError{404, what + " not found."} }

// handler returns a value to send as JSON, or an error.
type handler func(r *http.Request) (any, error)

func (s *Server) json(h handler) http.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) {
		v, err := h(r)
		if err != nil {
			writeErr(w, err)
			return
		}
		if v == nil {
			v = map[string]bool{"ok": true}
		}
		writeJSON(w, 200, v)
	}
}

func writeErr(w http.ResponseWriter, err error) {
	var ue *userError
	switch {
	case errors.As(err, &ue):
		writeJSON(w, ue.status, map[string]string{"error": ue.msg})
	case errors.Is(err, errNotFound), errors.Is(err, sql.ErrNoRows):
		writeJSON(w, 404, map[string]string{"error": "Not found."})
	case strings.Contains(err.Error(), "UNIQUE constraint failed"):
		writeJSON(w, 409, map[string]string{"error": "That name is already used."})
	default:
		log.Printf("error: %v", err)
		writeJSON(w, 500, map[string]string{"error": err.Error()})
	}
}

func writeJSON(w http.ResponseWriter, status int, v any) {
	// encode first: a value that can't be encoded must not become an empty 200
	body, err := json.Marshal(v)
	if err != nil {
		log.Printf("encoding a %d response: %v", status, err)
		status, body = 500, []byte(`{"error":"internal error: the response could not be encoded"}`)
	}
	w.Header().Set("Content-Type", "application/json")
	w.Header().Set("Cache-Control", "no-store")
	w.WriteHeader(status)
	_, _ = w.Write(append(body, '\n'))
}

func decode[T any](r *http.Request) (T, error) {
	var v T
	dec := json.NewDecoder(io.LimitReader(r.Body, 8<<20))
	if err := dec.Decode(&v); err != nil {
		return v, userErr("Send a JSON body (%v).", err)
	}
	return v, nil
}

// ---- sessions

const cookieName = "ore_session"
const sessionTTL = 30 * 24 * time.Hour

type User struct {
	ID, Name, Email, Role string
	Banned                bool
}

func (u *User) Super() bool { return u.Role == "superadmin" }

type ctxKey int

const userKey ctxKey = 0

func (s *Server) startSession(w http.ResponseWriter, r *http.Request, userID string) error {
	t := token(32)
	exp := time.Now().Add(sessionTTL)
	_, err := s.db.ExecContext(r.Context(), "INSERT INTO session (hash, user_id, expires_at, created_at, ip, user_agent) VALUES (?,?,?,?,?,?)",
		sha256hex(t), userID, exp.UnixMilli(), nowMs(), clientIP(r), r.UserAgent())
	if err != nil {
		return err
	}
	http.SetCookie(w, &http.Cookie{Name: cookieName, Value: t, Path: "/", Expires: exp, HttpOnly: true, Secure: s.secure, SameSite: http.SameSiteLaxMode})
	return nil
}

func clientIP(r *http.Request) string {
	if ip := r.Header.Get("Cf-Connecting-Ip"); ip != "" {
		return ip
	}
	if ip := r.Header.Get("X-Forwarded-For"); ip != "" {
		return strings.TrimSpace(strings.Split(ip, ",")[0])
	}
	return r.RemoteAddr
}

func (s *Server) currentUser(r *http.Request) *User {
	if u, ok := r.Context().Value(userKey).(*User); ok {
		return u
	}
	c, err := r.Cookie(cookieName)
	if err != nil || c.Value == "" {
		return nil
	}
	var u User
	var banned int
	err = s.db.QueryRowContext(r.Context(), `SELECT u.id, u.name, u.email, u.role, u.banned FROM session s JOIN user u ON u.id = s.user_id
		WHERE s.hash = ? AND s.expires_at > ?`, sha256hex(c.Value), nowMs()).Scan(&u.ID, &u.Name, &u.Email, &u.Role, &banned)
	if err != nil || banned != 0 {
		return nil
	}
	return &u
}

// authed wraps a handler that needs a signed-in user.
func (s *Server) authed(h func(r *http.Request, u *User) (any, error)) http.HandlerFunc {
	return s.json(func(r *http.Request) (any, error) {
		u := s.currentUser(r)
		if u == nil {
			return nil, &userError{401, "Sign in first."}
		}
		return h(r, u)
	})
}

func (s *Server) super(h func(r *http.Request, u *User) (any, error)) http.HandlerFunc {
	return s.authed(func(r *http.Request, u *User) (any, error) {
		if !u.Super() {
			return nil, notFound("Page")
		}
		return h(r, u)
	})
}

// ---- organization context

type Org struct {
	ID, Name, Slug string
	CreatedAt      int64
}

type OrgCtx struct {
	User     *User
	Org      Org
	MemberID string
	Role     string // comma-separated; "superadmin" for a super admin who is not a member
	Perms    Perms
}

func (c *OrgCtx) Can(res, act string) bool { return c.Perms.Can(res, act) }

func (c *OrgCtx) Need(res, act string) error {
	if !c.Can(res, act) {
		return forbidden("You need the %s:%s permission in %s.", res, act, c.Org.Name)
	}
	return nil
}

func (s *Server) orgCtx(r *http.Request, u *User) (*OrgCtx, error) {
	slug := r.PathValue("slug")
	var o Org
	err := s.db.QueryRowContext(r.Context(), "SELECT id, name, slug, created_at FROM organization WHERE slug=?", slug).Scan(&o.ID, &o.Name, &o.Slug, &o.CreatedAt)
	if err != nil {
		return nil, notFound("Organization")
	}
	c := &OrgCtx{User: u, Org: o}
	err = s.db.QueryRowContext(r.Context(), "SELECT id, role FROM member WHERE organization_id=? AND user_id=?", o.ID, u.ID).Scan(&c.MemberID, &c.Role)
	switch {
	case u.Super():
		c.Perms = everything()
		if err != nil {
			c.Role = "superadmin"
		}
	case err != nil:
		return nil, notFound("Organization")
	default:
		c.Perms = s.memberPerms(r.Context(), o.ID, c.Role)
	}
	return c, nil
}

// org wraps a handler under /api/o/{slug}/; with perm "res:act" it is checked first.
func (s *Server) org(perm string, h func(r *http.Request, c *OrgCtx) (any, error)) http.HandlerFunc {
	return s.authed(func(r *http.Request, u *User) (any, error) {
		c, err := s.orgCtx(r, u)
		if err != nil {
			return nil, err
		}
		if perm != "" {
			res, act, _ := strings.Cut(perm, ":")
			if err := c.Need(res, act); err != nil {
				return nil, err
			}
		}
		return h(r, c)
	})
}

func (s *Server) record(ctx context.Context, a activity) {
	if len(a.Text) > 4000 {
		a.Text = a.Text[:4000]
	}
	if len(a.Error) > 2000 {
		a.Error = a.Error[:2000]
	}
	var conn, errS, user any
	if a.ConnectionID != "" {
		conn = a.ConnectionID
	}
	if a.Error != "" {
		errS = a.Error
	}
	if a.UserID != "" {
		user = a.UserID
	}
	_, err := s.db.ExecContext(context.WithoutCancel(ctx), "INSERT INTO activity (id, organization_id, user_id, kind, connection_id, text, ok, rows, ms, error, created_at) VALUES (?,?,?,?,?,?,?,?,?,?,?)",
		newID(), a.OrgID, user, a.Kind, conn, a.Text, a.OK, a.Rows, a.Ms, errS, nowMs())
	if err != nil {
		log.Printf("activity: %v", err)
	}
}

type activity struct {
	OrgID, UserID, Kind, ConnectionID, Text, Error string
	OK                                             bool
	Rows                                           *int64
	Ms                                             int64
}
