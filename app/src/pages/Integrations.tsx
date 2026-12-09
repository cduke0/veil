import { motion } from "motion/react";
import {
  BellOff,
  Camera,
  ClipboardX,
  Eye,
  Hash,
  Info,
  MessageSquareLock,
  MonitorSmartphone,
  QrCode,
  Radio,
  RefreshCw,
  ShieldCheck,
  SlidersHorizontal,
  StickyNote,
  UserPlus,
  VenetianMask,
} from "lucide-react";
import { categoryEnabled } from "@shared/config";
import { BrowserExtension } from "@/components/BrowserExtension";
import { ConfigGate } from "@/components/ConfigGate";
import { DiscordShownBanner } from "@/components/discord/DiscordShownBanner";
import { PrivateChannels } from "@/components/discord/PrivateChannels";
import { DiscordInstalls } from "@/components/DiscordInstalls";
import { ShareGuide } from "@/components/home/ShareGuide";
import { SaveIndicator } from "@/components/shell/SaveIndicator";
import { Button } from "@/components/ui/button";
import { Badge } from "@/components/ui/feedback";
import { Card, PageBody, PageHeader, Section } from "@/components/ui/layout";
import { SwitchRow } from "@/components/ui/rows";
import { OUTPUT_WINDOW_NAME } from "@/lib/copy";
import { itemVariants, listVariants } from "@/lib/motion";
import { useIntegrations } from "@/lib/useIntegrations";
import { setCategory } from "@/store/configEdit";

const LATER = [
  { icon: MonitorSmartphone, name: "Veil screen", text: "A virtual display for apps that can only share a whole screen." },
  { icon: Camera, name: "Virtual camera", text: "Use the protected view as a webcam in any app." },
  { icon: Radio, name: "OBS source", text: "Add Veil to a scene directly, no window capture needed." },
];

