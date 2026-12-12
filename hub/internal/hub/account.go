package hub

import (
	"net/http"
	"net/mail"
	"regexp"
	"strings"
	"time"
)

func cleanEmail(s string) (string, error) {
	s = strings.ToLower(strings.TrimSpace(s))
	if a, err := mail.ParseAddress(s); err != nil || a.Address != s {
		return "", userErr("email: enter an email address like ada@example.com")
	}
	return s, nil
}

func checkNewPassword(pw string) error {
	if len(pw) < 8 || len(pw) > 200 {
		return userErr("password: use 8 to 200 characters")
	}
	return nil
}

func (s *Server) needsSetup(r *http.Request) bool {
	var n int
	_ = s.db.QueryRowContext(r.Context(), "SELECT count(*) FROM user").Scan(&n)
	return n == 0
}

// createUser makes an account; with an empty password one is generated and returned.
func (s *Server) createUser(r *http.Request, name, email, pw, role string) (id, generated string, err error) {
	email, err = cleanEmail(email)
	if err != nil {
		return "", "", err
	}
	name = strings.TrimSpace(name)
	if name == "" {
		name = strings.Split(email, "@")[0]
	}
	if len(name) > 100 {
		return "", "", userErr("name: at most 100 characters")
	}
	if pw == "" {
		pw = token(12)
		generated = pw
	} else if err := checkNewPassword(pw); err != nil {
		return "", "", err
	}
	var taken int
	_ = s.db.QueryRowContext(r.Context(), "SELECT count(*) FROM user WHERE email=?", email).Scan(&taken)
	if taken > 0 {
		return "", "", userErr("%s already has an account.", email)
	}
	id = newID()
	_, err = s.db.ExecContext(r.Context(), "INSERT INTO user (id, name, email, password, role, created_at) VALUES (?,?,?,?,?,?)", id, name, email, hashPassword(pw), role, nowMs())
	return id, generated, err
}

func (s *Server) handleSetupState(r *http.Request) (any, error) {
	return map[string]bool{"needsSetup": s.needsSetup(r)}, nil
}

// First run only: the first account becomes the super admin.
func (s *Server) handleSetup(w http.ResponseWriter, r *http.Request) {
	in, err := decode[struct{ Name, Email, Password string }](r)
	if err == nil && !s.needsSetup(r) {
		err = userErr("Setup is done already. Sign in.")
	}
	if err == nil && strings.TrimSpace(in.Name) == "" {
		err = userErr("name: required")
	}
	if err == nil && in.Password == "" {
		err = userErr("password: required")
	}
	var id string
	if err == nil {
		id, _, err = s.createUser(r, in.Name, in.Email, in.Password, "superadmin")
	}
	if err == nil {
		err = s.startSession(w, r, id)
	}
	if err != nil {
		writeErr(w, err)
		return
	}
	writeJSON(w, 200, map[string]bool{"ok": true})
}

var loginLimiter = newLimiter(10, time.Minute)

func (s *Server) handleLogin(w http.ResponseWriter, r *http.Request) {
	in, err := decode[struct{ Email, Password string }](r)
	if err != nil {
		writeErr(w, err)
		return
	}
	email := strings.ToLower(strings.TrimSpace(in.Email))
	if !loginLimiter.allow(clientIP(r) + "|" + email) {
		writeErr(w, &userError{429, "Too many tries. Wait a minute and try again."})
		return
	}
	var id, hash string
	var banned int
	var reason *string
	err = s.db.QueryRowContext(r.Context(), "SELECT id, password, banned, ban_reason FROM user WHERE email=?", email).Scan(&id, &hash, &banned, &reason)
	ok, rehash := false, false
	if err == nil {
		ok, rehash = checkPassword(hash, in.Password)
	} else {
		checkPassword(hashPassword("x"), in.Password) // same time either way
	}
	if !ok {
		writeErr(w, &userError{401, "That email and password don't match."})
		return
	}
	if banned != 0 {
		msg := "This account is disabled."
		if reason != nil && *reason != "" {
			msg += " " + *reason
		}
		writeErr(w, &userError{403, msg})
		return
	}
	if rehash {
		_, _ = s.db.ExecContext(r.Context(), "UPDATE user SET password=? WHERE id=?", hashPassword(in.Password), id)
	}
	if err := s.startSession(w, r, id); err != nil {
		writeErr(w, err)
		return
	}
	writeJSON(w, 200, map[string]bool{"ok": true})
}

