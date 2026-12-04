import { cx } from "../lib/platform";

/** The "or" between a passkey and a password (§4.1): a footnote between two hairlines. */
export function OrDivider({ className }: { className?: string }) {
  return (
    <div className={cx("flex items-center gap-3 text-footnote text-muted-foreground", className)} aria-hidden>
      <span className="h-px flex-1 bg-border" />
      or
      <span className="h-px flex-1 bg-border" />
    </div>
  );
}