export function Integrations() {
  const api = useIntegrations();
  return (
    <>
      <PageHeader title="Discord & other apps" description="Veil works with any app that can share a window. Discord gets a little extra." aside={<SaveIndicator />} />
      <ConfigGate>
        {(config, update) => (
          <PageBody>
            <Section
              title="Discord on this PC"
              description="Turn it on and Go Live is protected by itself. Works next to Vencord, Equicord, BetterDiscord and Replugged."
              action={
                <Button size="sm" variant="ghost" icon={<RefreshCw />} onClick={api.refresh}>
                  Refresh
                </Button>
              }
            >
              <DiscordInstalls api={api} />
              <p className="mt-2.5 flex gap-2 px-1 text-xs text-fg-3">
                <Info className="mt-px size-3.5 shrink-0" aria-hidden="true" />
                Vesktop, Legcord and Discord in a browser don't get the automatic Go Live yet. Start protecting in Veil and share
                “{OUTPUT_WINDOW_NAME}” there instead.
              </p>
            </Section>

            <Section title="In Discord">
              <Card>
                <SwitchRow
                  icon={<ShieldCheck />}
                  title="Protect when I Go Live"
                  description="Veil swaps in the protected window as soon as you start a stream."
                  checked={config.discord.autoProtect}
                  onChange={(on) => update((c) => (c.discord.autoProtect = on))}
                />
                <SwitchRow
                  icon={<SlidersHorizontal />}
                  title="Veil buttons in Discord"
                  description="A Veil badge with the live count, plus panic, pause and click-to-hide next to Discord's stream buttons."
                  checked={config.discord.streamControls}
                  onChange={(on) => update((c) => (c.discord.streamControls = on))}
                />
                <SwitchRow
                  icon={<VenetianMask />}
                  title="Streamer Mode while live"
                  description="Turns on Discord's Streamer Mode during a stream, then puts it back."
                  checked={config.stream.autoStreamerMode}
                  onChange={(on) => update((c) => (c.stream.autoStreamerMode = on))}
                />
              </Card>
              <p className="mt-2.5 flex gap-2 px-1 text-xs text-fg-3">
                <Info className="mt-px size-3.5 shrink-0" aria-hidden="true" />
                Discord's terms don't allow client mods. Few people hear about it, but it's a real risk to your account. If Discord changes
                and Veil can't hook in, your stream freezes or goes black. It never shows your raw screen.
              </p>
            </Section>

            <Section
              title="DMs and private channels"
              description="While you stream, your DMs and the server channels you pick stay hidden whole. Press Show on one in Discord to put it on stream until you leave it."
            >
              <DiscordShownBanner className="mb-3" />
              <Card>
                <SwitchRow
                  icon={<MessageSquareLock />}
                  title="Hide DMs"
                  description="Your DM list, and any DM or group DM you open."
                  checked={categoryEnabled(config, "discord_dms")}
                  onChange={(on) => update((c) => setCategory(c, "discord_dms", on))}
                />
                <SwitchRow
                  icon={<Hash />}
                  title="Hide private channels"
                  description="The channels below: their messages, header, member list and their name in the channel list."
                  checked={categoryEnabled(config, "discord_private_channel")}
                  onChange={(on) => update((c) => setCategory(c, "discord_private_channel", on))}
                />
                <SwitchRow
                  icon={<Eye />}
                  title="Show button in Discord"
                  description="Lets you show the DM or channel you have open, until you leave it or the stream ends. Off keeps them hidden."
                  checked={config.discord.allowShow}
                  onChange={(on) => update((c) => (c.discord.allowShow = on))}
                />
              </Card>
              <Card className="mt-3">
                <PrivateChannels channels={config.discord.privateChannels} update={update} />
              </Card>
              <p className="mt-2.5 flex gap-2 px-1 text-xs text-fg-3">
                <Info className="mt-px size-3.5 shrink-0" aria-hidden="true" />
                Veil keeps each channel's ID and the name you see here in its settings file on this PC, and nowhere else.
              </p>
            </Section>

            <Section title="Leak guards" description="Other ways private things slip out of Discord, on stream and in chat.">
              <Card>
                <SwitchRow
                  icon={<ClipboardX />}
                  title="Ask before pasting secrets"
                  description="Before a password, key or token, private key or seed phrase goes into a Discord message box. Veil checks the paste on this PC and keeps nothing."
                  checked={config.discord.pasteGuard}
                  onChange={(on) => update((c) => (c.discord.pasteGuard = on))}
                />
                <SwitchRow
                  icon={<UserPlus />}
                  title="Hide friend requests"
                  description="Requests you've had or sent, on Discord's Friends page, while you stream."
                  checked={categoryEnabled(config, "discord_friend_request")}
                  onChange={(on) => update((c) => setCategory(c, "discord_friend_request", on))}
                />
                <SwitchRow
                  icon={<StickyNote />}
                  title="Hide your notes on people"
                  description="The notes you've written on someone's profile, while you stream."
                  checked={categoryEnabled(config, "discord_note")}
                  onChange={(on) => update((c) => setCategory(c, "discord_note", on))}
                />
                <SwitchRow
                  icon={<BellOff />}
                  title="Mute Discord's sounds while live"
                  description="Message pings, joins and leaves stay quiet during a stream, using Streamer Mode's Disable Sounds. Streamer Mode turns on for the stream too."
                  checked={config.discord.muteSoundsLive}
                  onChange={(on) => update((c) => (c.discord.muteSoundsLive = on))}
                />
                <SwitchRow
                  icon={<QrCode />}
                  title="Warn about QR logins"
                  description="While you're live: a warning when Discord's QR login opens, and a question before a Discord login link opens. Scammers use these to take over accounts."
                  checked={config.discord.qrLoginWarning}
                  onChange={(on) => update((c) => (c.discord.qrLoginWarning = on))}
                />
              </Card>
            </Section>

            <Section
              title="Browsers"
              description="Chrome, Edge, Brave, Opera, Vivaldi and Chromium. The extension only talks to Veil on this PC and sends nothing anywhere else."
            >
              <BrowserExtension />
            </Section>

            <Section title="Other apps" description="Zoom, Teams, Google Meet, OBS, Slack and recorders: start protecting on Home, then share Veil's window.">
              <ShareGuide />
            </Section>

            <Section title="Coming later">
              <motion.div variants={listVariants} initial="hidden" animate="show" className="grid grid-cols-3 gap-3">
                {LATER.map(({ icon: Icon, name, text }) => (
                  <motion.div key={name} variants={itemVariants} className="rounded-xl border border-dashed border-line-strong p-4">
                    <div className="flex items-center justify-between">
                      <Icon className="size-[18px] text-fg-3" aria-hidden="true" />
                      <Badge>Later</Badge>
                    </div>
                    <div className="mt-3 text-sm font-semibold text-fg-2">{name}</div>
                    <div className="mt-0.5 text-xs text-fg-3">{text}</div>
                  </motion.div>
                ))}
              </motion.div>
            </Section>
          </PageBody>
        )}
      </ConfigGate>
    </>
  );
}
