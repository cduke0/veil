// Content script entry: top frame of every page, at document_idle, and
// injected into tabs already open when the extension is installed. A second
// copy in the same page (injected and declared) takes over from the first.

import type { ContentChrome } from "../shared/chrome";
import { pageScheduler } from "./schedule";
import { ContentScript } from "./script";

declare const chrome: ContentChrome;

const INSTANCE = "__veilContentScript";
const slot = globalThis as unknown as Record<string, ContentScript | undefined>;

slot[INSTANCE]?.dispose();
const script = new ContentScript(chrome, window, pageScheduler(window));
slot[INSTANCE] = script;
script.start();
