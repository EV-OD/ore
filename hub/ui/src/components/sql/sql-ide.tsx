import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type * as M from "monaco-editor";
import {
  ChevronDown, Gauge, History, ListTree, Lock, MessageSquare, Play, Plus, Redo2, Square, Undo2, Wand2, X, CheckCheck,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { ResizableHandle, ResizablePanel, ResizablePanelGroup } from "@/components/ui/resizable";
import { CodeEditor, type Monaco } from "@/components/editor/monaco";
import { cn } from "@/lib/utils";
import { SqlSession, loadSchema, type RunOutput, type Schema, type SessionInfo, type TxStatus } from "./api";
import { registerSqlCompletion, setCompletionSchema } from "./completion";
import { ResultGrid } from "./grid";
import { PlanView, planOf } from "./plan";
import { SchemaTree } from "./schema-tree";
import { codePointsToIndex, isDml, splitSql, statementAt } from "./split";

export type IdeConn = { id: string; name: string; database: string; readOnly: boolean };

type Tab = { id: string; title: string; sql: string };
type HistoryItem = { sql: string; at: number; ms: number; ok: boolean; conn: string; rows: number };
type Ran = { script: string; base: number; shift: number; tab: string; title: string };
type Pane = { kind: "result"; i: number } | { kind: "plan" } | { kind: "messages" } | { kind: "history" };

const isMac = typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.platform);
const MOD = isMac ? "⌘" : "Ctrl+";

function stored<T>(key: string, fallback: T): T {
  try {
    const v = localStorage.getItem(key);
    return v ? (JSON.parse(v) as T) : fallback;
  } catch {
    return fallback;
  }
}
const store = (key: string, v: unknown) => {
  try {
    localStorage.setItem(key, JSON.stringify(v));
  } catch {
    /* full or blocked: the editor still works */
  }
};
const newTab = (n: number, sql = ""): Tab => ({ id: Math.random().toString(36).slice(2, 10), title: `Query ${n}`, sql });

const WELCOME = `-- ${MOD}Enter runs the statement at the cursor (or the selection).
-- ${MOD}Shift+Enter runs everything; ${MOD}E explains; Shift+Alt+F formats.
select now(), current_user, version();
`;

