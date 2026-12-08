// "Hide while streaming" in a server channel's right-click menu: picks the
// channel as private (or unpicks it). DOM only, no menu patching: the
// channel comes from the element that was right-clicked (its list entry's
// `data-list-item-id`, or a channel link), the menu is found by Discord's
// menu id, and the item copies the classes of one of Discord's own items.
// If any of that isn't found, nothing is added and the self-test notes it.
// The same list is managed in the Veil app.

import { isChannelId } from "@shared/config";
import type { VeilClient } from "../client";
import { parseChannelRoute } from "../regions/gate";
import { byClassPrefix, onDomChange, query, queryAll } from "./dom";
import { itemClassFrom } from "./settings";

const ITEM_ATTR = "data-veil-menu-item";
const ENTRY_PREFIX = "channels___";
/** A menu that opens this soon after a right-click on a channel is that channel's menu. */
export const MENU_WINDOW_MS = 1500;

/** The server channel a right-click landed on, or null (DMs and everything else). */
export function channelFromTarget(target: EventTarget | null): string | null {
  if (!target || typeof (target as Element).closest !== "function") return null;
  const el = target as Element;
  const entry = el.closest(`[data-list-item-id^="${ENTRY_PREFIX}"]`);
  const fromEntry = entry?.getAttribute("data-list-item-id")?.slice(ENTRY_PREFIX.length) ?? "";
  if (isChannelId(fromEntry)) return fromEntry;
  const link = el.closest('a[href^="/channels/"]');
  const route = link ? parseChannelRoute(link.getAttribute("href") ?? "") : null;
  if (route && route.guildId !== "@me" && route.channelId) return route.channelId;
  return null;
}

/** Discord's channel (or thread) menu, by its id. */
export function findChannelMenu(doc: ParentNode): Element | null {
  return (
    query(doc, '[role="menu"]#channel-context') ??
    query(doc, '[role="menu"][id^="channel-context"]') ??
    query(doc, '[role="menu"]#thread-context') ??
    null
  );
}

export function menuLabel(picked: boolean): string {
  return picked ? "Stop hiding while streaming" : "Hide while streaming";
}

/** Add our item (idempotent): a group of its own after the menu's first group. */
export function insertMenuItem(menu: Element, picked: boolean, onClick: () => void): HTMLElement {
  const existing = menu.querySelector(`[${ITEM_ATTR}]`);
  if (existing instanceof HTMLElement) return existing;
  const items = queryAll(menu, '[role="menuitem"]').filter((i) => !i.hasAttribute(ITEM_ATTR));
  const template = items.find((i) => !/danger/i.test(i.className)) ?? items[0] ?? null;
  const labelTemplate = template ? query(template, byClassPrefix("label")) : null;

  const item = document.createElement("div");
  item.setAttribute(ITEM_ATTR, "");
  item.setAttribute("role", "menuitem");
  item.setAttribute("tabindex", "-1");
  item.id = "channel-context-veil-hide-while-streaming";
  item.className = `${template ? itemClassFrom(template) : ""} veil-menu-item`.trim();
  const label = document.createElement("div");
  label.className = labelTemplate ? itemClassFrom(labelTemplate) : "veil-menu-label";
  label.textContent = menuLabel(picked);
  item.appendChild(label);
  const run = (e: Event) => {
    e.preventDefault();
    e.stopPropagation();
    onClick();
  };
  item.addEventListener("click", run);
  item.addEventListener("keydown", (e) => {
    if (e.key === "Enter" || e.key === " ") run(e);
  });

  const groups = queryAll(menu, '[role="group"]');
  const first = groups[0];
  if (first?.parentElement) {
    const group = document.createElement("div");
    group.setAttribute("role", "group");
    group.setAttribute(`${ITEM_ATTR}-group`, "");
    group.appendChild(item);
    const sepTemplate = query(menu, byClassPrefix("separator"));
    const parent = first.parentElement;
    const after = first.nextSibling;
    if (sepTemplate) {
      const sep = document.createElement("div");
      sep.className = itemClassFrom(sepTemplate);
      sep.setAttribute(`${ITEM_ATTR}-sep`, "");
      parent.insertBefore(sep, after);
      parent.insertBefore(group, sep.nextSibling);
    } else {
      parent.insertBefore(group, after);
    }
  } else {
    (query(menu, byClassPrefix("scroller")) ?? menu).appendChild(item);
  }
  return item;
}

/** Close Discord's menu the way a key press would. */
function closeMenu(): void {
  try {
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", code: "Escape", keyCode: 27, bubbles: true }));
  } catch {
    // the user can click away
  }
}

export function mountChannelMenu(client: VeilClient): () => void {
  let last: { id: string; at: number } | null = null;
  // Self-test changes re-attach to the engine: report success once, and a
  // failure only while it never worked.
  let worked = false;
  let failed = false;

  const onContextMenu = (e: Event) => {
    try {
      const id = channelFromTarget(e.target);
      last = id ? { id, at: performance.now() } : null;
    } catch {
      last = null;
    }
  };

  const toggle = async (id: string) => {
    closeMenu();
    const picked = await client.togglePrivateChannel(id);
    if (picked === null && client.locked) {
      void client.openUnlock();
    } else if (picked === null) {
      client.notices.emit({ level: "warn", code: "mod_private_channel_failed", message: "Veil couldn't save that. Is Veil running?" });
    } else {
      client.notices.emit({
        level: "info",
        code: picked ? "mod_private_channel_added" : "mod_private_channel_removed",
        message: picked
          ? "Veil will hide this channel while you stream. Your list is in the Veil app."
          : "Veil won't hide this channel any more.",
      });
    }
  };

  const decorate = () => {
    if (!last || performance.now() - last.at > MENU_WINDOW_MS) return;
    const menu = findChannelMenu(document);
    if (!menu) {
      if (!worked && !failed && performance.now() - last.at > 500 && query(document, '[role="menu"]')) {
        failed = true;
        client.reportUiCheck({ id: "ui:channel_menu", ok: false, critical: false, message: "Couldn't add Veil to Discord's channel menu." });
      }
      return;
    }
    if (menu.querySelector(`[${ITEM_ATTR}]`)) return;
    const id = last.id;
    insertMenuItem(menu, client.isPrivateChannel(id), () => void toggle(id));
    if (!worked) {
      worked = true;
      client.reportUiCheck({ id: "ui:channel_menu", ok: true, critical: false, message: "Added to Discord's channel menu." });
    }
  };

  document.addEventListener("contextmenu", onContextMenu, true);
  const stop = onDomChange(decorate);
  return () => {
    document.removeEventListener("contextmenu", onContextMenu, true);
    stop();
  };
}
