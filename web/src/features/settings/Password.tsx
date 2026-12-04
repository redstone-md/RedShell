import { useMutation } from "@tanstack/react-query";
import { type SubmitEvent, useState } from "react";
import { ApiRequestError } from "../../api/http";
import { useAccountSettings, useApi, useInfo } from "../../api/queries";
import { Button } from "../../components/Button";
import { PasswordField } from "../../components/Field";
import { Screen } from "../../components/Screen";
import { useNav } from "../../lib/nav";
import { toast } from "../../state/ui";

/** Settings → Password: current, new and confirm. In passkey-only mode it explains instead. */
export function Password() {
  const api = useApi();
  const settings = useAccountSettings();
  const info = useInfo();
  const nav = useNav();
  const [current, setCurrent] = useState("");
  const [next, setNext] = useState("");
  const [confirm, setConfirm] = useState("");
  const [tried, setTried] = useState(false);
  const min = info.data?.min_password_length ?? 10;

  const change = useMutation({
    mutationFn: () => api.account.changePassword({ current_password: current, new_password: next }),
    onSuccess: () => {
      toast("Password changed. Other devices were signed out.", "done");
      nav.back("/settings");
    },
  });

  if (settings.data?.passkey_only) {
    return (
      <Screen title="Password" back="/settings">
        <p className="px-5 pt-4 text-body text-muted-foreground">
          Password sign-in is turned off for this account. Turn off passkey-only sign-in in Settings to use a password
          again.
        </p>
      </Screen>
    );
  }

  const tooShort = next.length > 0 && next.length < min;
  const mismatch = confirm.length > 0 && confirm !== next;
  const onSubmit = (event: SubmitEvent) => {
    event.preventDefault();
    setTried(true);
    if (next.length >= min && confirm === next && current) change.mutate();
  };
  const serverError =
    change.error instanceof ApiRequestError && change.error.code === "invalid_credentials"
      ? "The current password is incorrect."
      : change.isError
        ? "Couldn't change the password. Try again."
        : undefined;

  return (
    <Screen title="Password" back="/settings">
      <form className="flex flex-col gap-3 px-4 pt-2" onSubmit={onSubmit}>
        <PasswordField label="Current password" autoComplete="current-password" value={current} onChange={(e) => setCurrent(e.target.value)} error={serverError} required />
        <PasswordField
          label="New password"
          autoComplete="new-password"
          value={next}
          onChange={(e) => setNext(e.target.value)}
          helper={`At least ${min} characters. A longer passphrase is better.`}
          error={tried && tooShort ? `Use at least ${min} characters.` : undefined}
          required
        />
        <PasswordField
          label="Confirm new password"
          autoComplete="new-password"
          value={confirm}
          onChange={(e) => setConfirm(e.target.value)}
          error={tried && mismatch ? "The passwords don't match." : undefined}
          required
        />
        <Button type="submit" variant="primary" size="large" className="mt-3" pending={change.isPending}>
          Save
        </Button>
      </form>
    </Screen>
  );
}
