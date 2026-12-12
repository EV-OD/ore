import { useCallback, useEffect, useRef, useState } from "react";
import { Play, Square, Eraser } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { ResizableHandle, ResizablePanel, ResizablePanelGroup } from "@/components/ui/resizable";
import { selectClass } from "@/components/app/kit";
import { cn } from "@/lib/utils";
import { CodeEditor } from "@/components/editor/monaco";
import { HELP, cell, metaCommand, psqlTable, runSql, type SqlResponse, type SqlResult } from "./sql";

export type Conn = { id: string; name: string; database: string; env: string; replication: boolean; readOnly: boolean };
export type Can = { write: boolean; wal: boolean; mirror: boolean; explain: boolean };
type Line = { kind: "in" | "out" | "err" | "info"; text: string };

export function Console({ slug, connections, initial, can }: { slug: string; connections: Conn[]; initial?: string; can: Can }) {
  const [connId, setConnId] = useState(connections.find((c) => c.id === initial)?.id ?? connections[0].id);
  const conn = connections.find((c) => c.id === connId)!;
  const envs = [...new Set(connections.map((c) => c.env))];
  return (
    <Tabs defaultValue="terminal" className="flex min-h-0 flex-1 flex-col gap-0">
      <div className="flex flex-wrap items-center gap-3 border-b px-4 py-2 md:px-6">
        <label className="flex items-center gap-2 text-sm">
          <span className="text-muted-foreground">Connection</span>
          <select className={cn(selectClass, "w-64")} value={connId} onChange={(e) => setConnId(e.target.value)}>
            {envs.map((env) => (
              <optgroup key={env} label={env}>
                {connections.filter((c) => c.env === env).map((c) => (
                  <option key={c.id} value={c.id}>{c.name} ({c.database})</option>
                ))}
              </optgroup>
            ))}
          </select>
        </label>
        <span className="text-xs text-muted-foreground">
          {conn.readOnly || !can.write ? "read-only session" : "read-write session"}
          {conn.replication ? ", replication allowed" : ""}
        </span>
        <TabsList className="ml-auto">
          <TabsTrigger value="terminal">Terminal</TabsTrigger>
          <TabsTrigger value="editor">SQL editor</TabsTrigger>
        </TabsList>
      </div>
      <TabsContent value="terminal" className="min-h-0 flex-1">
        <Terminal key={connId} slug={slug} conn={conn} can={can} />
      </TabsContent>
      <TabsContent value="editor" className="min-h-0 flex-1">
        <SqlEditor slug={slug} conn={conn} />
      </TabsContent>
    </Tabs>
  );
}

// ------------------------------------------------------------------ terminal

function parseOredb(line: string): { url?: string; error?: string; explain?: string } {
  const words = line.trim().split(/\s+/).slice(1);
  const sub = words.shift();
  const flags = new Map<string, string>();
  const rest: string[] = [];
  for (let i = 0; i < words.length; i++) {
    if (words[i].startsWith("--")) flags.set(words[i].slice(2), words[++i] ?? "");
    else rest.push(words[i]);
  }
  if (sub === "explain") return { explain: line.trim().replace(/^oredb\s+explain\s+/, "") };
  if (sub === "wal-dump" || sub === "mirror") {
    const q = new URLSearchParams({ cmd: sub });
    for (const k of ["limit", "start", "seconds"]) if (flags.get(k)) q.set(k, flags.get(k)!);
    if (sub === "mirror") {
      if (!rest.length) return { error: "name the tables: oredb mirror public.orders" };
      rest.forEach((t) => q.append("table", t));
    }
    return { url: q.toString() };
  }
  return { error: `unknown oredb command ${sub ?? ""}; try oredb wal-dump, oredb mirror or oredb explain` };
}

