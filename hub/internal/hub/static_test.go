package hub

import (
	"net/http/httptest"
	"strings"
	"testing"
	"testing/fstest"
)

// Missing scripts get a 404, not index.html (which the browser reports as "Unexpected token '<'").
func TestStaticMissingAssets(t *testing.T) {
	s := &Server{ui: fstest.MapFS{
		"index.html":          {Data: []byte("<!doctype html>app")},
		"monaco/vs/loader.js": {Data: []byte("var require;")},
	}}
	h := s.static()
	for _, c := range []struct {
		path string
		code int
		body string
	}{
		{"/monaco/vs/loader.js", 200, "var require"},
		{"/monaco/vs/editor/editor.main.js", 404, "not in this build"},
		{"/assets/index-abc.js", 404, "not in this build"},
		{"/app/o/acme/console", 200, "<!doctype"},
		{"/", 200, "<!doctype"},
	} {
		w := httptest.NewRecorder()
		h.ServeHTTP(w, httptest.NewRequest("GET", c.path, nil))
		if w.Code != c.code || !strings.Contains(w.Body.String(), c.body) {
			t.Errorf("%s: %d %q", c.path, w.Code, w.Body.String())
		}
	}
}
