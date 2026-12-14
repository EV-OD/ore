// Package engine runs orec and oredb for the Hub.
//
// The Hub never builds file paths for the engine's machine. It sends a Job
// whose arguments may contain placeholders, and the engine fills them in:
//
//	{work}   a fresh folder holding the job's files (deleted afterwards)
//	{std}    the Ore standard library
//	{store}  the organization's log store (jobs on one store run one at a
//	         time, because oredb allows one process per store)
//
// In development the Hub runs jobs in its own process (Local). In
// production `orehub engine` serves the same Local over HTTP on another
// machine and the Hub talks to it with Remote.
package engine

import (
	"bufio"
	"context"
	"errors"
	"fmt"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"runtime"
	"strings"
	"sync"
	"syscall"
	"time"
)

type File struct {
	Path    string `json:"path"`
	Content string `json:"content"`
}

type Job struct {
	Tool  string   `json:"tool"` // orec | oredb
	Args  []string `json:"args"`
	Store string   `json:"store,omitempty"` // organization id whose log store {store} means
	Files []File   `json:"files,omitempty"` // written into {work} first
	Input string   `json:"input,omitempty"` // stdin
	Env   struct {
		PGPASSWORD string `json:"PGPASSWORD,omitempty"`
	} `json:"env"`
	Sandbox bool `json:"sandbox,omitempty"` // no network, writes only to {work}
	// Tunnel: the Hub connection whose database "{tunnel}" reaches, through
	// the Hub (see tunnel.go); "{tunnel}" becomes "host=127.0.0.1 port=N"
	Tunnel    string `json:"tunnel,omitempty"`
	TimeoutMs int64  `json:"timeoutMs"`
	MaxLines  int    `json:"maxLines,omitempty"` // default 20,000
}

type Done struct {
	Code     *int    `json:"code"`
	Signal   *string `json:"signal"`
	TimedOut bool    `json:"timedOut"`
	Ms       int64   `json:"ms"`
	Lines    int     `json:"lines"`
}

func (d Done) OK() bool { return d.Code != nil && *d.Code == 0 }

// Event is one line of output ("out", "err", "info") or the end ("done").
type Event struct {
	T    string `json:"t"`
	Line string `json:"line,omitempty"`
	*Done
}

type Info struct {
	Host          string   `json:"host"`
	Targets       []string `json:"targets"`
	DefaultTarget string   `json:"defaultTarget"`
	Sandbox       string   `json:"sandbox"` // sandbox-exec | bwrap | none | unavailable
}

// Client is what the Hub needs from an engine, in-process or remote.
type Client interface {
	Info(ctx context.Context) (Info, error)
	Run(ctx context.Context, j Job, emit func(Event)) (Done, error)
	// ServeTunnel lets jobs and captures with a tunnel reach their databases
	// through the Hub (connections behind agents), until ctx ends.
	ServeTunnel(ctx context.Context, dial DialFunc)
	SetCaptures(ctx context.Context, specs []CaptureSpec) ([]CaptureStatus, error)
	Captures(ctx context.Context) ([]CaptureStatus, error)
}

// Local runs jobs on this machine.
type Local struct {
	OreHome string // the Ore checkout: std/, examples/
	Data    string // DATA/orgs/<id>/logs are the log stores
	Orec    string
	Oredb   string

	mu     sync.Mutex
	queues map[string]*sync.Mutex
	caps   *captures
	tun    tunnel
}

func NewLocal(oreHome, data string) *Local {
	l := &Local{
		OreHome: oreHome,
		Data:    data,
		Orec:    envOr("OREC_BIN", filepath.Join(oreHome, "target/release/orec")),
		Oredb:   envOr("OREDB_BIN", filepath.Join(oreHome, "oredb/target/release/oredb")),
		queues:  map[string]*sync.Mutex{},
	}
	l.caps = newCaptures(l)
	return l
}

