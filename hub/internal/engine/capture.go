package engine

import (
	"bufio"
	"context"
	"encoding/json"
	"fmt"
	"os/exec"
	"regexp"
	"strings"
	"sync"
	"syscall"
	"time"
)

// Change capture: one long-running `oredb capture --json` per enabled
// connection, its events written to the organization's log store in batches.
//
// The capture process never opens the store itself (oredb allows one process
// per store, and searches need it too). It prints events as JSON lines; the
// engine collects them and runs a short `oredb store ingest` job every second
// under the same per-store lock as searches.
//
// The Hub owns the list of captures and sends all of it (every 30 s and after
// each change), so an engine restart picks them up again without the engine
// keeping passwords on disk.

type CaptureSpec struct {
	ID       string   `json:"id"`    // the connection id
	Store    string   `json:"store"` // organization id
	Conn     string   `json:"conn"`  // "host=.. port=.. user=.. dbname=..", no password
	Password string   `json:"password,omitempty"`
	Tables   []string `json:"tables"`
	Snapshot bool     `json:"snapshot"` // store every row as op=snapshot each time capture starts
	// Tunnel: reach the database through the Hub (a connection behind an
	// agent); Conn then has no host or port
	Tunnel bool `json:"tunnel,omitempty"`
}

type CaptureStatus struct {
	ID         string  `json:"id"`
	State      string  `json:"state"` // starting | running | retrying | stopped
	Since      *int64  `json:"since"` // when the current process started (ms)
	Stored     int64   `json:"stored"`
	LastCommit *int64  `json:"lastCommit"` // ns
	LastLsn    *string `json:"lastLsn"`
	Pending    int     `json:"pending"`
	Error      *string `json:"error"`
	Restarts   int     `json:"restarts"`
	RetryAt    *int64  `json:"retryAt"` // ms
}

var tableRe = regexp.MustCompile(`^[A-Za-z_][A-Za-z0-9_$]*\.[A-Za-z_][A-Za-z0-9_$]*$`)
var uuidRe = regexp.MustCompile(`^[0-9a-f-]{32,36}$`)
var passwordInConn = regexp.MustCompile(`password\s*=`)
var hostInConn = regexp.MustCompile(`(^|\s)(host|hostaddr|port)\s*=`)

const (
	flushEvery = time.Second
	maxPending = 50_000
)

var backoff = []time.Duration{5 * time.Second, 15 * time.Second, time.Minute, 5 * time.Minute}

type capture struct {
	spec    CaptureSpec
	key     string
	mu      sync.Mutex
	st      CaptureStatus
	lines   []string
	cmd     *exec.Cmd
	stopped bool
	flushMu sync.Mutex
	kick    chan struct{}
	tunErr  string // why the tunnel couldn't reach the database in this run: clearer than oredb's own error
}

type captures struct {
	l  *Local
	mu sync.Mutex
	m  map[string]*capture
}

func newCaptures(l *Local) *captures { return &captures{l: l, m: map[string]*capture{}} }

func validate(s CaptureSpec) error {
	if !SafeID(s.ID) && !uuidRe.MatchString(s.ID) {
		return fmt.Errorf("bad capture id %s", s.ID)
	}
	if !SafeID(s.Store) {
		return fmt.Errorf("bad store id for %s", s.ID)
	}
	if len(s.Tables) == 0 {
		return fmt.Errorf("capture %s: no tables", s.ID)
	}
	for _, t := range s.Tables {
		if !tableRe.MatchString(t) {
			return fmt.Errorf("capture %s: tables look like schema.table", s.ID)
		}
	}
	if strings.ContainsAny(s.Conn, "\r\n") || passwordInConn.MatchString(s.Conn) || (s.Tunnel && hostInConn.MatchString(s.Conn)) {
		return fmt.Errorf("capture %s: bad connection string", s.ID)
	}
	return nil
}

