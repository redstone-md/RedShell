import { useMutation } from "@tanstack/react-query";
import { ArrowDownToLine, ChevronLeft, Ellipsis, Keyboard, SquareDashed, TextCursorInput, TextSelect, WifiOff } from "lucide-react";
import { useCallback, useState } from "react";
import { useParams } from "react-router";
import { useApi, useApprovals, useProfiles, useSessions } from "../../api/queries";
import type { Approval, CreateSessionRequest, SessionInfo } from "../../api/types";
import { Button } from "../../components/Button";
import { EmptyState } from "../../components/EmptyState";
import { Menu, type MenuItem } from "../../components/Menu";
import { Screen } from "../../components/Screen";
import { StateBadge } from "../../components/StateBadge";
import { useFinePointer, useNow, useWide } from "../../lib/hooks";
import { useNav } from "../../lib/nav";
import { cx, displayPath } from "../../lib/platform";
import { approvalVerb } from "../../lib/preview";
import { agentIdentity, restartRequest, sessionStatus, sessionTitle, sshHostName } from "../../lib/sessions";
import { endedAt } from "../../lib/time";
import { useConnection } from "../../state/connection";
import { usePrefs } from "../../state/prefs";
import { toast, useUi } from "../../state/ui";
import { useSessionActions } from "../sessions/SessionActions";
import { ApprovalSheet } from "./ApprovalSheet";
import { Composer } from "./Composer";
import type { TerminalController, TerminalState } from "./controller";
import { FontSizeDialog } from "./FontSizeDialog";
import { KeyBar } from "./KeyBar";
import { TerminalArea } from "./TerminalArea";
import { useVisualViewportFrame } from "./viewport";

const INITIAL: TerminalState = { ready: false, focused: false, scrolledUp: false, detached: false };

function Header({ session, onMenu, keyboardToggle }: { session: SessionInfo; onMenu: (at: { x: number; y: number }) => void; keyboardToggle: boolean }) {
  const nav = useNav();
  const wide = useWide();
  const profiles = useProfiles();
  const toggleKeyBar = usePrefs((prefs) => prefs.toggleKeyBarOnDesktop);
  const keyBarShown = usePrefs((prefs) => prefs.keyBarOnDesktop);
  const host = sshHostName(session);
  const sub = host ? (profiles.data?.find((p) => p.id === session.profile)?.description ?? host) : session.cwd && displayPath(session.cwd);
  return (
    <header className="shrink-0 border-b border-border bg-background pt-safe">
      <div className="flex h-13 items-center gap-1 px-1">
        {!wide && (
          <Button variant="ghost" size="icon" aria-label="Back to sessions" onClick={() => nav.back("/")}>
            <ChevronLeft size={24} aria-hidden />
          </Button>
        )}
        <div className={cx("flex min-w-0 flex-1 flex-col", wide && "pl-3")}>
          <h1 className="truncate text-body leading-tight font-semibold">{sessionTitle(session)}</h1>
          {sub && (
            <p className="truncate-start font-mono text-mono-caption text-muted-foreground">
              <bdi>{sub}</bdi>
            </p>
          )}
        </div>
        <StateBadge status={sessionStatus(session)} className="mx-1" />
        {keyboardToggle && (
          <Button variant="ghost" size="icon" aria-label="Key bar" aria-pressed={keyBarShown} onClick={toggleKeyBar}>
            <Keyboard size={20} aria-hidden />
          </Button>
        )}
        <Button
          variant="ghost"
          size="icon"
          aria-label="More"
          onClick={(event) => {
            // 4px below the header's edge, right-aligned with the button.
            const rect = event.currentTarget.getBoundingClientRect();
            const header = event.currentTarget.closest("header")?.getBoundingClientRect().bottom ?? rect.bottom;
            onMenu({ x: rect.right - 224, y: header + 4 });
          }}
        >
          <Ellipsis size={20} aria-hidden />
        </Button>
      </div>
    </header>
  );
}

