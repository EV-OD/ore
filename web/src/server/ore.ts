import "server-only";
import type { Job, JobFile } from "@/engine/core";

export type OreFile = JobFile;
export type Diagnostic = { file: string; line: number; col?: number; message: string; severity: "error" | "warning" };

const safePath = (p: string) => /^[A-Za-z0-9_\-./]+\.(ore|oml)$/.test(p) && !p.split("/").includes("..") && !p.startsWith("/");

/** orec prints `error: <file>:<line>[:<col>]: message` (and `warning: ...`); paths are relative to the workspace */
export function parseDiagnostics(text: string): Diagnostic[] {
  const out: Diagnostic[] = [];
  const re = /^(error|warning): (.+?):(\d+)(?::(\d+))?: (.*)$/;
  for (const line of text.split("\n")) {
    const m = line.match(re);
    if (!m) continue;
    out.push({ severity: m[1] as "error" | "warning", file: m[2].replace(/^\.\//, ""), line: Number(m[3]), col: m[4] ? Number(m[4]) : undefined, message: m[5] });
  }
  return out;
}

/** An orec job over the workspace files. Runs are sandboxed on the engine. */
export function orecJob(mode: "run" | "asm" | "expand", main: string, target: string, files: OreFile[]): Job {
  for (const f of files) if (!safePath(f.path)) throw new Error(`bad file name ${f.path}`);
  const args = [mode, `{work}/${main}`];
  if (mode !== "expand") args.push("--target", target);
  args.push("-I", "{std}");
  if (mode === "run") args.push("-o", "{work}/out", "--timeout", "10");
  return { tool: "orec", args, files, sandbox: mode === "run", timeoutMs: mode === "run" ? 30_000 : 15_000 };
}
