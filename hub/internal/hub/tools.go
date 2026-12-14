package hub

import (
	"context"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"os"
	"path/filepath"
	"regexp"
	"sort"
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/EV-OD/ore/hub/internal/engine"
)

// ---- Server-Sent Events

// sse streams a job to the browser:
//
//	event: info | out | err   (data: one line)
//	event: done               (data: JSON {code, signal, timedOut, ms})
//
// Closing the page kills the process.
func (s *Server) sse(w http.ResponseWriter, r *http.Request, j engine.Job, prelude []string, onDone func(engine.Done)) {
	w.Header().Set("Content-Type", "text/event-stream")
	w.Header().Set("Cache-Control", "no-store")
	w.Header().Set("X-Accel-Buffering", "no")
	w.WriteHeader(200)
	fl, _ := w.(http.Flusher)
	var mu sync.Mutex
	last := time.Now()
	send := func(event, data string, flush bool) {
		mu.Lock()
		defer mu.Unlock()
		var b strings.Builder
		b.WriteString("event: " + event + "\n")
		for _, l := range strings.Split(data, "\n") {
			b.WriteString("data: " + l + "\n")
		}
		b.WriteString("\n")
		_, _ = io.WriteString(w, b.String())
		if fl != nil && (flush || time.Since(last) > 50*time.Millisecond) {
			fl.Flush()
			last = time.Now()
		}
	}
	for _, l := range prelude {
		send("info", l, true)
	}
	d, err := s.engine.Run(r.Context(), j, func(e engine.Event) {
		if e.Done == nil {
			send(e.T, e.Line, false)
		}
	})
	if err != nil {
		send("err", err.Error(), false)
		code := 1
		d = engine.Done{Code: &code}
	}
	if onDone != nil {
		onDone(d)
	}
	js, _ := json.Marshal(map[string]any{"code": d.Code, "signal": d.Signal, "timedOut": d.TimedOut, "ms": d.Ms})
	send("done", string(js), true)
}

// ---- logs

var (
	kvRe    = regexp.MustCompile(`^[^=\s]+=.+$`)
	sinceRe = regexp.MustCompile(`^\d+(ms|s|m|h|d|w)$`)
	digits  = regexp.MustCompile(`^\d+$`)
)

