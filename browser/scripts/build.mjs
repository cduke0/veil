// Builds the unpacked extension into browser/dist:
//   manifest.json  with Veil's version
//   background.js  service worker (a classic script, so no "type": "module")
//   content.js     content script, runs in every page's isolated world
//   popup.*        the toolbar popup (static/ and src/popup)
//   icon-*.png     the Veil mark (icons/, drawn by app/src-tauri/icons/source/build_icons.py)
import { build } from "esbuild";
import { copyFileSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const dist = join(root, "dist");

rmSync(dist, { recursive: true, force: true });
mkdirSync(dist, { recursive: true });
// The extension's version is Veil's (package.json, which Release Please
// bumps). Chrome takes only numbers in `version`; `version_name` keeps a
// pre-release label.
const pkg = JSON.parse(readFileSync(join(root, "package.json"), "utf8"));
const manifest = JSON.parse(readFileSync(join(root, "manifest.json"), "utf8"));
const numeric = /^(\d+)\.(\d+)\.(\d+)/.exec(pkg.version);
if (!numeric) throw new Error(`package.json version ${pkg.version} isn't SemVer`);
manifest.version = numeric.slice(1).join(".");
if (pkg.version !== manifest.version) manifest.version_name = pkg.version;
writeFileSync(join(dist, "manifest.json"), `${JSON.stringify(manifest, null, 2)}\n`);
// Flat next to the scripts: Setup copies the folder's files, not subfolders.
for (const dir of ["icons", "static"]) {
  for (const f of readdirSync(join(root, dir))) {
    if (/\.(png|html|css)$/.test(f)) copyFileSync(join(root, dir, f), join(dist, f));
  }
}

const common = {
  bundle: true,
  platform: "browser",
  target: "chrome116",
  logLevel: "info",
  legalComments: "none",
  // No eval, no remote code: everything ships in these two files.
  sourcemap: false,
};

await Promise.all([
  build({
    ...common,
    entryPoints: [join(root, "src/background.ts")],
    outfile: join(dist, "background.js"),
    format: "iife",
  }),
  build({
    ...common,
    entryPoints: [join(root, "src/content/index.ts")],
    outfile: join(dist, "content.js"),
    format: "iife",
  }),
  build({
    ...common,
    entryPoints: [join(root, "src/popup/index.ts")],
    outfile: join(dist, "popup.js"),
    format: "iife",
  }),
]);
