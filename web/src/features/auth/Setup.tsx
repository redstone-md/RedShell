import { useMutation, useQueryClient } from "@tanstack/react-query";
import { Bell, CircleCheck, TimerOff } from "lucide-react";
import { type SubmitEvent, type ReactNode, useState } from "react";
import { useNavigate, useSearchParams } from "react-router";
import { ApiRequestError } from "../../api/http";
import { keys, useApi, useInfo } from "../../api/queries";
import { Button } from "../../components/Button";
import { EmptyState } from "../../components/EmptyState";
import { Field, PasswordField } from "../../components/Field";
import { InlineError } from "../../components/InlineError";
import { cx, isIOS, needsInstallForPush } from "../../lib/platform";
import { useEnablePush } from "../../pwa/push";
import { InstallHint } from "../settings/Notifications";
import { PasskeyIcon } from "../../components/PasskeyIcon";
import { isUserCancel } from "../../lib/cancel";
import { useAddPasskey } from "./passkey";
import { Unreachable } from "./Unreachable";

type Step = "account" | "passkey" | "notifications" | "done";
const STEPS: Step[] = ["account", "passkey", "notifications"];

/** The numbered steps; adding a passkey only where the server offers passkeys. */
function useSteps(): Step[] {
  const info = useInfo();
  return info.data?.passkeys === false ? STEPS.filter((step) => step !== "passkey") : STEPS;
}

interface StepScreenProps {
  step?: Step;
  /** A 48px glyph for a step without a form; its title block is then centred in the free space. */
  glyph?: ReactNode;
  title: string;
  body?: ReactNode;
  children?: ReactNode;
  actions: ReactNode;
}

/**
 * A setup step: "Step 1 of 3", the title and body, the content, and the actions pinned at the
 * bottom. The step line keeps its height on screens without one, so titles never jump.
 */
function StepScreen({ step, glyph, title, body, children, actions }: StepScreenProps) {
  const steps = useSteps();
  const index = step ? steps.indexOf(step) + 1 : 0;
  return (
    <div key={title} className="mx-auto flex min-h-dvh w-full max-w-[400px] animate-enter flex-col px-4 pt-safe [--enter-from:0px]">
      <div className="flex flex-1 flex-col pt-3">
        <p className="flex h-11 shrink-0 items-center text-footnote text-muted-foreground">
          {index > 0 && `Step ${index} of ${steps.length}`}
        </p>
        <div className={cx(glyph !== undefined && "flex flex-1 flex-col justify-center pb-[12vh]")}>
          {glyph && (
            <span aria-hidden className="mb-4 block text-muted-foreground [&>svg]:size-12">
              {glyph}
            </span>
          )}
          <h1 className="text-title">{title}</h1>
          {body && <p className="mt-2 text-body text-muted-foreground">{body}</p>}
          {children && <div className="mt-6">{children}</div>}
        </div>
      </div>
      <div className="sticky bottom-0 flex flex-col gap-1 bg-background pt-3 pb-[calc(var(--safe-bottom)+1rem)]">{actions}</div>
    </div>
  );
}

function AccountStep({ code, onDone, onExpired }: { code: string; onDone: () => void; onExpired: () => void }) {
  const api = useApi();
  const info = useInfo();
  const client = useQueryClient();
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [confirm, setConfirm] = useState("");
  const [tried, setTried] = useState(false);
  const min = info.data?.min_password_length ?? 10;

  const create = useMutation({
    mutationFn: () => api.auth.setup({ code, username: username.trim(), password }),
    onSuccess: ({ user }) => {
      client.setQueryData(keys.me, user);
      onDone();
    },
    onError: (error) => {
      if (error instanceof ApiRequestError && (error.code === "forbidden" || error.code === "conflict")) onExpired();
    },
  });

  const onSubmit = (event: SubmitEvent) => {
    event.preventDefault();
    setTried(true);
    if (username.trim() && password.length >= min && confirm === password) create.mutate();
  };

  return (
    <form onSubmit={onSubmit}>
      <StepScreen
        step="account"
        title="Create your account"
        body={<>This is the first account on {api.host}.</>}
        actions={
          <Button type="submit" variant="primary" size="large" pending={create.isPending}>
            Continue
          </Button>
        }
      >
        <div className="flex flex-col gap-3">
          <Field label="Username" autoComplete="username" autoCapitalize="none" autoCorrect="off" spellCheck={false} value={username} onChange={(e) => setUsername(e.target.value)} required />
          <PasswordField
            label="Password"
            autoComplete="new-password"
            value={password}
            onChange={(e) => setPassword(e.target.value)}
            helper={`At least ${min} characters. A longer passphrase is better.`}
            error={tried && password.length < min ? `Use at least ${min} characters.` : undefined}
            required
          />
          <PasswordField
            label="Confirm password"
            autoComplete="new-password"
            value={confirm}
            onChange={(e) => setConfirm(e.target.value)}
            error={tried && confirm !== password ? "The passwords don't match." : undefined}
            required
          />
          {create.isError && !(create.error instanceof ApiRequestError && create.error.code === "forbidden") && (
            <InlineError alert>Couldn't create the account. Try again.</InlineError>
          )}
        </div>
      </StepScreen>
    </form>
  );
}

