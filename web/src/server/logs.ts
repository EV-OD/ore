import "server-only";
import { record } from "./activity";
import { jobToEnd } from "./engine";

export type LogRow = { time: number; labels: Record<string, string>; msg: string; fields: Record<string, string | number | boolean> };
export type ScanStats = {
  matched: number; seconds: number; parts: number; parts_skipped: number; blocks: number;
  blocks_skipped_time: number; blocks_skipped_stream: number; blocks_skipped_bloom: number; rows_read: number; bytes_read: number;
};

const kv = /^[^=\s]+=.+$/;

export async function searchLogs(
  orgId: string,
  userId: string,
  q: { since?: string; from?: string; to?: string; labels: string[]; words: string[]; fields: string[]; limit: number },
) {
  const args = ["store", "scan", "--json", "--limit", String(Math.max(1, Math.min(q.limit || 200, 5000)))];
  if (q.since) {
    if (!/^\d+(ms|s|m|h|d|w)$/.test(q.since)) throw new Error("since looks like 15m, 1h or 7d");
    args.push("--since", q.since);
  }
  for (const [k, v] of [["--from", q.from], ["--to", q.to]] as const) if (v) {
    if (!/^\d+$/.test(v)) throw new Error(`${k} takes nanoseconds`);
    args.push(k, v);
  }
  for (const l of q.labels) { if (!kv.test(l)) throw new Error(`label filters look like service=api (got ${l})`); args.push("--label", l); }
  for (const f of q.fields) { if (!kv.test(f)) throw new Error(`field filters look like status=500 (got ${f})`); args.push("--field", f); }
  for (const w of q.words) { if (!w.trim()) continue; args.push("--word", w.trim()); }
  const out = await jobToEnd({ tool: "oredb", args: [...args, "--dir", "{store}"], store: orgId, timeoutMs: 60_000, maxLines: 1_000_000 });
  if (out.code !== 0) throw new Error(out.stderr.trim() || "search failed");
  const rows: LogRow[] = [];
  let stats: ScanStats | null = null;
  for (const line of out.stdout.split("\n")) {
    if (!line) continue;
    const j = JSON.parse(line);
    if (j.stats) stats = j.stats;
    else rows.push(j);
  }
  rows.sort((a, b) => b.time - a.time);
  const text = ["search", q.since && `since ${q.since}`, ...q.labels, ...q.fields, ...q.words.map((w) => `"${w}"`)].filter(Boolean).join(" ");
  void record({ organizationId: orgId, userId, kind: "logs", text, ok: true, rows: stats?.matched ?? rows.length, ms: out.ms });
  return { rows, stats };
}

export async function storeStats(orgId: string) {
  const out = await jobToEnd({ tool: "oredb", args: ["store", "stats", "--json", "--dir", "{store}"], store: orgId, timeoutMs: 30_000 });
  if (out.code !== 0) throw new Error(out.stderr.trim());
  return JSON.parse(out.stdout) as {
    parts: number; rows_in_parts: number; memtable_rows: number; streams: number; part_bytes: number; bloom_bytes: number; min_time: number | null; max_time: number | null;
  };
}

export async function ingestLines(orgId: string, body: string) {
  const out = await jobToEnd({ tool: "oredb", args: ["store", "ingest", "--dir", "{store}"], store: orgId, input: body, timeoutMs: 120_000 });
  if (out.code !== 0) throw new Error(out.stderr.replace(/^oredb: /, "").trim());
  return JSON.parse(out.stdout) as { ingested: number };
}

export async function retain(orgId: string, days: number) {
  // drops whole parts whose newest event is older than the window
  const out = await jobToEnd({ tool: "oredb", args: ["store", "retain", "--dir", "{store}", "--older-than", `${Math.max(1, Math.floor(days))}d`], store: orgId, timeoutMs: 600_000 });
  if (out.code !== 0) throw new Error(out.stderr.trim());
  return JSON.parse(out.stdout) as { parts_dropped: number };
}