func (s *Server) handleLogout(w http.ResponseWriter, r *http.Request) {
	if c, err := r.Cookie(cookieName); err == nil {
		_, _ = s.db.ExecContext(r.Context(), "DELETE FROM session WHERE hash=?", sha256hex(c.Value))
	}
	http.SetCookie(w, &http.Cookie{Name: cookieName, Value: "", Path: "/", MaxAge: -1, HttpOnly: true, Secure: s.secure, SameSite: http.SameSiteLaxMode})
	writeJSON(w, 200, map[string]bool{"ok": true})
}

// GET /api/me: the user and their organizations (for the sidebar and home page).
func (s *Server) handleMe(r *http.Request, u *User) (any, error) {
	q := `SELECT o.id, o.name, o.slug, m.role FROM member m JOIN organization o ON o.id=m.organization_id WHERE m.user_id=? ORDER BY o.name`
	args := []any{u.ID}
	if u.Super() {
		q = `SELECT o.id, o.name, o.slug, COALESCE((SELECT role FROM member WHERE organization_id=o.id AND user_id=?), 'superadmin') AS role FROM organization o ORDER BY o.name`
	}
	orgs, err := s.db.rows(r.Context(), q, args...)
	if err != nil {
		return nil, err
	}
	return map[string]any{"user": map[string]any{"id": u.ID, "name": u.Name, "email": u.Email, "role": u.Role, "superadmin": u.Super()}, "orgs": orgs}, nil
}

func (s *Server) handleProfile(r *http.Request, u *User) (any, error) {
	in, err := decode[struct{ Name string }](r)
	if err != nil {
		return nil, err
	}
	n := strings.TrimSpace(in.Name)
	if n == "" || len(n) > 100 {
		return nil, userErr("name: use 1 to 100 characters")
	}
	_, err = s.db.ExecContext(r.Context(), "UPDATE user SET name=? WHERE id=?", n, u.ID)
	return nil, err
}

func (s *Server) handlePassword(w http.ResponseWriter, r *http.Request) {
	u := s.currentUser(r)
	if u == nil {
		writeErr(w, &userError{401, "Sign in first."})
		return
	}
	in, err := decode[struct {
		Current, New string
		RevokeOthers bool `json:"revokeOthers"`
	}](r)
	if err != nil {
		writeErr(w, err)
		return
	}
	var hash string
	_ = s.db.QueryRowContext(r.Context(), "SELECT password FROM user WHERE id=?", u.ID).Scan(&hash)
	if ok, _ := checkPassword(hash, in.Current); !ok {
		writeErr(w, userErr("Your current password is not right."))
		return
	}
	if err := checkNewPassword(in.New); err != nil {
		writeErr(w, err)
		return
	}
	_, _ = s.db.ExecContext(r.Context(), "UPDATE user SET password=? WHERE id=?", hashPassword(in.New), u.ID)
	if in.RevokeOthers {
		c, _ := r.Cookie(cookieName)
		_, _ = s.db.ExecContext(r.Context(), "DELETE FROM session WHERE user_id=? AND hash<>?", u.ID, sha256hex(c.Value))
	}
	writeJSON(w, 200, map[string]bool{"ok": true})
}

// ---- super admin

func (s *Server) handleAdmin(r *http.Request, _ *User) (any, error) {
	users, err := s.db.rows(r.Context(), "SELECT id, name, email, role, banned, ban_reason, created_at FROM user ORDER BY created_at")
	if err != nil {
		return nil, err
	}
	orgs, err := s.db.rows(r.Context(), `SELECT o.id, o.name, o.slug, o.created_at, count(m.id) AS members FROM organization o
		LEFT JOIN member m ON m.organization_id=o.id GROUP BY o.id ORDER BY o.name`)
	if err != nil {
		return nil, err
	}
	return map[string]any{"users": users, "orgs": orgs}, nil
}

func (s *Server) handleCreateUser(r *http.Request, _ *User) (any, error) {
	in, err := decode[struct {
		Name, Email, Password string
		Superadmin            bool
	}](r)
	if err != nil {
		return nil, err
	}
	if strings.TrimSpace(in.Name) == "" {
		return nil, userErr("name: required")
	}
	role := "user"
	if in.Superadmin {
		role = "superadmin"
	}
	_, gen, err := s.createUser(r, in.Name, in.Email, in.Password, role)
	if err != nil {
		return nil, err
	}
	return map[string]any{"generatedPassword": nilIfEmpty(gen)}, nil
}

func nilIfEmpty(s string) any {
	if s == "" {
		return nil
	}
	return s
}

