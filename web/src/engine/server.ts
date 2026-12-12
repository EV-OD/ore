/**
 * Ore engine service: runs website jobs (orec, oredb) on this machine.
 *
 *   GET  /info   {host, targets, defaultTarget, sandbox}
 *   POST /job    a Job (core.ts) as JSON -> newline-delimited JSON events,
 *                the last one {"t":"done",...}. Closing the connection kills
 *                the process.
 *   PUT  /captures   the full list of change captures to run (capture.ts) -> their status
 *   GET  /captures   their status
 *
 * Every request needs `Authorization: Bearer $ENGINE_TOKEN`. Listen on a
 * private address only (ENGINE_LISTEN=10.99.0.1:7700).
 *
 * Build: pnpm engine:build  ->  dist/engine.mjs (no dependencies, Node 18+)
 */
import http from "node:http";
import { timingSafeEqual } from "node:crypto";
import { engineInfo, runJob, type Job } from "./core";
import { captureStatus, setCaptures, type CaptureSpec } from "./capture";

const token = process.env.ENGINE_TOKEN ?? "";
if (token.length < 32) {
  console.error("ENGINE_TOKEN must be set (32+ characters)");
  process.exit(1);
}
const [host, port] = (process.env.ENGINE_LISTEN ?? "127.0.0.1:7700").split(":");
const MAX_BODY = 64 << 20;

function authorized(req: http.IncomingMessage) {
  const got = Buffer.from(req.headers.authorization ?? "");
  const want = Buffer.from(`Bearer ${token}`);
  return got.length === want.length && timingSafeEqual(got, want);
}

function body(req: http.IncomingMessage): Promise<string> {
  return new Promise((resolve, reject) => {
    const parts: Buffer[] = [];
    let n = 0;
    req.on("data", (b: Buffer) => {
      n += b.length;
      if (n > MAX_BODY) {
        reject(new Error("request too large"));
        req.destroy();
      } else parts.push(b);
    });
    req.on("end", () => resolve(Buffer.concat(parts).toString()));
    req.on("error", reject);
  });
}

const server = http.createServer(async (req, res) => {
  const json = (status: number, v: unknown) => {
    res.writeHead(status, { "Content-Type": "application/json" });
    res.end(JSON.stringify(v));
  };
  if (!authorized(req)) return json(401, { error: "unauthorized" });
  if (req.method === "GET" && req.url === "/info") return json(200, engineInfo());
  if (req.url === "/captures") {
    if (req.method === "GET") return json(200, captureStatus());
    if (req.method === "PUT") {
      try {
        return json(200, setCaptures(JSON.parse(await body(req)) as CaptureSpec[]));
      } catch (e) {
        return json(400, { error: (e as Error).message });
      }
    }
  }
  if (req.method !== "POST" || req.url !== "/job") return json(404, { error: "not found" });

  let job: Job;
  try {
    job = JSON.parse(await body(req));
  } catch (e) {
    return json(400, { error: (e as Error).message });
  }
  const ac = new AbortController();
  res.on("close", () => ac.abort());
  res.writeHead(200, { "Content-Type": "application/x-ndjson", "Cache-Control": "no-cache" });
  const t0 = Date.now();
  try {
    const d = await runJob(job, (e) => res.write(JSON.stringify(e) + "\n"), ac.signal);
    console.log(`${new Date().toISOString()} ${job.tool} ${job.args[0] ?? ""} ${job.args[1] ?? ""} code=${d.code} ${d.ms}ms`);
  } catch (e) {
    res.write(JSON.stringify({ t: "err", line: (e as Error).message }) + "\n");
    res.write(JSON.stringify({ t: "done", code: 1, signal: null, timedOut: false, ms: Date.now() - t0, lines: 0 }) + "\n");
  }
  res.end();
});
server.requestTimeout = 0; // streams (wal-dump, mirror) last up to 15 minutes
server.listen(Number(port), host, () => console.log(`ore engine on ${host}:${port}, ${JSON.stringify(engineInfo())}`));
