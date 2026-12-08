// Applies the app's look: theme (system/dark/light), Mica, and reduce motion.
// Reduce motion = config.app.reduceMotion, or Windows' setting when that is
// null. Under it, <MotionConfig reducedMotion="always"> makes motion skip
// transforms (crossfades only) and decorative loops stop (useReduceMotion).

import { createContext, useContext, useEffect, useState, type ReactNode } from "react";
import { MotionConfig } from "motion/react";
import type { Theme } from "@shared/config";
import { useHost, useVeil } from "@/store/react";

const ReduceMotionContext = createContext(false);

export function useReduceMotion(): boolean {
  return useContext(ReduceMotionContext);
}

function useMedia(query: string): boolean {
  const [matches, setMatches] = useState(() => (typeof matchMedia === "undefined" ? false : matchMedia(query).matches));
  useEffect(() => {
    if (typeof matchMedia === "undefined") return;
    const mq = matchMedia(query);
    const on = () => setMatches(mq.matches);
    on();
    mq.addEventListener("change", on);
    return () => mq.removeEventListener("change", on);
  }, [query]);
  return matches;
}

export function resolveTheme(theme: Theme, systemDark: boolean): "dark" | "light" {
  return theme === "system" ? (systemDark ? "dark" : "light") : theme;
}

export function AppearanceProvider({ children, mica = false, forceTheme }: { children: ReactNode; mica?: boolean; forceTheme?: "dark" | "light" }) {
  const host = useHost();
  const theme = useVeil((s) => s.config?.app.theme ?? "system");
  const reducePref = useVeil((s) => s.config?.app.reduceMotion ?? null);
  const systemDark = useMedia("(prefers-color-scheme: dark)");
  const systemReduce = useMedia("(prefers-reduced-motion: reduce)");
  const resolved = forceTheme ?? resolveTheme(theme, systemDark);
  const reduce = reducePref ?? systemReduce;

  useEffect(() => {
    const root = document.documentElement;
    root.dataset.theme = resolved;
    if (mica) root.dataset.mica = "";
    else delete root.dataset.mica;
    if (reduce) root.dataset.reduceMotion = "";
    else delete root.dataset.reduceMotion;
  }, [resolved, mica, reduce]);

  useEffect(() => {
    if (!forceTheme) host.setTheme(theme);
  }, [host, theme, forceTheme]);

  return (
    <ReduceMotionContext.Provider value={reduce}>
      <MotionConfig reducedMotion={reduce ? "always" : "never"}>{children}</MotionConfig>
    </ReduceMotionContext.Provider>
  );
}
