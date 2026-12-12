// Copies Monaco's prebuilt AMD files (node_modules/monaco-editor/min/vs) to
// public/monaco/vs, so the IDE page loads them at runtime and Vite never bundles
// Monaco. Runs before `vite` and `vite build`; skips the copy when it is current.
// Left out: UI translations (English is built in) and the 7 MB TypeScript
// language worker (no page edits TypeScript/JavaScript).
import { cpSync, existsSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const pkg = join(root, "node_modules/monaco-editor");
const src = join(pkg, "min/vs");
const dest = join(root, "public/monaco/vs");
const stamp = join(root, "public/monaco/VERSION");

if (!existsSync(src)) {
  console.error("copy-monaco: node_modules/monaco-editor is missing; run pnpm install");
  process.exit(1);
}
const version = JSON.parse(readFileSync(join(pkg, "package.json"), "utf8")).version;
if (existsSync(join(dest, "loader.js")) && existsSync(stamp) && readFileSync(stamp, "utf8").trim() === version) process.exit(0);

rmSync(dest, { recursive: true, force: true });
const skip = (p) => /[\\/]nls[\\/]lang([\\/]|$)/.test(p) || /[\\/]assets[\\/]ts\.worker-[^\\/]*\.js$/.test(p);
cpSync(src, dest, { recursive: true, filter: (p) => !skip(p) });
writeFileSync(stamp, version + "\n");
console.log(`copy-monaco: monaco-editor ${version} -> public/monaco/vs`);
