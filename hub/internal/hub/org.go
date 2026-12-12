package hub

import (
	"encoding/json"
	"net/http"
	"regexp"
	"strconv"
	"strings"
	"sync"
	"time"
)

// GET /api/o/{slug}: the organization, my roles and permissions.
func (s *Server) handleOrg(r *http.Request, c *OrgCtx) (any, error) {
	return map[string]any{
		"org":        map[string]any{"id": c.Org.ID, "name": c.Org.Name, "slug": c.Org.Slug, "createdAt": c.Org.CreatedAt},
		"role":       c.Role,
		"perms":      c.Perms,
		"superadmin": c.User.Super(),
	}, nil
}

// GET /api/o/{slug}/overview: numbers for the organization's home page.
func (s *Server) handleOverview(r *http.Request, c *OrgCtx) (any, error) {
	count := func(q string) int {
		var n int
		_ = s.db.QueryRowContext(r.Context(), q, c.Org.ID).Scan(&n)
		return n
	}
	recent, err := s.db.rows(r.Context(), `SELECT a.id, a.kind, a.text, a.ok, a.rows, a.ms, a.created_at, u.name AS user_name
		FROM activity a LEFT JOIN user u ON u.id=a.user_id WHERE a.organization_id=? ORDER BY a.created_at DESC LIMIT 8`, c.Org.ID)
	if err != nil {
		return nil, err
	}
	return map[string]any{
		"members":      count("SELECT count(*) FROM member WHERE organization_id=?"),
		"environments": count("SELECT count(*) FROM environment WHERE organization_id=?"),
		"connections":  count("SELECT count(*) FROM connection WHERE organization_id=?"),
		"files":        count("SELECT count(*) FROM ore_file WHERE organization_id=?"),
		"recent":       recent,
	}, nil
}

func (s *Server) handleUpdateOrg(r *http.Request, c *OrgCtx) (any, error) {
	in, err := decode[struct{ Name string }](r)
	if err != nil {
		return nil, err
	}
	n := strings.TrimSpace(in.Name)
	if len(n) < 2 || len(n) > 80 {
		return nil, userErr("name: use 2 to 80 characters")
	}
	_, err = s.db.ExecContext(r.Context(), "UPDATE organization SET name=? WHERE id=?", n, c.Org.ID)
	return nil, err
}

func (s *Server) logAdmin(r *http.Request, c *OrgCtx, text string) {
	s.record(r.Context(), activity{OrgID: c.Org.ID, UserID: c.User.ID, Kind: "admin", Text: text, OK: true})
}

// ---- members

func (s *Server) handleMembers(r *http.Request, c *OrgCtx) (any, error) {
	members, err := s.db.rows(r.Context(), `SELECT m.id, m.role, m.created_at, u.id AS user_id, u.name, u.email, u.banned
		FROM member m JOIN user u ON u.id=m.user_id WHERE m.organization_id=? ORDER BY u.name`, c.Org.ID)
	if err != nil {
		return nil, err
	}
	roles, err := s.roleList(r, c)
	if err != nil {
		return nil, err
	}
	return map[string]any{"members": members, "roles": roles, "me": c.MemberID}, nil
}

func (s *Server) knownRoles(r *http.Request, orgID string) map[string]bool {
	known := map[string]bool{}
	for k := range builtinRoles {
		known[k] = true
	}
	rows, _ := s.db.QueryContext(r.Context(), "SELECT role FROM org_role WHERE organization_id=?", orgID)
	if rows != nil {
		defer rows.Close()
		for rows.Next() {
			var x string
			_ = rows.Scan(&x)
			known[x] = true
		}
	}
	return known
}

func (s *Server) checkRoles(r *http.Request, c *OrgCtx, list []string) ([]string, error) {
	clean := []string{}
	for _, x := range list {
		if x = strings.TrimSpace(x); x != "" && !contains(clean, x) {
			clean = append(clean, x)
		}
	}
	if len(clean) == 0 {
		return nil, userErr("Pick at least one role.")
	}
	known := s.knownRoles(r, c.Org.ID)
	for _, x := range clean {
		if !known[x] {
			return nil, userErr("Unknown role %s.", x)
		}
	}
	if contains(clean, "owner") && !c.User.Super() && !contains(splitRoles(c.Role), "owner") {
		return nil, forbidden("Only an owner can make someone an owner.")
	}
	return clean, nil
}

// Add someone by email. If they have no account yet, one is made and its password returned once.
func (s *Server) handleAddMember(r *http.Request, c *OrgCtx) (any, error) {
	in, err := decode[struct {
		Email, Name string
		Roles       []string
	}](r)
	if err != nil {
		return nil, err
	}
	email, err := cleanEmail(in.Email)
	if err != nil {
		return nil, err
	}
	roles, err := s.checkRoles(r, c, in.Roles)
	if err != nil {
		return nil, err
	}
	var uid, gen string
	if s.db.QueryRowContext(r.Context(), "SELECT id FROM user WHERE email=?", email).Scan(&uid) != nil {
		if uid, gen, err = s.createUser(r, in.Name, email, "", "user"); err != nil {
			return nil, err
		}
	}
	_, err = s.db.ExecContext(r.Context(), "INSERT INTO member (id, organization_id, user_id, role, created_at) VALUES (?,?,?,?,?)", newID(), c.Org.ID, uid, strings.Join(roles, ","), nowMs())
	if err != nil {
		if strings.Contains(err.Error(), "UNIQUE") {
			return nil, userErr("%s is already a member.", email)
		}
		return nil, err
	}
	s.logAdmin(r, c, "added "+email+" as "+strings.Join(roles, ", "))
	return map[string]any{"generatedPassword": nilIfEmpty(gen)}, nil
}