func (s *Server) handleUpdateUser(r *http.Request, me *User) (any, error) {
	id := r.PathValue("id")
	in, err := decode[struct {
		Superadmin *bool
		Banned     *bool
		BanReason  string `json:"banReason"`
	}](r)
	if err != nil {
		return nil, err
	}
	if in.Superadmin != nil {
		if id == me.ID && !*in.Superadmin {
			return nil, userErr("You can't remove your own super admin role.")
		}
		role := "user"
		if *in.Superadmin {
			role = "superadmin"
		}
		if _, err := s.db.ExecContext(r.Context(), "UPDATE user SET role=? WHERE id=?", role, id); err != nil {
			return nil, err
		}
	}
	if in.Banned != nil {
		if id == me.ID {
			return nil, userErr("You can't ban yourself.")
		}
		if _, err := s.db.ExecContext(r.Context(), "UPDATE user SET banned=?, ban_reason=? WHERE id=?", *in.Banned, nilIfEmpty(in.BanReason), id); err != nil {
			return nil, err
		}
		if *in.Banned {
			_, _ = s.db.ExecContext(r.Context(), "DELETE FROM session WHERE user_id=?", id)
		}
	}
	return nil, nil
}

func (s *Server) handleResetPassword(r *http.Request, _ *User) (any, error) {
	id := r.PathValue("id")
	pw := token(12)
	res, err := s.db.ExecContext(r.Context(), "UPDATE user SET password=? WHERE id=?", hashPassword(pw), id)
	if err != nil {
		return nil, err
	}
	if n, _ := res.RowsAffected(); n == 0 {
		return nil, notFound("User")
	}
	_, _ = s.db.ExecContext(r.Context(), "DELETE FROM session WHERE user_id=?", id)
	return map[string]any{"generatedPassword": pw}, nil
}

func (s *Server) handleDeleteUser(r *http.Request, me *User) (any, error) {
	id := r.PathValue("id")
	if id == me.ID {
		return nil, userErr("You can't delete your own account here.")
	}
	_, err := s.db.ExecContext(r.Context(), "DELETE FROM user WHERE id=?", id)
	return nil, err
}

var slugRe = regexp.MustCompile(`[^a-z0-9]+`)

func slugify(s string) string {
	s = strings.Trim(slugRe.ReplaceAllString(strings.ToLower(strings.TrimSpace(s)), "-"), "-")
	if len(s) > 40 {
		s = strings.TrimRight(s[:40], "-")
	}
	return s
}

// Super admin creates an organization and makes one person its owner.
func (s *Server) handleCreateOrg(r *http.Request, _ *User) (any, error) {
	in, err := decode[struct {
		Name, Slug  string
		AdminUserID string `json:"adminUserId"`
	}](r)
	if err != nil {
		return nil, err
	}
	name := strings.TrimSpace(in.Name)
	if len(name) < 2 || len(name) > 80 {
		return nil, userErr("name: use 2 to 80 characters")
	}
	if in.AdminUserID == "" {
		return nil, userErr("Choose who administers the organization.")
	}
	slug := in.Slug
	if strings.TrimSpace(slug) == "" {
		slug = name
	}
	slug = slugify(slug)
	if slug == "" {
		return nil, userErr("Pick a name with letters or digits.")
	}
	var n int
	_ = s.db.QueryRowContext(r.Context(), "SELECT count(*) FROM organization WHERE slug=?", slug).Scan(&n)
	if n > 0 {
		return nil, userErr("The address /%s is taken.", slug)
	}
	tx, err := s.db.BeginTx(r.Context(), nil)
	if err != nil {
		return nil, err
	}
	defer tx.Rollback()
	id := newID()
	if _, err := tx.Exec("INSERT INTO organization (id, name, slug, created_at) VALUES (?,?,?,?)", id, name, slug, nowMs()); err != nil {
		return nil, err
	}
	if _, err := tx.Exec("INSERT INTO member (id, organization_id, user_id, role, created_at) VALUES (?,?,?,?,?)", newID(), id, in.AdminUserID, "owner", nowMs()); err != nil {
		return nil, userErr("That user doesn't exist.")
	}
	return map[string]string{"slug": slug}, tx.Commit()
}

func (s *Server) handleDeleteOrg(r *http.Request, _ *User) (any, error) {
	_, err := s.db.ExecContext(r.Context(), "DELETE FROM organization WHERE id=?", r.PathValue("id"))
	if err == nil {
		go s.syncCaptures()
	}
	return nil, err
}
