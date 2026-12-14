import { defineConfig } from "vite";
import preact from "@preact/preset-vite";
import tailwindcss from "@tailwindcss/vite";
import path from "node:path";
import { readFileSync } from "node:fs";

// Monaco is served from public/monaco/<version>/vs (scripts/copy-monaco.mjs)
const monacoVersion = JSON.parse(readFileSync(path.resolve(__dirname, "node_modules/monaco-editor/package.json"), "utf8")).version;

// The built SPA is embedded in the Go binary (hub/internal/web/dist).
// `pnpm dev` proxies /api to `orehub serve` on :3100.
export default defineConfig({
  plugins: [preact(), tailwindcss()],
  define: { __MONACO_VERSION__: JSON.stringify(monacoVersion) },
  resolve: {
    alias: {
      "@": path.resolve(__dirname, "src"),
      react: "preact/compat",
      "react-dom": "preact/compat",
      "react/jsx-runtime": "preact/jsx-runtime",
    },
  },
  build: { outDir: "../internal/web/dist", emptyOutDir: true, chunkSizeWarningLimit: 900 },
  server: { port: 5173, proxy: { "/api": { target: "http://127.0.0.1:3100", changeOrigin: false } } },
});
