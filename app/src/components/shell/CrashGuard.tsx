import { Component, type ErrorInfo, type ReactNode } from "react";
import { RotateCcw } from "lucide-react";
import { Button } from "@/components/ui/button";

interface Props {
  children: ReactNode;
  /** Closes the window (to the tray, like the title bar's X). */
  onClose?: () => void;
}

interface State {
  crashed: boolean;
}

/**
 * If a screen throws while drawing, show a way out instead of an empty
 * window. The window has no system title bar, so without this a crash leaves
 * nothing to click. Protection doesn't depend on this window: the engine keeps
 * running.
 */
export class CrashGuard extends Component<Props, State> {
  override state: State = { crashed: false };

  static getDerivedStateFromError(): State {
    return { crashed: true };
  }

  override componentDidCatch(_error: unknown, info: ErrorInfo) {
    // Where it happened only: the error's own text could quote data.
    console.error("Veil's window stopped drawing", info.componentStack);
  }

  override render() {
    if (!this.state.crashed) return this.props.children;
    return <CrashScreen onClose={this.props.onClose} />;
  }
}

function CrashScreen({ onClose }: { onClose?: () => void }) {
  return (
    <div className="flex h-full flex-col">
      <div data-tauri-drag-region className="flex h-10 shrink-0 items-center justify-between pl-4">
        <span data-tauri-drag-region className="text-xs font-semibold tracking-wide text-fg-2">
          Veil
        </span>
        {onClose && (
          <button
            type="button"
            aria-label="Close"
            title="Close"
            onClick={onClose}
            className="grid h-full w-[46px] place-items-center text-fg-2 transition-colors duration-100 hover:bg-[#c42b1c] hover:text-white"
          >
            <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
              <path d="M0.5 0.5l9 9M9.5 0.5l-9 9" stroke="currentColor" strokeWidth="1" />
            </svg>
          </button>
        )}
      </div>
      <div role="alert" className="flex flex-1 flex-col items-center justify-center gap-4 px-10 text-center">
        <h1 className="text-lg font-semibold text-fg">This window ran into a problem</h1>
        <p className="max-w-md text-sm text-fg-2">
          Veil keeps working in the background, and protection isn't affected. Only this window stopped. Reloading it usually fixes this.
        </p>
        <Button variant="primary" icon={<RotateCcw />} onClick={() => location.reload()}>
          Reload window
        </Button>
      </div>
    </div>
  );
}
