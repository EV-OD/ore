// Copies Monaco's prebuilt AMD files (node_modules/monaco-editor/min/vs) to
// public/monaco/<version>/vs, so the IDE page loads them at runtime and Vite
// never bundles Monaco. The version in the path means a browser or CDN never
// reuses an old copy: they can be cached for good. Runs at the start of
// `pnpm dev` and `pnpm build`; skips the copy when it is current.
// Left out: UI translations (English is built in) and the 7 MB TypeScript
// language worker (no page edits TypeScript/JavaScript).
import { cpSync, existsSync, readdirSync, readFileSync, rmSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const pkg = join(root, "node_modules/monaco-editor");
const src = join(pkg, "min/vs");

if (!existsSync(src)) {
  console.error("copy-monaco: node_modules/monaco-editor is missing; run pnpm install");
  process.exit(1);
}
const version = JSON.parse(readFileSync(join(pkg, "package.json"), "utf8")).version;
const top = join(root, "public/monaco");
const dest = join(top, version, "vs");
// other versions, and the unversioned layout from before
for (const d of existsSync(top) ? readdirSync(top) : []) if (d !== version) rmSync(join(top, d), { recursive: true, force: true });
if (existsSync(join(dest, "editor/editor.main.js"))) process.exit(0);

rmSync(dest, { recursive: true, force: true });
const skip = (p) => /[\\/]nls[\\/]lang([\\/]|$)/.test(p) || /[\\/]assets[\\/]ts\.worker-[^\\/]*\.js$/.test(p);
cpSync(src, dest, { recursive: true, filter: (p) => !skip(p) });
console.log(`copy-monaco: monaco-editor ${version} -> public/monaco/${version}/vs`);