// GET logs ?since=1h&label=k=v&word=w&field=k=v&limit=200  (or ?stats=1)
func (s *Server) handleLogs(r *http.Request, c *OrgCtx) (any, error) {
	q := r.URL.Query()
	if q.Get("stats") != "" {
		d, out, errs, err := engine.ToEnd(r.Context(), s.engine, engine.Job{Tool: "oredb", Args: []string{"store", "stats", "--json", "--dir", "{store}"}, Store: c.Org.ID, TimeoutMs: 30_000})
		if err != nil {
			return nil, err
		}
		if !d.OK() {
			return nil, userErr("%s", strings.TrimSpace(errs))
		}
		return json.RawMessage(out), nil
	}
	limit, _ := strconv.Atoi(q.Get("limit"))
	if limit <= 0 {
		limit = 200
	}
	limit = min(limit, 5000)
	args := []string{"store", "scan", "--json", "--limit", strconv.Itoa(limit)}
	var text []string
	text = append(text, "search")
	if v := q.Get("since"); v != "" {
		if !sinceRe.MatchString(v) {
			return nil, userErr("since looks like 15m, 1h or 7d")
		}
		args = append(args, "--since", v)
		text = append(text, "since "+v)
	}
	for _, k := range []string{"from", "to"} {
		if v := q.Get(k); v != "" {
			if !digits.MatchString(v) {
				return nil, userErr("%s takes nanoseconds", k)
			}
			args = append(args, "--"+k, v)
		}
	}
	for _, l := range q["label"] {
		if !kvRe.MatchString(l) {
			return nil, userErr("label filters look like service=api (got %s)", l)
		}
		args = append(args, "--label", l)
		text = append(text, l)
	}
	for _, f := range q["field"] {
		if !kvRe.MatchString(f) {
			return nil, userErr("field filters look like status=500 (got %s)", f)
		}
		args = append(args, "--field", f)
		text = append(text, f)
	}
	for _, w := range q["word"] {
		if w = strings.TrimSpace(w); w != "" {
			args = append(args, "--word", w)
			text = append(text, `"`+w+`"`)
		}
	}
	args = append(args, "--dir", "{store}")
	type row = json.RawMessage
	rows := []row{}
	var stats json.RawMessage
	var errb strings.Builder
	d, err := s.engine.Run(r.Context(), engine.Job{Tool: "oredb", Args: args, Store: c.Org.ID, TimeoutMs: 60_000, MaxLines: 1_000_000}, func(e engine.Event) {
		switch e.T {
		case "out":
			if strings.HasPrefix(e.Line, `{"stats"`) {
				var x struct{ Stats json.RawMessage }
				if json.Unmarshal([]byte(e.Line), &x) == nil {
					stats = x.Stats
				}
			} else if e.Line != "" {
				rows = append(rows, row(e.Line))
			}
		case "err":
			errb.WriteString(e.Line + "\n")
		}
	})
	if err != nil {
		return nil, err
	}
	if !d.OK() {
		msg := strings.TrimSpace(errb.String())
		if msg == "" {
			msg = "search failed"
		}
		return nil, userErr("%s", msg)
	}
	// newest first
	times := make([]int64, len(rows))
	for i, x := range rows {
		var t struct{ Time int64 }
		_ = json.Unmarshal(x, &t)
		times[i] = t.Time
	}
	idx := make([]int, len(rows))
	for i := range idx {
		idx[i] = i
	}
	sort.SliceStable(idx, func(a, b int) bool { return times[idx[a]] > times[idx[b]] })
	sorted := make([]row, len(rows))
	for i, j := range idx {
		sorted[i] = rows[j]
	}
	var matched int64 = int64(len(rows))
	var st struct{ Matched int64 }
	if json.Unmarshal(stats, &st) == nil && st.Matched > 0 {
		matched = st.Matched
	}
	s.record(r.Context(), activity{OrgID: c.Org.ID, UserID: c.User.ID, Kind: "logs", Text: strings.Join(text, " "), OK: true, Rows: &matched, Ms: d.Ms})
	if stats == nil {
		stats = json.RawMessage("null")
	}
	return map[string]any{"rows": sorted, "stats": stats}, nil
}

func (s *Server) ingest(ctx context.Context, orgID, body string) (json.RawMessage, error) {
	d, out, errs, err := engine.ToEnd(ctx, s.engine, engine.Job{Tool: "oredb", Args: []string{"store", "ingest", "--dir", "{store}"}, Store: orgID, Input: body, TimeoutMs: 120_000})
	if err != nil {
		return nil, err
	}
	if !d.OK() {
		return nil, userErr("%s", strings.TrimSpace(strings.TrimPrefix(strings.TrimSpace(errs), "oredb: ")))
	}
	return json.RawMessage(out), nil
}

// POST /api/ingest   Authorization: Bearer ohk_...
// Body: JSON lines (application/x-ndjson) or a JSON array of events:
//
//	{"time": "2026-12-11T10:00:00Z", "labels": {"service": "api"}, "msg": "...", "status": 500}
func (s *Server) handleIngest(w http.ResponseWriter, r *http.Request) {
	key := strings.TrimSpace(strings.TrimPrefix(strings.TrimPrefix(r.Header.Get("Authorization"), "Bearer "), "bearer "))
	if !strings.HasPrefix(key, "ohk_") {
		writeJSON(w, 401, map[string]string{"error": "Send an ingest key: Authorization: Bearer ohk_..."})
		return
	}
	var id, org string
	if s.db.QueryRowContext(r.Context(), "SELECT id, organization_id FROM ingest_key WHERE hash=?", sha256hex(key)).Scan(&id, &org) != nil {
		writeJSON(w, 401, map[string]string{"error": "Unknown ingest key."})
		return
	}
	b, err := io.ReadAll(io.LimitReader(r.Body, 50<<20+1))
	if err != nil {
		writeErr(w, err)
		return
	}
	if len(b) > 50<<20 {
		writeJSON(w, 413, map[string]string{"error": "Send at most 50 MB per request."})
		return
	}
	body := string(b)
	if strings.HasPrefix(strings.TrimSpace(body), "[") {
		var arr []json.RawMessage
		if json.Unmarshal(b, &arr) != nil {
			writeJSON(w, 400, map[string]string{"error": "The body starts with [ but is not a JSON array."})
			return
		}
		lines := make([]string, len(arr))
		for i, e := range arr {
			lines[i] = string(e)
		}
		body = strings.Join(lines, "\n")
	}
	out, err := s.ingest(r.Context(), org, body)
	if err != nil {
		writeErr(w, err)
		return
	}
	_, _ = s.db.ExecContext(r.Context(), "UPDATE ingest_key SET last_used_at=? WHERE id=?", nowMs(), id)
	w.Header().Set("Content-Type", "application/json")
	_, _ = w.Write(out)
}