func (s *Server) memberRow(r *http.Request, c *OrgCtx) (id, userID, role string, err error) {
	id = r.PathValue("id")
	err = s.db.QueryRowContext(r.Context(), "SELECT user_id, role FROM member WHERE id=? AND organization_id=?", id, c.Org.ID).Scan(&userID, &role)
	if err != nil {
		err = notFound("Member")
	}
	return
}

func (s *Server) handleSetMemberRoles(r *http.Request, c *OrgCtx) (any, error) {
	in, err := decode[struct{ Roles []string }](r)
	if err != nil {
		return nil, err
	}
	roles, err := s.checkRoles(r, c, in.Roles)
	if err != nil {
		return nil, err
	}
	id, userID, old, err := s.memberRow(r, c)
	if err != nil {
		return nil, err
	}
	if contains(splitRoles(old), "owner") && !c.User.Super() && !contains(splitRoles(c.Role), "owner") {
		return nil, forbidden("Only an owner can change an owner's roles.")
	}
	if userID == c.User.ID && !c.User.Super() && !contains(roles, "owner") && !contains(roles, "admin") {
		return nil, userErr("You can't take away your own admin role. Ask another admin.")
	}
	if _, err := s.db.ExecContext(r.Context(), "UPDATE member SET role=? WHERE id=?", strings.Join(roles, ","), id); err != nil {
		return nil, err
	}
	s.logAdmin(r, c, "set roles of member "+id+" to "+strings.Join(roles, ", "))
	return nil, nil
}

func (s *Server) handleRemoveMember(r *http.Request, c *OrgCtx) (any, error) {
	id, userID, role, err := s.memberRow(r, c)
	if err != nil {
		return nil, err
	}
	if userID == c.User.ID {
		return nil, userErr("You can't remove yourself.")
	}
	if contains(splitRoles(role), "owner") && !c.User.Super() {
		return nil, forbidden("Owners can only be removed by a super admin.")
	}
	if _, err := s.db.ExecContext(r.Context(), "DELETE FROM member WHERE id=?", id); err != nil {
		return nil, err
	}
	s.logAdmin(r, c, "removed member "+id)
	return nil, nil
}

// ---- roles

type roleInfo struct {
	ID         string `json:"id,omitempty"`
	Name       string `json:"name"`
	Builtin    bool   `json:"builtin"`
	Permission Perms  `json:"permission"`
	Members    int    `json:"members"`
}

func (s *Server) roleList(r *http.Request, c *OrgCtx) ([]roleInfo, error) {
	counts := map[string]int{}
	rows, err := s.db.QueryContext(r.Context(), "SELECT role FROM member WHERE organization_id=?", c.Org.ID)
	if err != nil {
		return nil, err
	}
	for rows.Next() {
		var x string
		_ = rows.Scan(&x)
		for _, r := range splitRoles(x) {
			counts[r]++
		}
	}
	rows.Close()
	out := []roleInfo{}
	for _, n := range builtinOrder {
		out = append(out, roleInfo{Name: n, Builtin: true, Permission: builtinRoles[n](), Members: counts[n]})
	}
	rows, err = s.db.QueryContext(r.Context(), "SELECT id, role, permission FROM org_role WHERE organization_id=? ORDER BY role", c.Org.ID)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	for rows.Next() {
		var ri roleInfo
		var js string
		_ = rows.Scan(&ri.ID, &ri.Name, &js)
		_ = json.Unmarshal([]byte(js), &ri.Permission)
		ri.Members = counts[ri.Name]
		out = append(out, ri)
	}
	return out, nil
}

// GET roles: every role plus the permission catalogue for the editor.
func (s *Server) handleRoles(r *http.Request, c *OrgCtx) (any, error) {
	roles, err := s.roleList(r, c)
	if err != nil {
		return nil, err
	}
	type group struct {
		Name    string   `json:"name"`
		Actions []string `json:"actions"`
	}
	groups := []group{}
	for _, k := range permissionOrder {
		groups = append(groups, group{k, statement[k]})
	}
	return map[string]any{"roles": roles, "groups": groups}, nil
}

var roleNameRe = regexp.MustCompile(`^[a-z][a-z0-9-]{1,30}$`)

