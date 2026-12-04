import type { ComponentProps } from "react";
import { cx } from "../lib/platform";

/** Safari 17.4+ draws `<input type="checkbox" switch>` natively, with the system haptic. */
const nativeSwitch = typeof HTMLInputElement !== "undefined" && "switch" in HTMLInputElement.prototype;

type SwitchProps = Omit<ComponentProps<"input">, "type" | "onChange"> & {
  checked: boolean;
  onCheckedChange: (checked: boolean) => void;
};

/**
 * The switch of §3.2: 51×31 with a 27px thumb; on is a `--foreground` track, off is `--secondary`
 * with a `--field-border` outline and the `--switch-thumb-off` thumb. Native where the platform has one.
 */
export function Switch({ checked, onCheckedChange, className, ...props }: SwitchProps) {
  if (nativeSwitch) {
    return (
      <input
        type="checkbox"
        {...{ switch: "" }}
        role="switch"
        checked={checked}
        aria-checked={checked}
        onChange={(event) => onCheckedChange(event.target.checked)}
        className={cx("shrink-0 accent-foreground", className)}
        {...props}
      />
    );
  }
  return (
    <span className={cx("relative inline-flex h-[31px] w-[51px] shrink-0", className)}>
      <input
        type="checkbox"
        role="switch"
        checked={checked}
        aria-checked={checked}
        onChange={(event) => onCheckedChange(event.target.checked)}
        className="peer absolute inset-0 z-10 m-0 appearance-none rounded-full opacity-0 disabled:cursor-default"
        {...props}
      />
      <span
        aria-hidden
        className={cx(
          "absolute inset-0 rounded-full border transition-colors duration-(--dur-fast)",
          "peer-focus-visible:shadow-[0_0_0_3px_color-mix(in_oklch,var(--ring)_35%,transparent)] peer-disabled:opacity-40",
          checked ? "border-foreground bg-foreground" : "border-field-border bg-secondary",
        )}
      />
      <span
        aria-hidden
        className={cx(
          "absolute top-[2px] left-[2px] size-[27px] rounded-full transition-transform duration-(--dur-fast) ease-out",
          "peer-disabled:opacity-40",
          checked
            ? "translate-x-5 bg-background"
            : "border border-(--switch-thumb-off-border) bg-(--switch-thumb-off) shadow-(--switch-thumb-off-shadow)",
        )}
      />
    </span>
  );
}
