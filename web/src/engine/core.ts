/**
 * The Ore engine: everything that starts a process (orec, oredb).
 *
 * The website never builds file paths for the engine's machine. It sends a
 * Job whose arguments may contain placeholders, and the engine fills them in:
 *   {work}   a fresh folder holding the job's files (deleted afterwards)
 *   {std}    the Ore standard library
 *   {store}  the organization's log store (jobs on one store run one at a time,
 *            because oredb allows one process per store)
 *
 * In development the website calls runJob() directly. In production the same
 * code runs as a small HTTP service (engine/server.ts) on another machine,
 * and the website talks to it with engine.ts.
 *
 * No Next.js imports here: this file is bundled on its own for the server.
 */
import { spawn, type ChildProcess } from "node:child_process";
import { existsSync } from "node:fs";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";

export type JobFile = { path: string; content: string };
export type Job = {
  tool: "orec" | "oredb";
  args: string[];
  /** organization id whose log store {store} means */
  store?: string;
  /** written into {work} first */
  files?: JobFile[];
  /** stdin */
  input?: string;
  /** only PGPASSWORD is passed through */
  env?: { PGPASSWORD?: string };
  /** run inside the sandbox (no network, writes only to {work}) */
  sandbox?: boolean;
  timeoutMs: number;
  /** stop sending lines after this many (default 20,000) */
  maxLines?: number;
};
export type JobDone = { code: number | null; signal: string | null; timedOut: boolean; ms: number; lines: number };
export type JobEvent =
  | { t: "out" | "err" | "info"; line: string }
  | ({ t: "done" } & JobDone);

export const ORE_HOME = process.env.ORE_HOME ?? path.resolve(process.cwd(), "..");
const DATA = process.env.HUB_DATA ?? path.resolve(process.cwd(), ".data");
export const BIN = {
  orec: process.env.OREC_BIN ?? path.join(ORE_HOME, "target/release/orec"),
  oredb: process.env.OREDB_BIN ?? path.join(ORE_HOME, "oredb/target/release/oredb"),
};

/** Ore targets this machine can build and run. */
export function engineInfo() {
  const host = `${process.platform}-${process.arch}`;
  const targets =
    host === "darwin-arm64"
      ? ["arm-macos", "arm", "x86"]
      : host === "linux-x64"
        ? ["x86-linux", "x86", "arm"]
        : host === "linux-arm64"
          ? ["arm-linux", "arm", "x86"]
          : ["arm", "x86"];
  return { host, targets, defaultTarget: targets[0], sandbox: sandboxKind() };
}

const safeFile = (p: string) => /^[A-Za-z0-9_\-./]+\.(ore|oml)$/.test(p) && !p.split("/").includes("..") && !p.startsWith("/");
export const safeId = (s: string) => /^[A-Za-z0-9_-]{1,64}$/.test(s);

export function cleanEnv(extra: Record<string, string> = {}) {
  const env: Record<string, string> = {};
  for (const k of ["PATH", "HOME", "LANG", "LC_ALL", "TMPDIR", "USER"]) if (process.env[k]) env[k] = process.env[k]!;
  env.ORE_HOME = ORE_HOME;
  return { ...env, ...extra };
}

function sandboxKind(): "sandbox-exec" | "bwrap" | "none" | "unavailable" {
  if (process.platform === "darwin" && existsSync("/usr/bin/sandbox-exec")) return "sandbox-exec";
  if (process.platform === "linux" && existsSync("/usr/bin/bwrap")) return "bwrap";
  return process.env.ORE_RUN_UNSANDBOXED === "1" ? "none" : "unavailable";
}

/**
 * Wrap a command so it can't reach the network or change anything outside
 * its work folder, and can't read other organizations' data.
 */
function sandboxed(work: string, cmd: string, args: string[]): [string, string[]] {
  const kind = sandboxKind();
  if (kind === "sandbox-exec") {
    const q = (s: string) => JSON.stringify(s);
    const profile = `(version 1)
(allow default)
(deny network*)
(allow network* (remote unix-socket))
(deny file-write*)
(allow file-write* (subpath ${q(work)}) (subpath "/private/var/folders") (subpath "/private/tmp") (subpath "/dev"))
(deny file-read* (subpath ${q(DATA)}) (subpath ${q(path.join(ORE_HOME, "web"))}))`;
    return ["/usr/bin/sandbox-exec", ["-p", profile, cmd, ...args]];
  }
  if (kind === "bwrap") {
    // a read-only view of the system, an empty /tmp and /home, the engine's
    // data hidden, no network, its own process tree; plus resource limits
    const hide = [DATA, "/home", "/root", path.join(ORE_HOME, "web")].filter((p) => existsSync(p));
    return [
      "/usr/bin/bwrap",
      [
        "--ro-bind", "/", "/",
        "--dev", "/dev",
        "--proc", "/proc",
        "--tmpfs", "/tmp",
        ...hide.flatMap((p) => ["--tmpfs", p]),
        "--bind", work, work,
        "--chdir", work,
        "--unshare-all",
        "--die-with-parent",
        "--new-session",
        "--cap-drop", "ALL",
        "--setenv", "HOME", work,
        "--setenv", "TMPDIR", work,
        "--",
        "/usr/bin/prlimit", "--nproc=200", "--fsize=67108864", "--cpu=30", "--nofile=256",
        cmd, ...args,
      ],
    ];
  }
  if (kind === "none") return [cmd, args];
  throw new Error("Running programs needs a sandbox on the engine machine: macOS sandbox-exec or Linux bubblewrap (apt install bubblewrap).");
}

