// Builds the four mod outputs into mod/dist:
//   main.js      Electron main-process loader (CommonJS, required from Discord's desktop_core index.js)
//   preload.js   preload bridge (CommonJS, sandbox-safe: only `electron` is required)
//   renderer.js  page runtime + UI (IIFE, injected into Discord's main world)
//   renderer.css UI styles (inserted with webFrame.insertCSS)
import { build, context } from "esbuild";
import { mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const dist = join(root, "dist");
const watch = process.argv.includes("--watch");
const pkg = JSON.parse(await import("node:fs").then((fs) => fs.readFileSync(join(root, "package.json"), "utf8")));

mkdirSync(dist, { recursive: true });

const common = {
  bundle: true,
  sourcemap: "inline",
  logLevel: "info",
  legalComments: "none",
  alias: { "@shared": join(root, "src/shared") },
  define: { __VEIL_VERSION__: JSON.stringify(pkg.version) },
};

const targets = [
  {
    ...common,
    entryPoints: [join(root, "src/main/index.ts")],
    outfile: join(dist, "main.js"),
    platform: "node",
    format: "cjs",
    target: "node20",
    external: ["electron", "original-fs"],
  },
  {
    ...common,
    entryPoints: [join(root, "src/preload/index.ts")],
    outfile: join(dist, "preload.js"),
    platform: "node",
    format: "cjs",
    target: "node20",
    external: ["electron"],
  },
  {
    ...common,
    entryPoints: [join(root, "src/renderer/index.ts")],
    outfile: join(dist, "renderer.js"),
    platform: "browser",
    format: "iife",
    target: "chrome120",
    jsx: "automatic",
    jsxImportSource: "preact",
    loader: { ".css": "css" },
  },
];

if (watch) {
  for (const t of targets) {
    const ctx = await context(t);
    await ctx.watch();
  }
} else {
  await Promise.all(targets.map((t) => build(t)));
}
