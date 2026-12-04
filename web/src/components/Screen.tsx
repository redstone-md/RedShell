import { ChevronLeft } from "lucide-react";
import { type ReactNode, useState } from "react";
import { useWide } from "../lib/hooks";
import { useNav } from "../lib/nav";
import { cx } from "../lib/platform";
import { Button } from "./Button";

/** Scroll distance after which the large title has gone under the nav row. */
const LARGE_TITLE_PX = 40;

interface ScreenProps {
  /** The small centred title in the 52px header. */
  title?: string;
  /** A large title that scrolls under the nav row, handing off to the small one (the inbox). */
  largeTitle?: string;
  subtitle?: ReactNode;
  /** Where the back button goes; no back button without it. */
  back?: string;
  /** A ghost button on the left instead of a back button (Cancel). */
  leading?: ReactNode;
  actions?: ReactNode;
  /** Under the header, not scrolling (the reconnecting strip). */
  strip?: ReactNode;
  children: ReactNode;
  className?: string;
}

/**
 * A screen with its own scroll: the 52px header pads the top safe area and gets its hairline
 * only once content scrolls under it. In the wide layout it is a centred 640px column.
 */
export function Screen({ title, largeTitle, subtitle, back, leading, actions, strip, children, className }: ScreenProps) {
  // Booleans, not the offset, so scrolling re-renders only when one of them flips.
  const [scrolled, setScrolled] = useState(false);
  const [handedOff, setHandedOff] = useState(false);
  const nav = useNav();
  const wide = useWide();
  const smallTitle = title ?? (largeTitle && handedOff ? largeTitle : undefined);

  return (
    <div
      className="flex h-dvh flex-col overflow-y-auto overscroll-contain px-safe"
      onScroll={(event) => {
        const top = event.currentTarget.scrollTop;
        setScrolled(top > 0);
        setHandedOff(top > LARGE_TITLE_PX);
      }}
    >
      <header
        className={cx(
          "sticky top-0 z-20 shrink-0 bg-background pt-safe transition-shadow duration-(--dur-fast)",
          scrolled && "shadow-[inset_0_-1px_0_var(--border)]",
        )}
      >
        <div className="relative mx-auto flex h-13 w-full max-w-[640px] items-center gap-1 px-1">
          {leading ??
            (back && !(wide && back === "/") ? (
              <Button variant="ghost" size="icon" aria-label="Back" onClick={() => nav.back(back)}>
                <ChevronLeft size={24} aria-hidden />
              </Button>
            ) : null)}
          {smallTitle && (
            <h1
              key={smallTitle}
              className="pointer-events-none absolute inset-x-16 animate-fade truncate text-center text-heading"
              aria-hidden={largeTitle !== undefined && title === undefined}
            >
              {smallTitle}
            </h1>
          )}
          <div className="ml-auto flex items-center">{actions}</div>
        </div>
        {strip}
      </header>
      <main className={cx("mx-auto w-full max-w-[640px] flex-1 pb-[calc(var(--safe-bottom)+1rem)]", className)}>
        {largeTitle && (
          <div className="px-5 pt-1 pb-4">
            <h1 className="text-title">{largeTitle}</h1>
            {subtitle && <p className="mt-1 font-mono text-footnote text-muted-foreground">{subtitle}</p>}
          </div>
        )}
        {children}
      </main>
    </div>
  );
}
