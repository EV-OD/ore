/**
 * Change capture on the engine machine: one long-running `oredb capture
 * --json` per enabled connection, its events written to the organization's
 * log store in batches.
 *
 * The capture process never opens the store itself (oredb allows one process
 * per store, and searches need it too). It prints events as JSON lines; the
 * engine collects them and runs a short `oredb store ingest` job every second
 * through the same per-store queue as searches.
 *
 * The website owns the list of captures and sends all of it with
 * setCaptures() (every 30 s and after each change), so an engine restart
 * picks them up again without the engine keeping passwords on disk.
 *
 * No Next.js imports here: this file is bundled into the engine service.
 */
import { spawn, type ChildProcess } from "node:child_process";
import { BIN, cleanEnv, runJob, safeId } from "./core";

export type CaptureSpec = {
  /** the connection id */
  id: string;
  /** organization id: whose log store */
  store: string;
  /** libpq-style "host=.. port=.. user=.. dbname=..", without the password */
  conn: string;
  password?: string;
  /** schema.table names */
  tables: string[];
  /** store every row as op=snapshot each time capture starts */
  snapshot: boolean;
};

export type CaptureStatus = {
  id: string;
  state: "starting" | "running" | "retrying" | "stopped";
  /** when the current process started (ms) */
  since: number | null;
  /** events stored since the engine started this capture */
  stored: number;
  /** commit time (ns) and LSN of the last change stored */
  lastCommit: number | null;
  lastLsn: string | null;
  /** events waiting to be stored */
  pending: number;
  /** the last error, from oredb's stderr or a failed write */
  error: string | null;
  restarts: number;
  /** when the next restart is due (ms), while retrying */
  retryAt: number | null;
};

const TABLE = /^[A-Za-z_][A-Za-z0-9_$]*\.[A-Za-z_][A-Za-z0-9_$]*$/;
const FLUSH_MS = 1000;
/** events held in memory at most; older ones are dropped (and counted) beyond this */
const MAX_PENDING = 50_000;
const BACKOFF_MS = [5_000, 15_000, 60_000, 300_000];

type Cap = {
  spec: CaptureSpec;
  key: string;
  child: ChildProcess | null;
  status: CaptureStatus;
  lines: string[];
  timer: NodeJS.Timeout | null;
  flushing: Promise<void> | null;
  stopped: boolean;
};

const caps = new Map<string, Cap>();

function validate(s: CaptureSpec) {
  if (!safeId(s.id) && !/^[0-9a-f-]{36}$/.test(s.id)) throw new Error(`bad capture id ${s.id}`);
  if (!safeId(s.store)) throw new Error(`bad store id for ${s.id}`);
  if (!s.tables.length || !s.tables.every((t) => TABLE.test(t))) throw new Error(`capture ${s.id}: tables look like schema.table`);
  if (/[\n\r]/.test(s.conn) || /password\s*=/.test(s.conn)) throw new Error(`capture ${s.id}: bad connection string`);
}

/** Replace the set of running captures with `specs`. */
export function setCaptures(specs: CaptureSpec[]): CaptureStatus[] {
  specs.forEach(validate);
  const want = new Map(specs.map((s) => [s.id, s]));
  for (const [id, c] of caps) {
    const s = want.get(id);
    if (!s || JSON.stringify(s) !== c.key) stop(id);
  }
  for (const s of specs) if (!caps.has(s.id)) start(s);
  return captureStatus();
}

export function captureStatus(): CaptureStatus[] {
  return [...caps.values()].map((c) => ({ ...c.status, pending: c.lines.length }));
}

function start(spec: CaptureSpec) {
  const c: Cap = {
    spec,
    key: JSON.stringify(spec),
    child: null,
    lines: [],
    timer: null,
    flushing: null,
    stopped: false,
    status: { id: spec.id, state: "starting", since: null, stored: 0, lastCommit: null, lastLsn: null, pending: 0, error: null, restarts: 0, retryAt: null },
  };
  caps.set(spec.id, c);
  launch(c);
}

