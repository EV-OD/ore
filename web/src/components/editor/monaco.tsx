"use client";
/**
 * Monaco served from our own bundle (no CDN). Only the core editor worker is
 * needed: SQL and Ore use Monarch tokenizers that run on the main thread.
 */
import { useEffect, useState } from "react";
import Editor, { loader, type EditorProps } from "@monaco-editor/react";
import { useTheme } from "next-themes";
import { registerOre } from "./ore-language";

type Monaco = typeof import("monaco-editor");
let ready: Promise<Monaco> | null = null;

function load() {
  ready ??= import("monaco-editor").then((monaco) => {
    (self as unknown as { MonacoEnvironment: unknown }).MonacoEnvironment = {
      getWorker: () => new Worker(new URL("monaco-editor/editor/editor.worker", import.meta.url), { type: "module" }),
    };
    loader.config({ monaco });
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
    return monaco;
  });
  return ready;
}

export function useMonaco() {
  const [m, setM] = useState<Monaco | null>(null);
  useEffect(() => {
    load().then(setM);
  }, []);
  return m;
}

export function CodeEditor(props: EditorProps) {
  const monaco = useMonaco();
  const { resolvedTheme } = useTheme();
  if (!monaco) return <div className="size-full animate-pulse bg-muted/40" />;
  return (
    <Editor
      theme={resolvedTheme === "dark" ? "ore-dark" : "ore-light"}
      {...props}
      options={{
        fontFamily: "var(--font-jetbrains), ui-monospace, monospace",
        fontSize: 13,
        fontLigatures: true,
        minimap: { enabled: false },
        scrollBeyondLastLine: false,
        renderLineHighlight: "line",
        smoothScrolling: true,
        tabSize: 4,
        automaticLayout: true,
        padding: { top: 10 },
        ...props.options,
      }}
    />
  );
}
