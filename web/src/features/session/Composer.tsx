import { ArrowUp, CornerDownLeft } from "lucide-react";
import { type SubmitEvent, type InputEvent, type KeyboardEvent, useRef, useState } from "react";
import { message, RETURN } from "../../lib/keys";
import { cx } from "../../lib/platform";
import { useKeys } from "../../state/keys";
import type { TerminalController } from "./controller";

const MAX_HEIGHT_PX = 140;

/** Grows the field with its content up to five lines, then it scrolls. */
const autosize = (field: HTMLTextAreaElement) => {
  field.style.height = "auto";
  field.style.height = `${Math.min(field.scrollHeight, MAX_HEIGHT_PX)}px`;
};

interface ComposerProps {
  controller: TerminalController | null;
  placeholder: string;
  disabled: boolean;
  /** Commands for a shell or SSH session: set in mono, still 16px. */
  mono?: boolean;
  /** Focus the field when it mounts (needs input, with the keyboard already open). */
  autoFocus?: boolean;
}

/**
 * The composer of §3.8: a line for the PTY. With text, Send types it and Return; empty, the
 * button sends Return alone, which confirms what an agent's TUI has highlighted. Text survives
 * reconnects, since only sending is disabled. In the wide layout it is capped at 720px, from the
 * terminal's left edge.
 */
export function Composer({ controller, placeholder, disabled, mono = false, autoFocus = false }: ComposerProps) {
  const [text, setText] = useState("");
  const field = useRef<HTMLTextAreaElement>(null);
  const modify = useKeys((state) => state.modify);
  const ctrl = useKeys((state) => state.ctrl);
  const empty = text.length === 0;

  const send = () => {
    if (disabled || !controller) return;
    controller.send(empty ? RETURN : message(text, controller.bracketedPaste));
    setText("");
    field.current?.style.removeProperty("height");
  };

  const onSubmit = (event: SubmitEvent) => {
    event.preventDefault();
    send();
  };

  const onKeyDown = (event: KeyboardEvent<HTMLTextAreaElement>) => {
    if (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing) {
      event.preventDefault();
      send();
    }
  };

  // With Ctrl latched, the next key from the phone's keyboard is a control key, not text.
  const onBeforeInput = (event: InputEvent<HTMLTextAreaElement>) => {
    const { data } = event;
    if (ctrl === "off" || !data || data.length !== 1 || !controller) return;
    event.preventDefault();
    controller.send(modify(data));
  };

  return (
    <form onSubmit={onSubmit} className="min-h-14 shrink-0 border-t border-border bg-background py-2 pr-2 pl-3">
      <div className="flex items-end gap-1 wide:max-w-[720px]">
        <textarea
          ref={field}
          rows={1}
          value={text}
          onChange={(event) => {
            setText(event.target.value);
            autosize(event.target);
          }}
          onKeyDown={onKeyDown}
          onBeforeInput={onBeforeInput}
          placeholder={placeholder}
          aria-label={placeholder}
          enterKeyHint="send"
          autoCapitalize="off"
          autoCorrect="off"
          spellCheck={false}
          autoFocus={autoFocus}
          className={cx(
            "min-h-10 min-w-0 flex-1 resize-none rounded-lg border border-field-border bg-muted px-3 py-[7px] text-body leading-[1.5rem] text-foreground",
            "placeholder:text-muted-foreground focus:border-ring focus:outline-none",
            // A tap focuses with the border alone; the halo stays for keyboard focus.
            "pointer-coarse:focus-visible:shadow-none",
            mono && "font-mono",
          )}
        />
        {/* -2px margins: the 36px circle sits 2px inside the field's bottom edge, however many lines it has. */}
        <button
          type="submit"
          disabled={disabled}
          aria-label={empty ? "Return" : "Send"}
          className="group -my-0.5 flex size-11 shrink-0 items-center justify-center disabled:opacity-40"
        >
          <span
            className={cx(
              "flex size-9 items-center justify-center rounded-full transition-colors duration-(--dur-fast) group-active:scale-[0.97]",
              empty ? "bg-secondary text-foreground" : "bg-primary-solid text-primary-foreground group-active:bg-primary-solid-pressed",
            )}
          >
            {empty ? <CornerDownLeft size={18} aria-hidden /> : <ArrowUp size={20} aria-hidden />}
          </span>
        </button>
      </div>
    </form>
  );
}