export function SqlIde({ slug, conn }: { slug: string; conn: IdeConn }) {
  const key = `ore-sql:${slug}`;
  const [tabs, setTabs] = useState<Tab[]>(() => stored(`${key}:tabs`, [{ ...newTab(1), sql: WELCOME }]));
  const [activeId, setActiveId] = useState<string>(() => stored(`${key}:active`, tabs[0].id));
  const tab = tabs.find((t) => t.id === activeId) ?? tabs[0];
  const [maxRows, setMaxRows] = useState<number>(() => stored(`${key}:maxRows`, 2000));
  const [history, setHistory] = useState<HistoryItem[]>(() => stored(`${key}:history`, []));

  const session = useRef<SqlSession | null>(null);
  const [info, setInfo] = useState<SessionInfo | null>(null);
  const [sessionError, setSessionError] = useState<string | null>(null);
  const [tx, setTx] = useState<TxStatus>("idle");
  const [busy, setBusy] = useState<number | null>(null); // start time while running
  const [, tick] = useState(0);
  const [out, setOut] = useState<RunOutput | null>(null);
  const [ran, setRan] = useState<Ran | null>(null);
  const [pane, setPane] = useState<Pane>({ kind: "messages" });

  const [schema, setSchema] = useState<Schema | undefined>();
  const [schemaErr, setSchemaErr] = useState<string | null>(null);
  const [schemaLoading, setSchemaLoading] = useState(false);
  const schemaRef = useRef(schema);
  schemaRef.current = schema;

  const editor = useRef<M.editor.IStandaloneCodeEditor | null>(null);
  const monaco = useRef<Monaco | null>(null);
  const running = useRef<string[]>([]); // decoration ids

  useEffect(() => store(`${key}:tabs`, tabs), [key, tabs]);
  useEffect(() => store(`${key}:active`, activeId), [key, activeId]);
  useEffect(() => store(`${key}:maxRows`, maxRows), [key, maxRows]);
  useEffect(() => store(`${key}:history`, history.slice(0, 200)), [key, history]);

  // one session per connection; closed when leaving
  useEffect(() => {
    const s = new SqlSession(slug, conn.id);
    session.current = s;
    setInfo(null);
    setSessionError(null);
    setTx("idle");
    setOut(null);
    s.open().then(
      (i) => session.current === s && (setInfo(i), setTx(i.txStatus)),
      (e: Error) => session.current === s && setSessionError(e.message),
    );
    const leave = () => s.close();
    window.addEventListener("pagehide", leave);
    return () => {
      window.removeEventListener("pagehide", leave);
      s.close();
    };
  }, [slug, conn.id]);

  // an open transaction is lost when the page closes
  useEffect(() => {
    if (tx === "idle") return;
    const warn = (e: BeforeUnloadEvent) => e.preventDefault();
    window.addEventListener("beforeunload", warn);
    return () => window.removeEventListener("beforeunload", warn);
  }, [tx]);

  const reloadSchema = useCallback(() => {
    setSchemaLoading(true);
    loadSchema(slug, conn.id).then(
      (s) => {
        setSchema(s);
        setSchemaErr(null);
        setSchemaLoading(false);
      },
      (e: Error) => {
        setSchemaErr(e.message);
        setSchemaLoading(false);
      },
    );
  }, [slug, conn.id]);
  useEffect(() => {
    setSchema(undefined);
    reloadSchema();
  }, [reloadSchema]);

  useEffect(() => {
    setCompletionSchema(editor.current?.getModel(), schema ?? null);
  }, [schema, activeId]);

  useEffect(() => {
    if (busy === null) return;
    const t = setInterval(() => tick((n) => n + 1), 200);
    return () => clearInterval(t);
  }, [busy]);

  const setSql = (sql: string) => setTabs((ts) => ts.map((t) => (t.id === tab.id ? { ...t, sql } : t)));

  // ---------------------------------------------------------------- running

  const markers = (out: RunOutput, r: Ran) => {
    const m = monaco.current;
    const model = editor.current?.getModel();
    if (!m || !model || r.tab !== tab.id) return;
    const e = out.error;
    if (!e) {
      m.editor.setModelMarkers(model, "sql", []);
      return;
    }
    let from: number;
    let to: number;
    if (e.position) {
      const at = codePointsToIndex(r.script, e.position - 1) - r.shift;
      from = r.base + Math.max(0, at);
      const word = /^[\w$."]+/.exec(r.script.slice(at + r.shift))?.[0] ?? " ";
      to = from + word.length;
    } else {
      const st = splitSql(r.script)[e.statement];
      from = r.base + Math.max(0, (st?.start ?? 0) - r.shift);
      to = r.base + Math.max(0, (st?.end ?? 1) - r.shift);
    }
    const a = model.getPositionAt(from);
    const b = model.getPositionAt(Math.max(to, from + 1));
    m.editor.setModelMarkers(model, "sql", [
      {
        severity: m.MarkerSeverity.Error,
        message: e.message + (e.detail ? `\n${e.detail}` : "") + (e.hint ? `\nHint: ${e.hint}` : ""),
        startLineNumber: a.lineNumber,
        startColumn: a.column,
        endLineNumber: b.lineNumber,
        endColumn: b.column,
      },
    ]);
    editor.current?.revealPositionInCenterIfOutsideViewport(a);
  };

  const exec = async (script: string, r: Omit<Ran, "script">, opts: { history?: boolean } = {}) => {
    const s = session.current;
    if (!s || busy !== null) return;
    setBusy(Date.now());
    const o = await s.run(script, maxRows);
    if (session.current !== s) return;
    setBusy(null);
    running.current = editor.current?.deltaDecorations(running.current, []) ?? [];
    setOut(o);
    setTx(s.txStatus);
    if (s.info) setInfo(s.info);
    const full = { ...r, script };
    setRan(full);
    markers(o, full);
    const plan = o.results.findIndex((x) => planOf(x));
    if (o.error) setPane({ kind: "messages" });
    else if (plan >= 0) setPane({ kind: "plan" });
    else {
      let last = -1;
      o.results.forEach((x, i) => x.fields.length && (last = i));
      setPane(last >= 0 ? { kind: "result", i: last } : { kind: "messages" });
    }
    if (opts.history !== false) {
      const rows = o.results.reduce((a, x) => a + (x.rowCount ?? x.rows.length), 0);
      setHistory((h) => [{ sql: script, at: Date.now(), ms: o.ms, ok: !o.error, conn: conn.name, rows }, ...h.filter((x) => x.sql !== script)].slice(0, 200));
    }
  };

  /** what to run: the selection, the statement at the cursor, or everything */
  const target = (all: boolean) => {
    const ed = editor.current;
    const model = ed?.getModel();
    if (!ed || !model) return null;
    const sel = ed.getSelection();
    if (sel && !sel.isEmpty()) return { text: model.getValueInRange(sel), base: model.getOffsetAt(sel.getStartPosition()) };
    const full = model.getValue();
    if (all) return { text: full, base: 0 };
    const st = statementAt(full, model.getOffsetAt(ed.getPosition()!));
    return st ? { text: st.text, base: st.start, single: true } : null;
  };

  const highlight = (from: number, len: number) => {
    const model = editor.current?.getModel();
    if (!model || !monaco.current) return;
    const a = model.getPositionAt(from);
    const b = model.getPositionAt(from + len);
    running.current = editor.current!.deltaDecorations(running.current, [
      { range: new monaco.current.Range(a.lineNumber, a.column, b.lineNumber, b.column), options: { className: "bg-primary/10", isWholeLine: false } },
    ]);
  };

  const run = (all: boolean) => {
    const t = target(all);
    if (!t || !t.text.trim()) return;
    highlight(t.base, t.text.length);
    void exec(t.text, { base: t.base, shift: 0, tab: tab.id, title: tab.title });
  };

  const explain = (analyze: boolean) => {
    const t = target(false);
    if (!t) return;
    const stmts = splitSql(t.text);
    if (stmts.length !== 1) {
      setOut({ results: [], error: { message: "Explain works on one statement: put the cursor in it or select it.", statement: 0 }, notices: [], statements: 0, ms: 0, txStatus: tx, readOnly: !!info?.readOnly });
      setPane({ kind: "messages" });
      return;
    }
    const st = stmts[0];
    const head = `EXPLAIN (${analyze ? "ANALYZE, BUFFERS, " : ""}FORMAT JSON) `;
    let pre = head;
    let post = "";
    if (analyze && isDml(st) && !info?.readOnly) {
      if (tx === "idle") {
        // measure it, then undo it
        pre = "BEGIN;\n" + head;
        post = ";\nROLLBACK";
      } else if (!confirm("Explain analyze really runs this statement, inside your open transaction. Continue?")) return;
    }
    highlight(t.base + st.start, st.text.length);
    void exec(pre + st.text + post, { base: t.base + st.start, shift: pre.length, tab: tab.id, title: tab.title }, { history: false });
  };

  const runRef = useRef({ run, explain });
  runRef.current = { run, explain };

  const insert = (text: string) => {
    const ed = editor.current;
    if (!ed) return;
    const sel = ed.getSelection()!;
    ed.executeEdits("schema", [{ range: sel, text, forceMoveMarkers: true }]);
    ed.focus();
  };

  const appendAndRun = (sql: string) => {
    const ed = editor.current;
    const model = ed?.getModel();
    if (!ed || !model || !monaco.current) return;
    const end = model.getFullModelRange().getEndPosition();
    const lead = model.getValue().trim() ? (model.getValue().endsWith("\n") ? "\n" : "\n\n") : "";
    ed.executeEdits("schema", [{ range: new monaco.current.Range(end.lineNumber, end.column, end.lineNumber, end.column), text: lead + sql + "\n", forceMoveMarkers: true }]);
    const start = model.getValue().length - sql.length - 1;
    ed.setPosition(model.getPositionAt(start));
    ed.revealPositionInCenter(model.getPositionAt(start));
    highlight(start, sql.length);
    void exec(sql, { base: start, shift: 0, tab: tab.id, title: tab.title });
  };

  const txCommand = (sql: "commit" | "rollback") => void exec(sql, { base: -1, shift: 0, tab: "", title: tab.title }, { history: false });

  // ---------------------------------------------------------------- tabs

  const addTab = (sql = "") => {
    const t = newTab(tabs.reduce((n, x) => Math.max(n, Number(/^Query (\d+)$/.exec(x.title)?.[1] ?? 0)), 0) + 1, sql);
    setTabs((ts) => [...ts, t]);
    setActiveId(t.id);
  };
  const closeTab = (id: string) => {
    const t = tabs.find((x) => x.id === id);
    if (t?.sql.trim() && !confirm(`Close "${t.title}"? Its text is not saved anywhere else.`)) return;
    const rest = tabs.filter((x) => x.id !== id);
    if (!rest.length) rest.push(newTab(1));
    setTabs(rest);
    if (id === activeId) setActiveId(rest[Math.max(0, tabs.findIndex((x) => x.id === id) - 1)].id);
    monaco.current?.editor.getModel(monaco.current.Uri.from({ scheme: "ore", path: `/sql/${id}.sql` }))?.dispose();
  };
  const renameTab = (id: string) => {
    const t = tabs.find((x) => x.id === id);
    const name = prompt("Tab name", t?.title)?.trim();
    if (name) setTabs((ts) => ts.map((x) => (x.id === id ? { ...x, title: name.slice(0, 40) } : x)));
  };

  // ---------------------------------------------------------------- view

  const plan = useMemo(() => (out ? out.results.map(planOf).find(Boolean) ?? null : null), [out]);
  const elapsed = busy !== null ? ((Date.now() - busy) / 1000).toFixed(1) : null;
  const readOnly = info?.readOnly ?? conn.readOnly;

  return (
    <ResizablePanelGroup orientation="horizontal" className="h-full">
      <ResizablePanel defaultSize="20%" minSize="12%" maxSize="40%" className="border-r">
        <SchemaTree schema={schema} loading={schemaLoading} error={schemaErr} reload={reloadSchema} actions={{ insert, run: appendAndRun }} />
      </ResizablePanel>
      <ResizableHandle />
      <ResizablePanel minSize="40%">
        <ResizablePanelGroup orientation="vertical" className="h-full">
          <ResizablePanel defaultSize="50%" minSize="15%">
            <div className="flex h-full flex-col">
              {/* tabs */}
              <div className="flex items-end gap-0.5 overflow-x-auto border-b bg-muted/40 px-2 pt-1">
                {tabs.map((t) => (
                  <div
                    key={t.id}
                    className={cn(
                      "group flex h-7 shrink-0 items-center gap-1 rounded-t-md border border-b-0 px-2.5 text-xs",
                      t.id === tab.id ? "bg-background font-medium" : "border-transparent text-muted-foreground hover:bg-background/60",
                    )}
                    onClick={() => setActiveId(t.id)}
                    onDoubleClick={() => renameTab(t.id)}
                    onAuxClick={(e) => e.button === 1 && closeTab(t.id)}
                    title="Double-click to rename"
                  >
                    {t.title}
                    <button
                      aria-label={`Close ${t.title}`}
                      onClick={(e) => {
                        e.stopPropagation();
                        closeTab(t.id);
                      }}
                      className={cn("rounded p-0.5 hover:bg-muted", t.id !== tab.id && "invisible group-hover:visible")}
                    >
                      <X className="size-3" />
                    </button>
                  </div>
                ))}
                <button aria-label="New query tab" title="New query tab" onClick={() => addTab()} className="mb-1 ml-1 rounded p-1 text-muted-foreground hover:bg-background">
                  <Plus className="size-3.5" />
                </button>
              </div>

              {/* toolbar */}
              <div className="flex flex-wrap items-center gap-1.5 border-b px-2 py-1.5">
                <Button size="sm" onClick={() => run(false)} disabled={busy !== null || !!sessionError} title={`Run the statement at the cursor or the selection (${MOD}Enter)`}>
                  <Play /> Run
                </Button>
                <Button size="sm" variant="outline" onClick={() => run(true)} disabled={busy !== null || !!sessionError} title={`Run the whole script (${MOD}Shift+Enter)`}>
                  Run all
                </Button>
                <DropdownMenu>
                  <DropdownMenuTrigger render={<Button size="sm" variant="ghost" disabled={busy !== null || !!sessionError} />}>
                    <ListTree /> Explain <ChevronDown className="size-3" />
                  </DropdownMenuTrigger>
                  <DropdownMenuContent align="start" className="min-w-64">
                    <DropdownMenuItem onClick={() => explain(false)}>
                      Explain <span className="ml-auto text-xs text-muted-foreground">{MOD}E</span>
                    </DropdownMenuItem>
                    <DropdownMenuItem onClick={() => explain(true)}>
                      <Gauge /> Explain analyze (runs it)
                    </DropdownMenuItem>
                  </DropdownMenuContent>
                </DropdownMenu>
                <Button size="sm" variant="ghost" onClick={() => void editor.current?.getAction("editor.action.formatDocument")?.run()} title="Format the script (Shift+Alt+F)">
                  <Wand2 /> Format
                </Button>
                {busy !== null && (
                  <Button size="sm" variant="destructive" onClick={() => session.current?.cancel()} title="Cancel the running query">
                    <Square /> Stop <span className="tabular-nums">{elapsed}s</span>
                  </Button>
                )}

                <div className="ml-auto flex flex-wrap items-center gap-1.5 text-xs">
                  {tx !== "idle" && (
                    <>
                      <span
                        className={cn(
                          "rounded-md px-2 py-1 font-medium",
                          tx === "transaction" ? "bg-[#d9822b]/15 text-[#a3561a] dark:text-[#e0a15a]" : "bg-destructive/15 text-destructive",
                        )}
                        title={tx === "failed" ? "A statement failed: only ROLLBACK works now" : "Changes are not visible to others until you commit"}
                      >
                        {tx === "transaction" ? "In transaction" : "Transaction failed"}
                      </span>
                      {tx === "transaction" && (
                        <Button size="xs" variant="outline" onClick={() => txCommand("commit")} disabled={busy !== null}>
                          <CheckCheck /> Commit
                        </Button>
                      )}
                      <Button size="xs" variant="outline" onClick={() => txCommand("rollback")} disabled={busy !== null}>
                        <Undo2 /> Rollback
                      </Button>
                    </>
                  )}
                  {tx === "idle" && !readOnly && <span className="text-muted-foreground" title="Each statement commits by itself unless you BEGIN a transaction">auto-commit</span>}
                  {readOnly && (
                    <span className="flex items-center gap-1 rounded-md bg-muted px-2 py-1" title="Every run is one read-only transaction that is rolled back">
                      <Lock className="size-3" /> read-only
                    </span>
                  )}
                  <label className="flex items-center gap-1 text-muted-foreground" title="Most rows a query returns to the browser">
                    rows
                    <select value={maxRows} onChange={(e) => setMaxRows(Number(e.target.value))} className="h-6 rounded border bg-background px-1 text-xs">
                      {[100, 500, 2000, 10000].map((n) => (
                        <option key={n} value={n}>{n.toLocaleString()}</option>
                      ))}
                    </select>
                  </label>
                  <span className="hidden text-muted-foreground lg:inline" title={info ? `PostgreSQL ${info.server}` : undefined}>
                    {sessionError ? <span className="text-destructive">{sessionError}</span> : info ? `${info.user}@${info.database}` : "connecting…"}
                  </span>
                </div>
              </div>

              <div className="min-h-0 flex-1">
                <CodeEditor
                  path={`sql/${tab.id}.sql`}
                  language="pgsql"
                  value={tab.sql}
                  onChange={(v) => {
                    setSql(v);
                    const model = editor.current?.getModel();
                    if (model && monaco.current) monaco.current.editor.setModelMarkers(model, "sql", []);
                  }}
                  options={{ tabSize: 2, wordBasedSuggestions: "off", quickSuggestions: { other: true, strings: false, comments: false }, suggestOnTriggerCharacters: true }}
                  onMount={(ed, m) => {
                    editor.current = ed;
                    monaco.current = m;
                    registerSqlCompletion(m);
                    setCompletionSchema(ed.getModel(), schema ?? null);
                    ed.onDidChangeModel(() => setCompletionSchema(ed.getModel(), schemaRef.current ?? null));
                    ed.addCommand(m.KeyMod.CtrlCmd | m.KeyCode.Enter, () => runRef.current.run(false));
                    ed.addCommand(m.KeyMod.CtrlCmd | m.KeyMod.Shift | m.KeyCode.Enter, () => runRef.current.run(true));
                    ed.addCommand(m.KeyMod.CtrlCmd | m.KeyCode.KeyE, () => runRef.current.explain(false));
                  }}
                />
              </div>
            </div>
          </ResizablePanel>
          <ResizableHandle withHandle />
          <ResizablePanel minSize="15%">
            <Results
              out={out}
              ran={ran}
              pane={pane}
              setPane={setPane}
              plan={plan}
              busy={busy !== null}
              history={history}
              tabTitle={tab.title}
              onHistory={(sql) => addTab(sql)}
              clearHistory={() => setHistory([])}
            />
          </ResizablePanel>
        </ResizablePanelGroup>
      </ResizablePanel>
    </ResizablePanelGroup>
  );
}

function Results({
  out, ran, pane, setPane, plan, busy, history, tabTitle, onHistory, clearHistory,
}: {
  out: RunOutput | null;
  ran: Ran | null;
  pane: Pane;
  setPane: (p: Pane) => void;
  plan: ReturnType<typeof planOf>;
  busy: boolean;
  history: HistoryItem[];
  tabTitle: string;
  onHistory: (sql: string) => void;
  clearHistory: () => void;
}) {
  const tabBtn = (active: boolean) => cn("flex shrink-0 items-center gap-1 rounded px-2 py-0.5", active ? "bg-accent text-accent-foreground" : "hover:bg-muted");
  const results = out?.results ?? [];
  const shown = pane.kind === "result" ? results[pane.i] : undefined;
  return (
    <div className="flex h-full flex-col">
      <div className="flex items-center gap-1 overflow-x-auto border-b px-2 py-1 text-xs text-muted-foreground">
        {results.map((r, i) =>
          r.fields.length ? (
            <button key={i} className={tabBtn(pane.kind === "result" && pane.i === i)} onClick={() => setPane({ kind: "result", i })}>
              {r.command} {r.rowCount ?? `${r.rows.length}+`}
            </button>
          ) : null,
        )}
        {plan && (
          <button className={tabBtn(pane.kind === "plan")} onClick={() => setPane({ kind: "plan" })}>
            <ListTree className="size-3.5" /> Plan
          </button>
        )}
        <button className={tabBtn(pane.kind === "messages")} onClick={() => setPane({ kind: "messages" })}>
          <MessageSquare className="size-3.5" /> Messages
          {out?.error && <span className="size-1.5 rounded-full bg-destructive" />}
        </button>
        <button className={tabBtn(pane.kind === "history")} onClick={() => setPane({ kind: "history" })}>
          <History className="size-3.5" /> History
        </button>
        <span className="ml-auto shrink-0 pl-2">{busy ? "Running…" : out ? `${out.ms} ms` : ""}</span>
      </div>
      {pane.kind === "result" && shown ? (
        <ResultGrid r={shown} name={`${tabTitle.replace(/[^\w-]+/g, "_")}-${pane.i + 1}`} />
      ) : pane.kind === "plan" && plan ? (
        <PlanView plan={plan} />
      ) : pane.kind === "history" ? (
        <HistoryList items={history} open={onHistory} clear={clearHistory} />
      ) : (
        <Messages out={out} ran={ran} busy={busy} />
      )}
    </div>
  );
}

function Messages({ out, ran, busy }: { out: RunOutput | null; ran: Ran | null; busy: boolean }) {
  if (!out) return <p className="p-4 text-sm text-muted-foreground">{busy ? "Running…" : "Results appear here."}</p>;
  const stmts = ran ? splitSql(ran.script) : [];
  const line = (i: number) => {
    const st = stmts[i];
    return st ? st.text.split("\n")[0].slice(0, 90) : "";
  };
  return (
    <div className="min-h-0 flex-1 space-y-1 overflow-auto p-3 font-mono text-xs">
      {out.results.map((r, i) => (
        <div key={i} className="flex gap-2">
          <span className="text-[#1E7A62] dark:text-[#4FC39E]">✓</span>
          <span className="font-semibold">
            {r.command}
            {r.rowCount !== null ? ` ${r.rowCount}` : ` ${r.rows.length}+`}
          </span>
          <span className="text-muted-foreground">{r.ms} ms</span>
          <span className="truncate text-muted-foreground">{line(r.statement)}</span>
        </div>
      ))}
      {out.notices.map((n, i) => (
        <div key={i} className="whitespace-pre-wrap text-[#3D6A8C] dark:text-[#86B6DA]">
          {n.severity}: {n.message}
          {n.detail ? `\nDETAIL: ${n.detail}` : ""}
          {n.hint ? `\nHINT: ${n.hint}` : ""}
        </div>
      ))}
      {out.error && (
        <div className="mt-2 rounded-md bg-destructive/10 p-3 whitespace-pre-wrap text-destructive">
          <div className="font-semibold">ERROR: {out.error.message}</div>
          {out.error.detail && <div>DETAIL: {out.error.detail}</div>}
          {out.error.hint && <div>HINT: {out.error.hint}</div>}
          <div className="mt-1 text-destructive/70">
            {out.statements > 1 ? `in statement ${out.error.statement + 1} of ${out.statements}` : ""}
            {out.error.code ? `${out.statements > 1 ? " · " : ""}SQLSTATE ${out.error.code}` : ""}
            {out.statements > 1 && !out.results.length && out.error.statement > 0
              ? " · nothing in the script ran"
              : out.statements > 1 && out.error.statement + 1 < out.statements
                ? " · the statements after it did not run"
                : ""}
          </div>
        </div>
      )}
      {!out.error && !out.results.length && !out.notices.length && <p className="text-muted-foreground">Nothing to run.</p>}
      <p className="pt-2 text-muted-foreground">
        {out.ms} ms total
        {out.readOnly ? " · read-only, rolled back" : out.txStatus === "transaction" ? " · transaction still open: commit or roll back" : out.txStatus === "failed" ? " · transaction failed: roll back" : ""}
      </p>
    </div>
  );
}

function HistoryList({ items, open, clear }: { items: HistoryItem[]; open: (sql: string) => void; clear: () => void }) {
  if (!items.length) return <p className="p-4 text-sm text-muted-foreground">Queries you run are listed here (kept in this browser).</p>;
  return (
    <div className="min-h-0 flex-1 overflow-auto text-xs">
      <div className="flex justify-end px-3 pt-2">
        <Button size="xs" variant="ghost" onClick={clear}>
          Clear history
        </Button>
      </div>
      {items.map((h, i) => (
        <button key={i} className="flex w-full items-start gap-3 border-b px-3 py-2 text-left hover:bg-accent/50" onClick={() => open(h.sql)} title="Open in a new tab">
          <span className={cn("mt-1 size-1.5 shrink-0 rounded-full", h.ok ? "bg-[#1E7A62]" : "bg-destructive")} />
          <span className="min-w-0 flex-1">
            <span className="block truncate font-mono">{h.sql.replace(/\s+/g, " ").slice(0, 200)}</span>
            <span className="text-muted-foreground">
              {new Date(h.at).toLocaleString()} · {h.conn} · {h.ms} ms{h.ok ? ` · ${h.rows.toLocaleString()} rows` : " · failed"}
            </span>
          </span>
          <Redo2 className="mt-0.5 size-3.5 shrink-0 text-muted-foreground" />
        </button>
      ))}
    </div>
  );
}