func envOr(k, def string) string {
	if v := os.Getenv(k); v != "" {
		return v
	}
	return def
}

func (l *Local) Info(context.Context) (Info, error) { return l.info(), nil }

func (l *Local) info() Info {
	host := runtime.GOOS + "-" + runtime.GOARCH
	var t []string
	switch host {
	case "darwin-arm64":
		t = []string{"arm-macos", "arm", "x86"}
	case "linux-amd64":
		t = []string{"x86-linux", "x86", "arm"}
	case "linux-arm64":
		t = []string{"arm-linux", "arm", "x86"}
	default:
		t = []string{"arm", "x86"}
	}
	return Info{Host: host, Targets: t, DefaultTarget: t[0], Sandbox: sandboxKind()}
}

var (
	safeFileRe = regexp.MustCompile(`^[A-Za-z0-9_\-./]+\.(ore|oml)$`)
	safeIDRe   = regexp.MustCompile(`^[A-Za-z0-9_-]{1,64}$`)
)

func SafeFile(p string) bool {
	return safeFileRe.MatchString(p) && !strings.HasPrefix(p, "/") && !contains(strings.Split(p, "/"), "..")
}
func SafeID(s string) bool { return safeIDRe.MatchString(s) }

func contains(xs []string, x string) bool {
	for _, y := range xs {
		if y == x {
			return true
		}
	}
	return false
}

func cleanEnv(oreHome string, extra map[string]string) []string {
	env := []string{"ORE_HOME=" + oreHome}
	for _, k := range []string{"PATH", "HOME", "LANG", "LC_ALL", "TMPDIR", "USER"} {
		if v := os.Getenv(k); v != "" {
			env = append(env, k+"="+v)
		}
	}
	for k, v := range extra {
		env = append(env, k+"="+v)
	}
	return env
}

func sandboxKind() string {
	if runtime.GOOS == "darwin" && exists("/usr/bin/sandbox-exec") {
		return "sandbox-exec"
	}
	if runtime.GOOS == "linux" && exists("/usr/bin/bwrap") {
		return "bwrap"
	}
	if os.Getenv("ORE_RUN_UNSANDBOXED") == "1" {
		return "none"
	}
	return "unavailable"
}

func exists(p string) bool { _, err := os.Stat(p); return err == nil }

// sandboxed wraps a command so it can't reach the network or change anything
// outside its work folder, and can't read other organizations' data.
func (l *Local) sandboxed(work, cmd string, args []string) (string, []string, error) {
	switch sandboxKind() {
	case "sandbox-exec":
		q := func(s string) string { return fmt.Sprintf("%q", s) }
		profile := fmt.Sprintf(`(version 1)
(allow default)
(deny network*)
(allow network* (remote unix-socket))
(deny file-write*)
(allow file-write* (subpath %s) (subpath "/private/var/folders") (subpath "/private/tmp") (subpath "/dev"))
(deny file-read* (subpath %s) (subpath %s))`, q(work), q(l.Data), q(filepath.Join(l.OreHome, "hub")))
		return "/usr/bin/sandbox-exec", append([]string{"-p", profile, cmd}, args...), nil
	case "bwrap":
		// a read-only view of the system, an empty /tmp and /home, the engine's
		// data hidden, no network, its own process tree; plus resource limits
		a := []string{"--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc", "--tmpfs", "/tmp"}
		for _, p := range []string{l.Data, "/home", "/root", filepath.Join(l.OreHome, "hub"), filepath.Join(l.OreHome, "web")} {
			if exists(p) {
				a = append(a, "--tmpfs", p)
			}
		}
		a = append(a, "--bind", work, work, "--chdir", work, "--unshare-all", "--die-with-parent", "--new-session", "--cap-drop", "ALL",
			"--setenv", "HOME", work, "--setenv", "TMPDIR", work, "--",
			"/usr/bin/prlimit", "--nproc=200", "--fsize=67108864", "--cpu=30", "--nofile=256", cmd)
		return "/usr/bin/bwrap", append(a, args...), nil
	case "none":
		return cmd, args, nil
	}
	return "", nil, errors.New("running programs needs a sandbox on the engine machine: macOS sandbox-exec or Linux bubblewrap (apt install bubblewrap)")
}

