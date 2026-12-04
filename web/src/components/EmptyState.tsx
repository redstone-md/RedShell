import type { ReactNode } from "react";
import { cx } from "../lib/platform";

interface EmptyStateProps {
  /** A Lucide glyph; it is drawn at 40px in `--muted-foreground`. */
  icon: ReactNode;
  title: string;
  body?: ReactNode;
  /** The action (or a command block), 16px under the text. */
  children?: ReactNode;
  /** `h1` when the state is the whole page, without a header of its own. */
  heading?: "h1" | "h2";
  className?: string;
}

/**
 * The one template for empty and error screens (§3.13): glyph, heading, muted body, action.
 * Callers place it (centred in the page, or 18vh down a screen with a header).
 */
export function EmptyState({ icon, title, body, children, heading: Heading = "h2", className }: EmptyStateProps) {
  return (
    <div className={cx("flex flex-col items-center px-8 text-center", className)}>
      <span aria-hidden className="text-muted-foreground [&>svg]:size-10">
        {icon}
      </span>
      <Heading className="mt-4 text-heading">{title}</Heading>
      {body && <p className="mt-1 max-w-[22rem] text-body text-muted-foreground">{body}</p>}
      {children && <div className="mt-4 flex w-full flex-col items-center gap-3">{children}</div>}
    </div>
  );
}
