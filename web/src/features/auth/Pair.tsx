import { useMutation, useQuery } from "@tanstack/react-query";
import { Check, TriangleAlert, X } from "lucide-react";
import { useState } from "react";
import { ApiRequestError, rateLimitMs } from "../../api/http";
import { keys, useApi, useMe } from "../../api/queries";
import { Button } from "../../components/Button";
import { EmptyState } from "../../components/EmptyState";
import { InlineError } from "../../components/InlineError";
import { inputClass } from "../../components/styles";
import { Screen } from "../../components/Screen";
import { isUserCancel } from "../../lib/cancel";
import { useNow } from "../../lib/hooks";
import { useNav } from "../../lib/nav";
import { cx } from "../../lib/platform";
import { CODE_LENGTH, formatCode } from "../../lib/pairing";
import { clock, longAge } from "../../lib/time";

/**
 * Pair a device (§4.3): the code the desktop shows is typed here, never taken from the URL, so
 * a pairing someone else started can't be approved by following a link.
 */
export function Pair() {
  const api = useApi();
  const nav = useNav();
  const now = useNow();
  const me = useMe();
  const [code, setCode] = useState("");
  const complete = code.replace("-", "").length === CODE_LENGTH;

  const request = useQuery({
    queryKey: keys.pairing(code),
    queryFn: () => api.pairing.get(code),
    enabled: complete,
    retry: false,
  });
  const answer = useMutation({
    mutationFn: (approve: boolean) => (approve ? api.pairing.approve(code) : api.pairing.reject(code)),
  });

  const wait = rateLimitMs(request.error);
  const problem =
    wait !== null
      ? `Too many wrong codes. Try again in ${clock(wait)}.`
      : request.error instanceof ApiRequestError
        ? "That code has expired or doesn't exist. Start pairing again on your computer."
        : null;

  if (answer.isSuccess) {
    const approved = answer.variables;
    return (
      <Screen title="Pair a device" back="/settings/devices">
        <EmptyState
          icon={approved ? <Check className="text-state-done" /> : <X />}
          title={`${answer.data.device_name} ${approved ? "is paired" : "was turned away"}`}
          body={approved ? "RedShell on that computer is signing in now." : "It can't sign in with this request."}
          className="pt-[14vh]"
        >
          <Button onClick={() => nav.back("/")}>Done</Button>
        </EmptyState>
      </Screen>
    );
  }

  return (
    <Screen title="Pair a device" back="/settings/devices">
      <div className="px-4 pt-2">
        <p className="text-body text-muted-foreground">Enter the code shown in RedShell on your computer.</p>
        <input
          aria-label="Pairing code"
          aria-describedby={problem ? "pair-error" : undefined}
          aria-invalid={problem ? true : undefined}
          autoComplete="one-time-code"
          inputMode="text"
          autoCapitalize="characters"
          autoCorrect="off"
          spellCheck={false}
          value={code}
          onChange={(event) => {
            setCode(formatCode(event.target.value));
            answer.reset();
          }}
          className={cx(inputClass, "mt-4 text-center font-mono text-mono-code uppercase")}
        />
        {problem && (
          <InlineError id="pair-error" className="mt-2">
            {problem}
          </InlineError>
        )}
        {request.data && (
          <div className="mt-6 animate-enter rounded-xl border border-border bg-card p-4">
            <p className="text-heading">{request.data.device_name}</p>
            <p className="mt-0.5 text-footnote text-muted-foreground">
              Named by the device{request.data.platform ? ` · ${request.data.platform}` : ""}
            </p>
            <p className="mt-0.5 text-footnote text-muted-foreground">
              Requested {longAge(request.data.created_at, now)} from <span className="font-mono">{request.data.ip}</span>
            </p>
            {request.data.same_address === false && (
              <p className="mt-3 flex items-start gap-1.5 text-footnote font-medium text-state-warn">
                <TriangleAlert size={14} className="mt-0.5 shrink-0" aria-hidden />
                <span>This request came from a different network than this browser. If someone sent you this code, reject it.</span>
              </p>
            )}
            <p className="mt-3 border-t border-border pt-3 text-body">
              Approving signs this device in as {me.data?.username ?? "you"}, with access to every session on this server.
            </p>
            {answer.isError && !isUserCancel(answer.error) && (
              <InlineError alert className="mt-3">
                Couldn't send your answer. Try again.
              </InlineError>
            )}
            <div className="mt-4 grid grid-cols-2 gap-2">
              <Button pending={answer.isPending && !answer.variables} onClick={() => answer.mutate(false)}>
                Reject
              </Button>
              <Button variant="primary" pending={answer.isPending && answer.variables} onClick={() => answer.mutate(true)}>
                Approve
              </Button>
            </div>
          </div>
        )}
      </div>
    </Screen>
  );
}
