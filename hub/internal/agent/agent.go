// Package agent is `orehub agent`: a small program that runs next to databases
// the Hub can't reach (a laptop, an office network, a private cloud network).
//
// It connects out to the Hub over a WebSocket, so it needs no open ports and
// works behind NAT. The Hub opens one stream per database connection over that
// socket (yamux); for each stream the agent dials the host and port the Hub
// asks for, if its allow list permits it, and copies bytes both ways. The
// PostgreSQL protocol, TLS included, runs end to end inside the stream.
//
// Each stream starts with one JSON line from the Hub, {"addr":"host:port"},
// and one line back: "ok" or "error <message>".
package agent

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log"
	"net"
	"net/http"
	"os"
	"strings"
	"sync"
	"time"

	"github.com/coder/websocket"
	"github.com/hashicorp/yamux"
)

// Proto is the protocol version, sent as X-Ore-Agent-Proto.
const Proto = "1"

// DefaultAllow is what an agent may reach unless told otherwise: its own machine.
var DefaultAllow = []string{"localhost:*", "127.0.0.1:*", "[::1]:*"}

type Config struct {
	Hub     string   // https://hub.example.com
	Token   string   // oat_...
	Allow   []string // host:port patterns; "*" as the port or the whole entry is a wildcard
	Version string
	Log     *log.Logger
}

// ErrRejected means the Hub refused the token: retrying won't help.
var ErrRejected = errors.New("the Hub rejected this agent's token (it was deleted or replaced); create a new one in the Hub")

// Run keeps the agent connected until ctx ends or the Hub rejects the token.
func Run(ctx context.Context, cfg Config) error {
	if cfg.Log == nil {
		cfg.Log = log.New(os.Stderr, "", log.LstdFlags)
	}
	if len(cfg.Allow) == 0 {
		cfg.Allow = DefaultAllow
	}
	wait := time.Second
	for {
		t0 := time.Now()
		err := connectOnce(ctx, cfg)
		if ctx.Err() != nil {
			return nil
		}
		if errors.Is(err, ErrRejected) {
			return err
		}
		if time.Since(t0) > 30*time.Second {
			wait = time.Second // it was up for a while: reconnect quickly
		}
		cfg.Log.Printf("%v; reconnecting in %s", err, wait)
		select {
		case <-ctx.Done():
			return nil
		case <-time.After(wait):
		}
		wait = min(wait*2, 30*time.Second)
	}
}

func wsURL(hub string) string {
	u := strings.TrimRight(hub, "/") + "/api/agent/connect"
	if rest, ok := strings.CutPrefix(u, "https://"); ok {
		return "wss://" + rest
	}
	if rest, ok := strings.CutPrefix(u, "http://"); ok {
		return "ws://" + rest
	}
	return u
}

func connectOnce(ctx context.Context, cfg Config) error {
	host, _ := os.Hostname()
	h := http.Header{}
	h.Set("Authorization", "Bearer "+cfg.Token)
	h.Set("X-Ore-Agent-Proto", Proto)
	h.Set("X-Ore-Agent-Version", cfg.Version)
	h.Set("X-Ore-Agent-Host", host)
	h.Set("X-Ore-Agent-Allow", strings.Join(cfg.Allow, ","))
	dctx, cancel := context.WithTimeout(ctx, 20*time.Second)
	ws, resp, err := websocket.Dial(dctx, wsURL(cfg.Hub), &websocket.DialOptions{HTTPHeader: h})
	cancel()
	if err != nil {
		if resp != nil && (resp.StatusCode == http.StatusUnauthorized || resp.StatusCode == http.StatusForbidden) {
			return ErrRejected
		}
		if resp != nil {
			return fmt.Errorf("connecting to %s: HTTP %s", cfg.Hub, resp.Status)
		}
		return fmt.Errorf("connecting to %s: %w", cfg.Hub, err)
	}
	ws.SetReadLimit(4 << 20)
	nc := websocket.NetConn(ctx, ws, websocket.MessageBinary)
	ycfg := yamux.DefaultConfig()
	ycfg.LogOutput = io.Discard
	ycfg.KeepAliveInterval = 20 * time.Second
	sess, err := yamux.Server(nc, ycfg)
	if err != nil {
		nc.Close()
		return err
	}
	defer sess.Close()
	cfg.Log.Printf("connected to %s as agent %q; allowing %s", cfg.Hub, resp.Header.Get("X-Ore-Agent-Name"), strings.Join(cfg.Allow, ", "))
	go func() {
		<-ctx.Done()
		sess.Close()
	}()
	var wg sync.WaitGroup
	defer wg.Wait()
	for {
		st, err := sess.AcceptStream()
		if err != nil {
			if ctx.Err() != nil {
				return nil
			}
			return errors.New("lost the connection to the Hub")
		}
		wg.Add(1)
		go func() {
			defer wg.Done()
			serveStream(ctx, cfg, st)
		}()
	}
}

type dialRequest struct {
	Addr string `json:"addr"`
}

func serveStream(ctx context.Context, cfg Config, st net.Conn) {
	defer st.Close()
	_ = st.SetDeadline(time.Now().Add(20 * time.Second))
	line, err := ReadLine(st)
	if err != nil {
		return
	}
	var req dialRequest
	if json.Unmarshal([]byte(line), &req) != nil {
		fmt.Fprint(st, "error bad request\n")
		return
	}
	if !Allowed(cfg.Allow, req.Addr) {
		cfg.Log.Printf("refused %s: not in the allow list", req.Addr)
		fmt.Fprintf(st, "error this agent may not connect to %s; start it with --allow %s\n", req.Addr, req.Addr)
		return
	}
	d := net.Dialer{Timeout: 10 * time.Second}
	db, err := d.DialContext(ctx, "tcp", req.Addr)
	if err != nil {
		fmt.Fprintf(st, "error %s\n", strings.ReplaceAll(dialMessage(err), "\n", " "))
		return
	}
	defer db.Close()
	if _, err := fmt.Fprint(st, "ok\n"); err != nil {
		return
	}
	_ = st.SetDeadline(time.Time{})
	Pipe(st, db)
}

func dialMessage(err error) string {
	var op *net.OpError
	if errors.As(err, &op) && op.Err != nil {
		return op.Err.Error()
	}
	return err.Error()
}

// Pipe copies both ways until either side closes, then closes both.
func Pipe(a, b net.Conn) {
	done := make(chan struct{}, 2)
	cp := func(dst, src net.Conn) {
		_, _ = io.Copy(dst, src)
		done <- struct{}{}
	}
	go cp(a, b)
	go cp(b, a)
	<-done
	a.Close()
	b.Close()
	<-done
}

// ReadLine reads up to "\n" one byte at a time, so nothing after the line is consumed.
func ReadLine(r io.Reader) (string, error) {
	var b []byte
	one := make([]byte, 1)
	for len(b) < 4096 {
		if _, err := io.ReadFull(r, one); err != nil {
			return "", err
		}
		if one[0] == '\n' {
			return string(b), nil
		}
		b = append(b, one[0])
	}
	return "", errors.New("line too long")
}

// Allowed reports whether host:port matches one of the patterns.
func Allowed(patterns []string, addr string) bool {
	host, port, err := net.SplitHostPort(addr)
	if err != nil {
		return false
	}
	for _, p := range patterns {
		if p == "*" {
			return true
		}
		ph, pp, err := net.SplitHostPort(p)
		if err != nil { // a bare host: any port
			ph, pp = strings.Trim(p, "[]"), "*"
		}
		if (ph == "*" || strings.EqualFold(ph, host)) && (pp == "*" || pp == port) {
			return true
		}
	}
	return false
}
