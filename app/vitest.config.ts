import { defineConfig } from "vitest/config";
import { aliases } from "./aliases.ts";

export default defineConfig({
  resolve: { alias: aliases },
  define: { __APP_VERSION__: JSON.stringify("0.0.0-test") },
  // Pages render in jsdom (test/*.test.tsx pick it per file); logic tests stay in node.
  test: { environment: "node", include: ["test/**/*.test.ts", "test/**/*.test.tsx"] },
});
