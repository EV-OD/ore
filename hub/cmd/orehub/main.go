// orehub is Ore Hub: the website and API (serve), the Ore engine (engine),
// and a few admin commands.
//
//	orehub serve          the Hub on $HOSTNAME:$PORT (default 127.0.0.1:3000)
//	orehub engine         the engine on $ENGINE_LISTEN for a Hub on another machine
//	orehub create-admin --email E [--name N] [--if-none]   make a super admin, print its password
//	orehub import-pg      copy the old Next.js Hub's PostgreSQL data ($DATABASE_URL) into SQLite
//
// Settings come from the environment (an EnvironmentFile under systemd):
//
//	HUB_DATA        data folder: hub.db, and the log stores when jobs run here (default ./.data)
//	HUB_DB          the SQLite file (default $HUB_DATA/hub.db)
//	CONNECTION_KEY  32 bytes, base64: seals connection passwords
//	ENGINE_URL, ENGINE_TOKEN   the engine to use; without ENGINE_URL jobs run in this process
//	ORE_HOME        the Ore checkout (std/, examples/, target/release/orec, oredb/target/release/oredb)
//	PUBLIC_URL      https://... makes cookies Secure
package main

import (
	"context"
	"flag"
	"fmt"
	"log"
	"net"
	"net/http"
	"os"
	"os/signal"
	"path/filepath"
	"strings"
	"syscall"
	"time"

	"github.com/EV-OD/ore/hub/internal/engine"
	"github.com/EV-OD/ore/hub/internal/hub"
	"github.com/EV-OD/ore/hub/internal/web"
)

func env(k, def string) string {
	if v := os.Getenv(k); v != "" {
		return v
	}
	return def
}

func main() {
	log.SetFlags(log.LstdFlags | log.Lmsgprefix)
	if len(os.Args) < 2 {
		fmt.Fprintln(os.Stderr, "usage: orehub serve | engine | create-admin --email E | import-pg")
		os.Exit(2)
	}
	var err error
	switch os.Args[1] {
	case "serve":
		err = serve()
	case "engine":
		err = runEngine()
	case "create-admin":
		err = createAdmin(os.Args[2:])
	case "import-pg":
		err = importPG()
	default:
		err = fmt.Errorf("unknown command %q", os.Args[1])
	}
	if err != nil {
		fmt.Fprintln(os.Stderr, "orehub:", err)
		os.Exit(1)
	}
}

func dataDir() string {
	d, _ := filepath.Abs(env("HUB_DATA", ".data"))
	return d
}

func oreHome() string {
	d, _ := filepath.Abs(env("ORE_HOME", ".."))
	return d
}

func openDB() (*hub.DB, error) {
	path := env("HUB_DB", filepath.Join(dataDir(), "hub.db"))
	if err := os.MkdirAll(filepath.Dir(path), 0o750); err != nil {
		return nil, err
	}
	return hub.OpenDB(path)
}

func listen(ctx context.Context, addr string, h http.Handler) error {
	srv := &http.Server{Addr: addr, Handler: h, ReadHeaderTimeout: 10 * time.Second}
	ln, err := net.Listen("tcp", addr)
	if err != nil {
		return err
	}
	log.Printf("listening on http://%s", ln.Addr())
	go func() {
		<-ctx.Done()
		sh, cancel := context.WithTimeout(context.Background(), 5*time.Second)
		defer cancel()
		_ = srv.Shutdown(sh)
	}()
	if err := srv.Serve(ln); err != http.ErrServerClosed {
		return err
	}
	return nil
}

func serve() error {
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()
	db, err := openDB()
	if err != nil {
		return err
	}
	sealer, err := hub.NewSealer(os.Getenv("CONNECTION_KEY"))
	if err != nil {
		return err
	}
	var eng engine.Client
	if u := os.Getenv("ENGINE_URL"); u != "" {
		eng = engine.NewRemote(u, os.Getenv("ENGINE_TOKEN"))
		log.Printf("engine: %s", u)
	} else {
		eng = engine.NewLocal(oreHome(), dataDir())
		log.Printf("engine: in this process (ORE_HOME %s)", oreHome())
	}
	pub := env("PUBLIC_URL", os.Getenv("BETTER_AUTH_URL"))
	s := hub.New(hub.Config{DB: db, Sealer: sealer, Engine: eng, UI: web.FS(), SecureCookies: strings.HasPrefix(pub, "https://"), OreHome: oreHome()})
	go s.CaptureLoop(ctx)
	go s.RetentionLoop(ctx)
	addr := env("HUB_ADDR", net.JoinHostPort(env("HOSTNAME", "127.0.0.1"), env("PORT", "3000")))
	return listen(ctx, addr, s)
}

func runEngine() error {
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()
	tok := os.Getenv("ENGINE_TOKEN")
	if len(tok) < 16 {
		return fmt.Errorf("set ENGINE_TOKEN (at least 16 characters)")
	}
	l := engine.NewLocal(oreHome(), dataDir())
	info, _ := l.Info(ctx)
	log.Printf("engine: %s, targets %v, sandbox %s, data %s", info.Host, info.Targets, info.Sandbox, dataDir())
	return listen(ctx, env("ENGINE_LISTEN", "127.0.0.1:7700"), engine.Handler(l, tok))
}

func createAdmin(args []string) error {
	fs := flag.NewFlagSet("create-admin", flag.ExitOnError)
	email := fs.String("email", "", "email")
	name := fs.String("name", "", "name")
	ifNone := fs.Bool("if-none", false, "only when there is no account yet (first install)")
	_ = fs.Parse(args)
	db, err := openDB()
	if err != nil {
		return err
	}
	if *ifNone {
		var n int
		if err := db.QueryRow("SELECT count(*) FROM user").Scan(&n); err != nil || n > 0 {
			return err
		}
	}
	pw, err := hub.CreateAdmin(db, *name, *email)
	if err != nil {
		return err
	}
	fmt.Printf("super admin %s, password: %s\n", *email, pw)
	return nil
}

func importPG() error {
	u := os.Getenv("DATABASE_URL")
	if u == "" {
		return fmt.Errorf("set DATABASE_URL to the old Hub's PostgreSQL database")
	}
	db, err := openDB()
	if err != nil {
		return err
	}
	return hub.ImportPG(context.Background(), db, u, os.Stdout)
}
