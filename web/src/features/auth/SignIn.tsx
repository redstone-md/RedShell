import { useMutation, useQueryClient } from "@tanstack/react-query";
import { type SubmitEvent, useEffect, useState } from "react";
import { Navigate, useNavigate, useSearchParams } from "react-router";
import { ApiRequestError, NetworkError } from "../../api/http";
import { keys, useApi, useInfo, useMe } from "../../api/queries";
import { Button } from "../../components/Button";
import { Field, PasswordField } from "../../components/Field";
import { InlineError } from "../../components/InlineError";
import { useNow } from "../../lib/hooks";
import { shortHost } from "../../lib/platform";
import { clock } from "../../lib/time";
import { Unreachable } from "./Unreachable";
import { PasskeyIcon } from "../../components/PasskeyIcon";
import { isUserCancel, usePasskeySignIn } from "./passkey";

/** Where to go after signing in: only paths inside the app. */
function useNext(): string {
  const [params] = useSearchParams();
  const next = params.get("next");
  return next?.startsWith("/") && !next.startsWith("//") ? next : "/";
}

/** The app icon, "Sign in to pi" (the host's short name, as in "Sign out of pi?") and the full host. */
function AppMark() {
  const api = useApi();
  return (
    <div className="flex flex-col items-center text-center">
      <img src="/pwa-192.png" alt="" width={64} height={64} className="size-16" />
      <h1 className="mt-4 text-title">Sign in to {shortHost(api.host)}</h1>
      <p className="mt-1 font-mono text-footnote text-muted-foreground">{api.host}</p>
    </div>
  );
}

function signInError(error: Error | null): string | null {
  if (!(error instanceof ApiRequestError) || error.code === "rate_limited") return null;
  if (error.code === "passkey_required") return "This account signs in with a passkey.";
  if (error.code === "invalid_credentials" || error.status === 401) return "Username or password is incorrect.";
  return "Couldn't sign in. Try again.";
}

interface PasswordFormProps {
  /** The server offers passkeys: they come first, and in the username field's suggestions. */
  passkeys: boolean;
  onSignedIn: () => void;
  onUnreachable: () => void;
}

function PasswordForm({ passkeys, onSignedIn, onUnreachable }: PasswordFormProps) {
  const api = useApi();
  const client = useQueryClient();
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [blockedUntil, setBlockedUntil] = useState<number | null>(null);
  const now = useNow(blockedUntil ? 250 : 60_000);
  const remaining = blockedUntil ? blockedUntil - now : 0;

  const signIn = useMutation({
    mutationFn: () => api.auth.signIn({ username, password }),
    onSuccess: ({ user }) => {
      client.setQueryData(keys.me, user);
      onSignedIn();
    },
    onError: (error) => {
      if (error instanceof NetworkError) onUnreachable();
      if (error instanceof ApiRequestError && error.code === "rate_limited") {
        setBlockedUntil(Date.now() + (error.retryAfterSecs ?? 30) * 1000);
      }
    },
  });

  const onSubmit = (event: SubmitEvent) => {
    event.preventDefault();
    if (remaining <= 0) signIn.mutate();
  };

  const error = remaining > 0 ? `Too many attempts. Try again in ${clock(remaining)}.` : signInError(signIn.error);

  return (
    <form className="flex flex-col" onSubmit={onSubmit}>
      <Field
        label="Username"
        name="username"
        autoComplete={passkeys ? "username webauthn" : "username"}
        autoCapitalize="none"
        autoCorrect="off"
        spellCheck={false}
        value={username}
        onChange={(event) => setUsername(event.target.value)}
        required
      />
      <PasswordField
        className="mt-3"
        label="Password"
        name="password"
        autoComplete="current-password"
        value={password}
        onChange={(event) => setPassword(event.target.value)}
        error={error ? <span className="tabular">{error}</span> : undefined}
        required
      />
      <Button
        type="submit"
        variant={passkeys ? "secondary" : "primary"}
        size="large"
        className="mt-4"
        pending={signIn.isPending}
        disabled={remaining > 0}
      >
        Sign in
      </Button>
    </form>
  );
}

/** Sign-in (§4.1): passkey first, password second; passkey autofill on the username field. */
export function SignIn() {
  const api = useApi();
  const me = useMe();
  const info = useInfo();
  const passkeys = info.data?.passkeys === true;
  const navigate = useNavigate();
  const next = useNext();
  const [unreachable, setUnreachable] = useState(false);
  const done = () => void navigate(next, { replace: true });
  const passkey = usePasskeySignIn(done);
  const autofill = usePasskeySignIn(done);

  // Conditional mediation waits on the browser's autofill for as long as this screen is open.
  const { mutate: startAutofill } = autofill;
  useEffect(() => {
    if (!passkeys) return;
    let cancelled = false;
    void api.webauthn.supportsAutofill().then((supported) => {
      if (supported && !cancelled) startAutofill(true);
    });
    return () => {
      cancelled = true;
      api.webauthn.cancel();
    };
  }, [api, passkeys, startAutofill]);

  if (me.data) return <Navigate to={next} replace />;
  if (unreachable || me.isError) {
    return (
      <Unreachable
        pending={me.isFetching}
        onRetry={() => {
          setUnreachable(false);
          void me.refetch();
        }}
      />
    );
  }

  const passkeyFailed = passkey.isError && !isUserCancel(passkey.error);

  return (
    <div className="flex min-h-dvh flex-col justify-center px-4 pt-[calc(var(--safe-top)+1.5rem)] pb-[calc(var(--safe-bottom)+1.5rem)]">
      <div className="mx-auto w-full max-w-[400px]">
        <AppMark />
        <div className="mt-8 flex flex-col">
          {passkeys && (
            <>
              <Button
                variant="primary"
                size="large"
                keepLabel
                pending={passkey.isPending}
                icon={<PasskeyIcon />}
                onClick={() => passkey.mutate(false)}
              >
                Sign in with passkey
              </Button>
              {passkeyFailed && (
                <InlineError alert className="mt-2">
                  {passkey.error instanceof NetworkError ? "Couldn't reach the server. Try again." : "That passkey didn't work. Try again or use your password."}
                </InlineError>
              )}
              <div className="my-6 flex items-center gap-3 text-footnote text-muted-foreground" aria-hidden>
                <span className="h-px flex-1 bg-border" />
                or
                <span className="h-px flex-1 bg-border" />
              </div>
            </>
          )}
          <PasswordForm passkeys={passkeys} onSignedIn={done} onUnreachable={() => setUnreachable(true)} />
        </div>
      </div>
    </div>
  );
}
