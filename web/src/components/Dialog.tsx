import { type ReactNode, useId } from "react";
import { cx } from "../lib/platform";
import { Button } from "./Button";
import { InlineError } from "./InlineError";
import type { ButtonVariant } from "./styles";

const showModal = (dialog: HTMLDialogElement | null) => {
  if (dialog && !dialog.open) dialog.showModal();
};

interface DialogProps {
  title: string;
  children?: ReactNode;
  onClose: () => void;
  className?: string;
}

/** A centred dialog on the native `<dialog>`: focus trap, Esc and the top layer come free. */
export function Dialog({ title, children, onClose, className }: DialogProps) {
  const titleId = useId();
  return (
    <dialog
      ref={showModal}
      aria-labelledby={titleId}
      onCancel={(event) => {
        event.preventDefault();
        onClose();
      }}
      onClick={(event) => {
        if (event.target === event.currentTarget) onClose();
      }}
      className={cx(
        "m-auto w-[calc(100%-2rem)] max-w-[22rem] animate-[dialog-in_var(--dur-base)_var(--ease-out)_both] rounded-xl border border-border bg-popover p-0 text-foreground shadow-dialog",
        "backdrop:bg-(--scrim-dialog)",
        className,
      )}
    >
      <div className="flex flex-col gap-2 p-5">
        <h2 id={titleId} className="text-heading">
          {title}
        </h2>
        {children}
      </div>
    </dialog>
  );
}

interface ConfirmProps {
  title: string;
  body?: ReactNode;
  confirmLabel: string;
  confirmVariant?: Extract<ButtonVariant, "primary" | "destructive">;
  pending?: boolean;
  error?: string | null;
  onConfirm: () => void;
  onCancel: () => void;
}

/** "Sign out of pi?" with Cancel and the action. */
export function Confirm({ title, body, confirmLabel, confirmVariant = "destructive", pending, error, onConfirm, onCancel }: ConfirmProps) {
  return (
    <Dialog title={title} onClose={onCancel}>
      {body && <p className="text-body text-muted-foreground">{body}</p>}
      {error && <InlineError alert>{error}</InlineError>}
      <div className="mt-3 grid grid-cols-2 gap-2">
        <Button onClick={onCancel} autoFocus>
          Cancel
        </Button>
        <Button variant={confirmVariant} pending={pending} onClick={onConfirm}>
          {confirmLabel}
        </Button>
      </div>
    </Dialog>
  );
}
