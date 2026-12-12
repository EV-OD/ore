import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useRouter, useSearchParams } from "@/lib/next";
import { Bookmark, ChevronRight, Search, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { useAction } from "@/components/app/kit";
import { call } from "@/lib/api";
import { bytes, nsTime, num } from "@/lib/format";

export type LogRow = { time: number; labels: Record<string, string>; msg: string; fields: Record<string, string | number | boolean> };
export type ScanStats = {
  matched: number; seconds: number; parts: number; parts_skipped: number; blocks: number;
  blocks_skipped_time: number; blocks_skipped_stream: number; blocks_skipped_bloom: number; rows_read: number; bytes_read: number;
};
export type SavedQuery = { q: string; since: string };

const RANGES = ["15m", "1h", "6h", "24h", "7d", "30d", "all"];

/** `{service=api}` is a label, `status=500` a field, anything else a word */
export function parseQuery(q: string) {
  const labels: string[] = [];
  const fields: string[] = [];
  const words: string[] = [];
  for (const m of q.matchAll(/\{([^}]*)\}|"([^"]*)"|(\S+)/g)) {
    if (m[1] !== undefined) m[1].split(",").map((s) => s.trim().replace(/"/g, "")).filter(Boolean).forEach((l) => labels.push(l));
    else if (m[2] !== undefined) m[2].split(/\s+/).filter(Boolean).forEach((w) => words.push(w));
    else if (/^[^=\s]+=.+$/.test(m[3])) fields.push(m[3]);
    else words.push(m[3]);
  }
  return { labels, fields, words };
}

type Result = { rows: LogRow[]; stats: ScanStats | null } | { error: string };

export function LogSearch({ slug, saved }: { slug: string; saved: { id: string; name: string; query: SavedQuery }[] }) {
  const router = useRouter();
  const sp = useSearchParams();
  const [q, setQ] = useState(sp.get("q") ?? "");
  const [since, setSince] = useState(sp.get("since") ?? "1h");
  const [res, setRes] = useState<Result | null>(null);
  const [busy, setBusy] = useState(false);
  const [open, setOpen] = useState<number | null>(null);
  const { run } = useAction();
  // the search in flight: a new search aborts it, and the server kills the abandoned job
  const inflight = useRef<AbortController | null>(null);
  useEffect(() => () => inflight.current?.abort(), []);

  const search = useCallback(
    async (query: string, range: string) => {
      setBusy(true);
      setOpen(null);
      const p = parseQuery(query);
      const params = new URLSearchParams({ limit: "500" });
      if (range !== "all") params.set("since", range);
      p.labels.forEach((l) => params.append("label", l));
      p.fields.forEach((f) => params.append("field", f));
      p.words.forEach((w) => params.append("word", w));
      inflight.current?.abort();
      const ac = new AbortController();
      inflight.current = ac;
      router.replace(`${location.pathname}?${new URLSearchParams({ q: query, since: range })}`);
      let r: Result;
      try {
        const x = await fetch(`/api/o/${slug}/logs?${params}`, { signal: ac.signal, credentials: "same-origin" });
        const body = await x.json().catch(() => ({ error: x.statusText }));
        r = x.ok ? body : { error: String(body?.error ?? x.statusText) };
      } catch (e) {
        if (ac.signal.aborted) return;
        r = { error: String(e) };
      }
      if (ac.signal.aborted) return;
      inflight.current = null;
      setRes(r);
      setBusy(false);
    },
    [slug, router],
  );

  // first search once the page is up (deferred so it isn't a setState inside the effect)
  useEffect(() => {
    const t = setTimeout(() => void search(q, since), 0);
    return () => clearTimeout(t);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const parsed = useMemo(() => parseQuery(q), [q]);
  const rows = res && "rows" in res ? res.rows : [];
  const stats = res && "stats" in res ? res.stats : null;

  return (
    <div className="flex flex-1 flex-col">
      <form
        className="space-y-2 border-b px-4 py-3 md:px-6"
        onSubmit={(e) => {
          e.preventDefault();
          void search(q, since);
        }}
      >
        <div className="flex flex-wrap gap-2">
          <div className="relative min-w-64 flex-1">
            <Search className="pointer-events-none absolute top-1/2 left-2.5 size-4 -translate-y-1/2 text-muted-foreground" />
            <Input
              value={q}
              onChange={(e) => setQ(e.target.value)}
              className="h-9 pl-8 font-mono"
              placeholder='{service=api} status=500 timeout'
              aria-label="Search"
              spellCheck={false}
            />
          </div>
          <div className="flex rounded-lg border p-0.5" role="group" aria-label="Time range">
            {RANGES.map((r) => (
              <button
                key={r}
                type="button"
                onClick={() => {
                  setSince(r);
                  void search(q, r);
                }}
                className={`rounded-md px-2.5 text-sm ${since === r ? "bg-primary text-primary-foreground" : "text-muted-foreground hover:text-foreground"}`}
              >
                {r}
              </button>
            ))}
          </div>
          <Button type="submit" className="h-9" disabled={busy}>
            {busy ? "Searching…" : "Search"}
          </Button>
          <Button
            type="button"
            variant="outline"
            className="h-9"
            onClick={() => {
              const name = prompt("Name this search");
              if (name) run(() => call("POST", `/o/${slug}/logs/searches`, { name, query: { q, since } }), "Search saved");
            }}
          >
            <Bookmark /> Save
          </Button>
        </div>
        <p className="text-xs text-muted-foreground">
          <Token kind="label">{"{key=value}"}</Token> matches a stream label, <Token kind="field">key=value</Token> a field, and other words must all appear in the
          message.
          {(parsed.labels.length > 0 || parsed.fields.length > 0 || parsed.words.length > 0) && (
            <span className="ml-2">
              Now: {parsed.labels.map((l) => <Token key={l} kind="label">{l}</Token>)}
              {parsed.fields.map((f) => <Token key={f} kind="field">{f}</Token>)}
              {parsed.words.map((w) => <Token key={w} kind="word">{w}</Token>)}
            </span>
          )}
        </p>
        {saved.length > 0 && (
          <div className="flex flex-wrap gap-1.5 pt-1">
            {saved.map((s) => (
              <span key={s.id} className="inline-flex items-center rounded-md border bg-card text-xs">
                <button
                  type="button"
                  className="px-2 py-1 hover:text-primary"
                  onClick={() => {
                    setQ(s.query.q);
                    setSince(s.query.since);
                    void search(s.query.q, s.query.since);
                  }}
                >
                  {s.name}
                </button>
                <button type="button" aria-label={`Delete ${s.name}`} className="border-l px-1.5 py-1 text-muted-foreground hover:text-destructive" onClick={() => run(() => call("DELETE", `/o/${slug}/logs/searches/${s.id}`))}>
                  <X className="size-3" />
                </button>
              </span>
            ))}
          </div>
        )}
      </form>

      {stats && <Assay stats={stats} shown={rows.length} />}
      {res && "error" in res && <p className="m-6 rounded-md bg-destructive/10 p-3 text-sm text-destructive">{res.error}</p>}

      <div className="flex-1">
        {res && "rows" in res && rows.length === 0 && (
          <div className="px-6 py-16 text-center text-sm text-muted-foreground">
            No events match. Try a longer time range, or remove a filter.
          </div>
        )}
        <ol className="font-mono text-xs">
          {rows.map((r, i) => {
            const level = String(r.fields.level ?? "");
            return (
              <li key={i} className="border-b">
                <button
                  className="flex w-full items-baseline gap-3 px-4 py-1.5 text-left hover:bg-accent/40 md:px-6"
                  onClick={() => setOpen(open === i ? null : i)}
                  aria-expanded={open === i}
                >
                  <ChevronRight className={`size-3 shrink-0 self-center text-muted-foreground transition-transform ${open === i ? "rotate-90" : ""}`} />
                  <time className="shrink-0 text-muted-foreground tabular-nums">{nsTime(r.time)}</time>
                  <span className={`w-10 shrink-0 ${level === "error" ? "text-destructive" : level === "warn" ? "text-pyrite" : "text-muted-foreground"}`}>{level}</span>
                  <span className="shrink-0 text-primary">{Object.values(r.labels).slice(0, 2).join("/")}</span>
                  <span className="min-w-0 truncate">{r.msg}</span>
                </button>
                {open === i && (
                  <dl className="grid grid-cols-[max-content_1fr] gap-x-6 gap-y-1 bg-muted/40 px-12 py-3">
                    {Object.entries(r.labels).map(([k, v]) => (
                      <Row key={`l${k}`} k={k} v={v} kind="label" onAdd={() => setQ(`${q} {${k}=${v}}`.trim())} />
                    ))}
                    {Object.entries(r.fields).map(([k, v]) => (
                      <Row key={`f${k}`} k={k} v={String(v)} kind="field" onAdd={() => setQ(`${q} ${k}=${v}`.trim())} />
                    ))}
                    <dt className="text-muted-foreground">message</dt>
                    <dd className="whitespace-pre-wrap break-all">{r.msg}</dd>
                  </dl>
                )}
              </li>
            );
          })}
        </ol>
      </div>
    </div>
  );
}

function Row({ k, v, kind, onAdd }: { k: string; v: string; kind: "label" | "field"; onAdd: () => void }) {
  return (
    <>
      <dt className={kind === "label" ? "text-primary" : "text-muted-foreground"}>{k}</dt>
      <dd className="group flex items-center gap-2 break-all">
        {v}
        <button onClick={onAdd} className="text-muted-foreground opacity-0 group-hover:opacity-100 focus:opacity-100 hover:text-primary" title="Add to the search">
          + filter
        </button>
      </dd>
    </>
  );
}

function Token({ kind, children }: { kind: "label" | "field" | "word"; children: React.ReactNode }) {
  const c = kind === "label" ? "bg-accent text-accent-foreground" : kind === "field" ? "bg-secondary" : "bg-muted";
  return <code className={`mx-0.5 rounded px-1 py-px font-mono ${c}`}>{children}</code>;
}

/**
 * The assay: how much of the store the search had to read. One bar per
 * reason a block was skipped, against all blocks.
 */
function Assay({ stats, shown }: { stats: ScanStats; shown: number }) {
  const total = Math.max(stats.blocks, 1);
  const read = stats.blocks - stats.blocks_skipped_time - stats.blocks_skipped_stream - stats.blocks_skipped_bloom;
  const segs = [
    { n: stats.blocks_skipped_time, label: "outside the time range", c: "bg-chart-3/60" },
    { n: stats.blocks_skipped_stream, label: "no matching stream", c: "bg-chart-5/60" },
    { n: stats.blocks_skipped_bloom, label: "bloom filter: word or value absent", c: "bg-chart-2/70" },
    { n: read, label: "read and decoded", c: "bg-primary" },
  ];
  return (
    <section className="border-b px-4 py-3 md:px-6" aria-label="Search statistics">
      <div className="flex flex-wrap items-baseline gap-x-6 gap-y-1 text-sm">
        <span>
          <strong className="tabular-nums">{num(stats.matched)}</strong> matching events
          {stats.matched > shown && <span className="text-muted-foreground">, newest {num(shown)} shown</span>}
        </span>
        <span className="text-muted-foreground">
          read {num(stats.rows_read)} rows ({bytes(stats.bytes_read)} compressed) in {(stats.seconds * 1000).toFixed(0)} ms
          {stats.parts_skipped > 0 && `, ${stats.parts_skipped} of ${stats.parts} parts skipped`}
        </span>
      </div>
      {stats.blocks > 0 && (
        <>
          <div className="mt-2 flex h-2 overflow-hidden rounded-full bg-muted" role="img" aria-label={segs.map((s) => `${s.n} blocks ${s.label}`).join(", ")}>
            {segs.map((s) => s.n > 0 && <div key={s.label} className={s.c} style={{ width: `${(s.n / total) * 100}%` }} />)}
          </div>
          <ul className="mt-1.5 flex flex-wrap gap-x-4 text-xs text-muted-foreground">
            {segs.map((s) => s.n > 0 && (
              <li key={s.label} className="flex items-center gap-1.5">
                <span className={`size-2 rounded-sm ${s.c}`} /> {s.n} block{s.n === 1 ? "" : "s"} {s.label}
              </li>
            ))}
          </ul>
        </>
      )}
    </section>
  );
}
