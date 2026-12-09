// Mirrors crates/veil-protocol/src/lib.rs, "Browser extension" section
// (spec: docs/browser-extension.md). Change both in the same change. Wire
// format is camelCase JSON; enum values are snake_case strings.

/** Engine categories (veil-core `Category`). Passed through from scan hits to page hits. */
export type Category = string;

export type BrowserKind = "chrome" | "edge" | "brave" | "opera" | "vivaldi" | "chromium" | "other";

export interface BrowserAttach {
  browser: BrowserKind;
  /** The host fills this in; the extension sends 0. */
  browserPid: number;
  extensionVersion: string;
}

export interface BrowserAttachResult {
  active: boolean;
}

/** One block of page text (a paragraph, a cell, an input's value). */
export interface BrowserBlock {
  id: number;
  text: string;
  before: string;
  after: string;
  field: boolean;
}

export interface BrowserScan {
  blocks: BrowserBlock[];
}

/** UTF-16 offsets into the block's `text`. */
export interface BrowserHit {
  block: number;
  start: number;
  end: number;
  category: Category;
  confidence: number;
}

export interface BrowserScanResult {
  hits: BrowserHit[];
}

export interface CssRect {
  x: number;
  y: number;
  w: number;
  h: number;
}

export interface CssSize {
  w: number;
  h: number;
}

/** A browser window as chrome.windows gives it (DIPs). */
export interface BrowserWindow {
  id: number;
  left: number;
  top: number;
  width: number;
  height: number;
  focused: boolean;
  state: string;
  incognito: boolean;
}

export interface BrowserPageHit {
  rect: CssRect;
  category: Category;
  confidence: number;
}

export interface BrowserPassword {
  rect: CssRect;
  revealed: boolean;
}

/** What one window's active tab shows. Rects: CSS px, top frame's viewport. */
export interface BrowserPage {
  seq: number;
  window: BrowserWindow;
  tab: number;
  url?: string;
  ready: boolean;
  complete: boolean;
  /** Wall clock (Unix ms) when the content script measured the page; 0 when not ready. */
  measuredAt: number;
  dpr: number;
  viewport: CssSize;
  hits: BrowserPageHit[];
  passwords: BrowserPassword[];
  media: CssRect[];
}

export interface BrowserGone {
  window: number;
}

export interface BrowserActive {
  active: boolean;
}

/** `browser_limits` in Rust. */
export const LIMITS = {
  /** UTF-16 units of one block's `text`. */
  maxBlockUnits: 20_000,
  /** UTF-16 units of `before` / `after`. */
  maxContextUnits: 256,
  maxBlocks: 400,
  /** Bytes of text per `browser.scan`. */
  maxScanBytes: 256 * 1024,
  maxHits: 2_000,
  maxPasswords: 64,
  maxMedia: 256,
} as const;

export interface Methods {
  "browser.attach": { params: BrowserAttach; result: BrowserAttachResult };
  "browser.scan": { params: BrowserScan; result: BrowserScanResult };
  "browser.page": { params: BrowserPage; result: never };
  "browser.gone": { params: BrowserGone; result: never };
}

export type Method = keyof Methods;

export type ErrorCode =
  | "unauthorized"
  | "bad_request"
  | "unknown_method"
  | "not_ready"
  | "no_session"
  | "unsupported"
  | "internal"
  | "locked";

export interface CallError {
  code: ErrorCode;
  message: string;
}

/**
 * Pushed to the extension. `browserActive` comes from the engine.
 * `hostConnected` is the native host's own (not in the Rust protocol): it
 * (re)connected to the engine, so the extension must `browser.attach` again.
 */
export type HostEvent =
  | { event: "browserActive"; data: BrowserActive }
  | { event: "hostConnected"; data: Record<string, never> };

/** The native messaging host's name (registered by the Veil app). */
export const HOST_NAME = "com.veil.bridge";
