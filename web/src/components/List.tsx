import { ChevronRight } from "lucide-react";
import { type ComponentProps, type ReactNode, useId } from "react";
import { Link } from "react-router";
import { cx } from "../lib/platform";

/** A section header: sentence case, footnote 500, muted, with an optional count. */
export function SectionHeader({ children, count, id }: { children: ReactNode; count?: number; id?: string }) {
  return (
    <h2 id={id} className="mb-2 px-5 text-footnote font-medium text-muted-foreground">
      {children}
      {count !== undefined && <span className="tabular"> {count}</span>}
    </h2>
  );
}

/** Explanations live under groups, not in rows. */
export function Footnote({ children, className, id }: { children: ReactNode; className?: string; id?: string }) {
  return (
    <p id={id} className={cx("mt-2 px-5 text-footnote text-muted-foreground", className)}>
      {children}
    </p>
  );
}

type FieldRowProps = Omit<ComponentProps<"input">, "className"> & {
  label: string;
  /** Hosts, ports and paths: mono, still 16px so iOS never zooms. */
  mono?: boolean;
};

/**
 * An editable single-line row (§3.4): the label on the left and the value as a right-aligned
 * input, as a read-only row shows it. The row tints while its field has focus. Helpers and
 * errors go under the group, linked with `aria-describedby`.
 */
export function FieldRow({ label, mono = false, ...input }: FieldRowProps) {
  const id = useId();
  return (
    <div role="listitem" className="flex min-h-12 items-center gap-3 px-4 transition-colors duration-(--dur-press) has-focus-visible:bg-accent">
      <label htmlFor={id} className="shrink-0 text-body">
        {label}
      </label>
      <input
        id={id}
        className={cx(
          "h-12 min-w-0 flex-1 bg-transparent text-right text-body text-foreground placeholder:text-muted-foreground focus:outline-none focus-visible:shadow-none",
          mono && "font-mono",
        )}
        autoCapitalize="none"
        autoCorrect="off"
        spellCheck={false}
        {...input}
      />
    </div>
  );
}

/** A list group (§3.4): card, hairline, 14px radius, inset 16px; rows separated by inset hairlines. */
export function Group({ children, className, ...props }: ComponentProps<"div">) {
  return (
    <div
      role="list"
      className={cx(
        "mx-4 overflow-hidden rounded-xl border border-border bg-card",
        "[&>*+*]:relative [&>*+*]:before:absolute [&>*+*]:before:top-0 [&>*+*]:before:right-0 [&>*+*]:before:left-(--row-inset,1rem) [&>*+*]:before:h-px [&>*+*]:before:bg-border",
        className,
      )}
      {...props}
    >
      {children}
    </div>
  );
}

/** A labelled block of the settings screens: header, group, footnote; groups are 24px apart. */
export function Section({ title, footnote, children, className }: { title?: ReactNode; footnote?: ReactNode; children: ReactNode; className?: string }) {
  return (
    <section className={cx("mt-6 first:mt-0", className)}>
      {title && <SectionHeader>{title}</SectionHeader>}
      {children}
      {footnote && <Footnote>{footnote}</Footnote>}
    </section>
  );
}

interface RowContent {
  /** A 20px glyph for action rows (Add port forward). */
  icon?: ReactNode;
  /** The 32px agent tile that leads the rows of things (sessions, hosts). */
  tile?: ReactNode;
  label: ReactNode;
  subtitle?: ReactNode;
  /** Mono subtitle for hosts and paths. */
  monoSubtitle?: boolean;
  value?: ReactNode;
  /** Detail rows end in a chevron; action rows don't. */
  chevron?: boolean;
  trailing?: ReactNode;
  tone?: "default" | "destructive";
}

const rowClass = (interactive: boolean, twoLine: boolean) =>
  cx(
    "flex w-full items-center gap-3 px-4 text-left",
    twoLine ? "min-h-15 py-2.5" : "min-h-12 py-2",
    interactive && "transition-colors duration-(--dur-press) pressed:bg-accent hover:bg-accent",
  );

function RowBody({ icon, tile, label, subtitle, monoSubtitle, value, chevron, trailing, tone = "default" }: RowContent) {
  return (
    <>
      {tile}
      {icon && <span className="flex size-5 shrink-0 items-center justify-center text-muted-foreground">{icon}</span>}
      <span className="flex min-w-0 flex-1 flex-col">
        <span className={cx("text-body", Boolean(subtitle) && "font-medium", tone === "destructive" && "text-destructive")}>{label}</span>
        {subtitle && (
          <span className={cx("truncate text-footnote text-muted-foreground", monoSubtitle && "font-mono")}>{subtitle}</span>
        )}
      </span>
      {value !== undefined && <span className="shrink-0 text-body text-muted-foreground tabular">{value}</span>}
      {trailing}
      {chevron && <ChevronRight size={16} className="-mr-1 shrink-0 text-muted-foreground" aria-hidden />}
    </>
  );
}

/** A row that navigates. */
export function LinkRow({ to, ...content }: RowContent & { to: string }) {
  return (
    <div role="listitem">
      <Link to={to} className={rowClass(true, Boolean(content.subtitle))}>
        <RowBody chevron {...content} />
      </Link>
    </div>
  );
}

/** A row that does something on tap. */
export function ButtonRow({ onClick, disabled, ...content }: RowContent & { onClick: () => void; disabled?: boolean }) {
  return (
    <div role="listitem">
      <button type="button" onClick={onClick} disabled={disabled} className={cx(rowClass(true, Boolean(content.subtitle)), "disabled:opacity-40")}>
        <RowBody {...content} />
      </button>
    </div>
  );
}

/** A row that only shows a value, or holds a control (a whole-row `<label>` for switches). */
export function Row({ as = "div", ...content }: RowContent & { as?: "div" | "label" }) {
  const Tag = as;
  return (
    <div role="listitem">
      <Tag className={rowClass(false, Boolean(content.subtitle))}>
        <RowBody {...content} />
      </Tag>
    </div>
  );
}