func (l *Local) storeDir(id string) string { return filepath.Join(l.Data, "orgs", id, "logs") }

// storeLock: one process per log store at a time.
func (l *Local) storeLock(id string) *sync.Mutex {
	l.mu.Lock()
	defer l.mu.Unlock()
	m := l.queues[id]
	if m == nil {
		m = &sync.Mutex{}
		l.queues[id] = m
	}
	return m
}

// Run runs a job and hands each event to emit. It returns when the process
// has exited and every event was emitted. Cancel ctx to kill it.
func (l *Local) Run(ctx context.Context, j Job, emitTo func(Event)) (Done, error) {
	var emu sync.Mutex // the tunnel reports dial errors from its own goroutines
	emit := func(e Event) {
		emu.Lock()
		defer emu.Unlock()
		emitTo(e)
	}
	var bin string
	switch j.Tool {
	case "orec":
		bin = l.Orec
	case "oredb":
		bin = l.Oredb
	default:
		return Done{}, errors.New("unknown tool")
	}
	if j.Store != "" && !SafeID(j.Store) {
		return Done{}, errors.New("bad store id")
	}
	uses := func(ph string) bool {
		for _, a := range j.Args {
			if strings.Contains(a, ph) {
				return true
			}
		}
		return false
	}
	store := ""
	if j.Store != "" {
		store = l.storeDir(j.Store)
	}
	if uses("{store}") && store == "" {
		return Done{}, errors.New("this job needs a store")
	}
	if store != "" {
		m := l.storeLock(j.Store)
		m.Lock()
		defer m.Unlock()
		if err := os.MkdirAll(store, 0o750); err != nil {
			return Done{}, err
		}
	}
	if ctx.Err() != nil { // the caller left while the job waited for the store
		return killed(), nil
	}
	work := ""
	if len(j.Files) > 0 || uses("{work}") || j.Sandbox {
		w, err := os.MkdirTemp("", "ore-job-")
		if err != nil {
			return Done{}, err
		}
		work = w
		defer os.RemoveAll(work)
		for _, f := range j.Files {
			if !SafeFile(f.Path) {
				return Done{}, fmt.Errorf("bad file name %s", f.Path)
			}
			p := filepath.Join(work, f.Path)
			_ = os.MkdirAll(filepath.Dir(p), 0o755)
			if err := os.WriteFile(p, []byte(f.Content), 0o644); err != nil {
				return Done{}, err
			}
		}
	}
	tun := ""
	if j.Tunnel != "" {
		if !SafeID(j.Tunnel) && !uuidRe.MatchString(j.Tunnel) {
			return Done{}, errors.New("bad tunnel id")
		}
		fctx, stop := context.WithCancel(ctx)
		defer stop()
		var err error
		if tun, err = l.forward(fctx, j.Tunnel, func(err error) { emit(Event{T: "err", Line: "oredb: " + err.Error()}) }); err != nil {
			return Done{}, err
		}
	}
	r := strings.NewReplacer("{work}", work, "{std}", filepath.Join(l.OreHome, "std"), "{store}", store, "{tunnel}", tun)
	args := make([]string, len(j.Args))
	for i, a := range j.Args {
		args[i] = r.Replace(a)
	}
	cmd := bin
	if j.Sandbox {
		var err error
		if cmd, args, err = l.sandboxed(work, bin, args); err != nil {
			return Done{}, err
		}
	}
	extra := map[string]string{}
	if j.Env.PGPASSWORD != "" {
		extra["PGPASSWORD"] = j.Env.PGPASSWORD
	}
	// paths of the engine machine are nobody's business
	strip := func(s string) string { return s }
	if work != "" {
		strip = strings.NewReplacer(work+"/", "", work, ".").Replace
	}
	maxLines := j.MaxLines
	if maxLines <= 0 {
		maxLines = 20_000
	}
	return spawn(ctx, cmd, args, cleanEnv(l.OreHome, extra), work, j.Input, time.Duration(j.TimeoutMs)*time.Millisecond, maxLines, func(e Event) {
		if e.Done == nil {
			e.Line = strip(e.Line)
		}
		emit(e)
	}), nil
}