function PasskeyStep({ onDone }: { onDone: () => void }) {
  const add = useAddPasskey();
  return (
    <StepScreen
      step="passkey"
      glyph={<PasskeyIcon />}
      title="Add a passkey"
      body="Sign in with Face ID, Touch ID, Windows Hello or a security key instead of a password."
      actions={
        <>
          {add.isError && !isUserCancel(add.error) && (
            <InlineError alert className="mb-2">
              Couldn't add the passkey. Try again.
            </InlineError>
          )}
          <Button variant="primary" size="large" keepLabel icon={<PasskeyIcon />} pending={add.isPending} onClick={() => add.mutate(undefined, { onSuccess: onDone })}>
            Add a passkey
          </Button>
          <Button variant="ghost" onClick={onDone}>
            Skip for now
          </Button>
        </>
      }
    />
  );
}

function NotificationsStep({ onDone }: { onDone: () => void }) {
  const enable = useEnablePush();
  if (needsInstallForPush()) {
    return (
      <StepScreen
        step="notifications"
        glyph={<Bell />}
        title="Get notified when an agent needs you"
        body="Notifications work once RedShell is on your Home Screen."
        actions={
          <Button variant="primary" size="large" onClick={onDone}>
            Continue
          </Button>
        }
      >
        <InstallHint />
      </StepScreen>
    );
  }
  return (
    <StepScreen
      step="notifications"
      glyph={<Bell />}
      title="Get notified when an agent needs you"
      body="Approvals, questions and finished work reach this device, even with RedShell closed."
      actions={
        <>
          <Button variant="primary" size="large" pending={enable.isPending} onClick={() => enable.mutate(undefined, { onSettled: onDone })}>
            Turn on notifications
          </Button>
          <Button variant="ghost" onClick={onDone}>
            Not now
          </Button>
        </>
      }
    />
  );
}

/** First-run setup (§4.2), from the one-time `/setup?code=…` link in the server log. */
export function Setup() {
  const [params] = useSearchParams();
  const navigate = useNavigate();
  const info = useInfo();
  const [step, setStep] = useState<Step>("account");
  const [expired, setExpired] = useState(false);
  const code = params.get("code") ?? "";

  if (info.isError) return <Unreachable onRetry={() => void info.refetch()} pending={info.isFetching} />;
  if (info.isPending) return null;

  if (step === "account" && (expired || !code || !info.data.setup_required)) {
    return (
      <div className="flex min-h-dvh flex-col justify-center pt-safe pb-safe">
        <EmptyState
          heading="h1"
          icon={<TimerOff />}
          title="This setup link has expired"
          body="Setup links work for 30 minutes. Restart redshell-server to get a new link, or create the account on the server with:"
        >
          <code className="max-w-full overflow-x-auto rounded-md bg-sunken p-3 font-mono text-mono-body whitespace-nowrap text-foreground">
            redshell-server user add
          </code>
        </EmptyState>
      </div>
    );
  }

  switch (step) {
    case "account":
      return (
        <AccountStep
          code={code}
          onDone={() => setStep(info.data.passkeys ? "passkey" : "notifications")}
          onExpired={() => setExpired(true)}
        />
      );
    case "passkey":
      return <PasskeyStep onDone={() => setStep("notifications")} />;
    case "notifications":
      return <NotificationsStep onDone={() => setStep("done")} />;
    case "done":
      return (
        <StepScreen
          glyph={<CircleCheck className="text-state-done" />}
          title="You're set"
          body="Your account is ready. Agents and shells you start on this server show up in Sessions, here and in RedShell on your computer."
          actions={
            <Button variant="primary" size="large" onClick={() => void navigate("/", { replace: true })}>
              Open sessions
            </Button>
          }
        >
          {isIOS() && needsInstallForPush() && <InstallHint />}
        </StepScreen>
      );
  }
}