func (l *Local) SetCaptures(_ context.Context, specs []CaptureSpec) ([]CaptureStatus, error) {
	for _, s := range specs {
		if err := validate(s); err != nil {
			return nil, err
		}
	}
	c := l.caps
	c.mu.Lock()
	want := map[string]CaptureSpec{}
	for _, s := range specs {
		want[s.ID] = s
	}
	for id, cp := range c.m {
		s, ok := want[id]
		if k, _ := json.Marshal(s); !ok || string(k) != cp.key {
			cp.stop()
			delete(c.m, id)
		}
	}
	for _, s := range specs {
		if _, ok := c.m[s.ID]; !ok {
			k, _ := json.Marshal(s)
			cp := &capture{spec: s, key: string(k), kick: make(chan struct{}, 1), st: CaptureStatus{ID: s.ID, State: "starting"}}
			c.m[s.ID] = cp
			go cp.loop(l)
			go cp.flusher(l)
		}
	}
	c.mu.Unlock()
	return l.Captures(context.Background())
}

func (l *Local) Captures(context.Context) ([]CaptureStatus, error) {
	c := l.caps
	c.mu.Lock()
	defer c.mu.Unlock()
	out := []CaptureStatus{}
	for _, cp := range c.m {
		cp.mu.Lock()
		st := cp.st
		st.Pending = len(cp.lines)
		cp.mu.Unlock()
		out = append(out, st)
	}
	return out, nil
}

func ptr[T any](v T) *T { return &v }

func (cp *capture) setErr(s string) {
	if s == "" {
		cp.st.Error = nil
	} else {
		cp.st.Error = &s
	}
}

func (cp *capture) stop() {
	cp.mu.Lock()
	cp.stopped = true
	cp.st.State = "stopped"
	if cp.cmd != nil && cp.cmd.Process != nil {
		_ = cp.cmd.Process.Signal(syscall.SIGTERM)
	}
	cp.mu.Unlock()
	select {
	case cp.kick <- struct{}{}:
	default:
	}
}

// loop runs oredb capture until stopped, restarting it with backoff.
func (cp *capture) loop(l *Local) {
	for {
		cp.mu.Lock()
		if cp.stopped {
			cp.mu.Unlock()
			return
		}
		cp.mu.Unlock()
		started := time.Now()
		cp.runOnce(l)
		cp.mu.Lock()
		if cp.stopped {
			cp.mu.Unlock()
			return
		}
		if time.Since(started) > 10*time.Minute {
			cp.st.Restarts = 0 // a run that lasted a while starts the backoff over
		}
		wait := backoff[min(cp.st.Restarts, len(backoff)-1)]
		cp.st.Restarts++
		cp.st.State = "retrying"
		cp.st.RetryAt = ptr(time.Now().Add(wait).UnixMilli())
		cp.mu.Unlock()
		select {
		case <-time.After(wait):
		case <-cp.kick:
		}
	}
}

func (cp *capture) runOnce(l *Local) {
	s := cp.spec
	conn := s.Conn
	if s.Tunnel {
		ctx, stop := context.WithCancel(context.Background())
		defer stop()
		cp.mu.Lock()
		cp.tunErr = ""
		cp.mu.Unlock()
		hp, err := l.forward(ctx, s.ID, func(err error) {
			cp.mu.Lock()
			cp.tunErr = "through the agent: " + err.Error()
			cp.setErr(cp.tunErr)
			cp.mu.Unlock()
		})
		if err != nil {
			cp.mu.Lock()
			cp.setErr(err.Error())
			cp.mu.Unlock()
			return
		}
		conn = hp + " " + conn
	}
	args := []string{"capture", "--json", "--conn", conn}
	for _, t := range s.Tables {
		args = append(args, "--table", t)
	}
	if s.Snapshot {
		args = append(args, "--snapshot")
	}
	cmd := exec.Command(l.Oredb, args...)
	extra := map[string]string{}
	if s.Password != "" {
		extra["PGPASSWORD"] = s.Password
	}
	cmd.Env = cleanEnv(l.OreHome, extra)
	stdout, _ := cmd.StdoutPipe()
	stderr, _ := cmd.StderrPipe()
	cp.mu.Lock()
	cp.cmd = cmd
	cp.st.State = "starting"
	cp.st.Since = ptr(time.Now().UnixMilli())
	cp.st.RetryAt = nil
	cp.mu.Unlock()
	if err := cmd.Start(); err != nil {
		cp.mu.Lock()
		cp.setErr(err.Error())
		cp.mu.Unlock()
		return
	}
	var wg sync.WaitGroup
	wg.Add(2)
	go func() {
		defer wg.Done()
		sc := bufio.NewScanner(stdout)
		sc.Buffer(make([]byte, 64<<10), 16<<20)
		for sc.Scan() {
			line := sc.Text()
			if line == "" {
				continue
			}
			cp.mu.Lock()
			cp.st.State = "running"
			cp.lines = append(cp.lines, line)
			if n := len(cp.lines) - maxPending; n > 0 {
				cp.lines = cp.lines[n:]
				cp.setErr(fmt.Sprintf("the store fell behind: %d changes dropped", n))
			}
			cp.mu.Unlock()
		}
	}()
	go func() {
		defer wg.Done()
		sc := bufio.NewScanner(stderr)
		for sc.Scan() {
			l := sc.Text()
			cp.mu.Lock()
			if strings.HasPrefix(l, "capturing changes from") { // the table copy is done
				cp.st.State = "running"
				cp.setErr("")
			} else if cp.tunErr != "" {
				cp.setErr(cp.tunErr)
			} else if strings.HasPrefix(l, "oredb: ") {
				cp.setErr(strings.TrimPrefix(l, "oredb: "))
			}
			cp.mu.Unlock()
		}
	}()
	wg.Wait()
	err := cmd.Wait()
	cp.mu.Lock()
	cp.cmd = nil
	if !cp.stopped && cp.st.Error == nil {
		cp.setErr(fmt.Sprintf("oredb capture exited (%v)", err))
	}
	cp.mu.Unlock()
	select {
	case cp.kick <- struct{}{}:
	default:
	}
}

