import { useState } from "react";
import { Button } from "../../components/Button";
import { Dialog } from "../../components/Dialog";
import { InlineError } from "../../components/InlineError";
import { inputClass } from "../../components/styles";
import { MAX_LENGTH } from "../../lib/limits";

interface RenameDialogProps {
  initial: string;
  placeholder: string;
  pending: boolean;
  failed: boolean;
  onSave: (name: string) => void;
  onCancel: () => void;
}

/** Rename a session; an empty name goes back to the program's title. */
export function RenameDialog({ initial, placeholder, pending, failed, onSave, onCancel }: RenameDialogProps) {
  const [name, setName] = useState(initial);
  return (
    <Dialog title="Rename session" onClose={onCancel}>
      <form
        className="flex flex-col gap-3"
        onSubmit={(event) => {
          event.preventDefault();
          onSave(name);
        }}
      >
        <input
          aria-label="Name"
          className={inputClass}
          value={name}
          onChange={(event) => setName(event.target.value)}
          autoFocus
          enterKeyHint="done"
          placeholder={placeholder}
          maxLength={MAX_LENGTH.sessionName}
        />
        {failed && <InlineError alert>Couldn't rename the session. Try again.</InlineError>}
        <div className="grid grid-cols-2 gap-2">
          <Button onClick={onCancel}>Cancel</Button>
          <Button type="submit" variant="primary" pending={pending}>
            Save
          </Button>
        </div>
      </form>
    </Dialog>
  );
}