/** One process per log store at a time. */
const queues = new Map<string, Promise<unknown>>();
function onStore<T>(id: string, f: () => Promise<T>): Promise<T> {
  const prev = queues.get(id) ?? Promise.resolve();
  const next = prev.catch(() => {}).then(f);
  queues.set(id, next);
  void next.finally(() => queues.get(id) === next && queues.delete(id)).catch(() => {});
  return next;
}

/**
 * Run a job and hand each event to `emit`. Resolves when the process has
 * exited and every event was emitted. Abort the signal to kill it.
 */
export async function runJob(job: Job, emit: (e: JobEvent) => void, signal?: AbortSignal): Promise<JobDone> {
  if (job.tool !== "orec" && job.tool !== "oredb") throw new Error("unknown tool");
  if (job.store !== undefined && !safeId(job.store)) throw new Error("bad store id");
  const uses = (ph: string) => job.args.some((a) => a.includes(ph));
  const storeDir = job.store ? path.join(DATA, "orgs", job.store, "logs") : undefined;
  if (uses("{store}") && !storeDir) throw new Error("this job needs a store");

  const go = async (): Promise<JobDone> => {
    let work: string | undefined;
    try {
      if (job.files?.length || uses("{work}") || job.sandbox) {
        work = await mkdtemp(path.join(os.tmpdir(), "ore-job-"));
        for (const f of job.files ?? []) {
          if (!safeFile(f.path)) throw new Error(`bad file name ${f.path}`);
          const p = path.join(work, f.path);
          await mkdir(path.dirname(p), { recursive: true });
          await writeFile(p, f.content);
        }
      }
      if (storeDir) await mkdir(storeDir, { recursive: true });
      const fill = (a: string) =>
        a.replaceAll("{work}", work ?? "").replaceAll("{std}", path.join(ORE_HOME, "std")).replaceAll("{store}", storeDir ?? "");
      let cmd = BIN[job.tool];
      let args = job.args.map(fill);
      if (job.sandbox) [cmd, args] = sandboxed(work!, cmd, args);
      const env = cleanEnv(job.env?.PGPASSWORD ? { PGPASSWORD: job.env.PGPASSWORD } : {});
      // paths of the engine machine are nobody's business
      const strip = (l: string) => (work ? l.split(work + "/").join("").split(work).join(".") : l);
      return await spawnJob(cmd, args, { env, cwd: work, input: job.input, timeoutMs: job.timeoutMs, maxLines: job.maxLines ?? 20_000 }, (e) =>
        emit(e.t === "done" ? e : { t: e.t, line: strip(e.line) }),
        signal,
      );
    } finally {
      if (work) void rm(work, { recursive: true, force: true });
    }
  };
  return job.store && storeDir ? onStore(job.store, go) : go();
}

function spawnJob(
  cmd: string,
  args: string[],
  o: { env: Record<string, string>; cwd?: string; input?: string; timeoutMs: number; maxLines: number },
  emit: (e: JobEvent) => void,
  signal?: AbortSignal,
): Promise<JobDone> {
  return new Promise((resolve) => {
    const t0 = Date.now();
    let lines = 0;
    let timedOut = false;
    let child: ChildProcess;
    try {
      child = spawn(cmd, args, { env: o.env as NodeJS.ProcessEnv, cwd: o.cwd, stdio: ["pipe", "pipe", "pipe"] });
    } catch (e) {
      emit({ t: "err", line: String(e) });
      const d = { code: 127, signal: null, timedOut: false, ms: 0, lines: 0 };
      emit({ t: "done", ...d });
      return resolve(d);
    }
    const kill = () => child.kill("SIGKILL");
    const pipe = (src: NodeJS.ReadableStream, t: "out" | "err") => {
      let buf = "";
      const line = (l: string) => {
        lines++;
        if (lines <= o.maxLines) emit({ t, line: l });
        else if (lines === o.maxLines + 1) emit({ t: "info", line: `output truncated after ${o.maxLines.toLocaleString("en")} lines` });
      };
      src.on("data", (b: Buffer) => {
        buf += b.toString();
        let i;
        while ((i = buf.indexOf("\n")) >= 0) {
          line(buf.slice(0, i));
          buf = buf.slice(i + 1);
        }
      });
      return new Promise<void>((r) => src.on("end", () => (buf && line(buf), r())));
    };
    const ends = Promise.all([pipe(child.stdout!, "out"), pipe(child.stderr!, "err")]);
    const timer = setTimeout(() => ((timedOut = true), kill()), o.timeoutMs);
    signal?.addEventListener("abort", kill);
    child.on("error", (e) => emit({ t: "err", line: String(e) }));
    child.on("close", async (code, sig) => {
      clearTimeout(timer);
      signal?.removeEventListener("abort", kill);
      await ends;
      const d = { code, signal: sig, timedOut, ms: Date.now() - t0, lines };
      emit({ t: "done", ...d });
      resolve(d);
    });
    child.stdin!.on("error", () => {});
    child.stdin!.end(o.input ?? "");
  });
}