// GET logs/settings: ingest keys, retention, store stats.
func (s *Server) handleLogSettings(r *http.Request, c *OrgCtx) (any, error) {
	keys, err := s.db.rows(r.Context(), `SELECT k.id, k.name, k.prefix, k.last_used_at, k.created_at, u.name AS created_by_name FROM ingest_key k
		LEFT JOIN user u ON u.id=k.created_by WHERE k.organization_id=? ORDER BY k.created_at`, c.Org.ID)
	if err != nil {
		return nil, err
	}
	var days *int64
	_ = s.db.QueryRowContext(r.Context(), "SELECT retention_days FROM log_settings WHERE organization_id=?", c.Org.ID).Scan(&days)
	return map[string]any{"keys": keys, "retentionDays": days, "canIngest": c.Can("logs", "ingest"), "canManage": c.Can("logs", "manage")}, nil
}

func (s *Server) handleCreateKey(r *http.Request, c *OrgCtx) (any, error) {
	in, err := decode[struct{ Name string }](r)
	if err != nil {
		return nil, err
	}
	n := strings.TrimSpace(in.Name)
	if n == "" || len(n) > 60 {
		return nil, userErr("name: use 1 to 60 characters")
	}
	key := "ohk_" + token(24)
	_, err = s.db.ExecContext(r.Context(), "INSERT INTO ingest_key (id, organization_id, name, prefix, hash, created_by, created_at) VALUES (?,?,?,?,?,?,?)",
		newID(), c.Org.ID, n, key[:10], sha256hex(key), c.User.ID, nowMs())
	return map[string]string{"key": key}, err
}

func (s *Server) handleDeleteKey(r *http.Request, c *OrgCtx) (any, error) {
	_, err := s.db.ExecContext(r.Context(), "DELETE FROM ingest_key WHERE id=? AND organization_id=?", r.PathValue("id"), c.Org.ID)
	return nil, err
}

func (s *Server) handleRetention(r *http.Request, c *OrgCtx) (any, error) {
	in, err := decode[struct{ Days *int }](r)
	if err != nil {
		return nil, err
	}
	if in.Days != nil && (*in.Days < 1 || *in.Days > 3650) {
		return nil, userErr("days: 1 to 3650")
	}
	if _, err := s.db.ExecContext(r.Context(), "INSERT INTO log_settings (organization_id, retention_days) VALUES (?,?) ON CONFLICT(organization_id) DO UPDATE SET retention_days=excluded.retention_days", c.Org.ID, in.Days); err != nil {
		return nil, err
	}
	dropped := 0
	if in.Days != nil {
		n, err := s.retain(r.Context(), c.Org.ID, *in.Days)
		if err != nil {
			return nil, err
		}
		dropped = n
	}
	return map[string]int{"dropped": dropped}, nil
}

// retain drops whole parts whose newest event is older than the window.
func (s *Server) retain(ctx context.Context, orgID string, days int) (int, error) {
	d, out, errs, err := engine.ToEnd(ctx, s.engine, engine.Job{Tool: "oredb", Args: []string{"store", "retain", "--dir", "{store}", "--older-than", fmt.Sprintf("%dd", max(1, days))}, Store: orgID, TimeoutMs: 600_000})
	if err != nil {
		return 0, err
	}
	if !d.OK() {
		return 0, userErr("%s", strings.TrimSpace(errs))
	}
	var x struct {
		PartsDropped int `json:"parts_dropped"`
	}
	_ = json.Unmarshal([]byte(out), &x)
	return x.PartsDropped, nil
}

