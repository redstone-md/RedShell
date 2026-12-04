import { CircleAlert } from "lucide-react";
import type { ReactNode } from "react";
import { cx } from "../lib/platform";

interface InlineErrorProps {
  children: ReactNode;
  id?: string;
  /** Announced as it appears: for errors that answer a tap rather than sit under a field. */
  alert?: boolean;
  className?: string;
}

/** An inline error (§3.2): a footnote in `--destructive` after a 14px `circle-alert`. */
export function InlineError({ children, id, alert = false, className }: InlineErrorProps) {
  return (
    <p id={id} role={alert ? "alert" : undefined} className={cx("flex items-start gap-1.5 text-footnote text-destructive", className)}>
      <CircleAlert size={14} className="mt-0.5 shrink-0" aria-hidden />
      <span className="min-w-0">{children}</span>
    </p>
  );
}