function launch(c: Cap) {
  if (c.stopped) return;
  const { spec } = c;
  const args = ["capture", "--json", "--conn", spec.conn, ...spec.tables.flatMap((t) => ["--table", t]), ...(spec.snapshot ? ["--snapshot"] : [])];
  const child = spawn(BIN.oredb, args, { env: cleanEnv(spec.password ? { PGPASSWORD: spec.password } : {}) as NodeJS.ProcessEnv, stdio: ["ignore", "pipe", "pipe"] });
  c.child = child;
  c.status.state = "starting";
  c.status.since = Date.now();
  c.status.retryAt = null;
  let out = "";
  child.stdout!.on("data", (b: Buffer) => {
    out += b.toString();
    let i;
    while ((i = out.indexOf("\n")) >= 0) {
      const line = out.slice(0, i);
      out = out.slice(i + 1);
      if (!line) continue;
      c.status.state = "running";
      c.lines.push(line);
      if (c.lines.length > MAX_PENDING) {
        const dropped = c.lines.splice(0, c.lines.length - MAX_PENDING).length;
        c.status.error = `the store fell behind: ${dropped} changes dropped`;
      }
    }
    if (!c.timer) c.timer = setTimeout(() => void flush(c), FLUSH_MS);
  });
  let err = "";
  child.stderr!.on("data", (b: Buffer) => {
    err += b.toString();
    const lines = err.split("\n");
    err = lines.pop() ?? "";
    for (const l of lines) {
      // "capturing changes from 0/709DD20": the table copy is done
      if (l.startsWith("capturing changes from")) {
        c.status.state = "running";
        c.status.error = null;
      } else if (l.startsWith("oredb: ")) c.status.error = l.slice(7);
    }
  });
  child.on("error", (e) => (c.status.error = e.message));
  child.on("close", (code, sig) => {
    c.child = null;
    void flush(c);
    if (c.stopped) return;
    if (!c.status.error) c.status.error = `oredb capture exited (${sig ?? `code ${code}`})`;
    // a run that lasted a while starts the backoff over
    const ran = Date.now() - (c.status.since ?? Date.now());
    if (ran > 10 * 60_000) c.status.restarts = 0;
    const wait = BACKOFF_MS[Math.min(c.status.restarts, BACKOFF_MS.length - 1)];
    c.status.restarts++;
    c.status.state = "retrying";
    c.status.retryAt = Date.now() + wait;
    setTimeout(() => launch(c), wait);
  });
}

function stop(id: string) {
  const c = caps.get(id);
  if (!c) return;
  c.stopped = true;
  c.status.state = "stopped";
  c.child?.kill("SIGTERM");
  caps.delete(id);
  // events already captured are still written
  void flush(c);
}

/** Write the pending events to the store (one at a time per capture). */
async function flush(c: Cap): Promise<void> {
  if (c.timer) clearTimeout(c.timer);
  c.timer = null;
  if (c.flushing) return c.flushing.then(() => flush(c));
  if (!c.lines.length) return;
  const batch = c.lines.splice(0);
  c.flushing = (async () => {
    let stderr = "";
    let stdout = "";
    try {
      const d = await runJob(
        { tool: "oredb", args: ["store", "ingest", "--dir", "{store}"], store: c.spec.store, input: batch.join("\n") + "\n", timeoutMs: 120_000 },
        (e) => {
          if (e.t === "err") stderr += e.line + "\n";
          else if (e.t === "out") stdout += e.line;
        },
      );
      if (d.code !== 0) throw new Error(stderr.trim().replace(/^oredb: /, "") || `store ingest exited ${d.code}`);
      c.status.stored += JSON.parse(stdout).ingested ?? batch.length;
      // the newest change in the batch: its commit time and LSN
      for (let i = batch.length - 1; i >= 0; i--) {
        const e = JSON.parse(batch[i]);
        if (e.labels?.op === "start" || e.labels?.op === "snapshot") continue;
        c.status.lastCommit = e.time;
        c.status.lastLsn = e.fields?.lsn ?? null;
        break;
      }
      if (c.status.error?.startsWith("writing to the log store failed")) c.status.error = null;
    } catch (e) {
      // keep the events for the next try, within the memory limit
      c.lines = batch.concat(c.lines);
      if (c.lines.length > MAX_PENDING) c.lines.splice(0, c.lines.length - MAX_PENDING);
      c.status.error = `writing to the log store failed: ${(e as Error).message}`;
      if (!c.timer && !c.stopped) c.timer = setTimeout(() => void flush(c), 5000);
    }
  })();
  try {
    await c.flushing;
  } finally {
    c.flushing = null;
  }
}