// RetentionLoop applies every organization's retention once an hour.
func (s *Server) RetentionLoop(ctx context.Context) {
	for {
		select {
		case <-ctx.Done():
			return
		case <-time.After(time.Hour):
		}
		rows, err := s.db.rows(ctx, "SELECT organization_id, retention_days FROM log_settings WHERE retention_days IS NOT NULL")
		if err != nil {
			continue
		}
		for _, r := range rows {
			days, _ := r["retentionDays"].(int64)
			_, _ = s.retain(ctx, r["organizationId"].(string), int(days))
		}
	}
}

func (s *Server) handleSearches(r *http.Request, c *OrgCtx) (any, error) {
	rows, err := s.db.rows(r.Context(), "SELECT id, name, query, created_at FROM saved_search WHERE organization_id=? ORDER BY name", c.Org.ID)
	for _, x := range rows {
		x["query"] = json.RawMessage(x["query"].(string))
	}
	return rows, err
}

func (s *Server) handleSaveSearch(r *http.Request, c *OrgCtx) (any, error) {
	in, err := decode[struct {
		Name  string
		Query json.RawMessage
	}](r)
	if err != nil {
		return nil, err
	}
	n := strings.TrimSpace(in.Name)
	if n == "" || len(n) > 80 {
		return nil, userErr("name: use 1 to 80 characters")
	}
	if len(in.Query) == 0 || len(in.Query) > 10_000 {
		return nil, userErr("query: required")
	}
	_, err = s.db.ExecContext(r.Context(), "INSERT INTO saved_search (id, organization_id, name, query, created_by, created_at) VALUES (?,?,?,?,?,?)", newID(), c.Org.ID, n, string(in.Query), c.User.ID, nowMs())
	return nil, err
}

func (s *Server) handleDeleteSearch(r *http.Request, c *OrgCtx) (any, error) {
	_, err := s.db.ExecContext(r.Context(), "DELETE FROM saved_search WHERE id=? AND organization_id=?", r.PathValue("id"), c.Org.ID)
	return nil, err
}

// ---- Ore IDE

var filePathRe = regexp.MustCompile(`^[A-Za-z0-9_\-./]+\.(ore|oml)$`)

func checkPath(p string) (string, error) {
	p = strings.TrimSpace(p)
	if !filePathRe.MatchString(p) || strings.HasPrefix(p, "/") || contains(strings.Split(p, "/"), "..") {
		return "", userErr("Name files like main.ore or lib/util.ore")
	}
	return p, nil
}

type libFn struct {
	Name      string `json:"name"`
	Signature string `json:"signature"`
	Doc       string `json:"doc"`
	File      string `json:"file"`
}

var fnRe = regexp.MustCompile(`(?i)^\s*(?:pub\s+)?(?:extern\s+)?(?:naked\s+)?fn\s+([a-z_][a-z0-9_]*)\s*(\([^)]*\)(?:\s*->\s*[^{;]+)?)`)
var docRe = regexp.MustCompile(`^\s*//`)

// oreLibrary lists the functions of std/*.ore with the // comment lines right above them.
func (s *Server) oreLibrary() []libFn {
	dir := filepath.Join(s.oreHome, "std")
	ents, _ := os.ReadDir(dir)
	out := []libFn{}
	seen := map[string]bool{}
	for _, e := range ents {
		if !strings.HasSuffix(e.Name(), ".ore") {
			continue
		}
		b, err := os.ReadFile(filepath.Join(dir, e.Name()))
		if err != nil {
			continue
		}
		lines := strings.Split(string(b), "\n")
		for i, l := range lines {
			m := fnRe.FindStringSubmatch(l)
			if m == nil || strings.HasPrefix(m[1], "_") || seen[m[1]] {
				continue
			}
			var doc []string
			for j := i - 1; j >= 0 && docRe.MatchString(lines[j]); j-- {
				t := strings.TrimLeft(lines[j], " \t")
				t = strings.TrimPrefix(strings.TrimPrefix(t, "//"), " ")
				doc = append([]string{t}, doc...)
			}
			seen[m[1]] = true
			out = append(out, libFn{m[1], "fn " + m[1] + strings.TrimSpace(m[2]), strings.Join(doc, "\n"), e.Name()})
		}
	}
	return out
}

