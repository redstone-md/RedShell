import { CircleAlert, Eye, EyeOff } from "lucide-react";
import { type ComponentProps, type ReactNode, useId, useState } from "react";
import { cx } from "../lib/platform";
import { inputClass } from "./styles";

type FieldProps = ComponentProps<"input"> & {
  label: string;
  helper?: ReactNode;
  error?: ReactNode;
  /** Hostnames and paths: mono, still 16px so iOS never zooms. */
  mono?: boolean;
  trailing?: ReactNode;
};

/** A labelled input (§3.2): label above, helper or error below, linked by aria-describedby. */
export function Field({ label, helper, error, mono = false, trailing, className, id, ...props }: FieldProps) {
  const fallbackId = useId();
  const inputId = id ?? fallbackId;
  const noteId = `${inputId}-note`;
  const note = error ?? helper;
  return (
    <div className={cx("flex flex-col gap-2", className)}>
      <label htmlFor={inputId} className="text-footnote font-medium">
        {label}
      </label>
      <div className="relative">
        <input
          id={inputId}
          className={cx(inputClass, mono && "font-mono", trailing ? "pr-12" : undefined)}
          aria-invalid={error ? true : undefined}
          aria-describedby={note ? noteId : undefined}
          {...props}
        />
        {trailing && <div className="absolute inset-y-0 right-0 flex items-center pr-0.5">{trailing}</div>}
      </div>
      {note && (
        <p id={noteId} className={cx("flex items-start gap-1.5 text-footnote", error ? "text-destructive" : "text-muted-foreground")}>
          {error && <CircleAlert size={14} className="mt-0.5 shrink-0" aria-hidden />}
          <span>{note}</span>
        </p>
      )}
    </div>
  );
}

/** A password field with the 44px eye toggle inside it. */
export function PasswordField(props: Omit<FieldProps, "type" | "trailing">) {
  const [visible, setVisible] = useState(false);
  return (
    <Field
      {...props}
      type={visible ? "text" : "password"}
      autoCapitalize="none"
      autoCorrect="off"
      spellCheck={false}
      trailing={
        <button
          type="button"
          className="flex size-11 items-center justify-center rounded-lg text-muted-foreground"
          aria-label={visible ? "Hide password" : "Show password"}
          aria-pressed={visible}
          onClick={() => setVisible((v) => !v)}
        >
          {visible ? <EyeOff size={20} aria-hidden /> : <Eye size={20} aria-hidden />}
        </button>
      }
    />
  );
}
