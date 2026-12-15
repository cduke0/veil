// A "Veil" entry in Discord's settings sidebar, DOM-injected when the
// settings layer opens. Its page shows status, the auto-protect toggle and an
// Open Veil button; every other setting lives in the Veil app. If Discord's
// settings look different from what we expect, the entry is skipped and the
// self-test notes it.

import { render } from "preact";
import { useState } from "preact/hooks";
import { isLockedError, LOCKED_MESSAGE, type VeilClient } from "../client";
import { byClassPrefix, createRoot, onDomChange, query, queryAll } from "./dom";
import { useConfig, useConnection, useRuntime, useStatus } from "./hooks";
import { OpenIcon, VeilAlertIcon, VeilIcon } from "./icons";

const ITEM_ATTR = "data-veil-settings-item";

export type SettingsStatus = "protected" | "attention" | "off" | "engine" | "veil_off";

export function settingsStatus(
  enabled: boolean,
  autoProtect: boolean,
  connected: boolean,
  available: boolean,
  veilOff = false,
): SettingsStatus {
  // Turned off in the app: the saved settings are from before, and don't apply.
  if (veilOff) return "veil_off";
  if (!enabled || !autoProtect) return "off";
  if (!connected) return "engine";
  return available ? "protected" : "attention";
}

const STATUS_TEXT: Record<SettingsStatus, { title: string; body: string }> = {
  protected: { title: "Protected", body: "Go Live streams are protected automatically." },
  attention: { title: "Needs attention", body: "Veil can't protect Go Live right now." },
  off: { title: "Auto-protect is off", body: "Go Live streams aren't swapped to Veil's protected window." },
  engine: { title: "Veil isn't running", body: "Open Veil to start protection." },
  veil_off: { title: "Veil is off", body: "Go Live shares your screen as it is, without protection. Open Veil to turn it back on." },
};

export function SettingsPage({ client }: { client: VeilClient }) {
  const config = useConfig(client);
  const runtime = useRuntime(client);
  const connection = useConnection(client);
  const status = useStatus(client);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const s = settingsStatus(
    config.enabled,
    config.discord.autoProtect,
    connection === "connected",
    runtime.protectionAvailable,
    connection === "off",
  );
  const text = STATUS_TEXT[s];

  const toggle = async (flip: (d: typeof config) => void) => {
    if (saving) return;
    setSaving(true);
    setError(null);
    try {
      await client.updateConfig(flip);
    } catch (e) {
      if (isLockedError(e)) {
        setError(LOCKED_MESSAGE);
        void client.openApp("unlock");
      } else {
        setError("Couldn't save. Is Veil running?");
      }
    } finally {
      setSaving(false);
    }
  };

  return (
    <div class="veil-settings-page">
      <h2 class="veil-settings-title">Veil</h2>
      <div class="veil-card veil-status-card" data-status={s}>
        <span class="veil-status-icon">{s === "protected" ? <VeilIcon size={22} /> : <VeilAlertIcon size={22} />}</span>
        <div class="veil-status-text">
          <div class="veil-status-title">{text.title}</div>
          <div class="veil-status-body">
            {s === "protected" && status.state === "live" ? `Live now · hiding ${status.hiddenCount}` : text.body}
          </div>
          {s === "attention" && runtime.problems.length > 0 && (
            <ul class="veil-problems">
              {runtime.problems.map((p) => (
                <li key={p}>{p}</li>
              ))}
            </ul>
          )}
        </div>
      </div>

      <SettingSwitch
        title="Protect Go Live automatically"
        body="Swap Discord's stream to Veil's protected window whenever you go live."
        checked={config.discord.autoProtect}
        disabled={saving || connection !== "connected"}
        onToggle={() => toggle((d) => void (d.discord.autoProtect = !d.discord.autoProtect))}
      />
      <SettingSwitch
        title="Ask before pasting secrets"
        body="Before a password, key or token, private key or seed phrase goes into a message box. Checked on this PC; nothing is kept."
        checked={config.discord.pasteGuard !== false}
        disabled={saving || connection !== "connected"}
        onToggle={() => toggle((d) => void (d.discord.pasteGuard = d.discord.pasteGuard === false))}
      />
      {error && <div class="veil-inline-error">{error}</div>}

      <div class="veil-settings-footer">
        <button
          type="button"
          class="veil-btn veil-btn-primary"
          onClick={async () => {
            if (!(await client.openApp("dashboard"))) setError("The Veil app wasn't found. Reinstall Veil to fix this.");
          }}
        >
          <OpenIcon /> Open Veil
        </button>
        <span class="veil-muted">Everything else (rules, hotkeys, styles) is in the Veil app.</span>
      </div>
    </div>
  );
}

function SettingSwitch(p: { title: string; body: string; checked: boolean; disabled: boolean; onToggle: () => void }) {
  const bodyId = `veil-setting-${p.title.toLowerCase().replace(/[^a-z]+/g, "-")}`;
  return (
    <div class="veil-card veil-row">
      <div class="veil-row-text">
        <div class="veil-row-title">{p.title}</div>
        <div class="veil-row-body" id={bodyId}>
          {p.body}
        </div>
      </div>
      <button
        type="button"
        role="switch"
        class="veil-switch"
        aria-checked={p.checked}
        aria-label={p.title}
        aria-describedby={bodyId}
        disabled={p.disabled}
        onClick={p.onToggle}
      >
        <span class="veil-switch-knob" />
      </button>
    </div>
  );
}

