/**
 * Monaco from static files: scripts/copy-monaco.mjs copies monaco-editor's
 * prebuilt AMD build to public/monaco/<version>/vs, and the first editor on a page loads
 * it with its AMD loader. Vite never bundles Monaco; only its types are imported.
 * The AMD build sets up its own workers and CSS. Ore and the asm view use
 * Monarch tokenizers that run on the main thread.
 */
import { useEffect, useRef, useState } from "react";
import type * as M from "monaco-editor";
import { registerOre } from "./ore-language";

export type Monaco = typeof M;
type AmdRequire = {
  (deps: string[], ok: (...mods: unknown[]) => void, fail?: (e: unknown) => void): void;
  config(c: object): void;
};

// versioned, so a browser never runs a cached copy from another build
const BASE = `/monaco/${__MONACO_VERSION__}/vs`;
let ready: Promise<Monaco> | null = null;

function script(src: string) {
  return new Promise<void>((resolve, reject) => {
    const s = document.createElement("script");
    s.src = src;
    s.async = true;
    s.onload = () => resolve();
    s.onerror = () => reject(new Error(`could not load ${src}`));
    document.head.appendChild(s);
  });
}

function setup(monaco: Monaco) {
  registerOre(monaco);
  monaco.editor.defineTheme("ore-light", {
    base: "vs",
    inherit: true,
    rules: [
      { token: "keyword", foreground: "1E7A62", fontStyle: "bold" },
      { token: "type", foreground: "3D6A8C" },
      { token: "number", foreground: "8A6A1C" },
      { token: "string", foreground: "9B4A2E" },
      { token: "comment", foreground: "7C8790", fontStyle: "italic" },
      { token: "register", foreground: "6C5A8E" },
      { token: "predefined", foreground: "3D6A8C" },
    ],
    colors: { "editor.background": "#FBFBFA", "editorLineNumber.foreground": "#A9B1B7", "editor.lineHighlightBackground": "#EEF1EE" },
  });
  monaco.editor.defineTheme("ore-dark", {
    base: "vs-dark",
    inherit: true,
    rules: [
      { token: "keyword", foreground: "4FC39E", fontStyle: "bold" },
      { token: "type", foreground: "86B6DA" },
      { token: "number", foreground: "D6B25A" },
      { token: "string", foreground: "E19A7E" },
      { token: "comment", foreground: "6E7A84", fontStyle: "italic" },
      { token: "register", foreground: "B6A3DA" },
      { token: "predefined", foreground: "86B6DA" },
    ],
    colors: { "editor.background": "#14181C", "editorLineNumber.foreground": "#4A545D", "editor.lineHighlightBackground": "#1B2025" },
  });
  // the web font may arrive after the editor measured the fallback font
  document.fonts?.ready.then(() => monaco.editor.remeasureFonts());
  return monaco;
}

/** loads Monaco once per page load */
export function loadMonaco(): Promise<Monaco> {
  ready ??= (async () => {
    const g = globalThis as unknown as { monaco?: Monaco; require?: AmdRequire };
    if (!g.monaco) {
      if (typeof g.require?.config !== "function") await script(`${BASE}/loader.js`);
      const req = g.require!;
      req.config({ paths: { vs: BASE } });
      await new Promise<void>((resolve, reject) => req(["vs/editor/editor.main"], () => resolve(), reject));
    }
    if (!g.monaco) throw new Error("Monaco did not load");
    return setup(g.monaco);
  })();
  ready.catch(() => (ready = null));
  return ready;
}

export function useMonaco() {
  const [m, setM] = useState<Monaco | null>(null);
  useEffect(() => {
    let live = true;
    loadMonaco().then(
      (x) => live && setM(x),
      (e) => console.error(e),
    );
    return () => {
      live = false;
    };
  }, []);
  return m;
}

/** the html element's dark class (lib/theme toggles it) */
export function useDarkClass() {
  const [dark, setDark] = useState(() => document.documentElement.classList.contains("dark"));
  useEffect(() => {
    const el = document.documentElement;
    const o = new MutationObserver(() => setDark(el.classList.contains("dark")));
    o.observe(el, { attributes: true, attributeFilter: ["class"] });
    return () => o.disconnect();
  }, []);
  return dark;
}