// Custom role with exactly the chosen permissions. POST creates, PUT {id} updates.
func (s *Server) handleSaveRole(r *http.Request, c *OrgCtx) (any, error) {
	id := r.PathValue("id")
	if err := c.Need("ac", map[bool]string{true: "update", false: "create"}[id != ""]); err != nil {
		return nil, err
	}
	in, err := decode[struct {
		Name       string
		Permission Perms
	}](r)
	if err != nil {
		return nil, err
	}
	name := strings.ToLower(strings.TrimSpace(in.Name))
	if !roleNameRe.MatchString(name) {
		return nil, userErr("name: use 2-31 lowercase letters, digits or dashes")
	}
	if _, ok := builtinRoles[name]; ok {
		return nil, userErr("%s is a built-in role.", name)
	}
	p, err := cleanPermission(in.Permission)
	if err != nil {
		return nil, err
	}
	js, _ := json.Marshal(p)
	tx, err := s.db.BeginTx(r.Context(), nil)
	if err != nil {
		return nil, err
	}
	defer tx.Rollback()
	if id == "" {
		if _, err := tx.Exec("INSERT INTO org_role (id, organization_id, role, permission, created_at) VALUES (?,?,?,?,?)", newID(), c.Org.ID, name, string(js), nowMs()); err != nil {
			return nil, err
		}
	} else {
		var old string
		if tx.QueryRow("SELECT role FROM org_role WHERE id=? AND organization_id=?", id, c.Org.ID).Scan(&old) != nil {
			return nil, notFound("Role")
		}
		if _, err := tx.Exec("UPDATE org_role SET role=?, permission=? WHERE id=?", name, string(js), id); err != nil {
			return nil, err
		}
		if old != name { // rename it in every member's list
			rows, _ := tx.Query("SELECT id, role FROM member WHERE organization_id=?", c.Org.ID)
			type mr struct{ id, role string }
			var ms []mr
			for rows.Next() {
				var m mr
				_ = rows.Scan(&m.id, &m.role)
				ms = append(ms, m)
			}
			rows.Close()
			for _, m := range ms {
				rs := splitRoles(m.role)
				if contains(rs, old) {
					for i := range rs {
						if rs[i] == old {
							rs[i] = name
						}
					}
					if _, err := tx.Exec("UPDATE member SET role=? WHERE id=?", strings.Join(rs, ","), m.id); err != nil {
						return nil, err
					}
				}
			}
		}
	}
	if err := tx.Commit(); err != nil {
		return nil, err
	}
	s.logAdmin(r, c, map[bool]string{true: "updated", false: "created"}[id != ""]+" role "+name)
	return nil, nil
}

func (s *Server) handleDeleteRole(r *http.Request, c *OrgCtx) (any, error) {
	var name string
	if s.db.QueryRowContext(r.Context(), "SELECT role FROM org_role WHERE id=? AND organization_id=?", r.PathValue("id"), c.Org.ID).Scan(&name) != nil {
		return nil, notFound("Role")
	}
	roles, _ := s.roleList(r, c)
	for _, x := range roles {
		if x.Name == name && x.Members > 0 {
			return nil, userErr("%d member(s) still have the %s role. Change their roles first.", x.Members, name)
		}
	}
	_, err := s.db.ExecContext(r.Context(), "DELETE FROM org_role WHERE id=?", r.PathValue("id"))
	return nil, err
}

// ---- activity

func (s *Server) handleActivity(r *http.Request, c *OrgCtx) (any, error) {
	if !c.Can("member", "update") && !c.Can("organization", "update") {
		return nil, forbidden("Only admins see the activity log.")
	}
	q := r.URL.Query()
	where := "a.organization_id=?"
	args := []any{c.Org.ID}
	if k := q.Get("kind"); k != "" {
		where += " AND a.kind=?"
		args = append(args, k)
	}
	if before, _ := strconv.ParseInt(q.Get("before"), 10, 64); before > 0 {
		where += " AND a.created_at<?"
		args = append(args, before)
	}
	rows, err := s.db.rows(r.Context(), `SELECT a.id, a.kind, a.text, a.ok, a.rows, a.ms, a.error, a.created_at, u.name AS user_name, cn.name AS connection_name
		FROM activity a LEFT JOIN user u ON u.id=a.user_id LEFT JOIN connection cn ON cn.id=a.connection_id
		WHERE `+where+` ORDER BY a.created_at DESC LIMIT 100`, args...)
	if err != nil {
		return nil, err
	}
	return map[string]any{"items": rows}, nil
}

// ---- a small rate limiter for sign-in

type limiter struct {
	mu     sync.Mutex
	n      int
	window time.Duration
	hits   map[string][]time.Time
}

func newLimiter(n int, window time.Duration) *limiter {
	return &limiter{n: n, window: window, hits: map[string][]time.Time{}}
}

func (l *limiter) allow(key string) bool {
	l.mu.Lock()
	defer l.mu.Unlock()
	now := time.Now()
	keep := l.hits[key][:0]
	for _, t := range l.hits[key] {
		if now.Sub(t) < l.window {
			keep = append(keep, t)
		}
	}
	if len(l.hits) > 10_000 { // forget everyone rather than grow forever
		l.hits = map[string][]time.Time{}
	}
	if len(keep) >= l.n {
		l.hits[key] = keep
		return false
	}
	l.hits[key] = append(keep, now)
	return true
}

