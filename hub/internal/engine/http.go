package engine

import (
	"bufio"
	"bytes"
	"context"
	"crypto/subtle"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"strings"
	"time"
)

// Handler serves a Local over HTTP for the Hub on another machine:
//
//	GET  /info       {host, targets, defaultTarget, sandbox}
//	POST /job        a Job as JSON -> newline-delimited JSON events, the last
//	                 one {"t":"done",...}. Closing the connection kills the process.
//	PUT  /captures   the full list of change captures to run -> their status
//	GET  /captures   their status
//	GET  /tunnel     WebSocket: the Hub's tunnel to databases behind agents (tunnel.go)
//
// Every request needs Authorization: Bearer <token>.
func Handler(l *Local, tok string) http.Handler {
	want := []byte("Bearer " + tok)
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		got := []byte(r.Header.Get("Authorization"))
		if tok == "" || subtle.ConstantTimeCompare(got, want) != 1 {
			http.Error(w, `{"error":"unauthorized"}`, 401)
			return
		}
		js := func(status int, v any) {
			w.Header().Set("Content-Type", "application/json")
			w.WriteHeader(status)
			_ = json.NewEncoder(w).Encode(v)
		}
		switch {
		case r.Method == "GET" && r.URL.Path == "/tunnel":
			l.acceptTunnel(w, r)
		case r.Method == "GET" && r.URL.Path == "/info":
			js(200, l.info())
		case r.URL.Path == "/captures" && r.Method == "GET":
			st, _ := l.Captures(r.Context())
			js(200, st)
		case r.URL.Path == "/captures" && r.Method == "PUT":
			var specs []CaptureSpec
			if err := json.NewDecoder(io.LimitReader(r.Body, 4<<20)).Decode(&specs); err != nil {
				js(400, map[string]string{"error": err.Error()})
				return
			}
			st, err := l.SetCaptures(r.Context(), specs)
			if err != nil {
				js(400, map[string]string{"error": err.Error()})
				return
			}
			js(200, st)
		case r.Method == "POST" && r.URL.Path == "/job":
			var j Job
			if err := json.NewDecoder(io.LimitReader(r.Body, 64<<20)).Decode(&j); err != nil {
				js(400, map[string]string{"error": err.Error()})
				return
			}
			w.Header().Set("Content-Type", "application/x-ndjson")
			w.WriteHeader(200)
			fl, _ := w.(http.Flusher)
			enc := json.NewEncoder(w)
			// flush at most every 50 ms: one write per line is slow for big outputs
			last := time.Now()
			emit := func(e Event) {
				_ = enc.Encode(e)
				if fl != nil && (e.Done != nil || time.Since(last) > 50*time.Millisecond) {
					fl.Flush()
					last = time.Now()
				}
			}
			if _, err := l.Run(r.Context(), j, emit); err != nil {
				emit(Event{T: "err", Line: err.Error()})
				code := 1
				emit(Event{T: "done", Done: &Done{Code: &code}})
			}
		default:
			js(404, map[string]string{"error": "not found"})
		}
	})
}

// Remote talks to an engine served by Handler.
type Remote struct {
	URL   string
	Token string
	HTTP  *http.Client
}

func NewRemote(url, tok string) *Remote {
	return &Remote{URL: strings.TrimRight(url, "/"), Token: tok, HTTP: &http.Client{}}
}

func (r *Remote) req(ctx context.Context, method, path string, body any) (*http.Response, error) {
	var rd io.Reader
	if body != nil {
		b, err := json.Marshal(body)
		if err != nil {
			return nil, err
		}
		rd = bytes.NewReader(b)
	}
	q, err := http.NewRequestWithContext(ctx, method, r.URL+path, rd)
	if err != nil {
		return nil, err
	}
	q.Header.Set("Authorization", "Bearer "+r.Token)
	q.Header.Set("Content-Type", "application/json")
	res, err := r.HTTP.Do(q)
	if err != nil {
		if ctx.Err() != nil {
			return nil, ctx.Err()
		}
		return nil, fmt.Errorf("the Ore engine is not reachable (%v)", err)
	}
	if res.StatusCode != 200 {
		defer res.Body.Close()
		var e struct{ Error string }
		_ = json.NewDecoder(res.Body).Decode(&e)
		if e.Error == "" {
			e.Error = res.Status
		}
		return nil, fmt.Errorf("the Ore engine refused the request: %s", e.Error)
	}
	return res, nil
}

func getJSON[T any](ctx context.Context, r *Remote, method, path string, body any, timeout time.Duration) (T, error) {
	var v T
	ctx, cancel := context.WithTimeout(ctx, timeout)
	defer cancel()
	res, err := r.req(ctx, method, path, body)
	if err != nil {
		return v, err
	}
	defer res.Body.Close()
	err = json.NewDecoder(res.Body).Decode(&v)
	return v, err
}

func (r *Remote) Info(ctx context.Context) (Info, error) {
	return getJSON[Info](ctx, r, "GET", "/info", nil, 5*time.Second)
}

func (r *Remote) SetCaptures(ctx context.Context, specs []CaptureSpec) ([]CaptureStatus, error) {
	if specs == nil {
		specs = []CaptureSpec{}
	}
	return getJSON[[]CaptureStatus](ctx, r, "PUT", "/captures", specs, 10*time.Second)
}

func (r *Remote) Captures(ctx context.Context) ([]CaptureStatus, error) {
	return getJSON[[]CaptureStatus](ctx, r, "GET", "/captures", nil, 5*time.Second)
}

func (r *Remote) Run(ctx context.Context, j Job, emit func(Event)) (Done, error) {
	res, err := r.req(ctx, "POST", "/job", j)
	if err != nil {
		if errors.Is(err, context.Canceled) {
			return killed(), nil
		}
		return Done{}, err
	}
	defer res.Body.Close()
	sc := bufio.NewScanner(res.Body)
	sc.Buffer(make([]byte, 64<<10), 32<<20)
	var done *Done
	for sc.Scan() {
		var e Event
		if err := json.Unmarshal(sc.Bytes(), &e); err != nil {
			return Done{}, fmt.Errorf("bad engine output: %v", err)
		}
		if e.T == "done" {
			if e.Done == nil {
				e.Done = &Done{}
			}
			done = e.Done
		}
		emit(e)
	}
	if done == nil {
		if ctx.Err() != nil {
			return killed(), nil
		}
		if err := sc.Err(); err != nil {
			return Done{}, fmt.Errorf("the Ore engine connection broke: %v", err)
		}
		return killed(), nil
	}
	return *done, nil
}
