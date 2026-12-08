import { ScanText, SquareTerminal, TextCursorInput, TextSearch } from "lucide-react";
import { NOT_SURE_MODES } from "@shared/config";
import { CategoryGroups } from "@/components/CategoryGroups";
import { ConfigGate } from "@/components/ConfigGate";
import { SaveIndicator } from "@/components/shell/SaveIndicator";
import { StrictnessPicker } from "@/components/StrictnessPicker";
import { Card, PageBody, PageHeader, Section } from "@/components/ui/layout";
import { SwitchRow } from "@/components/ui/rows";
import { Segmented } from "@/components/ui/segmented";
import { NOT_SURE_MODE_COPY, NOT_SURE_RELAXED_NOTE } from "@/lib/copy";

export function Protection() {
  return (
    <>
      <PageHeader title="What to hide" description="Choose what Veil hides and how careful it is." aside={<SaveIndicator />} />
      <ConfigGate>
        {(config, update) => (
          <PageBody>
            <Section title="How careful" description="Stricter means fewer chances for a leak, and more brief blurs.">
              <Card className="p-4">
                <StrictnessPicker config={config} update={update} />
              </Card>
            </Section>

            <Section
              title="When Veil isn't sure"
              description="Some things only look a bit like an email, a phone number or a key. Veil can hide them anyway and ask you."
            >
              <Card className="p-4">
                <Segmented
                  stretch
                  label="When Veil isn't sure"
                  value={config.notSure}
                  onChange={(m) => update((c) => (c.notSure = m))}
                  options={NOT_SURE_MODES.map((m) => ({ value: m, label: NOT_SURE_MODE_COPY[m].name }))}
                />
                <p className="mt-3 px-1 text-sm text-fg-2">
                  {config.strictness === "relaxed" && config.notSure !== "off"
                    ? NOT_SURE_RELAXED_NOTE
                    : NOT_SURE_MODE_COPY[config.notSure].description}
                </p>
              </Card>
            </Section>

            <Section title="Kinds of things" description="Open a group to fine-tune each kind.">
              <CategoryGroups config={config} update={update} />
            </Section>

            <Section title="How Veil finds them" description="All of this runs on your PC. Nothing is sent anywhere.">
              <Card>
                <SwitchRow
                  icon={<ScanText />}
                  title="Read text on screen"
                  description="Windows' built-in text recognition. Needed for emails, keys, card numbers, QR codes and your words."
                  checked={config.scanning.ocr}
                  onChange={(on) => update((c) => (c.scanning.ocr = on))}
                />
                <SwitchRow
                  icon={<TextCursorInput />}
                  title="Read app structure"
                  description="Finds password boxes, browser addresses, private links and profile menus even before the text shows."
                  checked={config.scanning.uia}
                  onChange={(on) => update((c) => (c.scanning.uia = on))}
                />
                <SwitchRow
                  icon={<TextSearch />}
                  title="Read text straight from apps"
                  description={
                    config.scanning.uia
                      ? "Reads web pages, chat apps and text boxes directly, for exact covers where screen reading misses a character."
                      : "Needs Read app structure."
                  }
                  checked={config.scanning.uia && config.scanning.readAppText}
                  disabled={!config.scanning.uia}
                  onChange={(on) => update((c) => (c.scanning.readAppText = on))}
                />
                <SwitchRow
                  icon={<SquareTerminal />}
                  title="Watch terminals and editors closely"
                  description="Extra care for secrets printed in terminals and .env files."
                  checked={config.scanning.terminals}
                  onChange={(on) => update((c) => (c.scanning.terminals = on))}
                />
              </Card>
            </Section>
          </PageBody>
        )}
      </ConfigGate>
    </>
  );
}