func (s *Server) oreExamples() []engine.File {
	dir := filepath.Join(s.oreHome, "examples")
	ents, _ := os.ReadDir(dir)
	out := []engine.File{}
	for _, e := range ents {
		if strings.HasSuffix(e.Name(), ".ore") {
			if b, err := os.ReadFile(filepath.Join(dir, e.Name())); err == nil {
				out = append(out, engine.File{Path: e.Name(), Content: string(b)})
			}
		}
	}
	return out
}

// GET ide: the workspace files, the standard library index, examples, targets.
func (s *Server) handleIDE(r *http.Request, c *OrgCtx) (any, error) {
	files, err := s.db.rows(r.Context(), "SELECT path, content FROM ore_file WHERE organization_id=? ORDER BY path", c.Org.ID)
	if err != nil {
		return nil, err
	}
	info, err := s.engine.Info(r.Context())
	if err != nil {
		info = engine.Info{Targets: []string{}, Sandbox: "unavailable"}
	}
	return map[string]any{"files": files, "lib": s.oreLibrary(), "examples": s.oreExamples(), "engine": info, "engineError": errString(err)}, nil
}

func errString(err error) any {
	if err == nil {
		return nil
	}
	return err.Error()
}

func (s *Server) handleSaveFile(r *http.Request, c *OrgCtx) (any, error) {
	in, err := decode[struct{ Path, Content string }](r)
	if err != nil {
		return nil, err
	}
	p, err := checkPath(in.Path)
	if err != nil {
		return nil, err
	}
	if len(in.Content) > 500_000 {
		return nil, userErr("Files are limited to 500 KB.")
	}
	_, err = s.db.ExecContext(r.Context(), `INSERT INTO ore_file (id, organization_id, path, content, updated_by, updated_at) VALUES (?,?,?,?,?,?)
		ON CONFLICT(organization_id, path) DO UPDATE SET content=excluded.content, updated_by=excluded.updated_by, updated_at=excluded.updated_at`,
		newID(), c.Org.ID, p, in.Content, c.User.ID, nowMs())
	return nil, err
}

func (s *Server) handleRenameFile(r *http.Request, c *OrgCtx) (any, error) {
	in, err := decode[struct{ From, To string }](r)
	if err != nil {
		return nil, err
	}
	to, err := checkPath(in.To)
	if err != nil {
		return nil, err
	}
	_, err = s.db.ExecContext(r.Context(), "UPDATE ore_file SET path=?, updated_at=? WHERE organization_id=? AND path=?", to, nowMs(), c.Org.ID, in.From)
	return nil, err
}

func (s *Server) handleDeleteFile(r *http.Request, c *OrgCtx) (any, error) {
	in, err := decode[struct{ Path string }](r)
	if err != nil {
		return nil, err
	}
	_, err = s.db.ExecContext(r.Context(), "DELETE FROM ore_file WHERE organization_id=? AND path=?", c.Org.ID, in.Path)
	return nil, err
}

type diagnostic struct {
	File     string `json:"file"`
	Line     int    `json:"line"`
	Col      *int   `json:"col,omitempty"`
	Message  string `json:"message"`
	Severity string `json:"severity"`
}

var diagRe = regexp.MustCompile(`^(error|warning): (.+?):(\d+)(?::(\d+))?: (.*)$`)

// parseDiagnostics reads orec's `error: <file>:<line>[:<col>]: message` lines.
func parseDiagnostics(text string) []diagnostic {
	out := []diagnostic{}
	for _, l := range strings.Split(text, "\n") {
		m := diagRe.FindStringSubmatch(l)
		if m == nil {
			continue
		}
		line, _ := strconv.Atoi(m[3])
		d := diagnostic{File: strings.TrimPrefix(m[2], "./"), Line: line, Message: m[5], Severity: m[1]}
		if m[4] != "" {
			col, _ := strconv.Atoi(m[4])
			d.Col = &col
		}
		out = append(out, d)
	}
	return out
}

