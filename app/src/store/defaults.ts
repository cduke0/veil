import { defaultConfig, type Config } from "@shared/config";
import { idleStatus, type Status } from "@shared/protocol";

type Plain = Record<string, unknown>;

function isPlain(v: unknown): v is Plain {
  return typeof v === "object" && v !== null && !Array.isArray(v);
}

/**
 * `value` with every field it lacks taken from `defaults`, at any depth.
 * What `value` has is kept as it is (lists, nulls, other types included).
 */
export function fillDefaults<T>(value: unknown, defaults: T): T {
  if (value === undefined) return structuredClone(defaults);
  if (!isPlain(value) || !isPlain(defaults)) return value as T;
  const out: Plain = { ...value };
  for (const [key, d] of Object.entries(defaults)) {
    out[key] = fillDefaults(value[key], d);
  }
  return out as T;
}

/**
 * The engine's config with anything it doesn't send filled in, like the
 * engine's own serde defaults: an engine older than the app (one left
 * running across an update) doesn't know settings added since.
 */
export function withConfigDefaults(config: Config): Config {
  return fillDefaults(config, defaultConfig());
}

/** The engine's status with fields an older engine doesn't send filled in. */
export function withStatusDefaults(status: Status): Status {
  return fillDefaults(status, idleStatus());
}
