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

### Capture changes into the event store

`oredb capture` follows tables like `mirror`, but stores every committed
change as an event in an [event store](#event-store-phase-2), so row changes
can be searched like logs:

```bash
./target/release/oredb capture --table public.orders --dir ./changes --snapshot
./target/release/oredb store scan --dir ./changes --since 1h --label op=update --field new.status=refunded
```

```
1797050777954389000 {db=oredb,op=update,source=pg,table=public.orders} UPDATE public.orders [1] (1, paid, NULL) -> (1, refunded, late)  key=1 lsn=0/709DE22 xid=8663 changed=status,note new.id=1 new.status=refunded new.note=late old.id=1 old.status=paid

1 matching rows in 0.000s
```

| | |
|---|---|
| time | the transaction's commit time, from its commit record |
| labels | `source=pg`, `db`, `table`, `op` = `insert`, `update`, `delete`, `snapshot` or `start` |
| msg | the line `oredb mirror` prints |
| fields | `key`, `lsn`, `xid`, `new.<column>`, `old.<column>` (as text; NULLs left out), and `changed` (the changed columns) on updates |

`--snapshot` first stores every existing row as `op=snapshot`. Each run
stores one `op=start` event with the LSN it started from. Changes are
stored in batches (up to 1,000 changes or 500 ms), and each batch prints a
JSON line: `{"stored": 2, "total": 2, "lsn": "0/709DF5E", "commit_time": ...}`.
Rolled-back transactions and savepoints leave nothing.

Changes made while no capture is running are **not** recorded: a run
always starts from a fresh copy of the tables at the current WAL position.
Use `--snapshot` on each start to keep a baseline.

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

## Event store (phase 2)

`src/store/` is oredb's storage for logs and events: one node, built for
large volumes. Queries in Assay don't run on it yet (that's phase 3); today
you write to it from Rust or the CLI and search it with simple filters.

### How data is written

1. **WAL.** `Store::insert` appends the batch to a write-ahead log and
   returns only after `fsync`. Concurrent inserters share fsyncs (group
   commit: one thread syncs everything buffered so far, the others wait).
2. **Memtable.** The rows go into memory. About every second, or every
   64 MB, the memtable is written out as a **part**.
3. **Parts** are immutable files. Rows are sorted by (stream, time) and cut
   into blocks of 65,536 rows. Each column is encoded on its own (time:
   varint deltas; stream: run-length; strings: dictionary when values
   repeat; integers: varint deltas; plus a null bitmap) and compressed with
   zstd. Each block stores its time range, stream range, min/max of numeric
   fields, and a **bloom filter** of the tokens of `_msg` and of every
   `field=value`.
4. **Catalog.** An SQLite file lists the parts, the stream index (which
   streams each part holds) and the WAL checkpoint. A flush records the new
   part and the checkpoint in **one transaction**, so after a crash every
   acknowledged event is in exactly one place: a part, or the WAL after the
   checkpoint.
5. **Merges.** In the background, 8 parts of one level are merged into one
   part of the next level by a streaming k-way merge (memory: one block per
   input part). **Retention** drops whole parts older than the limit, and
   merges drop expired rows.

A `LOCK` file keeps a second process from opening the same store.

### How data is searched

`Store::scan(filter, …)` skips work in this order: parts outside the time
range or without a matching stream; then blocks whose time range, stream
range or bloom filter rules them out. Only the remaining blocks are read and
checked row by row.

### CLI

```bash
oredb store gen     --dir D --rows 100_000_000      # synthetic access logs (200 instances, 8 services)
oredb store stats   --dir D
oredb store scan    --dir D --field trace_id=4660372f9d9be3c7
oredb store scan    --dir D --word deadlock --since 1h --label service=pay --limit 20
oredb store compact --dir D                          # run merges now
```

### Numbers

Measured on an 8-core Apple Silicon Mac. The generated rows are HTTP access
logs as structured events: a short message plus 8 fields (level, method,
path, status, took_ms, user, a random 16-hex trace_id, seq). "Raw" means the
same events written as one logfmt text line each.

| | 5M rows | 100M rows |
|---|---|---|
| ingest, acknowledged (4 threads) | 337K rows/s | 268K rows/s (6 min 13 s) |
| raw size → on disk | 610 MB → 94 MB (6.5×) | 11.9 GB → 1.9 GB (6.2×) |
| bloom filters, share of disk | 15% | 15% (283 MB) |
| find one trace_id | 0.08 s (80 of 82 blocks skipped) | 0.31 s (1,539 of 1,547 blocks skipped) |
| one instance of 200 | 0.36 s (72 of 82 blocks skipped) | 1.9 s (1,499 of 1,547 blocks skipped) |
| word search, last hour (`deadlock --since 1h`) | 0.43 s (6 of 10 parts skipped) | 10.0 s (28 of 43 parts skipped, 15M rows read) |
| full scan, no skipping (`status=503`) | 3.0 s (~1.6M rows/s) | 62 s (~1.6M rows/s) |

At 100M rows the process peaked at 2.0 GB of memory (memtables waiting to
be flushed plus merges running in parallel), and when ingest stopped the
background merger was still behind (43 parts: 7 at level 0, 33 at level 1,
3 at level 2); `oredb store compact` finishes that work.

The word search reads every block of the recent parts because "deadlock"
appears in all of them; a bloom filter only helps for rare words. The full
scan rate is the same at both sizes, so scan time grows linearly with data.

Compression can't go much above ~7.5× on this data: every row carries about
10 bytes of randomness (the trace id and user) that no encoding can shrink.
Real logs repeat more and usually compress better.

**Crash test** (`tests/store_crash.rs`): a child process inserts nonstop
with tiny flush and merge thresholds and is killed with SIGKILL at random
moments. Over 25 rounds and 488,800 acknowledged events, none was lost or
duplicated, and an unacknowledged batch was either fully present or absent.

### Limits of the event store today

- Blocks in a part are sorted by stream first, so each block spans the
  part's whole time range: time skipping works per part, not per block.
- Scans run on one thread and decode every column of a block. Phase 3
  (DataFusion, reading only the columns a query needs) should make full
  scans much faster.
- A field column has one type per block: integers mixed with floats become
  floats, any other mix becomes strings.
- No query language on top yet: `scan` takes time range, label, word and
  field=value filters.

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
src/store/          event store: WAL (log.rs), parts (part.rs), blooms, SQLite catalog, merges (mod.rs)
tests/store_crash.rs  kill -9 during ingest, check nothing acknowledged is lost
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
