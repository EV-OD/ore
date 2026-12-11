import "server-only";
import { readdir, readFile } from "node:fs/promises";
import path from "node:path";
import { ORE_HOME } from "./run";
import type { LibFn } from "@/components/editor/ore-language";

let cache: LibFn[] | null = null;

/** Functions of std/*.ore with the `//` comment lines right above them. */
export async function oreLibrary(): Promise<LibFn[]> {
  if (cache) return cache;
  const dir = path.join(ORE_HOME, "std");
  const out: LibFn[] = [];
  for (const file of (await readdir(dir)).filter((f) => f.endsWith(".ore")).sort()) {
    const lines = (await readFile(path.join(dir, file), "utf8")).split("\n");
    lines.forEach((line, i) => {
      const m = line.match(/^\s*(?:pub\s+)?(?:extern\s+)?(?:naked\s+)?fn\s+([a-z_][a-z0-9_]*)\s*(\([^)]*\)(?:\s*->\s*[^{;]+)?)/i);
      if (!m || m[1].startsWith("_")) return;
      const doc: string[] = [];
      for (let j = i - 1; j >= 0 && /^\s*\/\//.test(lines[j]); j--) doc.unshift(lines[j].replace(/^\s*\/\/\s?/, ""));
      out.push({ name: m[1], signature: `fn ${m[1]}${m[2].trim()}`, doc: doc.join("\n"), file });
    });
  }
  const seen = new Set<string>();
  cache = out.filter((f) => !seen.has(f.name) && seen.add(f.name));
  return cache;
}

export async function oreExamples() {
  const dir = path.join(ORE_HOME, "examples");
  const files = (await readdir(dir)).filter((f) => f.endsWith(".ore"));
  return Promise.all(files.map(async (f) => ({ path: f, content: await readFile(path.join(dir, f), "utf8") })));
}
