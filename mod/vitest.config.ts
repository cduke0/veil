import { fileURLToPath } from "node:url";
import { defineConfig } from "vitest/config";

export default defineConfig({
  resolve: { alias: { "@shared": fileURLToPath(new URL("./src/shared", import.meta.url)) } },
  // Vite 8 transforms with oxc (esbuild options are ignored there).
  oxc: { jsx: { runtime: "automatic", importSource: "preact" } },
  define: { __VEIL_VERSION__: JSON.stringify("0.0.0-test") },
  test: {
    environment: "jsdom",
    include: ["test/**/*.test.ts", "test/**/*.test.tsx"],
    // Worker threads start much faster than forked processes (one jsdom per file either way).
    pool: "threads",
  },
});
