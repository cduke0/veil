import { BrowsersPanel } from "@/components/browsers/BrowsersPanel";
import { PageBody, PageHeader } from "@/components/ui/layout";

/** Veil's browser extension: which browsers have it, and adding it to the rest. */
export function Browsers() {
  return (
    <>
      <PageHeader
        title="Browsers"
        description="Veil's extension reads web pages from inside your browser, so it covers private things faster and more exactly than from the screen."
      />
      <PageBody>
        <BrowsersPanel variant="page" />
      </PageBody>
    </>
  );
}
