import type { ComponentProps, ReactNode } from "react";
import { cx } from "../lib/platform";
import { buttonClass, type ButtonSize, type ButtonVariant } from "./styles";
import { Spinner } from "./Spinner";

type ButtonProps = ComponentProps<"button"> & {
  variant?: ButtonVariant;
  size?: ButtonSize;
  /** A request is running: a spinner replaces the label (or the icon, with `keepLabel`), keeping the width. */
  pending?: boolean;
  keepLabel?: boolean;
  icon?: ReactNode;
};

/** Buttons of §3.1. One primary per screen or sheet. */
export function Button({
  variant = "secondary",
  size = "default",
  pending = false,
  keepLabel = false,
  icon,
  className,
  children,
  type = "button",
  disabled,
  ...props
}: ButtonProps) {
  const hideLabel = pending && !keepLabel;
  return (
    <button
      type={type}
      className={cx(buttonClass(variant, size), className)}
      disabled={disabled}
      aria-busy={pending || undefined}
      {...props}
    >
      {pending && keepLabel ? <Spinner /> : icon}
      <span className={cx("inline-flex items-center gap-2", hideLabel && "invisible")}>{children}</span>
      {hideLabel && (
        <span className="absolute inset-0 flex items-center justify-center">
          <Spinner />
        </span>
      )}
    </button>
  );
}
