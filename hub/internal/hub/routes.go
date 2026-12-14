package hub

import (
	"io/fs"
	"net/http"
	"path"
	"strings"
)

func (s *Server) routes() {
	m := s.mux
	// accounts
	m.HandleFunc("GET /api/setup", s.json(s.handleSetupState))
	m.HandleFunc("POST /api/setup", s.handleSetup)
	m.HandleFunc("POST /api/login", s.handleLogin)
	m.HandleFunc("POST /api/logout", s.handleLogout)
	m.HandleFunc("GET /api/me", s.authed(s.handleMe))
	m.HandleFunc("PATCH /api/me", s.authed(s.handleProfile))
	m.HandleFunc("POST /api/me/password", s.handlePassword)
	m.HandleFunc("GET /api/engine", s.authed(func(r *http.Request, _ *User) (any, error) { return s.engine.Info(r.Context()) }))

	// super admin
	m.HandleFunc("GET /api/admin", s.super(s.handleAdmin))
	m.HandleFunc("POST /api/admin/users", s.super(s.handleCreateUser))
	m.HandleFunc("PATCH /api/admin/users/{id}", s.super(s.handleUpdateUser))
	m.HandleFunc("POST /api/admin/users/{id}/reset-password", s.super(s.handleResetPassword))
	m.HandleFunc("DELETE /api/admin/users/{id}", s.super(s.handleDeleteUser))
	m.HandleFunc("POST /api/admin/orgs", s.super(s.handleCreateOrg))
	m.HandleFunc("DELETE /api/admin/orgs/{id}", s.super(s.handleDeleteOrg))

	// organizations
	o := "/api/o/{slug}"
	m.HandleFunc("GET "+o, s.org("", s.handleOrg))
	m.HandleFunc("PATCH "+o, s.org("organization:update", s.handleUpdateOrg))
	m.HandleFunc("GET "+o+"/overview", s.org("", s.handleOverview))
	m.HandleFunc("GET "+o+"/activity", s.org("", s.handleActivity))

	m.HandleFunc("GET "+o+"/members", s.org("", s.handleMembers))
	m.HandleFunc("POST "+o+"/members", s.org("member:create", s.handleAddMember))
	m.HandleFunc("PUT "+o+"/members/{id}", s.org("member:update", s.handleSetMemberRoles))
	m.HandleFunc("DELETE "+o+"/members/{id}", s.org("member:delete", s.handleRemoveMember))

	m.HandleFunc("GET "+o+"/roles", s.org("", s.handleRoles))
	m.HandleFunc("POST "+o+"/roles", s.org("", s.handleSaveRole))
	m.HandleFunc("PUT "+o+"/roles/{id}", s.org("", s.handleSaveRole))
	m.HandleFunc("DELETE "+o+"/roles/{id}", s.org("ac:delete", s.handleDeleteRole))

	m.HandleFunc("GET "+o+"/connections", s.org("", s.handleConnections))
	m.HandleFunc("POST "+o+"/environments", s.org("environment:create", s.handleCreateEnv))
	m.HandleFunc("DELETE "+o+"/environments/{id}", s.org("environment:delete", s.handleDeleteEnv))
	m.HandleFunc("POST "+o+"/connections", s.org("", s.handleSaveConn))
	m.HandleFunc("POST "+o+"/connections/test", s.org("", s.handleTestConn))
	m.HandleFunc("PUT "+o+"/connections/{id}", s.org("", s.handleSaveConn))
	m.HandleFunc("DELETE "+o+"/connections/{id}", s.org("connection:delete", s.handleDeleteConn))
	m.HandleFunc("PUT "+o+"/connections/{id}/capture", s.org("connection:update", s.handleSetCapture))

	m.HandleFunc("GET "+o+"/agents", s.org("", s.handleAgents))
	m.HandleFunc("POST "+o+"/agents", s.org("agent:create", s.handleCreateAgent))
	m.HandleFunc("POST "+o+"/agents/{id}/token", s.org("agent:create", s.handleAgentToken))
	m.HandleFunc("DELETE "+o+"/agents/{id}", s.org("agent:delete", s.handleDeleteAgent))
	m.HandleFunc("GET /api/agent/connect", s.handleAgentConnect)

	m.HandleFunc("POST "+o+"/sql", s.handleSQL)
	m.HandleFunc("GET "+o+"/sql/schema", s.org("", s.handleSQLSchema))
	m.HandleFunc("POST "+o+"/sql/sessions", s.org("", s.handleOpenSQLSession))
	m.HandleFunc("POST "+o+"/sql/sessions/{id}/run", s.org("", s.handleRunSQLSession))
	m.HandleFunc("POST "+o+"/sql/sessions/{id}/cancel", s.org("", s.handleCancelSQLSession))
	m.HandleFunc("DELETE "+o+"/sql/sessions/{id}", s.org("", s.handleCloseSQLSession))
	m.HandleFunc("GET "+o+"/oredb", s.handleOredb)
	m.HandleFunc("POST "+o+"/ore", s.handleOre)

	m.HandleFunc("GET "+o+"/logs", s.org("logs:read", s.handleLogs))
	m.HandleFunc("GET "+o+"/logs/settings", s.org("logs:read", s.handleLogSettings))
	m.HandleFunc("POST "+o+"/logs/keys", s.org("logs:ingest", s.handleCreateKey))
	m.HandleFunc("DELETE "+o+"/logs/keys/{id}", s.org("logs:ingest", s.handleDeleteKey))
	m.HandleFunc("PUT "+o+"/logs/retention", s.org("logs:manage", s.handleRetention))
	m.HandleFunc("GET "+o+"/logs/searches", s.org("logs:read", s.handleSearches))
	m.HandleFunc("POST "+o+"/logs/searches", s.org("logs:read", s.handleSaveSearch))
	m.HandleFunc("DELETE "+o+"/logs/searches/{id}", s.org("logs:read", s.handleDeleteSearch))
	m.HandleFunc("POST /api/ingest", s.handleIngest)

	m.HandleFunc("GET "+o+"/ide", s.org("ore:run", s.handleIDE))
	m.HandleFunc("PUT "+o+"/files", s.org("ore:run", s.handleSaveFile))
	m.HandleFunc("POST "+o+"/files/rename", s.org("ore:run", s.handleRenameFile))
	m.HandleFunc("POST "+o+"/files/delete", s.org("ore:run", s.handleDeleteFile))

	m.HandleFunc("/api/", func(w http.ResponseWriter, r *http.Request) {
		writeJSON(w, 404, map[string]string{"error": "No such API: " + r.Method + " " + r.URL.Path})
	})
	m.HandleFunc("GET /healthz", func(w http.ResponseWriter, r *http.Request) { _, _ = w.Write([]byte("ok\n")) })
	m.Handle("/", s.static())
}

