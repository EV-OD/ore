package hub

import (
	"net/http/httptest"
	"strings"
	"testing"
)

// written by the Node.js Hub (crypto.ts seal) with the key below
const nodeKey = "b3JlLWh1Yi11bml0LXRlc3Qta2V5LTMyLWJ5dGVzISE="
const nodeSealed = "v1.BwcHBwcHBwcHBwcH.Sv9p9Ibrk2asspqsAc-vVw.wVy0Z-fCztFU"

func TestSealerReadsNodeFormat(t *testing.T) {
	s, err := NewSealer(nodeKey)
	if err != nil {
		t.Fatal(err)
	}
	got, err := s.Open(nodeSealed)
	if err != nil || got != "s3cret pw" {
		t.Fatalf("Open = %q, %v", got, err)
	}
	again, err := s.Open(s.Seal("x y z"))
	if err != nil || again != "x y z" {
		t.Fatalf("round trip = %q, %v", again, err)
	}
	if _, err := NewSealer("c2hvcnQ="); err == nil {
		t.Fatal("a short key must be refused")
	}
}

func TestPasswords(t *testing.T) {
	h := hashPassword("correct horse")
	if ok, rehash := checkPassword(h, "correct horse"); !ok || rehash {
		t.Fatalf("argon2id: ok=%v rehash=%v", ok, rehash)
	}
	if ok, _ := checkPassword(h, "wrong"); ok {
		t.Fatal("wrong password accepted")
	}
	// better-auth (scrypt over the NFKC form, hex salt text as the salt)
	ba := "00112233445566778899aabbccddeeff:c99f4ab8106e1086dc3851b5dddd9cd9aa382293481292e1b6a4346239804e276c4e930a3f461d8be40d6fa218066223f928e55a455c7259e46282154c009e52"
	if ok, rehash := checkPassword(ba, "pässword"); !ok || !rehash {
		t.Fatalf("better-auth hash: ok=%v rehash=%v", ok, rehash)
	}
	if ok, _ := checkPassword(ba, "password"); ok {
		t.Fatal("wrong password accepted for a better-auth hash")
	}
}

func TestRoles(t *testing.T) {
	if !builtinRoles["admin"]().Can("member", "create") || builtinRoles["admin"]().Can("organization", "delete") {
		t.Fatal("admin permissions")
	}
	m := builtinRoles["member"]()
	if !m.Can("query", "run") || m.Can("query", "write") || m.Can("member", "create") {
		t.Fatal("member permissions")
	}
	if _, err := cleanPermission(Perms{"nope": {"x"}}); err == nil {
		t.Fatal("unknown group accepted")
	}
	p, _ := cleanPermission(Perms{"logs": {"read", "fly"}})
	if len(p["logs"]) != 1 {
		t.Fatalf("cleanPermission kept %v", p)
	}
}

func TestSlugifyAndDiagnostics(t *testing.T) {
	if s := slugify("  Acme Co. — Nepal  "); s != "acme-co-nepal" {
		t.Fatalf("slugify = %q", s)
	}
	d := parseDiagnostics("error: ./main.ore:3:5: unknown name `x`\nnoise\nwarning: lib/a.ore:9: unused")
	if len(d) != 2 || d[0].File != "main.ore" || d[0].Line != 3 || *d[0].Col != 5 || d[1].Severity != "warning" {
		t.Fatalf("diagnostics = %+v", d)
	}
}

// the whole HTTP flow against an empty database: setup, sign in, org, roles
func TestAPIFlow(t *testing.T) {
	db, err := OpenDB(t.TempDir() + "/hub.db")
	if err != nil {
		t.Fatal(err)
	}
	sealer, _ := NewSealer(nodeKey)
	s := New(Config{DB: db, Sealer: sealer, Engine: nil})
	cookie := ""
	do := func(method, path, body string) (int, string) {
		r := httptest.NewRequest(method, path, strings.NewReader(body))
		if cookie != "" {
			r.Header.Set("Cookie", cookie)
		}
		w := httptest.NewRecorder()
		s.ServeHTTP(w, r)
		if c := w.Result().Cookies(); len(c) > 0 {
			cookie = c[0].Name + "=" + c[0].Value
		}
		return w.Code, w.Body.String()
	}
	if c, b := do("GET", "/api/me", ""); c != 401 {
		t.Fatalf("me before sign-in: %d %s", c, b)
	}
	if c, b := do("POST", "/api/setup", `{"name":"Root","email":"root@example.com","password":"long enough"}`); c != 200 {
		t.Fatalf("setup: %d %s", c, b)
	}
	if c, _ := do("POST", "/api/setup", `{"name":"Again","email":"b@example.com","password":"long enough"}`); c != 400 {
		t.Fatal("setup must work only once")
	}
	c, b := do("GET", "/api/me", "")
	if c != 200 || !strings.Contains(b, `"superadmin":true`) {
		t.Fatalf("me: %d %s", c, b)
	}
	var uid string
	_ = db.QueryRow("SELECT id FROM user").Scan(&uid)
	if c, b := do("POST", "/api/admin/orgs", `{"name":"Acme Co","adminUserId":"`+uid+`"}`); c != 200 || !strings.Contains(b, "acme-co") {
		t.Fatalf("create org: %d %s", c, b)
	}
	if c, b := do("POST", "/api/o/acme-co/members", `{"email":"ann@example.com","roles":["member"]}`); c != 200 || !strings.Contains(b, "generatedPassword") {
		t.Fatalf("add member: %d %s", c, b)
	}
	if c, b := do("POST", "/api/o/acme-co/roles", `{"name":"analyst","permission":{"logs":["read"],"query":["run"]}}`); c != 200 {
		t.Fatalf("role: %d %s", c, b)
	}
	if c, b := do("GET", "/api/o/acme-co/roles", ""); c != 200 || !strings.Contains(b, "analyst") {
		t.Fatalf("roles: %d %s", c, b)
	}
	if c, _ := do("GET", "/api/o/nope", ""); c != 404 {
		t.Fatal("unknown org must be 404")
	}
	// the new member signs in and can't manage members
	var pw string
	_ = db.QueryRow("SELECT password FROM user WHERE email='ann@example.com'").Scan(&pw)
	_, _ = db.Exec("UPDATE user SET password=? WHERE email='ann@example.com'", hashPassword("ann password"))
	cookie = ""
	if c, b := do("POST", "/api/login", `{"email":"ann@example.com","password":"ann password"}`); c != 200 {
		t.Fatalf("login: %d %s", c, b)
	}
	if c, _ := do("POST", "/api/o/acme-co/members", `{"email":"x@example.com","roles":["member"]}`); c != 403 {
		t.Fatalf("member added a member: %d", c)
	}
	if c, _ := do("GET", "/api/admin", ""); c != 404 {
		t.Fatal("admin API must be hidden from non-admins")
	}
}
