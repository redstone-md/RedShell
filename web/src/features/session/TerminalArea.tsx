import "@xterm/xterm/css/xterm.css";
import { ArrowDown } from "lucide-react";
import { useEffect, useRef } from "react";
import { useApi } from "../../api/queries";
import { cx } from "../../lib/platform";
import { useKeys } from "../../state/keys";
import { usePrefs } from "../../state/prefs";
import { toast } from "../../state/ui";
import { TerminalController, type TerminalState } from "./controller";

interface TerminalAreaProps {
  session: string;
  state: TerminalState;
  dimmed: boolean;
  onState: (state: Partial<TerminalState>) => void;
  onController: (controller: TerminalController | null) => void;
  controller: TerminalController | null;
}

/**
 * The full-bleed terminal: mounts a `TerminalController` once the bundled mono font is loaded
 * (so xterm measures the right cell), and keeps it in step with the font and screen-reader
 * preferences.
 */
export function TerminalArea({ session, state, dimmed, onState, onController, controller }: TerminalAreaProps) {
  const api = useApi();
  const area = useRef<HTMLDivElement>(null);
  const box = useRef<HTMLDivElement>(null);
  const fontSize = usePrefs((prefs) => prefs.fontSize);
  const screenReader = usePrefs((prefs) => prefs.screenReader);

  useEffect(() => {
    let disposed = false;
    let mounted: TerminalController | null = null;
    const { fontSize: size, screenReader: reader, setFontSize } = usePrefs.getState();
    void document.fonts.load(`${size}px 'JetBrains Mono'`).finally(() => {
      if (disposed || !area.current || !box.current) return;
      mounted = new TerminalController({
        connection: api.connection,
        session,
        fontSize: size,
        screenReader: reader,
        modify: (data) => useKeys.getState().modify(data),
        onState,
        onZoom: (px, cols) => {
          setFontSize(px);
          toast(`${px}px · ${cols} columns`);
        },
      });
      mounted.mount(area.current, box.current);
      onController(mounted);
    });
    return () => {
      disposed = true;
      mounted?.dispose();
      onController(null);
      useKeys.getState().reset();
    };
  }, [api, session, onState, onController]);

  useEffect(() => controller?.setFontSize(fontSize), [controller, fontSize]);
  useEffect(() => controller?.setScreenReader(screenReader), [controller, screenReader]);

  return (
    <div
      ref={area}
      className={cx(
        "relative min-h-0 flex-1 touch-none overflow-hidden bg-(--terminal-background) transition-opacity duration-(--dur-fast)",
        dimmed && "opacity-60",
      )}
    >
      <div ref={box} className="absolute top-0 left-2" />
      {!state.ready && (
        <p className="absolute inset-0 flex animate-[fade_1ms_300ms_both] items-center justify-center text-footnote text-muted-foreground">
          Connecting…
        </p>
      )}
      {state.scrolledUp && (
        <button
          type="button"
          aria-label="Scroll to bottom"
          onClick={() => controller?.scrollToBottom()}
          className="absolute right-3 bottom-3 flex size-11 animate-enter items-center justify-center"
        >
          <span className="flex size-9 items-center justify-center rounded-full border border-border bg-popover shadow-float">
            <ArrowDown size={18} aria-hidden />
          </span>
        </button>
      )}
    </div>
  );
}