var targetRe = regexp.MustCompile(`^[a-z0-9-]+$`)

// POST ore {mode, target, main, files}
// check: JSON {diagnostics}; asm/expand: JSON {text}; run: Server-Sent Events with the output.
func (s *Server) handleOre(w http.ResponseWriter, r *http.Request) {
	u := s.currentUser(r)
	if u == nil {
		writeErr(w, &userError{401, "Sign in first."})
		return
	}
	c, err := s.orgCtx(r, u)
	if err == nil {
		err = c.Need("ore", "run")
	}
	if err != nil {
		writeErr(w, err)
		return
	}
	in, err := decode[struct {
		Mode, Target, Main string
		Files              []engine.File
	}](r)
	if err != nil {
		writeErr(w, err)
		return
	}
	if !contains([]string{"check", "run", "asm", "expand"}, in.Mode) || len(in.Files) == 0 || len(in.Files) > 200 {
		writeErr(w, userErr("Send {mode: check|run|asm|expand, main, files}."))
		return
	}
	found := false
	for _, f := range in.Files {
		if !engine.SafeFile(f.Path) || len(f.Content) > 500_000 {
			writeErr(w, userErr("bad file %s", f.Path))
			return
		}
		found = found || f.Path == in.Main
	}
	if !found {
		writeErr(w, userErr("%s is not in the workspace", in.Main))
		return
	}
	info, err := s.engine.Info(r.Context())
	if err != nil {
		writeErr(w, &userError{502, err.Error()})
		return
	}
	target := in.Target
	if target == "" {
		target = info.DefaultTarget
	}
	if !targetRe.MatchString(target) || !contains(info.Targets, target) {
		writeErr(w, userErr("The engine builds for %s; not %s.", strings.Join(info.Targets, ", "), target))
		return
	}
	mode := in.Mode
	if mode == "check" {
		mode = "asm"
	}
	args := []string{mode, "{work}/" + in.Main}
	if mode != "expand" {
		args = append(args, "--target", target)
	}
	args = append(args, "-I", "{std}")
	if mode == "run" {
		args = append(args, "-o", "{work}/out", "--timeout", "10")
	}
	j := engine.Job{Tool: "orec", Args: args, Files: in.Files, Sandbox: mode == "run", TimeoutMs: 15_000}
	if mode == "run" {
		j.TimeoutMs = 30_000
	}
	if in.Mode != "run" {
		d, out, errs, err := engine.ToEnd(r.Context(), s.engine, j)
		if err != nil {
			writeErr(w, &userError{502, err.Error()})
			return
		}
		if in.Mode == "check" {
			writeJSON(w, 200, map[string]any{"ok": d.OK(), "diagnostics": parseDiagnostics(errs), "ms": d.Ms})
		} else {
			writeJSON(w, 200, map[string]any{"ok": d.OK(), "text": out, "diagnostics": parseDiagnostics(errs), "stderr": errs})
		}
		return
	}
	if info.Sandbox == "unavailable" {
		writeErr(w, &userError{501, "The engine has no sandbox, so running programs is off."})
		return
	}
	text := fmt.Sprintf("orec run %s --target %s", in.Main, target)
	s.sse(w, r, j, []string{text + "  (sandboxed: no network, 10 s limit)"}, func(d engine.Done) {
		s.record(r.Context(), activity{OrgID: c.Org.ID, UserID: u.ID, Kind: "ore", Text: text, OK: d.OK(), Ms: d.Ms})
	})
}

var lsnRe = regexp.MustCompile(`^[0-9A-Fa-f]{1,8}/[0-9A-Fa-f]{1,8}$`)