// flusher writes pending events to the store about once a second; after the
// capture stops it writes what is left and ends.
func (cp *capture) flusher(l *Local) {
	t := time.NewTicker(flushEvery)
	defer t.Stop()
	for range t.C {
		cp.flush(l)
		cp.mu.Lock()
		done := cp.stopped && len(cp.lines) == 0
		cp.mu.Unlock()
		if done {
			return
		}
	}
}

func (cp *capture) flush(l *Local) {
	cp.flushMu.Lock()
	defer cp.flushMu.Unlock()
	cp.mu.Lock()
	batch := cp.lines
	cp.lines = nil
	cp.mu.Unlock()
	if len(batch) == 0 {
		return
	}
	d, out, errs, err := ToEnd(context.Background(), l, Job{
		Tool: "oredb", Args: []string{"store", "ingest", "--dir", "{store}"}, Store: cp.spec.Store,
		Input: strings.Join(batch, "\n") + "\n", TimeoutMs: 120_000,
	})
	if err == nil && !d.OK() {
		msg := strings.TrimPrefix(strings.TrimSpace(errs), "oredb: ")
		if msg == "" {
			msg = "store ingest failed"
		}
		err = fmt.Errorf("%s", msg)
	}
	cp.mu.Lock()
	defer cp.mu.Unlock()
	if err != nil {
		// keep the events for the next try, within the memory limit
		cp.lines = append(batch, cp.lines...)
		if n := len(cp.lines) - maxPending; n > 0 {
			cp.lines = cp.lines[n:]
		}
		cp.setErr("writing to the log store failed: " + err.Error())
		return
	}
	var r struct{ Ingested int64 }
	if json.Unmarshal([]byte(out), &r) == nil && r.Ingested > 0 {
		cp.st.Stored += r.Ingested
	} else {
		cp.st.Stored += int64(len(batch))
	}
	// the newest change in the batch: its commit time and LSN
	for i := len(batch) - 1; i >= 0; i-- {
		var e struct {
			Time   int64             `json:"time"`
			Labels map[string]string `json:"labels"`
			Fields map[string]any    `json:"fields"`
		}
		if json.Unmarshal([]byte(batch[i]), &e) != nil || e.Labels["op"] == "start" || e.Labels["op"] == "snapshot" {
			continue
		}
		cp.st.LastCommit = ptr(e.Time)
		if s, ok := e.Fields["lsn"].(string); ok {
			cp.st.LastLsn = &s
		}
		break
	}
	if cp.st.Error != nil && strings.HasPrefix(*cp.st.Error, "writing to the log store failed") {
		cp.setErr("")
	}
}
