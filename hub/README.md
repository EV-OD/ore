# Ore Hub

The web app for Ore and oredb: organizations and roles, database connections, a SQL IDE and psql-style console (sessions with real transactions, schema browser, autocompletion, explain plans) with oredb tools, log search, live change capture, agents for databases on private networks, and an Ore IDE that builds and runs programs in a sandbox.

User docs: `web/content/docs/hub/` (served at `/docs/hub` in the Hub), starting with [Install](../web/content/docs/hub/install.mdx).

One Go binary, `orehub`, holds the API and the web UI (a Preact single-page app embedded at build time). The Hub's own data lives in one SQLite file.

```
orehub serve          the Hub (API + UI) on $HOSTNAME:$PORT
orehub engine         runs orec/oredb jobs for a Hub on another machine
orehub agent --hub URL   reaches databases on a private network for the Hub (token in ORE_AGENT_TOKEN)
orehub import-pg      copies the data of the old Next.js Hub (DATABASE_URL) into SQLite
orehub create-admin --email you@example.com [--if-none]
```

## Develop

```bash
cd hub/ui && pnpm install && pnpm dev          # UI on http://localhost:5173, /api proxied to :3100
```

```bash
cd hub && CONNECTION_KEY=$(openssl rand -base64 32) ORE_HOME=.. PORT=3100 go run ./cmd/orehub serve
```

Without `ENGINE_URL`, jobs (orec, oredb) run in the Hub's own process, using `$ORE_HOME/target/release/orec` and `$ORE_HOME/oredb/target/release/oredb` (or `OREC_BIN`, `OREDB_BIN`). Build those once with `cargo build --release` in the repository root and in `oredb/`.

Tests: `go test ./...` in `hub/`, `pnpm typecheck` in `hub/ui/`. The SQL console tests also need a PostgreSQL where the user may create tables; without it they are skipped:

```bash
OREHUB_TEST_PG="host=127.0.0.1 port=54321 user=oredb password=oredb dbname=oredb" go test ./...
```

(`oredb/testenv/pg.sh` starts that test cluster.)

## Try it in Docker (OrbStack)

```bash
docker compose -f hub/compose.yaml up --build
```

Open http://localhost:8080 and create the super admin. Then create an organization, an environment, and a connection to the bundled PostgreSQL standby: host `pg-standby`, port 5432, database `shop`, user `oredb`, password `oredb`, SSL `disable`, Replication on. Writes go to `pg-primary` (same credentials), for example `docker compose -f hub/compose.yaml exec pg-primary psql -U oredb shop`.

## Settings

| Variable | Meaning |
|---|---|
| `HUB_DATA` | data folder (default `./.data`): `hub.db`, and log stores when jobs run in this process |
| `HUB_DB` | the SQLite file (default `$HUB_DATA/hub.db`) |
| `CONNECTION_KEY` | 32 bytes, base64: encrypts saved database passwords. Keep it: a new key can't open old passwords |
| `ENGINE_URL`, `ENGINE_TOKEN` | the engine to use; the engine reads `ENGINE_LISTEN` and the same token |
| `ORE_HOME` | the Ore checkout: `std/`, `examples/` and the built tools |
| `PUBLIC_URL` | `https://…` marks the session cookie Secure |
| `HOSTNAME`, `PORT` | where `orehub serve` listens (default 127.0.0.1:3000) |

## Production

Two machines on a private network (see `deploy/`):

- `deploy/setup-hub.sh` on the web machine: builds the UI and the binary (about a minute), runs `orehub serve` under systemd, and on its first run imports the old Next.js Hub's PostgreSQL data.
- Every push to `linux-engine` that changes `hub/` or the docs deploys the Hub by itself (`.github/workflows/deploy-hub.yml`, no tests): GitHub builds the UI and the binary and sends it over SSH to `deploy/hub-deploy.sh` on the web machine, which restarts the Hub and puts the previous binary back if it doesn't come up. `deploy/setup-cd.sh` sets up the restricted `oredeploy` user once; the key and host are the `DEPLOY_*` repository secrets. Rerun it from the Actions tab (Run workflow).
- `deploy/setup-engine.sh` on the engine machine: builds orec, oredb and orehub, and runs `orehub engine` under systemd. Programs run inside bubblewrap. The engine is not deployed by the workflow: rerun this script after engine changes (`hub/internal/engine`).

Both scripts default to `BRANCH=main`; the Go Hub is on `linux-engine`, so pass `BRANCH=linux-engine`.

The Hub keeps a WebSocket tunnel open to the engine (`GET /tunnel`, same token), so capture and the oredb tools can reach databases behind agents: engine → Hub → agent → database.