// GET oredb from the browser console:
//
//	?cmd=wal-dump&connection=ID[&limit=N][&start=X/Y]   stream WAL records (SSE)
//	?cmd=mirror&connection=ID&table=public.t[&table=...] stream mirrored changes (SSE)
//	?cmd=explain&q=...                                    Assay plan (JSON)
//
// The connection's password reaches oredb through PGPASSWORD, never the browser or argv.
func (s *Server) handleOredb(w http.ResponseWriter, r *http.Request) {
	u := s.currentUser(r)
	if u == nil {
		writeErr(w, &userError{401, "Sign in first."})
		return
	}
	c, err := s.orgCtx(r, u)
	if err != nil {
		writeErr(w, err)
		return
	}
	q := r.URL.Query()
	cmd := q.Get("cmd")
	if cmd == "explain" {
		if err := c.Need("logs", "read"); err != nil {
			writeErr(w, err)
			return
		}
		d, out, errs, err := engine.ToEnd(r.Context(), s.engine, engine.Job{Tool: "oredb", Args: []string{"assay", "explain", "-"}, Input: q.Get("q"), TimeoutMs: 5000})
		if err != nil {
			writeErr(w, err)
			return
		}
		if d.OK() {
			writeJSON(w, 200, map[string]string{"plan": out})
		} else {
			writeJSON(w, 200, map[string]string{"error": strings.TrimSpace(errs)})
		}
		return
	}
	if cmd != "wal-dump" && cmd != "mirror" {
		writeErr(w, userErr("cmd must be wal-dump, mirror or explain"))
		return
	}
	perm := "wal"
	if cmd == "mirror" {
		perm = "mirror"
	}
	if err := c.Need("connection", "use"); err != nil {
		writeErr(w, err)
		return
	}
	if err := c.Need("oredb", perm); err != nil {
		writeErr(w, err)
		return
	}
	conn, err := s.getConn(r.Context(), c.Org.ID, q.Get("connection"))
	if err != nil {
		writeErr(w, err)
		return
	}
	if !conn.Replication {
		writeErr(w, forbidden("%s is not marked as accepting replication connections. An admin can enable it in Environments.", conn.Name))
		return
	}
	connStr := conn.oredbConn()
	if conn.tunnel() {
		connStr = "{tunnel} " + connStr
	}
	args := []string{cmd, "--conn", connStr}
	if cmd == "wal-dump" {
		limit, _ := strconv.Atoi(q.Get("limit"))
		if limit <= 0 {
			limit = 200
		}
		args = append(args, "--limit", strconv.Itoa(min(limit, 100_000)))
		if st := q.Get("start"); st != "" {
			if !lsnRe.MatchString(st) {
				writeErr(w, userErr("start looks like 0/1A2B3C4D"))
				return
			}
			args = append(args, "--start", st)
		}
	} else {
		if len(q["table"]) == 0 {
			writeErr(w, userErr("Name at least one table: mirror public.orders"))
			return
		}
		for _, t := range q["table"] {
			if !tableRe.MatchString(t) {
				writeErr(w, userErr("Write tables as schema.table (got %s)", t))
				return
			}
			args = append(args, "--table", t)
		}
	}
	seconds, _ := strconv.Atoi(q.Get("seconds"))
	if seconds <= 0 {
		seconds = 120
	}
	seconds = min(seconds, 900)
	pw, err := s.password(conn)
	if err != nil {
		writeErr(w, userErr("%v", err))
		return
	}
	j := engine.Job{Tool: "oredb", Args: args, TimeoutMs: int64(seconds) * 1000}
	if conn.tunnel() {
		j.Tunnel = conn.ID
	}
	j.Env.PGPASSWORD = pw
	text := strings.TrimSpace("oredb " + cmd + " " + strings.Join(args[3:], " "))
	s.sse(w, r, j, []string{fmt.Sprintf("%s  on %s (stops after %ds or when you press Stop)", text, conn.Name, seconds)}, func(d engine.Done) {
		n := int64(d.Lines)
		ok := d.OK() || d.TimedOut || (d.Signal != nil && *d.Signal == "SIGKILL")
		s.record(r.Context(), activity{OrgID: c.Org.ID, UserID: u.ID, Kind: "oredb", ConnectionID: conn.ID, Text: text, OK: ok, Rows: &n, Ms: d.Ms})
	})
}
