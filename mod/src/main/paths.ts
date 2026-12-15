// On-disk locations, mirroring crates/veil-protocol/src/paths.rs:
//   %LOCALAPPDATA%\Veil\install.json  InstallManifest (where the engine, app and mod live)
//   %LOCALAPPDATA%\Veil\engine.json   EngineInfo (pipe + per-run token, written by the engine)
//   %LOCALAPPDATA%\Veil\off.json      there while the user has turned Veil off (OffMarker)

import { readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { EngineInfo, InstallManifest } from "@shared/protocol";

export function localDir(env: NodeJS.ProcessEnv = process.env): string {
  return join(env.LOCALAPPDATA || tmpdir(), "Veil");
}

export function installManifestPath(env?: NodeJS.ProcessEnv): string {
  return join(localDir(env), "install.json");
}

export function engineInfoPath(env?: NodeJS.ProcessEnv): string {
  return join(localDir(env), "engine.json");
}

/** While this file exists Veil is turned off: nothing starts the engine (docs/engine.md#turning-veil-off). */
export function offMarkerPath(env?: NodeJS.ProcessEnv): string {
  return join(localDir(env), "off.json");
}

function isObj(v: unknown): v is Record<string, unknown> {
  return typeof v === "object" && v !== null && !Array.isArray(v);
}

/** Strip a UTF-8 BOM (PowerShell likes to write one). */
function stripBom(text: string): string {
  return text.charCodeAt(0) === 0xfeff ? text.slice(1) : text;
}

export function parseInstallManifest(text: string): InstallManifest | null {
  let v: unknown;
  try {
    v = JSON.parse(stripBom(text));
  } catch {
    return null;
  }
  if (!isObj(v)) return null;
  const str = (k: string) => (typeof v[k] === "string" && (v[k] as string).length > 0 ? (v[k] as string) : null);
  const enginePath = str("enginePath");
  const modDir = str("modDir");
  if (!enginePath || !modDir) return null;
  return {
    version: str("version") ?? "0.0.0",
    appPath: str("appPath"),
    enginePath,
    cliPath: str("cliPath") ?? "",
    modDir,
    dev: v.dev === true,
  };
}

export function parseEngineInfo(text: string): EngineInfo | null {
  let v: unknown;
  try {
    v = JSON.parse(stripBom(text));
  } catch {
    return null;
  }
  if (!isObj(v)) return null;
  const { pipe, token, pid, engineVersion, protocolVersion } = v;
  if (typeof pipe !== "string" || !pipe.startsWith("\\\\.\\pipe\\")) return null;
  if (typeof token !== "string" || token.length === 0) return null;
  if (typeof pid !== "number" || !Number.isInteger(pid) || pid <= 0) return null;
  return {
    pipe,
    token,
    pid,
    engineVersion: typeof engineVersion === "string" ? engineVersion : "unknown",
    protocolVersion: typeof protocolVersion === "number" ? protocolVersion : 0,
  };
}

function readText(path: string): string | null {
  try {
    return readFileSync(path, "utf8");
  } catch {
    return null;
  }
}

export function readInstallManifest(env?: NodeJS.ProcessEnv): InstallManifest | null {
  const text = readText(installManifestPath(env));
  return text === null ? null : parseInstallManifest(text);
}

export function readEngineInfo(env?: NodeJS.ProcessEnv): EngineInfo | null {
  const text = readText(engineInfoPath(env));
  return text === null ? null : parseEngineInfo(text);
}
