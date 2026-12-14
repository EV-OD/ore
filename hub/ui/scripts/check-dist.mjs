// After `vite build`: fails the build if the output lacks files the pages load
// at runtime (a build that skipped copy-monaco serves the editor's loader as
// index.html), then writes the placeholder git keeps in internal/web/dist.
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const ui = join(dirname(fileURLToPath(import.meta.url)), "..");
const dist = join(ui, "../internal/web/dist");
const version = JSON.parse(readFileSync(join(ui, "node_modules/monaco-editor/package.json"), "utf8")).version;
const needed = ["index.html", `monaco/${version}/vs/loader.js`, `monaco/${version}/vs/editor/editor.main.js`];
const missing = needed.filter((f) => !existsSync(join(dist, f)));
if (missing.length) {
  console.error(`check-dist: the build is missing ${missing.join(", ")} (run node scripts/copy-monaco.mjs, then build again)`);
  process.exit(1);
}
writeFileSync(join(dist, ".placeholder"), "");