function Terminal({ slug, conn, can }: { slug: string; conn: Conn; can: Can }) {
  const [lines, setLines] = useState<Line[]>([
    { kind: "info", text: `Connected to ${conn.name} (database ${conn.database}) through Ore Hub. Type \\? for help.` },
  ]);
  const [input, setInput] = useState("");
  const [buffer, setBuffer] = useState("");
  const [busy, setBusy] = useState(false);
  const history = useRef<string[]>([]);
  const hpos = useRef(-1);
  const es = useRef<EventSource | null>(null);
  const out = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLTextAreaElement>(null);
  const push = useCallback((...l: Line[]) => setLines((x) => [...x, ...l].slice(-5000)), []);

  useEffect(() => {
    out.current?.scrollTo({ top: out.current.scrollHeight });
  }, [lines]);
  useEffect(() => () => es.current?.close(), []);

  const stop = () => {
    if (es.current) {
      es.current.close();
      es.current = null;
      push({ kind: "info", text: "stopped" });
      setBusy(false);
    }
  };

  async function sql(text: string) {
    setBusy(true);
    const r: SqlResponse = await runSql(slug, conn.id, text).catch((e) => ({ error: String(e) }));
    setBusy(false);
    if ("error" in r) {
      push({ kind: "err", text: `ERROR:  ${r.error}${r.hint ? `\nHINT:  ${r.hint}` : ""}` });
      return;
    }
    for (const res of r.results) push({ kind: "out", text: psqlTable(res) });
    push({ kind: "info", text: `Time: ${r.ms} ms` });
  }

  async function exec(raw: string) {
    const text = raw.trim();
    if (!text) return;
    history.current = [text, ...history.current.filter((h) => h !== text)].slice(0, 200);
    hpos.current = -1;
    push({ kind: "in", text: raw });
    if (text === "clear") return setLines([]);
    if (text.startsWith("oredb")) {
      const p = parseOredb(text);
      if (p.error) return push({ kind: "err", text: p.error });
      if (p.explain !== undefined) {
        if (!can.explain) return push({ kind: "err", text: "You need the logs:read permission." });
        const r = await fetch(`/api/o/${slug}/oredb?${new URLSearchParams({ cmd: "explain", q: p.explain })}`).then((x) => x.json());
        return push(r.error ? { kind: "err", text: r.error } : { kind: "out", text: r.plan.trimEnd() });
      }
      if (/wal-dump/.test(text) && !can.wal) return push({ kind: "err", text: "You need the oredb:wal permission." });
      if (/mirror/.test(text) && !can.mirror) return push({ kind: "err", text: "You need the oredb:mirror permission." });
      setBusy(true);
      const source = new EventSource(`/api/o/${slug}/oredb?${p.url}&connection=${conn.id}`);
      es.current = source;
      let opened = false;
      source.addEventListener("out", (e) => push({ kind: "out", text: (e as MessageEvent).data }));
      source.addEventListener("err", (e) => push({ kind: "err", text: (e as MessageEvent).data }));
      source.addEventListener("info", (e) => {
        opened = true;
        push({ kind: "info", text: (e as MessageEvent).data });
      });
      source.addEventListener("done", (e) => {
        const d = JSON.parse((e as MessageEvent).data);
        push({ kind: "info", text: d.timedOut ? `time limit reached after ${(d.ms / 1000).toFixed(0)} s` : `exited with code ${d.code} after ${(d.ms / 1000).toFixed(1)} s` });
        source.close();
        es.current = null;
        setBusy(false);
      });
      source.onerror = async () => {
        if (!opened) {
          // the route answered with JSON (permission or validation error)
          const r = await fetch(`/api/o/${slug}/oredb?${p.url}&connection=${conn.id}&seconds=1`).then((x) => x.json()).catch(() => null);
          push({ kind: "err", text: r?.error ?? "could not start oredb" });
        }
        source.close();
        es.current = null;
        setBusy(false);
      };
      return;
    }
    const meta = metaCommand(text);
    if (meta?.text) return push({ kind: "out", text: meta.text });
    await sql(meta?.sql ?? text);
  }

  return (
    <div className="flex h-full flex-col bg-code font-mono text-[13px] text-code-foreground [font-variant-ligatures:none]" onClick={() => inputRef.current?.focus()}>
      <div ref={out} className="min-h-0 flex-1 overflow-auto px-4 py-3 md:px-6" role="log" aria-live="polite">
        {lines.map((l, i) => (
          <pre
            key={i}
            className={`whitespace-pre-wrap break-words ${l.kind === "err" ? "text-[#f08a73]" : l.kind === "info" ? "text-white/45" : l.kind === "in" ? "text-[#7fd6b7]" : ""}`}
          >
            {l.kind === "in" ? `${conn.database}=> ${l.text}` : l.text}
          </pre>
        ))}
      </div>
      <div className="flex items-start gap-2 border-t border-white/10 px-4 py-2 md:px-6">
        <span className="select-none pt-0.5 text-[#7fd6b7]">{conn.database}{buffer ? "->" : "=>"}</span>
        <textarea
          ref={inputRef}
          value={input}
          rows={Math.min(8, input.split("\n").length)}
          autoFocus
          spellCheck={false}
          aria-label="Command"
          className="min-w-0 flex-1 resize-none bg-transparent outline-none placeholder:text-white/30"
          placeholder={busy ? "running… Ctrl+C stops it" : "select now();   \\dt   oredb wal-dump --limit 20"}
          onChange={(e) => setInput(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "c" && e.ctrlKey) {
              if (busy) {
                e.preventDefault();
                stop();
              } else if (!input) {
                setBuffer("");
              }
              return;
            }
            if (e.key === "Enter" && !e.shiftKey) {
              e.preventDefault();
              const t = (buffer ? buffer + "\n" : "") + input;
              const trimmed = t.trim();
              // SQL runs at ";", commands run at once
              if (!trimmed || trimmed.endsWith(";") || /^(\\|oredb\b|clear$|help$)/.test(trimmed)) {
                setBuffer("");
                setInput("");
                void exec(t);
              } else {
                setBuffer(t);
                push({ kind: "in", text: input });
                setInput("");
              }
              return;
            }
            if ((e.key === "ArrowUp" || e.key === "ArrowDown") && !input.includes("\n")) {
              e.preventDefault();
              const h = history.current;
              hpos.current = Math.max(-1, Math.min(h.length - 1, hpos.current + (e.key === "ArrowUp" ? 1 : -1)));
              setInput(hpos.current < 0 ? "" : h[hpos.current]);
            }
          }}
        />
        {busy && (
          <Button size="xs" variant="secondary" onClick={stop}>
            <Square /> Stop
          </Button>
        )}
      </div>
    </div>
  );
}

