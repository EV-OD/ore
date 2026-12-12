/**
 * The Ore IDE: workspace files (autosaved to the hub), live diagnostics,
 * assembly/expansion side view, sandboxed runs streamed over SSE.
 */
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type * as M from "monaco-editor";
import { toast } from "sonner";
import {
  BookOpen, Cpu, FileCode2, FilePlus2, Layers, Play, Square, Trash2, Pencil, CircleAlert, TriangleAlert, Star,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { ResizableHandle, ResizablePanel, ResizablePanelGroup } from "@/components/ui/resizable";
import { selectClass } from "@/components/app/kit";
import { cn } from "@/lib/utils";
import { call } from "@/lib/api";
import { CodeEditor, modelPath, useMonaco, type Monaco } from "./monaco";
import { registerOreProviders, type LibFn } from "./ore-language";
import { CommandPalette, type PaletteGroup } from "./palette";

export type File = { path: string; content: string };
type Diag = { file: string; line: number; col?: number; message: string; severity: "error" | "warning" };
type Out = { kind: "out" | "err" | "info"; text: string };
const TARGET_LABELS: Record<string, string> = {
  "arm-macos": "macOS arm64 (native)",
  "x86-linux": "Linux x86-64 (native)",
  "arm-linux": "Linux AArch64 (native)",
  arm: "AArch64 bare metal (QEMU)",
  x86: "x86-64 bare metal (QEMU)",
};

function registerAsm(monaco: typeof M) {
  if (monaco.languages.getLanguages().some((l) => l.id === "ore-asm")) return;
  monaco.languages.register({ id: "ore-asm" });
  monaco.languages.setMonarchTokensProvider("ore-asm", {
    tokenizer: {
      root: [
        [/\/\/.*$/, "comment"],
        [/(^|\s)#\s.*$/, "comment"],
        [/^\s*[.\w$]+:/, "type"],
        [/^\s*\.[a-z_]+/, "annotation"],
        [/\b([xwr]\d+|[re]?[abcd]x|[re]?[sd]i|[re]?[sb]p|r\d+[dwb]?|sp|lr|xzr|wzr)\b/, "register"],
        [/#?-?(0x[0-9a-f]+|\d+)\b/i, "number"],
        [/^\s*[a-z][a-z0-9.]*/, "keyword"],
      ],
    },
  });
}

export function OreIde({
  slug,
  initialFiles,
  lib,
  examples,
  targets: targetIds,
  defaultTarget,
  fresh = false,
}: {
  slug: string;
  initialFiles: File[];
  lib: LibFn[];
  examples: File[];
  targets: string[];
  defaultTarget?: string;
  /** the workspace was empty: save initialFiles (the starter) right away */
  fresh?: boolean;
}) {
  const TARGETS = targetIds.map((id) => ({ id, label: TARGET_LABELS[id] ?? id }));
  const monaco = useMonaco();
  const [files, setFiles] = useState<File[]>(initialFiles);
  const [open, setOpen] = useState<string[]>([initialFiles[0].path]);
  const [current, setCurrent] = useState(initialFiles[0].path);
  const [entry, setEntry] = useState(initialFiles.find((f) => f.path === "main.ore")?.path ?? initialFiles[0].path);
  const [target, setTarget] = useState(defaultTarget && targetIds.includes(defaultTarget) ? defaultTarget : (targetIds[0] ?? ""));
  const [diags, setDiags] = useState<Diag[]>([]);
  const [out, setOut] = useState<Out[]>([]);
  const [bottom, setBottom] = useState<"output" | "problems">("output");
  const [running, setRunning] = useState(false);
  const [side, setSide] = useState<"asm" | "expand" | null>(null);
  const [sideText, setSideText] = useState("");
  const [palette, setPalette] = useState(false);
  const [saving, setSaving] = useState<"saved" | "saving" | "unsaved">("saved");
  const editorRef = useRef<M.editor.IStandaloneCodeEditor | null>(null);
  const asmRef = useRef<M.editor.IStandaloneCodeEditor | null>(null);
  const asmDecos = useRef<M.editor.IEditorDecorationsCollection | null>(null);
  const abort = useRef<AbortController | null>(null);
  const filesRef = useRef(files);
  filesRef.current = files;
  const file = files.find((f) => f.path === current) ?? files[0];

  useEffect(() => {
    if (!monaco) return;
    registerAsm(monaco);
    return registerOreProviders(monaco, lib);
  }, [monaco, lib]);

  // ---------------------------------------------------------------- save
  const dirty = useRef(new Set<string>());
  const flush = useCallback(async () => {
    const paths = [...dirty.current];
    dirty.current.clear();
    if (!paths.length) return;
    setSaving("saving");
    for (const p of paths) {
      const f = filesRef.current.find((x) => x.path === p);
      if (!f) continue;
      const r = await call("PUT", `/o/${slug}/files`, { path: f.path, content: f.content });
      if (!r.ok) {
        toast.error(r.error);
        setSaving("unsaved");
        return;
      }
    }
    setSaving("saved");
  }, [slug]);
  useEffect(() => {
    if (saving !== "unsaved") return;
    const t = setTimeout(flush, 900);
    return () => clearTimeout(t);
  }, [files, saving, flush]);
  // persist the starter file the first time
  useEffect(() => {
    if (!fresh) return;
    files.forEach((f) => dirty.current.add(f.path));
    setSaving("unsaved");
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // ---------------------------------------------------------------- compile
  const post = useCallback(
    (mode: string, signal?: AbortSignal) =>
      fetch(`/api/o/${slug}/ore`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        credentials: "same-origin",
        body: JSON.stringify({ mode, target, main: entry, files: filesRef.current }),
        signal,
      }),
    [slug, target, entry],
  );

  const check = useCallback(async () => {
    const r = await post("check").then((x) => x.json()).catch(() => null);
    if (r?.diagnostics) setDiags(r.diagnostics);
  }, [post]);

  useEffect(() => {
    const t = setTimeout(check, 700);
    return () => clearTimeout(t);
  }, [files, target, entry, check]);

  // diagnostics -> editor markers
  useEffect(() => {
    if (!monaco) return;
    for (const m of monaco.editor.getModels()) {
      const path = modelPath(m);
      monaco.editor.setModelMarkers(
        m,
        "orec",
        diags
          .filter((d) => d.file === path)
          .map((d) => ({
            severity: d.severity === "error" ? monaco.MarkerSeverity.Error : monaco.MarkerSeverity.Warning,
            message: d.message,
            startLineNumber: d.line,
            endLineNumber: d.line,
            startColumn: d.col ?? m.getLineFirstNonWhitespaceColumn(Math.min(d.line, m.getLineCount())) ?? 1,
            endColumn: m.getLineMaxColumn(Math.min(d.line, m.getLineCount())),
          })),
      );
    }
  }, [diags, monaco, current]);

  const showSide = useCallback(
    async (mode: "asm" | "expand") => {
      setSide(mode);
      setSideText("; building…");
      const r = await post(mode).then((x) => x.json()).catch((e) => ({ text: "", stderr: String(e) }));
      setSideText(r.ok ? r.text : `// ${mode === "asm" ? "assembly" : "expansion"} failed\n${(r.stderr ?? r.error ?? "").replace(/^/gm, "// ")}`);
      if (r.diagnostics) setDiags(r.diagnostics);
    },
    [post],
  );
  useEffect(() => {
    if (side) {
      const t = setTimeout(() => showSide(side), 900);
      return () => clearTimeout(t);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [files, target]);

  // asm <-> source: comments look like `// main.ore:12 | source`
  const asmMap = useMemo(() => {
    const map: { file: string; line: number; from: number; to: number }[] = [];
    const lines = sideText.split("\n");
    let cur: (typeof map)[number] | null = null;
    lines.forEach((l, i) => {
      const m = l.match(/^\s*\/\/ (.+?):(\d+) \|/);
      if (m) {
        cur = { file: m[1], line: Number(m[2]), from: i + 1, to: i + 1 };
        map.push(cur);
      } else if (cur && /^\s*\S/.test(l) && !/^\S+:$/.test(l.trim())) cur.to = i + 1;
    });
    return map;
  }, [sideText]);

  const syncAsm = useCallback(
    (line: number) => {
      if (!monaco || side !== "asm" || !asmRef.current) return;
      const hits = asmMap.filter((m) => m.file === current && m.line === line);
      asmDecos.current?.clear();
      asmDecos.current = asmRef.current.createDecorationsCollection(
        hits.map((h) => ({ range: new monaco.Range(h.from, 1, h.to, 1), options: { isWholeLine: true, className: "asm-hit" } })),
      );
      if (hits[0]) asmRef.current.revealLineInCenterIfOutsideViewport(hits[0].from);
    },
    [monaco, side, asmMap, current],
  );

  // ---------------------------------------------------------------- run
  const run = useCallback(async () => {
    await flush();
    abort.current?.abort();
    const ac = new AbortController();
    abort.current = ac;
    setRunning(true);
    setBottom("output");
    setOut([]);
    try {
      const res = await post("run", ac.signal);
      if (!res.ok || !res.body) {
        const j = await res.json().catch(() => ({ error: res.statusText }));
        setOut((o) => [...o, { kind: "err", text: j.error ?? res.statusText }]);
        return;
      }
      const reader = res.body.pipeThrough(new TextDecoderStream()).getReader();
      let buf = "";
      for (;;) {
        const { value, done } = await reader.read();
        if (done) break;
        buf += value;
        let i;
        while ((i = buf.indexOf("\n\n")) >= 0) {
          const block = buf.slice(0, i);
          buf = buf.slice(i + 2);
          const ev = block.match(/^event: (\w+)/)?.[1] ?? "out";
          const data = block.split("\n").filter((l) => l.startsWith("data: ")).map((l) => l.slice(6)).join("\n");
          if (ev === "done") {
            const d = JSON.parse(data);
            const how = d.timedOut ? "stopped: time limit" : d.signal ? `killed by ${d.signal}` : `exit code ${d.code}`;
            setOut((o) => [...o, { kind: "info", text: `${how} · ${(d.ms / 1000).toFixed(2)} s` }]);
          } else setOut((o) => [...o, { kind: ev === "err" ? "err" : ev === "info" ? "info" : "out", text: data }]);
        }
      }
    } catch (e) {
      if ((e as Error).name !== "AbortError") setOut((o) => [...o, { kind: "err", text: String(e) }]);
      else setOut((o) => [...o, { kind: "info", text: "stopped" }]);
    } finally {
      setRunning(false);
    }
  }, [flush, post]);

  // ---------------------------------------------------------------- files
  const update = (content: string) => {
    setFiles((fs) => fs.map((f) => (f.path === current ? { ...f, content } : f)));
    dirty.current.add(current);
    setSaving("unsaved");
  };
  const openFile = (p: string) => {
    setOpen((o) => (o.includes(p) ? o : [...o, p]));
    setCurrent(p);
  };
  const newFile = (name?: string, content = "") => {
    const p = name ?? prompt("File name", "lib/util.ore");
    if (!p) return;
    if (!/^[A-Za-z0-9_\-./]+\.(ore|oml)$/.test(p)) return toast.error("Name files like util.ore or lib/util.ore");
    if (files.some((f) => f.path === p)) return openFile(p);
    setFiles((fs) => [...fs, { path: p, content }].sort((a, b) => a.path.localeCompare(b.path)));
    dirty.current.add(p);
    setSaving("unsaved");
    openFile(p);
  };
  const remove = async (p: string) => {
    if (files.length === 1) return toast.error("Keep at least one file.");
    if (!confirm(`Delete ${p}? This can't be undone.`)) return;
    const r = await call("POST", `/o/${slug}/files/delete`, { path: p });
    if (!r.ok) return toast.error(r.error);
    const rest = files.filter((f) => f.path !== p);
    setFiles(rest);
    setOpen((o) => o.filter((x) => x !== p));
    if (current === p) setCurrent(rest[0].path);
    if (entry === p) setEntry(rest[0].path);
  };
  const rename = async (p: string) => {
    const to = prompt("Rename to", p);
    if (!to || to === p) return;
    if (!/^[A-Za-z0-9_\-./]+\.(ore|oml)$/.test(to)) return toast.error("Name files like util.ore or lib/util.ore");
    if (files.some((f) => f.path === to)) return toast.error(`${to} already exists.`);
    await flush();
    const r = await call("POST", `/o/${slug}/files/rename`, { from: p, to });
    if (!r.ok) return toast.error(r.error);
    setFiles((fs) => fs.map((f) => (f.path === p ? { ...f, path: to } : f)).sort((a, b) => a.path.localeCompare(b.path)));
    setOpen((o) => o.map((x) => (x === p ? to : x)));
    if (current === p) setCurrent(to);
    if (entry === p) setEntry(to);
  };

  // ---------------------------------------------------------------- keys
  const runRef = useRef(run);
  runRef.current = run;
  const flushRef = useRef(flush);
  flushRef.current = flush;
  const sideRef = useRef(showSide);
  sideRef.current = showSide;
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const mod = e.metaKey || e.ctrlKey;
      if (e.key === "F5" || (mod && e.key === "Enter")) {
        e.preventDefault();
        void runRef.current();
      } else if (mod && e.key.toLowerCase() === "s") {
        e.preventDefault();
        void flushRef.current();
      } else if (mod && e.key.toLowerCase() === "p") {
        e.preventDefault();
        setPalette(true);
      } else if (mod && e.shiftKey && e.key.toLowerCase() === "a") {
        e.preventDefault();
        void sideRef.current("asm");
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  // Monaco handles ⌘↵ (insert line) and ⌘⇧A itself before the window sees them
  const bindKeys = (ed: M.editor.IStandaloneCodeEditor, m: Monaco) => {
    const { KeyMod: K, KeyCode: C } = m;
    ed.addCommand(K.CtrlCmd | C.Enter, () => void runRef.current());
    ed.addCommand(C.F5, () => void runRef.current());
    ed.addCommand(K.CtrlCmd | K.Shift | C.KeyA, () => void sideRef.current("asm"));
    ed.addCommand(K.CtrlCmd | C.KeyS, () => void flushRef.current());
    ed.addCommand(K.CtrlCmd | C.KeyP, () => setPalette(true));
  };

  const syncRef = useRef(syncAsm);
  syncRef.current = syncAsm;
  const asmMapRef = useRef(asmMap);
  asmMapRef.current = asmMap;

  const paletteGroups: PaletteGroup[] = [
    {
      heading: "Commands",
      items: [
        { label: "Run", key: "⌘↵", f: run },
        { label: "Show assembly", key: "⌘⇧A", f: () => showSide("asm") },
        { label: "Show expanded source", key: "", f: () => showSide("expand") },
        { label: "New file", key: "", f: () => newFile() },
        { label: "Save all", key: "⌘S", f: flush },
        { label: `Make ${current} the entry file`, key: "", f: () => setEntry(current) },
        ...TARGETS.map((t) => ({ label: `Target: ${t.label}`, key: "", f: () => setTarget(t.id) })),
      ].map((c) => ({ id: c.label, label: c.label, shortcut: c.key, onSelect: () => void c.f() })),
    },
    {
      heading: "Files",
      items: files.map((f) => ({
        id: f.path,
        keywords: f.path,
        icon: <FileCode2 />,
        label: <span className="font-mono text-xs">{f.path}</span>,
        onSelect: () => openFile(f.path),
      })),
    },
    {
      heading: "Standard library",
      items: lib.map((f) => ({
        id: `${f.file}:${f.name}`,
        keywords: `${f.name} ${f.file}`,
        label: <span className="font-mono text-xs">{f.signature}</span>,
        shortcut: `std/${f.file}`,
        onSelect: () => {
          editorRef.current?.trigger("palette", "type", { text: `${f.name}()` });
          editorRef.current?.focus();
        },
      })),
    },
  ];

  const errors = diags.filter((d) => d.severity === "error").length;
  const warnings = diags.length - errors;

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex flex-wrap items-center gap-2 border-b px-3 py-1.5">
        <Button size="sm" onClick={run} disabled={running}>
          <Play /> Run
        </Button>
        {running && (
          <Button size="sm" variant="secondary" onClick={() => abort.current?.abort()}>
            <Square /> Stop
          </Button>
        )}
        <select className={cn(selectClass, "w-56")} value={target} onChange={(e) => setTarget(e.target.value)} aria-label="Target">
          {TARGETS.map((t) => (
            <option key={t.id} value={t.id}>{t.label}</option>
          ))}
        </select>
        <span className="text-xs text-muted-foreground">
          entry <code className="font-mono">{entry}</code>
        </span>
        <div className="ml-auto flex items-center gap-1">
          <Button size="sm" variant={side === "asm" ? "secondary" : "ghost"} onClick={() => (side === "asm" ? setSide(null) : showSide("asm"))}>
            <Cpu /> Assembly
          </Button>
          <Button size="sm" variant={side === "expand" ? "secondary" : "ghost"} onClick={() => (side === "expand" ? setSide(null) : showSide("expand"))}>
            <Layers /> Expanded
          </Button>
          <Button size="sm" variant="ghost" onClick={() => setPalette(true)}>
            Commands <kbd className="ml-1 rounded border px-1 font-mono text-[10px] text-muted-foreground">⌘P</kbd>
          </Button>
          <span className="w-16 text-right text-xs text-muted-foreground" aria-live="polite">{saving === "saved" ? "saved" : saving === "saving" ? "saving…" : "edited"}</span>
        </div>
      </div>

      <ResizablePanelGroup orientation="horizontal" className="min-h-0 flex-1">
        <ResizablePanel defaultSize="17%" minSize="10%" maxSize="35%">
          <nav className="flex h-full flex-col overflow-y-auto text-sm" aria-label="Files">
            <div className="flex items-center justify-between px-3 pt-3 pb-1">
              <span className="text-xs font-medium text-muted-foreground">Workspace</span>
              <Button size="icon-xs" variant="ghost" onClick={() => newFile()} aria-label="New file">
                <FilePlus2 />
              </Button>
            </div>
            <ul>
              {files.map((f) => {
                const fd = diags.filter((d) => d.file === f.path);
                return (
                  <li key={f.path} className={`group flex items-center gap-1.5 px-3 py-1 ${f.path === current ? "bg-accent text-accent-foreground" : "hover:bg-muted"}`}>
                    <button className="flex min-w-0 flex-1 items-center gap-1.5 text-left" onClick={() => openFile(f.path)}>
                      <FileCode2 className="size-3.5 shrink-0 text-muted-foreground" />
                      <span className="truncate font-mono text-xs">{f.path}</span>
                      {f.path === entry && <Star className="size-3 shrink-0 fill-current text-pyrite" aria-label="entry file" />}
                      {fd.length > 0 && <span className="ml-auto text-xs text-destructive">{fd.length}</span>}
                    </button>
                    <span className="hidden gap-0.5 group-hover:flex group-focus-within:flex">
                      {f.path !== entry && (
                        <button className="text-muted-foreground hover:text-foreground" title="Make this the entry file" onClick={() => setEntry(f.path)}>
                          <Star className="size-3" />
                        </button>
                      )}
                      <button className="text-muted-foreground hover:text-foreground" title="Rename" onClick={() => rename(f.path)}>
                        <Pencil className="size-3" />
                      </button>
                      <button className="text-muted-foreground hover:text-destructive" title="Delete" onClick={() => remove(f.path)}>
                        <Trash2 className="size-3" />
                      </button>
                    </span>
                  </li>
                );
              })}
            </ul>
            <div className="mt-4 px-3 pb-1 text-xs font-medium text-muted-foreground">Examples</div>
            <ul className="pb-3">
              {examples.map((x) => (
                <li key={x.path}>
                  <button className="flex w-full items-center gap-1.5 px-3 py-1 text-left hover:bg-muted" onClick={() => newFile(`examples/${x.path}`, x.content)} title="Copy into the workspace">
                    <BookOpen className="size-3.5 shrink-0 text-muted-foreground" />
                    <span className="truncate font-mono text-xs">{x.path}</span>
                  </button>
                </li>
              ))}
            </ul>
          </nav>
        </ResizablePanel>
        <ResizableHandle />
        <ResizablePanel minSize="30%">
          <ResizablePanelGroup orientation="vertical">
            <ResizablePanel defaultSize="70%" minSize="25%">
              <div className="flex h-full flex-col">
                <div className="flex overflow-x-auto border-b bg-muted/40" role="tablist">
                  {open.map((p) => (
                    <div key={p} role="tab" aria-selected={p === current} className={`flex items-center gap-1 border-r px-3 py-1.5 font-mono text-xs ${p === current ? "bg-background" : "text-muted-foreground"}`}>
                      <button onClick={() => setCurrent(p)}>{p}</button>
                      {open.length > 1 && (
                        <button
                          aria-label={`Close ${p}`}
                          className="ml-1 text-muted-foreground hover:text-foreground"
                          onClick={() => {
                            const rest = open.filter((x) => x !== p);
                            setOpen(rest);
                            if (current === p) setCurrent(rest[0]);
                          }}
                        >
                          ×
                        </button>
                      )}
                    </div>
                  ))}
                </div>
                <div className="min-h-0 flex-1">
                  <ResizablePanelGroup orientation="horizontal">
                    <ResizablePanel minSize="30%">
                      <CodeEditor
                        path={file.path}
                        language="ore"
                        value={file.content}
                        onChange={(v) => update(v ?? "")}
                        onMount={(ed, m) => {
                          editorRef.current = ed;
                          bindKeys(ed, m);
                          ed.onDidChangeCursorPosition((e) => syncRef.current(e.position.lineNumber));
                        }}
                      />
                    </ResizablePanel>
                    {side && (
                      <>
                        <ResizableHandle withHandle />
                        <ResizablePanel defaultSize="45%" minSize="20%">
                          <div className="flex h-full flex-col">
                            <div className="border-b px-3 py-1 text-xs text-muted-foreground">
                              {side === "asm" ? `Assembly for ${TARGETS.find((t) => t.id === target)?.label}: click a line to find its source` : "Source after imports are pasted in"}
                            </div>
                            <div className="min-h-0 flex-1">
                              <CodeEditor
                                path={`__${side}.s`}
                                language={side === "asm" ? "ore-asm" : "ore"}
                                value={sideText}
                                options={{ readOnly: true, lineNumbers: "off", fontSize: 12 }}
                                onMount={(ed, m) => {
                                  asmRef.current = ed;
                                  bindKeys(ed, m);
                                  ed.onMouseDown((e) => {
                                    const line = e.target.position?.lineNumber;
                                    if (!line) return;
                                    const hit = asmMapRef.current.find((m) => line >= m.from && line <= m.to);
                                    if (hit && filesRef.current.some((f) => f.path === hit.file)) {
                                      openFile(hit.file);
                                      setTimeout(() => {
                                        editorRef.current?.revealLineInCenter(hit.line);
                                        editorRef.current?.setPosition({ lineNumber: hit.line, column: 1 });
                                        editorRef.current?.focus();
                                      }, 30);
                                    }
                                  });
                                }}
                              />
                            </div>
                          </div>
                        </ResizablePanel>
                      </>
                    )}
                  </ResizablePanelGroup>
                </div>
              </div>
            </ResizablePanel>
            <ResizableHandle />
            <ResizablePanel defaultSize="30%" minSize="10%">
              <div className="flex h-full flex-col">
                <div className="flex items-center gap-1 border-b px-2 py-1 text-xs">
                  <button className={`rounded px-2 py-0.5 ${bottom === "output" ? "bg-accent text-accent-foreground" : "text-muted-foreground"}`} onClick={() => setBottom("output")}>
                    Output
                  </button>
                  <button className={`flex items-center gap-1 rounded px-2 py-0.5 ${bottom === "problems" ? "bg-accent text-accent-foreground" : "text-muted-foreground"}`} onClick={() => setBottom("problems")}>
                    Problems
                    {errors > 0 && <span className="flex items-center gap-0.5 text-destructive"><CircleAlert className="size-3" />{errors}</span>}
                    {warnings > 0 && <span className="flex items-center gap-0.5 text-pyrite"><TriangleAlert className="size-3" />{warnings}</span>}
                  </button>
                </div>
                {bottom === "output" ? (
                  <OutputView out={out} />
                ) : (
                  <ul className="min-h-0 flex-1 overflow-auto text-sm">
                    {diags.length === 0 && <li className="px-3 py-2 text-muted-foreground">No problems: {entry} compiles for {target}.</li>}
                    {diags.map((d, i) => (
                      <li key={i}>
                        <button
                          className="flex w-full items-start gap-2 px-3 py-1 text-left hover:bg-muted"
                          onClick={() => {
                            if (!filesRef.current.some((f) => f.path === d.file)) return;
                            openFile(d.file);
                            setTimeout(() => {
                              editorRef.current?.revealLineInCenter(d.line);
                              editorRef.current?.setPosition({ lineNumber: d.line, column: d.col ?? 1 });
                              editorRef.current?.focus();
                            }, 30);
                          }}
                        >
                          {d.severity === "error" ? <CircleAlert className="mt-0.5 size-3.5 shrink-0 text-destructive" /> : <TriangleAlert className="mt-0.5 size-3.5 shrink-0 text-pyrite" />}
                          <span className="flex-1">{d.message}</span>
                          <span className="font-mono text-xs text-muted-foreground">{d.file}:{d.line}</span>
                        </button>
                      </li>
                    ))}
                  </ul>
                )}
              </div>
            </ResizablePanel>
          </ResizablePanelGroup>
        </ResizablePanel>
      </ResizablePanelGroup>

      <CommandPalette open={palette} onOpenChange={setPalette} title="Commands" description="Open a file or run a command" placeholder="Type a file name or a command" groups={paletteGroups} />
    </div>
  );
}

function OutputView({ out }: { out: Out[] }) {
  const ref = useRef<HTMLPreElement>(null);
  useEffect(() => {
    ref.current?.scrollTo({ top: ref.current.scrollHeight });
  }, [out]);
  return (
    <pre ref={ref} className="min-h-0 flex-1 overflow-auto bg-code px-3 py-2 font-mono text-xs leading-relaxed text-code-foreground" role="log" aria-live="polite">
      {out.length === 0 && <span className="text-white/40">Run the program (⌘↵ or F5) to see its output here.</span>}
      {out.map((o, i) => (
        <div key={i} className={o.kind === "err" ? "text-[#f08a73]" : o.kind === "info" ? "text-white/45" : ""}>
          {o.text}
        </div>
      ))}
    </pre>
  );
}
