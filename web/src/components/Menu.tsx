import { Fragment, type ReactNode } from "react";
import { cx } from "../lib/platform";

export interface MenuItem {
  label: string;
  icon?: ReactNode;
  destructive?: boolean;
  onSelect: () => void;
}

const MENU_WIDTH = 224;

const openPopover = (element: HTMLDivElement | null) => {
  if (!element) return;
  element.showPopover();
  element.querySelector<HTMLButtonElement>("button")?.focus();
};

/**
 * A light-dismiss menu (long-press, right-click, overflow) at a point on screen, on the native
 * popover API: outside taps and Esc close it. A level-3 surface; a hairline sets the destructive
 * item (End session) apart from the rest.
 */
export function Menu({ at, items, label, onClose }: { at: { x: number; y: number }; items: MenuItem[]; label: string; onClose: () => void }) {
  const left = Math.min(Math.max(8, at.x), window.innerWidth - MENU_WIDTH - 8);
  const top = Math.min(at.y, window.innerHeight - items.length * 44 - 32);
  return (
    <div
      ref={openPopover}
      popover="auto"
      role="menu"
      aria-label={label}
      onToggle={(event) => {
        if (event.newState === "closed") onClose();
      }}
      className="m-0 animate-[dialog-in_var(--dur-fast)_var(--ease-out)_both] rounded-lg border border-border bg-popover py-1 text-foreground shadow-float"
      style={{ left, top, width: MENU_WIDTH, position: "fixed" }}
    >
      {items.map((item, index) => (
        <Fragment key={item.label}>
          {item.destructive && index > 0 && <div role="separator" className="my-1 h-px bg-border" />}
          <button
            type="button"
            role="menuitem"
            onClick={() => {
              onClose();
              item.onSelect();
            }}
            className={cx(
              "flex min-h-11 w-full items-center gap-3 px-4 text-left text-body pressed:bg-accent hover:bg-accent focus-visible:bg-accent",
              item.destructive && "text-destructive",
            )}
          >
            {item.icon && <span className="text-muted-foreground [&>svg]:size-5">{item.icon}</span>}
            {item.label}
          </button>
        </Fragment>
      ))}
    </div>
  );
}