// ------------------------------------------------------------------ editor

function SqlEditor({ slug, conn }: { slug: string; conn: Conn }) {
  const [sql, setSql] = useState("select now(), current_user, version();\n");
  const [res, setRes] = useState<SqlResponse | null>(null);
  const [busy, setBusy] = useState(false);
  const [active, setActive] = useState(0);
  const run = useCallback(
    async (text: string) => {
      setBusy(true);
      const r = await runSql(slug, conn.id, text).catch((e) => ({ error: String(e) }) as SqlResponse);
      setRes(r);
      setActive(0);
      setBusy(false);
    },
    [slug, conn.id],
  );
  const runRef = useRef(run);
  useEffect(() => {
    runRef.current = run;
  }, [run]);
  return (
    <ResizablePanelGroup orientation="vertical" className="h-full">
      <ResizablePanel defaultSize="45%" minSize="15%">
        <div className="flex h-full flex-col">
          <div className="flex items-center gap-2 border-b px-4 py-1.5">
            <Button size="sm" onClick={() => run(sql)} disabled={busy}>
              <Play /> Run
            </Button>
            <span className="text-xs text-muted-foreground">⌘/Ctrl+Enter runs the selection or the whole script</span>
            <Button size="sm" variant="ghost" className="ml-auto" onClick={() => setRes(null)}>
              <Eraser /> Clear results
            </Button>
          </div>
          <div className="min-h-0 flex-1">
            <CodeEditor
              path="console.sql"
              language="sql"
              value={sql}
              onChange={(v) => setSql(v)}
              onMount={(editor, monaco) => {
                editor.addCommand(monaco.KeyMod.CtrlCmd | monaco.KeyCode.Enter, () => {
                  const sel = editor.getSelection();
                  const text = sel && !sel.isEmpty() ? editor.getModel()!.getValueInRange(sel) : editor.getValue();
                  void runRef.current(text);
                });
              }}
            />
          </div>
        </div>
      </ResizablePanel>
      <ResizableHandle withHandle />
      <ResizablePanel minSize="15%">
        <div className="flex h-full flex-col">
          {!res ? (
            <p className="p-4 text-sm text-muted-foreground">{busy ? "Running…" : "Results appear here."}</p>
          ) : "error" in res ? (
            <pre className="m-4 whitespace-pre-wrap rounded-md bg-destructive/10 p-3 font-mono text-sm text-destructive">
              {res.error}
              {res.hint ? `\nHint: ${res.hint}` : ""}
            </pre>
          ) : (
            <>
              <div className="flex items-center gap-1 border-b px-4 py-1.5 text-xs text-muted-foreground">
                {res.results.map((r, i) => (
                  <button
                    key={i}
                    onClick={() => setActive(i)}
                    className={`rounded px-2 py-0.5 ${i === active ? "bg-accent text-accent-foreground" : "hover:bg-muted"}`}
                  >
                    {r.command} {r.rowCount ?? ""}
                  </button>
                ))}
                <span className="ml-auto">
                  {res.ms} ms{res.readOnly ? ", read-only" : ""}
                </span>
              </div>
              <Grid r={res.results[active]} />
            </>
          )}
        </div>
      </ResizablePanel>
    </ResizablePanelGroup>
  );
}

function Grid({ r }: { r?: SqlResult }) {
  if (!r) return null;
  if (!r.fields.length) return <p className="p-4 font-mono text-sm">{r.command} {r.rowCount}</p>;
  return (
    <div className="min-h-0 flex-1 overflow-auto">
      <table className="w-max min-w-full border-separate border-spacing-0 font-mono text-xs">
        <thead className="sticky top-0 z-10 bg-muted">
          <tr>
            <th className="border-b border-r px-2 py-1.5 text-right font-normal text-muted-foreground">#</th>
            {r.fields.map((f, i) => (
              <th key={i} className="border-b border-r px-3 py-1.5 text-left font-semibold">{f.name}</th>
            ))}
          </tr>
        </thead>
        <tbody>
          {r.rows.map((row, i) => (
            <tr key={i} className="hover:bg-accent/40">
              <td className="border-b border-r px-2 py-1 text-right text-muted-foreground">{i + 1}</td>
              {row.map((v, j) => (
                <td key={j} className={`max-w-96 truncate border-b border-r px-3 py-1 ${v === null ? "text-muted-foreground italic" : typeof v === "number" ? "text-right tabular-nums" : ""}`} title={cell(v)}>
                  {cell(v)}
                </td>
              ))}
            </tr>
          ))}
        </tbody>
      </table>
      {r.truncated && <p className="p-3 text-xs text-muted-foreground">Showing the first {r.rows.length} rows.</p>}
    </div>
  );
}

export { HELP };
