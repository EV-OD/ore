import "server-only";
import { spawn, type ChildProcess } from "node:child_process";
import path from "node:path";
import { mkdir } from "node:fs/promises";

export const ORE_HOME = process.env.ORE_HOME ?? path.resolve(process.cwd(), "..");
export const HUB_DATA = process.env.HUB_DATA ?? path.resolve(process.cwd(), ".data");
export const OREDB_BIN = process.env.OREDB_BIN ?? path.join(ORE_HOME, "oredb/target/release/oredb");
export const OREC_BIN = process.env.OREC_BIN ?? path.join(ORE_HOME, "target/release/orec");

export async function orgDir(orgId: string, sub: string) {
  if (!/^[A-Za-z0-9_-]+$/.test(orgId)) throw new Error("bad organization id");
  const d = path.join(HUB_DATA, "orgs", orgId, sub);
  await mkdir(d, { recursive: true });
  return d;
}

/** Environment for child processes: nothing from the web server's own secrets. */
export function cleanEnv(extra: Record<string, string> = {}) {
  const keep = ["PATH", "HOME", "LANG", "LC_ALL", "TMPDIR", "USER"];
  const env: Record<string, string> = {};
  for (const k of keep) if (process.env[k]) env[k] = process.env[k]!;
  env.ORE_HOME = ORE_HOME;
  return { ...env, ...extra };
}

export type Done = { code: number | null; signal: string | null; timedOut: boolean; ms: number };

/** Run a program to completion and collect its output. */
export function runToEnd(
  cmd: string,
  args: string[],
  opts: { env?: Record<string, string>; input?: string; timeoutMs?: number; cwd?: string; maxBytes?: number } = {},
): Promise<Done & { stdout: string; stderr: string }> {
  return new Promise((resolve, reject) => {
    const t0 = Date.now();
    const p = spawn(cmd, args, { env: (opts.env ?? cleanEnv()) as NodeJS.ProcessEnv, cwd: opts.cwd, stdio: ["pipe", "pipe", "pipe"] });
    const max = opts.maxBytes ?? 20 << 20;
    let out = "";
    let err = "";
    let timedOut = false;
    p.stdout.on("data", (b: Buffer) => {
      if (out.length < max) out += b.toString();
    });
    p.stderr.on("data", (b: Buffer) => {
      if (err.length < 1 << 20) err += b.toString();
    });
    const timer = setTimeout(() => {
      timedOut = true;
      p.kill("SIGKILL");
    }, opts.timeoutMs ?? 30_000);
    p.on("error", (e) => {
      clearTimeout(timer);
      reject(e);
    });
    p.on("close", (code, signal) => {
      clearTimeout(timer);
      resolve({ code, signal, timedOut, ms: Date.now() - t0, stdout: out, stderr: err });
    });
    p.stdin.end(opts.input ?? "");
  });
}

/**
 * Run a program and stream its output as Server-Sent Events:
 *   event: out | err  (data: one line)
 *   event: done       (data: JSON {code, signal, timedOut, ms})
 * The process is killed when the browser disconnects or the time limit passes.
 */
export function sseProcess(
  request: Request,
  cmd: string,
  args: string[],
  opts: { env?: Record<string, string>; cwd?: string; timeoutMs: number; input?: string; onDone?: (d: Done, lines: number) => void; prelude?: string[] },
): Response {
  const enc = new TextEncoder();
  let child: ChildProcess | undefined;
  const stream = new ReadableStream({
    start(controller) {
      const send = (event: string, data: string) => {
        try {
          controller.enqueue(enc.encode(`event: ${event}\n` + data.split("\n").map((l) => `data: ${l}`).join("\n") + "\n\n"));
        } catch {
          /* closed */
        }
      };
      for (const l of opts.prelude ?? []) send("info", l);
      const t0 = Date.now();
      let lines = 0;
      let timedOut = false;
      child = spawn(cmd, args, { env: (opts.env ?? cleanEnv()) as NodeJS.ProcessEnv, cwd: opts.cwd, stdio: ["pipe", "pipe", "pipe"] });
      const pipe = (src: NodeJS.ReadableStream, ev: string) => {
        let buf = "";
        src.on("data", (b: Buffer) => {
          buf += b.toString();
          let i;
          while ((i = buf.indexOf("\n")) >= 0) {
            lines++;
            if (lines <= 20_000) send(ev, buf.slice(0, i));
            else if (lines === 20_001) send("info", "output truncated after 20,000 lines");
            buf = buf.slice(i + 1);
          }
        });
        src.on("end", () => buf && send(ev, buf));
      };
      pipe(child.stdout!, "out");
      pipe(child.stderr!, "err");
      const timer = setTimeout(() => {
        timedOut = true;
        child?.kill("SIGKILL");
      }, opts.timeoutMs);
      child.on("error", (e) => send("err", String(e)));
      child.on("close", (code, signal) => {
        clearTimeout(timer);
        const d = { code, signal, timedOut, ms: Date.now() - t0 };
        opts.onDone?.(d, lines);
        send("done", JSON.stringify(d));
        try {
          controller.close();
        } catch {}
      });
      child.stdin!.end(opts.input ?? "");
      request.signal.addEventListener("abort", () => child?.kill("SIGKILL"));
    },
    cancel() {
      child?.kill("SIGKILL");
    },
  });
  return new Response(stream, {
    headers: { "Content-Type": "text/event-stream; charset=utf-8", "Cache-Control": "no-cache, no-transform", "X-Accel-Buffering": "no" },
  });
}

/** One store per organization; oredb allows one process per store at a time, so calls queue. */
const queues = new Map<string, Promise<unknown>>();
export function withStore<T>(orgId: string, f: (dir: string) => Promise<T>): Promise<T> {
  const prev = queues.get(orgId) ?? Promise.resolve();
  const next = prev.catch(() => {}).then(async () => f(await orgDir(orgId, "logs")));
  queues.set(orgId, next);
  return next;
}
