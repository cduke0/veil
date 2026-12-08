import { fileURLToPath } from "node:url";

// One source of truth for the IPC and config types: the app imports the
// Discord mod's shared mirrors (mod/src/shared) instead of copying them.
export const aliases = {
  "@": fileURLToPath(new URL("./src", import.meta.url)),
  "@shared": fileURLToPath(new URL("../mod/src/shared", import.meta.url)),
};