function PeekBar({ approval, agent, onReview }: { approval: Approval; agent: string; onReview: () => void }) {
  return (
    <div className="flex h-12 shrink-0 items-center gap-2 border-t border-border bg-background pr-1 pl-4">
      <span aria-hidden className="size-2 shrink-0 rounded-full bg-state-attention" />
      <p className="min-w-0 flex-1 truncate text-footnote">
        {agent} wants to {approvalVerb(approval.tool)} <span className="font-mono">{approval.summary}</span>
      </p>
      <Button variant="ghost" onClick={onReview}>
        Review
      </Button>
    </div>
  );
}

function EndedBar({ session }: { session: SessionInfo }) {
  const api = useApi();
  const nav = useNav();
  const exit = session.exit;
  const now = useNow(60_000);
  const start = useMutation({
    mutationFn: (request: CreateSessionRequest) => api.sessions.create(request),
    onSuccess: (created) => nav.replace(`/s/${encodeURIComponent(created.id)}`),
    onError: () => toast("Couldn't start the session again.", "error"),
  });
  if (!exit) return null;
  const failed = exit.code !== 0;
  const restart = restartRequest(session);
  return (
    <div className="flex min-h-14 shrink-0 items-center gap-3 border-t border-border bg-background pr-3 pb-safe pl-4">
      <p className={cx("flex-1 text-body", failed ? "text-destructive" : "text-muted-foreground")}>
        {failed ? `Failed · exit ${exit.code ?? "unknown"}` : "Ended"}
        <span className="text-muted-foreground tabular"> · {endedAt(exit.at, now)}</span>
      </p>
      {restart && (
        <Button onClick={() => start.mutate(restart)} pending={start.isPending}>
          Start again
        </Button>
      )}
    </div>
  );
}

function SelectBar({ controller, onDone }: { controller: TerminalController | null; onDone: () => void }) {
  const copy = () => {
    const selected = window.getSelection()?.toString() || controller?.visibleText() || "";
    navigator.clipboard.writeText(selected).then(
      () => toast("Copied", "done"),
      () => toast("Couldn't copy.", "error"),
    );
  };
  return (
    <div className="flex h-11 shrink-0 items-center justify-between border-t border-border bg-background px-1">
      <Button variant="ghost" onClick={copy}>
        Copy
      </Button>
      <Button variant="ghost" onClick={onDone}>
        Done
      </Button>
    </div>
  );
}

function placeholderFor(session: SessionInfo, profiles: { id: string; name: string }[] | undefined): string {
  const agent = session.agent ? agentIdentity(session.agent, session.profile_name).short : null;
  if (agent && session.agent_state === "needs_input") return `${agent} is waiting for you`;
  if (agent) return `Message ${agent}`;
  const host = sshHostName(session);
  if (host) return `Command on ${profiles?.find((p) => p.id === session.profile)?.name ?? host}`;
  return "Command";
}

