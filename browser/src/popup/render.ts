// Puts a status into the popup's page (static/popup.html).

import { popupView, type PopupStatus, type Row } from "../shared/popup";

function byId(doc: Document, id: string): HTMLElement {
  const el = doc.getElementById(id);
  if (!el) throw new Error(`popup.html has no #${id}`);
  return el;
}

function setRow(el: HTMLElement, row: Row): void {
  el.textContent = row.value;
  el.dataset.tone = row.tone;
}

export function renderPopup(doc: Document, status: PopupStatus): void {
  const v = popupView(status);
  byId(doc, "hero").dataset.tone = v.tone;
  byId(doc, "title").textContent = v.title;
  byId(doc, "detail").textContent = v.detail;
  setRow(byId(doc, "app"), v.app);
  setRow(byId(doc, "stream"), v.stream);
  setRow(byId(doc, "page"), v.page);
  byId(doc, "reload").hidden = !v.reload;
}

/** "v0.2.1", or the pre-release name when there is one. */
export function versionLabel(manifest: { version: string; version_name?: string }): string {
  return `v${manifest.version_name ?? manifest.version}`;
}