// static serves the built SPA: files as they are (hashed assets cached for a
// year), and index.html for every other path so the browser router takes over.
func (s *Server) static() http.Handler {
	if s.ui == nil {
		return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			http.Error(w, "The UI is not built into this binary. Run `pnpm build` in hub/ui, or use the Vite dev server.", 404)
		})
	}
	files := http.FileServerFS(s.ui)
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		p := strings.TrimPrefix(path.Clean(r.URL.Path), "/")
		if p != "" && p != "index.html" {
			if st, err := fs.Stat(s.ui, p); err == nil && !st.IsDir() {
				if strings.HasPrefix(p, "assets/") || strings.HasPrefix(p, "monaco/") { // hashed or versioned paths
					w.Header().Set("Cache-Control", "public, max-age=31536000, immutable")
				} else {
					w.Header().Set("Cache-Control", "public, max-age=3600")
				}
				files.ServeHTTP(w, r)
				return
			}
			// a missing script or style must fail as one: index.html in its place
			// shows up as "Unexpected token '<'" far from the cause
			if strings.HasPrefix(p, "assets/") || strings.HasPrefix(p, "monaco/") {
				http.Error(w, "not found: /"+p+" is not in this build of the UI", http.StatusNotFound)
				return
			}
		}
		w.Header().Set("Cache-Control", "no-cache")
		w.Header().Set("X-Frame-Options", "DENY")
		w.Header().Set("Referrer-Policy", "same-origin")
		http.ServeFileFS(w, r, s.ui, "index.html")
	})
}
