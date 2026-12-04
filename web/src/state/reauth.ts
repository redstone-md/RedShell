import { create } from "zustand";
import type { Account } from "../api/types";

interface Pending {
  promise: Promise<void>;
  resolve: () => void;
  reject: (reason: unknown) => void;
}

/**
 * "Confirm it's you": a change that needs a recent re-authentication waits here while the dialog
 * (src/features/auth/ConfirmIdentity.tsx) asks for the password or a passkey.
 */
export const useReauth = create<{ pending: Pending | null }>()(() => ({ pending: null }));

/**
 * Asks the user to confirm it's them. Settles once they did, or rejects with an `AbortError`
 * when they closed the dialog, which callers treat as a cancel (`isUserCancel`). Changes that
 * ask while the dialog is open share its answer.
 */
export function askReauth(): Promise<void> {
  const open = useReauth.getState().pending;
  if (open) return open.promise;
  let resolve: () => void = () => undefined;
  let reject: (reason: unknown) => void = () => undefined;
  const promise = new Promise<void>((done, fail) => {
    resolve = done;
    reject = fail;
  });
  useReauth.setState({ pending: { promise, resolve, reject } });
  return promise;
}

/** The dialog's answer: the user confirmed it's them, or closed it without doing so. */
export function settleReauth(confirmed: boolean): void {
  const pending = useReauth.getState().pending;
  if (!pending) return;
  useReauth.setState({ pending: null });
  if (confirmed) pending.resolve();
  else pending.reject(new DOMException("The user didn't confirm it's them", "AbortError"));
}

/** The account's last re-authentication still holds, so changes that need one go through. */
export const reauthHolds = (account: Account | undefined): boolean => (account?.reauth_expires_at ?? 0) > Date.now();
