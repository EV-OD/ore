import "server-only";
import { mkdtemp, mkdir, rm, writeFile } from "node:fs/promises";
import { existsSync } from "node:fs";
import path from "node:path";
import os from "node:os";
import { ORE_HOME, OREC_BIN, cleanEnv } from "./run";

export type OreFile = { path: string; content: string };
export type Diagnostic = { file: string; line: number; col?: number; message: string; severity: "error" | "warning" };

const safePath = (p: string) => /^[A-Za-z0-9_\-./]+\.(ore|oml)$/.test(p) && !p.split("/").includes("..") && !p.startsWith("/");

/** Write the workspace files to a fresh directory. */
export async function materialize(files: OreFile[]) {
  const dir = await mkdtemp(path.join(os.tmpdir(), "orehub-"));
  for (const f of files) {
    if (!safePath(f.path)) throw new Error(`bad file name ${f.path}`);
    const p = path.join(dir, f.path);
    await mkdir(path.dirname(p), { recursive: true });
    await writeFile(p, f.content);
  }
  return { dir, cleanup: () => rm(dir, { recursive: true, force: true }) };
}

/** orec prints `error: <file>:<line>[:<col>]: message` (and `warning: ...`) */
export function parseDiagnostics(text: string, dir: string): Diagnostic[] {
  const out: Diagnostic[] = [];
  const re = /^(error|warning): (.+?):(\d+)(?::(\d+))?: (.*)$/;
  for (const line of text.split("\n")) {
    const m = line.match(re);
    if (!m) continue;
    let file = m[2];
    if (file.startsWith(dir + "/")) file = file.slice(dir.length + 1);
    out.push({ severity: m[1] as "error" | "warning", file, line: Number(m[3]), col: m[4] ? Number(m[4]) : undefined, message: m[5] });
  }
  return out;
}

/**
 * Programs run inside macOS's sandbox: no network, and writes only to the
 * build directory and temp folders. Elsewhere running is refused unless
 * ORE_RUN_UNSANDBOXED=1 is set by the operator.
 */
export function sandboxed(dir: string, cmd: string, args: string[]): [string, string[]] {
  if (process.platform === "darwin" && existsSync("/usr/bin/sandbox-exec")) {
    const q = (s: string) => JSON.stringify(s);
    const profile = `(version 1)
(allow default)
(deny network*)
(allow network* (remote unix-socket))
(deny file-write*)
(allow file-write* (subpath ${q(dir)}) (subpath "/private/var/folders") (subpath "/private/tmp") (subpath "/dev"))
(deny file-read* (subpath ${q(path.join(ORE_HOME, "web"))}))`;
    return ["/usr/bin/sandbox-exec", ["-p", profile, cmd, ...args]];
  }
  if (process.env.ORE_RUN_UNSANDBOXED === "1") return [cmd, args];
  throw new Error("Running programs needs macOS sandbox-exec on this server (or ORE_RUN_UNSANDBOXED=1).");
}

export const TARGETS = ["arm-macos", "arm", "x86"] as const;
export type Target = (typeof TARGETS)[number];

export function orecArgs(mode: "run" | "asm" | "expand" | "build", main: string, target: Target, dir: string) {
  const args = [mode, path.join(dir, main)];
  if (mode !== "expand") args.push("--target", target);
  args.push("-I", path.join(ORE_HOME, "std"));
  if (mode === "run" || mode === "build") args.push("-o", path.join(dir, "out"), "--timeout", "10");
  return args;
}

export const oreEnv = () => cleanEnv({ ORE_HOME });
export { OREC_BIN };
