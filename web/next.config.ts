import type { NextConfig } from "next";
import path from "node:path";
import { createMDX } from "fumadocs-mdx/next";

const nextConfig: NextConfig = {
  // Every app page is per-user and reads the session, so pages render per
  // request (the classic dynamic model) instead of Cache Components.
  reactStrictMode: true,
  // a self-contained server in .next/standalone (deploy/setup-hub.sh)
  output: "standalone",
  outputFileTracingRoot: path.resolve(__dirname),
  turbopack: {
    rules: {
      "*.css": {
        loaders: ["@tailwindcss/turbopack"],
        as: "*.css",
      },
    },
  },
};

export default createMDX()(nextConfig);
