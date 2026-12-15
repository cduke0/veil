import { useEffect, useState } from "react";
import { Power } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Dialog } from "@/components/ui/overlay";
import { TURN_OFF_COPY } from "@/lib/copy";
import { onAskTurnOff, turnVeilOff, turnVeilOn } from "@/lib/power";
import { isLive } from "@/store/derive";
import { useHost, useStore, useVeil } from "@/store/react";

/**
 * "Turn Veil off?": opened from General, Home and the tray. Confirming ends
 * Veil completely (engine, protected window, tray) until it's opened again.
 */
export function TurnOffDialog() {
  const store = useStore();
  const host = useHost();
  const [open, setOpen] = useState(false);
  const live = useVeil((s) => s.connection.state === "connected" && isLive(s.status));

  useEffect(() => {
    const show = () => setOpen(true);
    const offAsk = onAskTurnOff(show);
    const offTray = host.onTurnOffRequest(show);
    return () => {
      offAsk();
      offTray();
    };
  }, [host]);

  const confirm = () => {
    // Close first, so a PIN prompt (when Veil is locked) isn't stacked on this one.
    setOpen(false);
    void turnVeilOff(store, host);
  };

  const C = TURN_OFF_COPY.dialog;
  return (
    <Dialog
      open={open}
      onOpenChange={setOpen}
      title={C.title}
      description={C.body}
      className="w-[min(460px,calc(100vw-48px))]"
      footer={
        <>
          <Button variant="ghost" onClick={() => setOpen(false)}>
            {C.cancel}
          </Button>
          <Button variant={live ? "danger" : "primary"} icon={<Power />} onClick={confirm}>
            {C.confirm}
          </Button>
        </>
      }
    >
      <div className="space-y-2 text-sm text-fg-2">
        {live && <p className="font-medium text-warn">{C.live}</p>}
        <p>{C.discord}</p>
      </div>
    </Dialog>
  );
}

/** "Turn Veil on", while the app is open and Veil is off. */
export function TurnOnButton({ size }: { size?: "md" | "lg" }) {
  const store = useStore();
  const host = useHost();
  const [busy, setBusy] = useState(false);
  return (
    <Button
      variant="primary"
      size={size}
      icon={<Power />}
      loading={busy}
      onClick={() => {
        setBusy(true);
        void turnVeilOn(store, host).finally(() => setBusy(false));
      }}
    >
      {TURN_OFF_COPY.off.button}
    </Button>
  );
}