/** A session (§4.5): the terminal edge to edge, the composer and key bar, and its approvals. */
function SessionScreen({ session }: { session: SessionInfo }) {
  const wide = useWide();
  const fine = useFinePointer();
  const keyBarOnDesktop = usePrefs((prefs) => prefs.keyBarOnDesktop);
  const profiles = useProfiles();
  const approvals = useApprovals();
  const stale = useConnection((state) => state.stale);
  const open = useConnection((state) => state.status === "open");
  const frame = useVisualViewportFrame(!wide);

  const [terminal, setTerminal] = useState(INITIAL);
  const [controller, setController] = useState<TerminalController | null>(null);
  const [peekedId, setPeekedId] = useState<string | null>(null);
  const [selecting, setSelecting] = useState(false);
  const [menuAt, setMenuAt] = useState<{ x: number; y: number } | null>(null);
  const [fontDialog, setFontDialog] = useState(false);
  const nav = useNav();
  const actions = useSessionActions(session, () => nav.back("/"));
  const setToastAnchor = useUi((state) => state.setToastAnchor);

  const onState = useCallback((next: Partial<TerminalState>) => setTerminal((current) => ({ ...current, ...next })), []);
  const queue = (approvals.data ?? []).filter((a) => a.session === session.id).sort((a, b) => a.created_at - b.created_at);
  const head = queue[0];
  const peeked = head !== undefined && head.id === peekedId;
  const agent = session.agent ? agentIdentity(session.agent, session.profile_name).short : "The agent";
  const ended = session.exit !== null;
  const disabled = !open || stale;
  const showKeyBar = !ended && (!fine || keyBarOnDesktop);
  const showComposer = !ended && !terminal.focused;

  const menuItems: MenuItem[] = [
    ...actions.items.filter((item) => item.label !== "End session"),
    { label: "Font size", icon: <TextCursorInput />, onSelect: () => setFontDialog(true) },
    { label: "Select text", icon: <TextSelect />, onSelect: () => setSelecting(true) },
    { label: "Scroll to bottom", icon: <ArrowDownToLine />, onSelect: () => controller?.scrollToBottom() },
    ...actions.items.filter((item) => item.label === "End session"),
  ];

  return (
    <div
      ref={frame}
      data-session-chrome
      className={cx("flex flex-col overflow-hidden bg-background", wide ? "relative h-dvh" : "fixed inset-x-0 top-0 h-dvh px-safe")}
    >
      <Header session={session} onMenu={setMenuAt} keyboardToggle={wide && fine && !ended} />
      <div className="relative flex min-h-0 flex-1 flex-col">
        <TerminalArea
          session={session.id}
          state={terminal}
          dimmed={stale}
          onState={onState}
          onController={setController}
          controller={controller}
        />
        {selecting && controller && (
          <pre className="absolute inset-0 overflow-auto bg-background/95 px-2 font-mono text-[13px] leading-[1.2] whitespace-pre select-text">
            {controller.visibleText()}
          </pre>
        )}
        {stale && (
          <p className="absolute top-2 left-1/2 flex h-7 -translate-x-1/2 animate-enter items-center gap-1.5 rounded-full border border-border bg-popover px-3 text-footnote shadow-float">
            <WifiOff size={14} className="text-state-warn" aria-hidden />
            Reconnecting…
          </p>
        )}
      </div>
      <div ref={setToastAnchor} className="relative flex shrink-0 flex-col in-data-keyboard:[--safe-bottom:0px]">
        {selecting && <SelectBar controller={controller} onDone={() => setSelecting(false)} />}
        {head && peeked && !ended && <PeekBar approval={head} agent={agent} onReview={() => setPeekedId(null)} />}
        {ended ? (
          <EndedBar session={session} />
        ) : (
          <>
            {showComposer && (
              <Composer
                controller={controller}
                placeholder={placeholderFor(session, profiles.data)}
                mono={session.agent === null}
                disabled={disabled}
              />
            )}
            {showKeyBar && <KeyBar controller={controller} disabled={disabled} />}
            <div aria-hidden className="h-(--safe-bottom) shrink-0 bg-background" />
          </>
        )}
      </div>
      {!ended && (
        <ApprovalSheet
          session={session}
          queue={queue}
          peeked={peeked}
          onPeek={() => setPeekedId(head?.id ?? null)}
          onTerminal={() => {
            setPeekedId(head?.id ?? null);
            controller?.focus();
          }}
        />
      )}
      {menuAt && <Menu at={menuAt} label="Session" items={menuItems} onClose={() => setMenuAt(null)} />}
      {fontDialog && <FontSizeDialog onClose={() => setFontDialog(false)} />}
      {actions.dialogs}
    </div>
  );
}

/** `/s/:id`: the session, or what to say when it is gone. */
export function SessionView() {
  const { id } = useParams();
  const sessions = useSessions();
  const nav = useNav();
  const session = sessions.data?.find((s) => s.id === id);
  if (sessions.isPending) return <div className="h-dvh bg-background" />;
  if (!session) {
    return (
      <Screen back="/">
        <EmptyState icon={<SquareDashed />} title="This session no longer exists" body="It ended and was removed from the server." className="pt-[18vh]">
          <Button onClick={() => nav.back("/")}>Back to sessions</Button>
        </EmptyState>
      </Screen>
    );
  }
  return <SessionScreen key={session.id} session={session} />;
}