/** a model per path, like @monaco-editor/react: ore:/main.ore */
export const modelUri = (monaco: Monaco, path: string) => monaco.Uri.from({ scheme: "ore", path: "/" + path });
/** the workspace path of a model made by CodeEditor */
export const modelPath = (m: M.editor.ITextModel) => m.uri.path.replace(/^\//, "");

export type CodeEditorProps = {
  path: string;
  language: string;
  value: string;
  onChange?: (value: string) => void;
  onMount?: (editor: M.editor.IStandaloneCodeEditor, monaco: Monaco) => void;
  options?: M.editor.IStandaloneEditorConstructionOptions;
};

/**
 * Keeps one model per path (switching paths keeps undo history and the
 * scroll/cursor of each), follows the dark class, and calls onChange on edits.
 */
export function CodeEditor(props: CodeEditorProps) {
  const monaco = useMonaco();
  if (!monaco) return <div className="size-full animate-pulse bg-muted/40" />;
  return <Editor monaco={monaco} {...props} />;
}

function Editor({ monaco, path, language, value, onChange, onMount, options }: CodeEditorProps & { monaco: Monaco }) {
  const box = useRef<HTMLDivElement>(null);
  const ed = useRef<M.editor.IStandaloneCodeEditor | null>(null);
  const views = useRef(new Map<string, M.editor.ICodeEditorViewState | null>());
  const changeRef = useRef(onChange);
  changeRef.current = onChange;
  const applying = useRef(false);
  const dark = useDarkClass();

  const model = () => {
    const uri = modelUri(monaco, path);
    let m = monaco.editor.getModel(uri);
    if (!m) m = monaco.editor.createModel(value, language, uri);
    else if (m.getLanguageId() !== language) monaco.editor.setModelLanguage(m, language);
    return m;
  };

  // create once
  useEffect(() => {
    const m = model();
    if (m.getValue() !== value) m.setValue(value);
    const e = monaco.editor.create(box.current!, {
      model: m,
      theme: dark ? "ore-dark" : "ore-light",
      fontFamily: '"JetBrains Mono Variable", ui-monospace, monospace',
      fontSize: 13,
      fontLigatures: true,
      minimap: { enabled: false },
      scrollBeyondLastLine: false,
      renderLineHighlight: "line",
      smoothScrolling: true,
      tabSize: 4,
      automaticLayout: true,
      padding: { top: 10 },
      ...options,
    });
    ed.current = e;
    const sub = e.onDidChangeModelContent(() => {
      if (!applying.current) changeRef.current?.(e.getValue());
    });
    onMount?.(e, monaco);
    return () => {
      sub.dispose();
      e.dispose();
      ed.current = null;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // switch models when the path changes
  const shown = useRef(path);
  useEffect(() => {
    const e = ed.current;
    if (!e || shown.current === path) return;
    views.current.set(shown.current, e.saveViewState());
    const m = model();
    if (m.getValue() !== value) m.setValue(value);
    e.setModel(m);
    const v = views.current.get(path);
    if (v) e.restoreViewState(v);
    shown.current = path;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [path]);

  // outside changes to value (not the user's typing, which already matches)
  useEffect(() => {
    const m = ed.current?.getModel();
    if (!m || m.getValue() === value) return;
    applying.current = true;
    try {
      if (options?.readOnly) m.setValue(value);
      else m.pushEditOperations([], [{ range: m.getFullModelRange(), text: value }], () => null);
    } finally {
      applying.current = false;
    }
  }, [value, options?.readOnly]);

  useEffect(() => {
    const m = ed.current?.getModel();
    if (m && m.getLanguageId() !== language) monaco.editor.setModelLanguage(m, language);
  }, [language, monaco]);

  useEffect(() => {
    monaco.editor.setTheme(dark ? "ore-dark" : "ore-light");
  }, [dark, monaco]);

  return <div ref={box} className="size-full" />;
}
