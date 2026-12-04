// Class strings shared by components that render as other elements (a Link styled as a button).

import { cx } from "../lib/platform";

export type ButtonVariant = "primary" | "secondary" | "ghost" | "destructive";
export type ButtonSize = "large" | "default" | "icon";

const VARIANT: Record<ButtonVariant, string> = {
  primary: "bg-primary-solid text-primary-foreground pressed:bg-primary-solid-pressed",
  secondary: "bg-secondary text-foreground border border-border pressed:bg-accent hover:bg-accent",
  ghost: "text-foreground pressed:bg-accent hover:bg-accent",
  destructive: "bg-secondary text-destructive pressed:bg-accent hover:bg-accent",
};

const SIZE: Record<ButtonSize, string> = {
  large: "min-h-13 px-4",
  default: "min-h-11 px-4",
  icon: "size-11 shrink-0",
};

export const buttonClass = (variant: ButtonVariant = "secondary", size: ButtonSize = "default") =>
  cx(
    "relative inline-flex items-center justify-center gap-2 rounded-lg text-body font-medium select-none",
    "transition-[transform,background-color] duration-(--dur-press) pressed:scale-[0.97]",
    "disabled:opacity-40",
    VARIANT[variant],
    SIZE[size],
  );

export const inputClass = cx(
  "h-12 w-full rounded-lg border border-field-border bg-muted px-3 text-body text-foreground",
  "placeholder:text-muted-foreground focus:border-ring focus:outline-none",
  "focus-visible:shadow-[0_0_0_3px_color-mix(in_oklch,var(--ring)_35%,transparent)]",
  "disabled:opacity-40",
);
