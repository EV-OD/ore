package engine

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log"
	"net"
	"net/http"
	"strings"
	"sync"
	"time"

	"github.com/EV-OD/ore/hub/internal/agent"
	"github.com/coder/websocket"
	"github.com/hashicorp/yamux"
)

// The tunnel lets oredb on the engine reach databases behind an agent: only
// the Hub can talk to agents. The Hub opens a WebSocket to the engine
// (GET /tunnel) and keeps it open; the engine opens one stream per database
// connection over it, the Hub dials the database through the agent and copies
// bytes. On the engine, a capture or job that needs it gets a listener on
// 127.0.0.1 for its oredb to connect to ("{tunnel}" in its connection string).
//
// Each stream starts with {"conn":"<connection id>"} and one line back,
// "ok" or "error <message>", as between the Hub and agents.

// DialFunc dials the database of a Hub connection, through its agent.
type DialFunc func(ctx context.Context, connID string) (net.Conn, error)

type tunnel struct {
	mu   sync.Mutex
	dial DialFunc
	gen  int // bumped by every set, so an old link can't clear a newer one
}

func (t *tunnel) set(d DialFunc) int {
	t.mu.Lock()
	defer t.mu.Unlock()
	t.dial = d
	t.gen++
	return t.gen
}

func (t *tunnel) clear(gen int) {
	t.mu.Lock()
	if t.gen == gen {
		t.dial = nil
	}
	t.mu.Unlock()
}

func (t *tunnel) get() DialFunc {
	t.mu.Lock()
	defer t.mu.Unlock()
	return t.dial
}

// ServeTunnel: in the Hub's own process the dial is a plain call.
func (l *Local) ServeTunnel(ctx context.Context, dial DialFunc) {
	gen := l.tun.set(dial)
	<-ctx.Done()
	l.tun.clear(gen)
}

// forward listens on 127.0.0.1 and passes each connection to connID's
// database through the Hub. It returns "host=127.0.0.1 port=N" for oredb's
// connection string; onErr hears why a dial failed (oredb only sees the
// connection close). Cancel ctx to stop it.
func (l *Local) forward(ctx context.Context, connID string, onErr func(error)) (string, error) {
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		return "", err
	}
	go func() {
		<-ctx.Done()
		ln.Close()
	}()
	go func() {
		for {
			c, err := ln.Accept()
			if err != nil {
				return
			}
			go func() {
				dial := l.tun.get()
				if dial == nil {
					c.Close()
					onErr(errors.New("the Hub has not connected its tunnel to this engine yet"))
					return
				}
				dctx, cancel := context.WithTimeout(ctx, 30*time.Second)
				db, err := dial(dctx, connID)
				cancel()
				if err != nil {
					c.Close()
					onErr(err)
					return
				}
				agent.Pipe(c, db)
			}()
		}
	}()
	return fmt.Sprintf("host=127.0.0.1 port=%d", ln.Addr().(*net.TCPAddr).Port), nil
}

// ---- over HTTP, between `orehub engine` and a Hub on another machine

func tunnelReq(connID string) []byte {
	b, _ := json.Marshal(map[string]string{"conn": connID})
	return append(b, '\n')
}

