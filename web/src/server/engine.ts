import "server-only";
import { engineInfo, runJob, type Job, type JobDone, type JobEvent } from "@/engine/core";
import { captureStatus, setCaptures, type CaptureSpec, type CaptureStatus } from "@/engine/capture";

/**
 * The website's door to the Ore engine. With ENGINE_URL set, jobs go to the
 * engine service over the private network; without it they run in this
 * process (development).
 */
const URL_ = process.env.ENGINE_URL;
const TOKEN = process.env.ENGINE_TOKEN ?? "";

export type { Job, JobDone, JobEvent, CaptureSpec, CaptureStatus };

async function remote(job: Job, emit: (e: JobEvent) => void, signal?: AbortSignal): Promise<JobDone> {
  let res: Response;
  try {
    res = await fetch(`${URL_}/job`, {
      method: "POST",
      headers: { Authorization: `Bearer ${TOKEN}`, "Content-Type": "application/json" },
      body: JSON.stringify(job),
      signal,
    });
  } catch (e) {
    if (signal?.aborted) return { code: null, signal: "SIGKILL", timedOut: false, ms: 0, lines: 0 };
    throw new Error(`The Ore engine is not reachable (${(e as Error).message}).`);
  }
  if (!res.ok || !res.body) throw new Error(`The Ore engine refused the job (${res.status}).`);
  const reader = res.body.getReader();
  const dec = new TextDecoder();
  let buf = "";
  let done: JobDone | null = null;
  try {
    for (;;) {
      const { value, done: end } = await reader.read();
      if (end) break;
      buf += dec.decode(value, { stream: true });
      let i;
      while ((i = buf.indexOf("\n")) >= 0) {
        const e = JSON.parse(buf.slice(0, i)) as JobEvent;
        buf = buf.slice(i + 1);
        if (e.t === "done") done = e;
        emit(e);
      }
    }
  } catch (e) {
    if (!signal?.aborted) throw e;
  }
  return done ?? { code: null, signal: "SIGKILL", timedOut: false, ms: 0, lines: 0 };
}

export function job(j: Job, emit: (e: JobEvent) => void, signal?: AbortSignal): Promise<JobDone> {
  return URL_ ? remote(j, emit, signal) : runJob(j, emit, signal);
}

/** Run a job and collect its output. */
export async function jobToEnd(j: Job) {
  let stdout = "";
  let stderr = "";
  const d = await job(j, (e) => {
    if (e.t === "out") stdout += e.line + "\n";
    else if (e.t === "err") stderr += e.line + "\n";
  });
  return { ...d, stdout, stderr };
}

/**
 * Stream a job to the browser as Server-Sent Events:
 *   event: info | out | err   (data: one line)
 *   event: done               (data: JSON {code, signal, timedOut, ms})
 * Closing the page kills the process.
 */
export function sseJob(request: Request, j: Job, opts: { prelude?: string[]; onDone?: (d: JobDone) => void } = {}): Response {
  const enc = new TextEncoder();
  const ac = new AbortController();
  request.signal.addEventListener("abort", () => ac.abort());
  const stream = new ReadableStream({
    async start(controller) {
      const send = (event: string, data: string) => {
        try {
          controller.enqueue(enc.encode(`event: ${event}\n` + data.split("\n").map((l) => `data: ${l}`).join("\n") + "\n\n"));
        } catch {
          /* the browser left */
        }
      };
      for (const l of opts.prelude ?? []) send("info", l);
      try {
        const d = await job(j, (e) => (e.t === "done" ? undefined : send(e.t, e.line)), ac.signal);
        opts.onDone?.(d);
        send("done", JSON.stringify({ code: d.code, signal: d.signal, timedOut: d.timedOut, ms: d.ms }));
      } catch (e) {
        send("err", (e as Error).message);
        send("done", JSON.stringify({ code: 1, signal: null, timedOut: false, ms: 0 }));
      }
      try {
        controller.close();
      } catch {}
    },
    cancel() {
      ac.abort();
    },
  });
  return new Response(stream, {
    headers: { "Content-Type": "text/event-stream; charset=utf-8", "Cache-Control": "no-cache, no-transform", "X-Accel-Buffering": "no" },
  });
}

let infoCache: { at: number; v: ReturnType<typeof engineInfo> } | null = null;
/** What the engine can build: targets for the IDE. */
export async function getEngineInfo(): Promise<ReturnType<typeof engineInfo>> {
  if (!URL_) return engineInfo();
  if (infoCache && Date.now() - infoCache.at < 60_000) return infoCache.v;
  try {
    const r = await fetch(`${URL_}/info`, { headers: { Authorization: `Bearer ${TOKEN}` }, signal: AbortSignal.timeout(3000) });
    const v = await r.json();
    infoCache = { at: Date.now(), v };
    return v;
  } catch {
    return { host: "unreachable", targets: ["x86-linux", "x86", "arm"], defaultTarget: "x86-linux", sandbox: "unavailable" };
  }
}

/** Hand the engine the full list of change captures; returns their status. */
export async function engineSetCaptures(specs: CaptureSpec[]): Promise<CaptureStatus[]> {
  if (!URL_) return setCaptures(specs);
  const r = await fetch(`${URL_}/captures`, {
    method: "PUT",
    headers: { Authorization: `Bearer ${TOKEN}`, "Content-Type": "application/json" },
    body: JSON.stringify(specs),
    signal: AbortSignal.timeout(10_000),
  });
  const v = await r.json();
  if (!r.ok) throw new Error(v.error ?? `The Ore engine refused the captures (${r.status}).`);
  return v;
}

/** Status of the captures the engine runs. */
export async function engineCaptureStatus(): Promise<CaptureStatus[]> {
  if (!URL_) return captureStatus();
  const r = await fetch(`${URL_}/captures`, { headers: { Authorization: `Bearer ${TOKEN}` }, signal: AbortSignal.timeout(5000) });
  if (!r.ok) throw new Error(`The Ore engine is not reachable (${r.status}).`);
  return r.json();
}
