# oredb

Live copies of PostgreSQL tables, from a **standby's physical WAL**. There's
no logical decoding, `wal_level` stays at its default `replica`, and nothing
changes on the primary. Written in Rust, usable from Ore as
`std/pgmirror.ore`.

## How it works (Option A)

```
 primary ──WAL──► standby ──physical WAL (cascading replication)──► oredb reader thread
                     ▲                                                   │ commit X touched
                     │ SELECT ctid, * WHERE ctid in pages P              │ pages P of table T
                     └────────────────── oredb mirror ◄──────────────────┘
                                         diff P against its copy -> INSERT / UPDATE / DELETE
```

1. **Follow the WAL.** oredb opens a replication connection to the standby
   (`START_REPLICATION PHYSICAL`), the same stream a cascading standby would
   get. It decodes every record: page headers, records that span pages,
   CRCs. For each heap record it notes which page of which relation file
   was touched, grouped by transaction.
2. **On commit** (including the savepoints listed in the commit record),
   it waits until the standby has replayed that commit, then re-reads only
   the touched pages with a TID range scan. Aborted transactions are dropped
   without reading anything.
3. **Diff** the pages against the mirror's copy: new key → INSERT, changed
   row → UPDATE, missing key → DELETE. A row that moved to another page is
   paired up by primary key. Postgres decodes rows, TOAST and types, so
   oredb never parses a heap tuple.

Edge cases handled:
- **Startup:** the WAL start position is taken before a REPEATABLE READ
  snapshot that copies the tables. Transactions still running at that
  moment trigger a full reload of the tables when they commit.
- **TRUNCATE, VACUUM FULL, CLUSTER and rewriting ALTER TABLE:** these show
  up as new relation files (`XLOG_SMGR_CREATE`). The table is looked up
  again, reloaded and diffed, so you still get the changes.
- **Tables without a primary key** are keyed by ctid. An update then shows
  up as a DELETE plus an INSERT.

## Use it

```bash
testenv/pg.sh up                    # local primary :54321 + standby :54322 (PostgreSQL 16)
PGVER=17 testenv/pg.sh up           # PostgreSQL 17 side by side: :54331 + :54332
OREDB_PG=17 cargo test --test live  # run the live test against it
cargo build --release
./target/release/oredb mirror --table public.orders
```

```
0/30A0ADA tx 749 INSERT public.orders [6] (6, new item, 1, hello)
0/30A0B92 tx 750 UPDATE public.orders [1] (1, item 1, 1, NULL) -> (1, item 1, 101, NULL)
0/30A0CC6 tx 751 DELETE public.orders [3] (3, item 3, 3, NULL)
```

`--conn "host=... port=... user=... password=... dbname=..."` selects the
server; the default is the local test standby. The user needs the
`REPLICATION` attribute and `SELECT` on the tables, and `pg_hba.conf` must
allow it a `replication` connection. Password login (SCRAM, md5) and
passwordless login both work.

`oredb wal-dump [--start X/Y] [--limit N]` prints the decoded records. On
the test cluster its output matches PostgreSQL's own `pg_waldump` record
for record (843 out of 843 compared).

From Rust:

```rust
let mut m = oredb::Mirror::open(conninfo, &["public.orders"])?;
while let Some(change) = m.next(Duration::from_secs(1))? { /* change.op, change.key, change.old, change.new */ }
```

From Ore: `examples/pgmirror.ore` in the Ore repo.

## Tests

```bash
cargo test                          # unit tests + the live test (skipped if the cluster is down)
OREDB_SEED=7 cargo test --test live -- --nocapture
```

The live test runs 300 random transactions on the primary while a mirror
follows the standby. The workload mixes inserts, updates, deletes,
savepoints, rollbacks, 4 KB TOAST values, a table without a primary key, a
transaction already open when the mirror starts, `VACUUM FULL` and
`TRUNCATE`. At the end, every mirrored table must equal the primary, row by
row. It passes for seeds 1, 7, 42, 99, 2026 and 31337.

## Assay: the query language (front end only, so far)

Assay is a pipe query language for logs, events and mirrored Postgres
tables, mixing KQL, SPL, LogQL, LogsQL, PPL and SQL pipe syntax. The full
design is in doc://ore/assay-design. Today the **parser** and `explain`
exist; storage and execution don't yet.

```bash
oredb assay explain 'from logs{service="api"} | search timeout -healthcheck
  | parse logfmt | stats p95(took_ms), count() by path | sort count desc | take 10'
```

`explain` prints the canonical query with a note per step: which search
terms can skip blocks (bloom filters, min/max) and which are checked per
row, what fields a step adds, what is approximate. Errors give the line,
column, a caret and a hint (`unknown step \`fliter\`; did you mean \`filter\`?`).

Code: `src/assay/` (lexer.rs, parser.rs, ast.rs, explain.rs, tests.rs).
Steps from other languages work as aliases: `filter`, `eval`, `fields`,
`keep`, `limit`, `summarize`, `order`, and `|>` for `|`.

## Limits

- **PostgreSQL versions: 14 to 18**, through one adapter per major version
  (`src/wal/version.rs`, trait `WalFormat`). The server's version picks the
  adapter, and every WAL page's magic number is checked against it.
  16 and 17 have been run live (randomized mirror test, and every record
  compared with `pg_waldump`). 14, 15 and 18 are written from their source
  headers but not run live yet. To add a version, see the comment at the
  top of version.rs.
- **Timeline switches** (standby promotion) end the stream. There's no
  automatic failover.
- **No replication slot yet.** If oredb falls far behind, the standby may
  recycle WAL it still needs. A physical slot is a small addition.
- **The mirror lives in memory** and starts with a full copy of each
  table. A persistent store is the next layer (the event-log core).
- **Reads go to the standby:** each commit costs one TID range scan per
  touched range of pages.
- **Changes can arrive slightly late.** A page is read in its *current*
  replayed state, so a change can show up with an earlier commit when the
  same rows were changed again right after. The mirror always converges to
  the standby's state.

## Code

```
src/repl.rs         physical replication client (startup, SCRAM, IDENTIFY_SYSTEM, START_REPLICATION, status updates)
src/wal/decoder.rs  WAL bytes -> records (adapted from Neon, Apache-2.0)
src/wal/record.rs   record -> touched blocks, main data (adapted from Neon / PostgreSQL)
src/wal/xact.rs     commit/abort/prepared + subtransactions (ported from PostgreSQL)
src/wal/version.rs  one adapter per PostgreSQL major version (what differs)
src/assay/          Assay query language: lexer, parser, AST, explain
src/wal/consts.rs   constants shared by all supported versions
src/mirror.rs       the change capture
src/ffi.rs          C interface for Ore
testenv/pg.sh       local primary + standby
tests/live.rs       randomized end-to-end test
```

The third-party code and its licenses are listed in
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

## License

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or
[MIT](LICENSE-MIT), at your option.

oredb includes code adapted from PostgreSQL (PostgreSQL License) and
Neon (Apache-2.0); see [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