// acceptTunnel is GET /tunnel on the engine: the Hub's side of the tunnel.
func (l *Local) acceptTunnel(w http.ResponseWriter, r *http.Request) {
	ws, err := websocket.Accept(w, r, nil)
	if err != nil {
		return
	}
	ws.SetReadLimit(4 << 20)
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	nc := websocket.NetConn(ctx, ws, websocket.MessageBinary)
	sess, err := yamux.Client(nc, yamuxConfig())
	if err != nil {
		nc.Close()
		return
	}
	var dial DialFunc = func(ctx context.Context, connID string) (net.Conn, error) {
		st, err := sess.OpenStream()
		if err != nil {
			return nil, errors.New("the tunnel to the Hub just closed")
		}
		if dl, ok := ctx.Deadline(); ok {
			_ = st.SetDeadline(dl)
		}
		var line string
		if _, err = st.Write(tunnelReq(connID)); err == nil {
			line, err = agent.ReadLine(st)
		}
		if err != nil {
			st.Close()
			return nil, errors.New("the Hub did not answer through the tunnel")
		}
		if line != "ok" {
			st.Close()
			return nil, errors.New(strings.TrimPrefix(line, "error "))
		}
		_ = st.SetDeadline(time.Time{})
		return st, nil
	}
	gen := l.tun.set(dial)
	log.Printf("engine: the Hub connected its tunnel")
	<-sess.CloseChan()
	l.tun.clear(gen) // unless a newer tunnel replaced this one already
	log.Printf("engine: the Hub's tunnel closed")
}

func yamuxConfig() *yamux.Config {
	c := yamux.DefaultConfig()
	c.LogOutput = io.Discard
	c.KeepAliveInterval = 20 * time.Second
	return c
}

// ServeTunnel keeps a tunnel open to the remote engine until ctx ends,
// answering its dials with dial.
func (r *Remote) ServeTunnel(ctx context.Context, dial DialFunc) {
	u := r.URL + "/tunnel"
	if rest, ok := strings.CutPrefix(u, "https://"); ok {
		u = "wss://" + rest
	} else if rest, ok := strings.CutPrefix(u, "http://"); ok {
		u = "ws://" + rest
	}
	wait, logged := time.Second, false
	for ctx.Err() == nil {
		t0 := time.Now()
		err := r.tunnelOnce(ctx, u, dial)
		if ctx.Err() != nil {
			return
		}
		if !logged { // once per outage, not every retry
			log.Printf("engine tunnel: %v; retrying", err)
			logged = true
		}
		if time.Since(t0) > 30*time.Second {
			wait, logged = time.Second, false
		}
		select {
		case <-ctx.Done():
			return
		case <-time.After(wait):
		}
		wait = min(wait*2, 30*time.Second)
	}
}

func (r *Remote) tunnelOnce(ctx context.Context, u string, dial DialFunc) error {
	h := http.Header{}
	h.Set("Authorization", "Bearer "+r.Token)
	dctx, cancel := context.WithTimeout(ctx, 15*time.Second)
	ws, resp, err := websocket.Dial(dctx, u, &websocket.DialOptions{HTTPHeader: h})
	cancel()
	if err != nil {
		if resp != nil {
			return fmt.Errorf("the engine answered %s (an engine older than this Hub has no tunnel)", resp.Status)
		}
		return fmt.Errorf("the engine is not reachable (%v)", err)
	}
	ws.SetReadLimit(4 << 20)
	nc := websocket.NetConn(ctx, ws, websocket.MessageBinary)
	sess, err := yamux.Server(nc, yamuxConfig())
	if err != nil {
		nc.Close()
		return err
	}
	defer sess.Close()
	log.Printf("engine tunnel: connected")
	for {
		st, err := sess.AcceptStream()
		if err != nil {
			return errors.New("the tunnel to the engine closed")
		}
		go func() {
			defer st.Close()
			_ = st.SetDeadline(time.Now().Add(30 * time.Second))
			line, err := agent.ReadLine(st)
			if err != nil {
				return
			}
			var req struct{ Conn string }
			if json.Unmarshal([]byte(line), &req) != nil {
				return
			}
			dctx, cancel := context.WithTimeout(ctx, 25*time.Second)
			db, err := dial(dctx, req.Conn)
			cancel()
			if err != nil {
				fmt.Fprintf(st, "error %s\n", strings.ReplaceAll(err.Error(), "\n", " "))
				return
			}
			if _, err := fmt.Fprint(st, "ok\n"); err != nil {
				db.Close()
				return
			}
			_ = st.SetDeadline(time.Time{})
			agent.Pipe(st, db)
		}()
	}
}