/** Discord's settings layer and its sidebar tab list, if open. */
export function findSettingsMount(doc: ParentNode): { tablist: Element; content: Element | null } | null {
  const view = query(doc, byClassPrefix("standardSidebarView"));
  if (!view) return null;
  const sidebar = query(view, byClassPrefix("sidebarRegion", "sidebar")) ?? view;
  const tablist = query(sidebar, '[role="tablist"]') ?? query(sidebar, "nav");
  if (!tablist) return null;
  const content = query(view, byClassPrefix("contentRegion", "contentColumn"));
  return { tablist, content };
}

/** Class names for our item copied from one of Discord's own items, minus selected/hover state. */
export function itemClassFrom(template: Element | null): string {
  if (!template) return "veil-settings-item-fallback";
  return [...template.classList]
    .filter((c) => !/^(selected|hover|active|focused)/i.test(c) && !c.startsWith("veil-"))
    .join(" ");
}

/** Insert our item into Discord's sidebar (idempotent). Returns it, or null if there's no place. */
export function insertSettingsItem(tablist: Element, onClick: () => void): HTMLElement {
  const existing = tablist.querySelector(`[${ITEM_ATTR}]`);
  if (existing instanceof HTMLElement) return existing;
  const tabs = queryAll(tablist, '[role="tab"]').filter((t) => !t.hasAttribute(ITEM_ATTR));
  const template = tabs.find((t) => t.getAttribute("aria-selected") !== "true") ?? tabs[0] ?? null;
  const item = document.createElement("div");
  item.setAttribute(ITEM_ATTR, "");
  item.setAttribute("role", "tab");
  // Discord's own arrow-key navigation doesn't know this tab, so Tab must reach it.
  item.setAttribute("tabindex", "0");
  item.setAttribute("aria-selected", "false");
  item.className = `${itemClassFrom(template)} veil-settings-item`;
  item.textContent = "Veil";
  item.addEventListener("click", onClick);
  item.addEventListener("keydown", (e) => {
    if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      onClick();
    }
  });
  // Before the last separator (just above "Log Out"), else at the end.
  const separators = queryAll(tablist, byClassPrefix("separator"));
  const last = separators[separators.length - 1];
  if (last && last.parentElement === tablist) tablist.insertBefore(item, last);
  else tablist.appendChild(item);
  return item;
}

export function mountSettingsEntry(client: VeilClient): () => void {
  const panelHost = createRoot("veil-root veil-settings-root");
  let item: HTMLElement | null = null;
  let open = false;
  let reportedFail = false;
  let ro: ResizeObserver | null = null;

  const position = (content: Element | null) => {
    const r = content?.getBoundingClientRect();
    if (!r || r.width === 0) return;
    Object.assign(panelHost.style, { left: `${r.left}px`, top: `${r.top}px`, width: `${r.width}px`, height: `${r.height}px` });
  };

  const close = () => {
    if (!open) return;
    open = false;
    item?.setAttribute("aria-selected", "false");
    item?.classList.remove("veil-settings-item-selected");
    ro?.disconnect();
    ro = null;
    render(null, panelHost);
    panelHost.remove();
  };

  const openPage = () => {
    const mount = findSettingsMount(document);
    if (!mount) return;
    open = true;
    item?.setAttribute("aria-selected", "true");
    item?.classList.add("veil-settings-item-selected");
    document.body.appendChild(panelHost);
    position(mount.content);
    if (mount.content && typeof ResizeObserver !== "undefined") {
      ro?.disconnect();
      ro = new ResizeObserver(() => position(mount.content));
      ro.observe(mount.content);
    }
    render(<SettingsPage client={client} />, panelHost);
  };

  const onTablistClick = (e: Event) => {
    const tab = (e.target as Element | null)?.closest?.('[role="tab"]');
    if (tab && !tab.hasAttribute(ITEM_ATTR)) close();
  };

  const sync = () => {
    const mount = findSettingsMount(document);
    if (!mount) {
      if (query(document, byClassPrefix("standardSidebarView")) && !reportedFail) {
        reportedFail = true;
        client.reportUiCheck({ id: "ui:settings_mount", ok: false, critical: false, message: "Couldn't add Veil to Discord's settings." });
      }
      item = null;
      close();
      return;
    }
    if (item && mount.tablist.contains(item)) {
      if (open) position(mount.content);
      return;
    }
    item = insertSettingsItem(mount.tablist, openPage);
    mount.tablist.addEventListener("click", onTablistClick, true);
    client.reportUiCheck({ id: "ui:settings_mount", ok: true, critical: false, message: "Veil entry added to Discord's settings." });
  };

  sync();
  // Runs for the whole session, so it's throttled; opening settings is never that fast anyway.
  const stop = onDomChange(sync, 150);
  window.addEventListener("resize", sync, { passive: true });
  return () => {
    stop();
    window.removeEventListener("resize", sync);
    close();
    item?.remove();
  };
}
