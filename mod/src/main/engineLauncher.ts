// Starts veil-engine.exe when engine.json is missing or stale. The engine is
// single-instance on its own, so a duplicate spawn just exits; we still
// rate-limit spawns so a broken engine isn't restarted in a tight loop. While
// the user has turned Veil off (off.json), it starts nothing.

import type { InstallManifest } from "@shared/protocol";
import type { EnsureResult } from "./engineClient";

export const SPAWN_MIN_INTERVAL_MS = 20_000;

export interface LauncherDeps {
  readInstall(): InstallManifest | null;
  exists(path: string): boolean;
  /** Veil is turned off (off.json exists). */
  isOff(): boolean;
  /** Spawn detached and hidden; must never throw or emit an unhandled error. */
  spawnDetached(exe: string, args: string[]): boolean;
  now(): number;
}

export function createEngineLauncher(deps: LauncherDeps): { ensure(): EnsureResult } {
  let lastSpawn = -Infinity;
  return {
    ensure(): EnsureResult {
      if (deps.isOff()) return "off";
      const install = deps.readInstall();
      if (!install || !deps.exists(install.enginePath)) return "missing";
      const t = deps.now();
      if (t - lastSpawn < SPAWN_MIN_INTERVAL_MS) return "pending";
      lastSpawn = t;
      return deps.spawnDetached(install.enginePath, []) ? "spawned" : "pending";
    },
  };
}

/** process.kill(pid, 0) probes without signalling; EPERM still means alive. */
export function isPidAlive(pid: number, kill: (pid: number, sig: 0) => void = (p, s) => process.kill(p, s)): boolean {
  try {
    kill(pid, 0);
    return true;
  } catch (e) {
    return (e as { code?: string }).code === "EPERM";
  }
}
