# Ore Hub (Next.js, replaced)

> This Next.js app is the first version of Ore Hub. It has been replaced by
> the Go server and Preact UI in [`hub/`](../hub/README.md), which is what
> runs in production; `orehub import-pg` moves this app's data there. The
> docs in `web/content/docs/` are still current: the new Hub serves them at
> `/docs`. The rest of this file describes the old app.

A web app for teams using Ore and oredb:

- **Accounts and organizations.** A super admin creates users and organizations and names each organization's admin. Admins add members and give them built-in or custom roles. Custom roles hold exactly the permissions you tick.
- **Environments and connections.** PostgreSQL connections are grouped by environment. Passwords are encrypted (AES-256-GCM) and never sent to the browser.
- **Console.** A psql-style terminal (SQL, `\dt`, `\d`, `oredb wal-dump`, `oredb mirror`, `oredb explain`) and a SQL editor. Members use a connection without seeing its credentials. Sessions are read-only unless both the connection and the member allow writes.
- **Logs.** Each organization has its own oredb event store, fed through `POST /api/ingest` with ingest keys. You can search by labels, fields and words, save searches and set retention. Every search shows how many blocks it skipped.
- **Ore IDE.** A Monaco editor with:
  - Ore highlighting, plus completion, hover and signature help built from `std/`;
  - errors from `orec` as you type;
  - an assembly view linked line-by-line to the source;
  - an expanded-imports view;
  - runs inside the macOS sandbox on arm-macos, AArch64 or x86-64 (QEMU).
- **Activity log** of every query, stream, search, run and membership change.
- **Docs** for Ore, oredb, Assay and the Hub at `/docs`.

Built with Next.js 16, shadcn/ui (Base UI), Better Auth (admin and organization plugins), Drizzle ORM, Monaco and Fumadocs.

## Run it locally

Requires Node 20+, pnpm, PostgreSQL 16 (Homebrew `postgresql@16`), and the release builds of `orec` and `oredb`:

```bash
cargo build --release                          # in the repo root: orec
(cd oredb && cargo build --release)            # oredb
cd web
pnpm install
cp .env.example .env.local                     # then fill in the secrets
dev/db.sh start                                # Postgres for the Hub on 127.0.0.1:54400
pnpm db:push                                   # create tables
pnpm seed                                      # optional demo: super admin, org "Acme", 2 users, 200k log events
pnpm dev
```

Without the seed, open http://localhost:3000/setup to create the first super admin. The seed writes its generated passwords to `.dev-accounts`, which git ignores. The demo connections point at oredb's test clusters (`oredb/testenv/pg.sh start`).

## Layout

```
src/app/              pages (App Router) and API routes
  api/o/[slug]/sql    run SQL on a connection
  api/o/[slug]/oredb  oredb wal-dump / mirror (Server-Sent Events), assay explain
  api/o/[slug]/logs   search the organization's event store
  api/o/[slug]/ore    check / asm / expand / run Ore programs
  api/ingest          write events with an ingest key
src/server/           session and permission checks, server actions, process runner, crypto
src/lib/permissions.ts  every permission and the built-in roles
src/components/console  terminal and SQL editor
src/components/editor   Monaco setup, the Ore language, the IDE
content/docs/         documentation (MDX)
```

## Security notes

- Every page, server action and API route checks the session and the member's permissions on the server. The proxy only redirects signed-out visitors.
- Connection passwords reach `pg` and `oredb` only on the server. oredb gets them through `PGPASSWORD`, never on its command line.
- Ore programs run under `sandbox-exec`: no network, writes only to their build folder, 10 s for the program and 30 s overall. On other systems, running is refused unless `ORE_RUN_UNSANDBOXED=1` is set.
- Ingest keys are stored as SHA-256 hashes.