func killed() Done {
	s := "SIGKILL"
	return Done{Signal: &s}
}

func spawn(ctx context.Context, name string, args, env []string, dir, input string, timeout time.Duration, maxLines int, emit func(Event)) Done {
	t0 := time.Now()
	c := exec.Command(name, args...)
	c.Env = env
	c.Dir = dir
	c.Stdin = strings.NewReader(input)
	c.SysProcAttr = &syscall.SysProcAttr{Setpgid: true}
	stdout, _ := c.StdoutPipe()
	stderr, _ := c.StderrPipe()
	finish := func(d Done) Done {
		d.Ms = time.Since(t0).Milliseconds()
		emit(Event{T: "done", Done: &d})
		return d
	}
	if err := c.Start(); err != nil {
		emit(Event{T: "err", Line: err.Error()})
		code := 127
		return finish(Done{Code: &code})
	}
	var mu sync.Mutex
	lines := 0
	line := func(t, l string) {
		mu.Lock()
		defer mu.Unlock()
		lines++
		if lines <= maxLines {
			emit(Event{T: t, Line: l})
		} else if lines == maxLines+1 {
			emit(Event{T: "info", Line: fmt.Sprintf("output truncated after %d lines", maxLines)})
		}
	}
	var wg sync.WaitGroup
	pipe := func(r io.Reader, t string) {
		defer wg.Done()
		sc := bufio.NewScanner(r)
		sc.Buffer(make([]byte, 64<<10), 16<<20)
		for sc.Scan() {
			line(t, sc.Text())
		}
	}
	wg.Add(2)
	go pipe(stdout, "out")
	go pipe(stderr, "err")
	timedOut := false
	kill := func() { _ = syscall.Kill(-c.Process.Pid, syscall.SIGKILL) }
	stop := make(chan struct{})
	go func() {
		select {
		case <-time.After(timeout):
			timedOut = true
			kill()
		case <-ctx.Done():
			kill()
		case <-stop:
		}
	}()
	wg.Wait()
	err := c.Wait()
	close(stop)
	d := Done{TimedOut: timedOut, Lines: lines}
	if ws, ok := c.ProcessState.Sys().(syscall.WaitStatus); ok && ws.Signaled() {
		s := sigName(ws.Signal())
		d.Signal = &s
	} else {
		code := c.ProcessState.ExitCode()
		d.Code = &code
	}
	_ = err
	return finish(d)
}

func sigName(s syscall.Signal) string {
	switch s {
	case syscall.SIGKILL:
		return "SIGKILL"
	case syscall.SIGTERM:
		return "SIGTERM"
	case syscall.SIGSEGV:
		return "SIGSEGV"
	case syscall.SIGABRT:
		return "SIGABRT"
	case syscall.SIGXCPU:
		return "SIGXCPU"
	}
	return fmt.Sprintf("signal %d", int(s))
}

// ToEnd runs a job and collects its output.
func ToEnd(ctx context.Context, c Client, j Job) (Done, string, string, error) {
	var out, errb strings.Builder
	d, err := c.Run(ctx, j, func(e Event) {
		switch e.T {
		case "out":
			out.WriteString(e.Line + "\n")
		case "err":
			errb.WriteString(e.Line + "\n")
		}
	})
	return d, out.String(), errb.String(), err
}
