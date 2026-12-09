import { createContext, useContext } from "react";
import { Gauge, Globe, Highlighter, History, House, Info, Keyboard, KeyRound, ListChecks, LockKeyhole, MessageSquare, Palette, Settings2, ShieldAlert, ShieldCheck, type LucideIcon } from "lucide-react";
import type { PageId } from "@/engine/types";

export interface NavItem {
  id: PageId;
  label: string;
  icon: LucideIcon;
}

export interface NavSection {
  title: string | null;
  items: NavItem[];
}

export const NAV: NavSection[] = [
  {
    title: null,
    items: [
      { id: "home", label: "Home", icon: House },
      { id: "reports", label: "Reports", icon: History },
    ],
  },
  {
    title: "Protect",
    items: [
      { id: "protection", label: "What to hide", icon: ShieldCheck },
      { id: "rules", label: "Rules", icon: ListChecks },
      { id: "vault", label: "Secrets vault", icon: KeyRound },
    ],
  },
  {
    title: "While live",
    items: [
      { id: "safety", label: "Stream safety", icon: ShieldAlert },
      { id: "appearance", label: "Hide style", icon: Palette },
      { id: "highlights", label: "On your screen", icon: Highlighter },
      { id: "hotkeys", label: "Hotkeys", icon: Keyboard },
    ],
  },
  {
    title: "Connect",
    items: [
      { id: "integrations", label: "Discord & apps", icon: MessageSquare },
      { id: "browsers", label: "Browsers", icon: Globe },
    ],
  },
  {
    title: "Veil",
    items: [
      { id: "general", label: "General", icon: Settings2 },
      { id: "performance", label: "Performance", icon: Gauge },
      { id: "security", label: "PIN & backup", icon: LockKeyhole },
      { id: "privacy", label: "Privacy & about", icon: Info },
    ],
  },
];

export const PAGE_ORDER: PageId[] = NAV.flatMap((s) => s.items.map((i) => i.id));

export interface Nav {
  page: PageId;
  /** Open a page; with `setting`, scroll to that row or section and flash it. */
  navigate: (page: PageId, setting?: string) => void;
  /** Open the one-minute setup again. */
  openWelcome: () => void;
}

export const NavContext = createContext<Nav>({ page: "home", navigate: () => {}, openWelcome: () => {} });

export function useNav(): Nav {
  return useContext(NavContext);
}
