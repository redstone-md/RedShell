import { useMutation, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { ApiRequestError } from "../../api/http";
import { keys, useAccount, useApi, usePasskeys } from "../../api/queries";
import type { Passkey } from "../../api/types";
import { Button } from "../../components/Button";
import { Confirm, Dialog } from "../../components/Dialog";
import { InlineError } from "../../components/InlineError";
import { inputClass } from "../../components/styles";
import { ButtonRow, Group, Section } from "../../components/List";
import { Screen } from "../../components/Screen";
import { useNow } from "../../lib/hooks";
import { MAX_LENGTH } from "../../lib/limits";
import { day } from "../../lib/time";
import { toast } from "../../state/ui";
import { PasskeyIcon } from "../../components/PasskeyIcon";
import { isUserCancel } from "../../lib/cancel";
import { useAddPasskey } from "../auth/passkey";

/** The last passkey can't go while passkey-only sign-in is on; the server says so with a 409. */
function removeError(error: Error | null): string | null {
  if (!error || isUserCancel(error)) return null;
  if (error instanceof ApiRequestError && error.code === "conflict") {
    return "This is your last passkey. Turn off passkey-only sign-in before removing it.";
  }
  return "Couldn't remove it. Try again.";
}

function PasskeyDialog({ passkey, last, onClose }: { passkey: Passkey; last: boolean; onClose: () => void }) {
  const api = useApi();
  const client = useQueryClient();
  const account = useAccount();
  const [name, setName] = useState(passkey.name);
  const [removing, setRemoving] = useState(false);
  const refresh = () =>
    Promise.all([
      client.invalidateQueries({ queryKey: keys.passkeys }),
      client.invalidateQueries({ queryKey: keys.account }),
    ]);
  const rename = useMutation({ mutationFn: () => api.passkeys.rename(passkey.id, name.trim()), onSuccess: async () => { await refresh(); onClose(); } });
  const remove = useMutation({
    mutationFn: () => api.passkeys.remove(passkey.id),
    onSuccess: async () => {
      await refresh();
      toast("Passkey removed", "done");
      onClose();
    },
  });
  const blocked = last && account.data?.passkey_only === true;

  if (removing) {
    return (
      <Confirm
        title={`Remove ${passkey.name}?`}
        body="You won't be able to sign in with it any more."
        confirmLabel="Remove"
        pending={remove.isPending}
        error={removeError(remove.error)}
        onConfirm={() => remove.mutate()}
        onCancel={() => setRemoving(false)}
      />
    );
  }
  return (
    <Dialog title="Passkey" onClose={onClose}>
      <form
        className="flex flex-col gap-3"
        onSubmit={(event) => {
          event.preventDefault();
          if (name.trim()) rename.mutate();
        }}
      >
        <input aria-label="Name" className={inputClass} value={name} maxLength={MAX_LENGTH.passkeyName} onChange={(event) => setName(event.target.value)} />
        <div className="grid grid-cols-2 gap-2">
          <Button onClick={onClose}>Cancel</Button>
          <Button type="submit" variant="primary" pending={rename.isPending} disabled={!name.trim()}>
            Rename
          </Button>
        </div>
        <Button variant="destructive" disabled={blocked} onClick={() => setRemoving(true)}>
          Remove
        </Button>
        {blocked && <p className="text-footnote text-muted-foreground">This is your last passkey. Turn off passkey-only sign-in before removing it.</p>}
      </form>
    </Dialog>
  );
}

/** Settings → Passkeys: each with its added and last-used dates; tap to rename or remove. */
export function Passkeys() {
  const passkeys = usePasskeys();
  const account = useAccount();
  const add = useAddPasskey();
  const now = useNow(60_000);
  const [open, setOpen] = useState<Passkey | null>(null);
  const list = passkeys.data ?? [];

  return (
    <Screen title="Passkeys" back="/settings">
      <div className="pt-2">
        {list.length > 0 && (
          <Section>
            <Group>
              {list.map((passkey) => (
                <ButtonRow
                  key={passkey.id}
                  label={passkey.name}
                  subtitle={`Added ${day(passkey.created_at, now)}${passkey.last_used_at ? ` · last used ${day(passkey.last_used_at, now)}` : ""}`}
                  chevron
                  onClick={() => setOpen(passkey)}
                />
              ))}
            </Group>
          </Section>
        )}
        {account.data?.passkeys_available === false ? (
          <Section
            footnote={
              <>
                Passkeys need this server at an https address. Set <code className="font-mono">public_url</code> in its config to turn them
                on.
              </>
            }
          >
            <Group>
              <ButtonRow icon={<PasskeyIcon />} label="Add a passkey" disabled onClick={() => undefined} />
            </Group>
          </Section>
        ) : (
          <>
            {passkeys.isSuccess && list.length === 0 && (
              <p className="px-4 pt-2 text-body text-muted-foreground">
                Sign in with Face ID, Touch ID, Windows Hello or a security key instead of a password.
              </p>
            )}
            <div className="mt-6 px-4">
              <Button variant="primary" size="large" className="w-full" keepLabel icon={<PasskeyIcon />} pending={add.isPending} onClick={() => add.mutate()}>
                Add a passkey
              </Button>
              {add.isError && !isUserCancel(add.error) && (
                <InlineError alert className="mt-2">
                  Couldn't add the passkey. Try again.
                </InlineError>
              )}
            </div>
          </>
        )}
      </div>
      {open && <PasskeyDialog passkey={open} last={list.length === 1} onClose={() => setOpen(null)} />}
    </Screen>
  );
}
