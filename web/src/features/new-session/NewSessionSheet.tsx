import { useMutation } from "@tanstack/react-query";
import { Check, ChevronLeft, ChevronRight, Search } from "lucide-react";
import { type ReactNode, useState } from "react";
import { ApiRequestError } from "../../api/http";
import { useApi, useFolders, useProfiles, useSessions } from "../../api/queries";
import type { Profile, SessionKind } from "../../api/types";
import { Button } from "../../components/Button";
import { InlineError } from "../../components/InlineError";
import { inputClass } from "../../components/styles";
import { Footnote, Group, SectionHeader } from "../../components/List";
import { Segmented } from "../../components/Segmented";
import { Sheet, SheetHeader } from "../../components/Sheet";
import { AgentTile } from "../../components/StateBadge";
import { focusOnMount } from "../../lib/dom";
import { useNav } from "../../lib/nav";
import { cx, displayPath, shortHost } from "../../lib/platform";
import { profileAgent, recentFolders } from "../../lib/sessions";
import { usePrefs } from "../../state/prefs";
import { useUi } from "../../state/ui";

type Tab = Extract<SessionKind, "agent" | "shell" | "ssh">;

const TABS = [
  { value: "agent", label: "Agent" },
  { value: "shell", label: "Shell" },
  { value: "ssh", label: "SSH" },
] as const satisfies readonly { value: Tab; label: string }[];

interface ChoiceRowProps {
  selected: boolean;
  onSelect: () => void;
  children: ReactNode;
  mono?: boolean;
  /** Can't be chosen (an agent that isn't installed): 40% opacity, no tap. */
  disabled?: boolean;
}

function ChoiceRow({ selected, onSelect, children, mono = false, disabled = false }: ChoiceRowProps) {
  return (
    <div role="listitem">
      <button
        type="button"
        role="radio"
        aria-checked={selected}
        disabled={disabled}
        onClick={onSelect}
        className={cx(
          "flex min-h-12 w-full items-center gap-3 px-4 py-2 text-left pressed:bg-accent hover:bg-accent disabled:opacity-40",
          mono && "font-mono text-mono-body",
        )}
      >
        <span className="flex min-w-0 flex-1 items-center gap-3">{children}</span>
        {selected && <Check size={18} className="shrink-0 text-foreground" aria-hidden />}
      </button>
    </div>
  );
}

/** "Install `opencode` on pi to use it.": the programs of the agents marked Not installed. */
function installNote(missing: Profile[], host: string): ReactNode {
  if (missing.length === 0) return null;
  const programs = missing.map((profile) => (
    <code key={profile.id} className="font-mono">
      {profileAgent(profile.id) ?? profile.name}
    </code>
  ));
  const list = programs.flatMap((program, i) => (i === 0 ? [program] : [i === programs.length - 1 ? " or " : ", ", program]));
  return (
    <>
      Install {list} on {host} to use {missing.length === 1 ? "it" : "them"}.
    </>
  );
}

function ProfileList({ profiles, selected, onSelect }: { profiles: Profile[]; selected: string | null; onSelect: (id: string) => void }) {
  const api = useApi();
  const note = installNote(
    profiles.filter((profile) => !profile.available),
    shortHost(api.host),
  );
  return (
    <>
      <Group role="radiogroup" className="[--row-inset:3.75rem]">
        {profiles.map((profile) => (
          <ChoiceRow key={profile.id} selected={profile.id === selected} disabled={!profile.available} onSelect={() => onSelect(profile.id)}>
            <AgentTile kind={profile.kind} agent={profileAgent(profile.id)} />
            <span className="truncate text-body">{profile.name}</span>
            {!profile.available && <span className="ml-auto shrink-0 text-footnote text-muted-foreground">Not installed</span>}
          </ChoiceRow>
        ))}
      </Group>
      {note && <Footnote>{note}</Footnote>}
    </>
  );
}

/** Server messages are clauses ("… is not a folder"); in a sentence they end with a period. */
const sentence = (text: string) => (/[.!?]$/.test(text) ? text : `${text}.`);

/** Server messages mark program names with backticks: `claude` was not found. */
function withCode(text: string): ReactNode {
  return text.split("`").map((part, i) => (i % 2 === 1 ? <code key={i} className="font-mono">{part}</code> : part));
}

/** "/home/andy/src/au" → ("/home/andy/src", "au"): the folder to list and the prefix to match. */
function splitPath(path: string): [string, string] {
  const slash = path.lastIndexOf("/");
  if (slash === -1) return ["", path];
  return [path.slice(0, slash) || "/", path.slice(slash + 1)];
}

const joinPath = (folder: string, name: string) => (folder.endsWith("/") ? `${folder}${name}` : `${folder}/${name}`);

/**
 * A folder path, absolute or from `~`, with completion from the server's folders (`GET
 * /api/fs/folders`, which reads `~` as the server user's home and answers in the same terms).
 * The chevron inside the field goes back to the recent folders.
 */
function FolderInput({ value, onChange, onBack }: { value: string; onChange: (path: string) => void; onBack: () => void }) {
  const [parent, prefix] = splitPath(value);
  const listing = useFolders(parent);
  const matches = (listing.data?.folders ?? [])
    .filter((name) => name.startsWith(prefix) && (prefix.startsWith(".") || !name.startsWith(".")))
    .map((name) => joinPath(listing.data?.path ?? parent, name));
  return (
    <div className="mx-4">
      <div className="relative">
        <span className="absolute inset-y-0 left-0 z-10 flex items-center pl-0.5">
          <Button variant="ghost" size="icon" className="text-muted-foreground" aria-label="Recent folders" onClick={onBack}>
            <ChevronLeft size={20} aria-hidden />
          </Button>
        </span>
        <input
          ref={focusOnMount}
          aria-label="Folder"
          className={cx(inputClass, "pl-11 font-mono")}
          value={value}
          onChange={(event) => onChange(event.target.value)}
          autoCapitalize="none"
          autoCorrect="off"
          spellCheck={false}
          placeholder="~/src/project"
        />
      </div>
      {matches.length > 0 && (
        <div role="listbox" aria-label="Folders" className="mt-2 overflow-hidden rounded-xl border border-border bg-card">
          {matches.map((path) => (
            <button
              key={path}
              type="button"
              role="option"
              aria-selected={path === value}
              onClick={() => onChange(`${path}/`)}
              className="flex min-h-11 w-full items-center px-4 text-left font-mono text-mono-body pressed:bg-accent hover:bg-accent"
            >
              {displayPath(path)}
            </button>
          ))}
        </div>
      )}
    </div>
  );
}

function FolderPicker({ value, onChange }: { value: string | null; onChange: (path: string) => void }) {
  const sessions = useSessions();
  const [typing, setTyping] = useState(false);
  const folders = recentFolders(sessions.data ?? []);
  return (
    <section className="mt-6">
      <SectionHeader>Folder</SectionHeader>
      {typing ? (
        <FolderInput value={value ?? ""} onChange={onChange} onBack={() => setTyping(false)} />
      ) : (
        <Group role="radiogroup">
          {folders.map((folder) => (
            <ChoiceRow key={folder} mono selected={folder === value} onSelect={() => onChange(folder)}>
              <span className="truncate">{displayPath(folder)}</span>
            </ChoiceRow>
          ))}
          {value !== null && !folders.includes(value) && (
            <ChoiceRow mono selected onSelect={() => setTyping(true)}>
              <span className="truncate">{displayPath(value)}</span>
            </ChoiceRow>
          )}
          <div role="listitem">
            <button type="button" onClick={() => setTyping(true)} className="flex min-h-12 w-full items-center gap-3 px-4 text-left text-body pressed:bg-accent hover:bg-accent">
              <span className="flex-1">Other folder…</span>
              <ChevronRight size={16} className="text-muted-foreground" aria-hidden />
            </button>
          </div>
        </Group>
      )}
    </section>
  );
}

function HostPicker({ hosts, selected, onSelect }: { hosts: Profile[]; selected: string | null; onSelect: (id: string) => void }) {
  const [query, setQuery] = useState("");
  const needle = query.trim().toLowerCase();
  const visible = hosts.filter((host) => !needle || `${host.name} ${host.description}`.toLowerCase().includes(needle));
  const groups = new Map<string, Profile[]>();
  for (const host of visible) groups.set(host.group ?? "Other", [...(groups.get(host.group ?? "Other") ?? []), host]);
  return (
    <>
      <div className="relative mx-4">
        <Search size={18} className="pointer-events-none absolute top-1/2 left-3 -translate-y-1/2 text-muted-foreground" aria-hidden />
        <input type="search" aria-label="Search hosts" placeholder="Search hosts" value={query} onChange={(event) => setQuery(event.target.value)} className={cx(inputClass, "pl-10")} />
      </div>
      {[...groups].map(([group, list]) => (
        <section key={group} className="mt-6">
          <SectionHeader>{group}</SectionHeader>
          <Group role="radiogroup" className="[--row-inset:3.75rem]">
            {list.map((host) => (
              <ChoiceRow key={host.id} selected={host.id === selected} onSelect={() => onSelect(host.id)}>
                <AgentTile kind="ssh" agent={null} />
                <span className="flex min-w-0 flex-col">
                  <span className="truncate text-body">{host.name}</span>
                  <span className="truncate font-mono text-footnote text-muted-foreground">{host.description}</span>
                </span>
              </ChoiceRow>
            ))}
          </Group>
        </section>
      ))}
    </>
  );
}

/** New session (§4.6): agent, shell or SSH host, and a folder; Start goes straight into it. */
export default function NewSessionSheet() {
  const api = useApi();
  const nav = useNav();
  const profiles = useProfiles();
  const setOpen = useUi((state) => state.setNewSessionOpen);
  const lastProfile = usePrefs((prefs) => prefs.lastProfile);
  const lastFolder = usePrefs((prefs) => prefs.lastFolder);
  const rememberStart = usePrefs((prefs) => prefs.rememberStart);
  const [open, setSheetOpen] = useState(true);
  const lastKind = profiles.data?.find((p) => p.id === lastProfile)?.kind;
  const [tab, setTab] = useState<Tab>(lastKind === "shell" || lastKind === "ssh" ? lastKind : "agent");
  const [picked, setPicked] = useState<Partial<Record<Tab, string>>>({});
  const sessions = useSessions();
  const [pickedFolder, setFolder] = useState<string | null>(null);
  // Until the user picks, the folder used last, else the most recent one.
  const folder = pickedFolder ?? lastFolder ?? recentFolders(sessions.data ?? [])[0] ?? null;

  const ofKind = (profiles.data ?? []).filter((p) => p.kind === tab);
  // Until the user picks, the default is the profile used last, else the first installed one;
  // never one that isn't installed.
  const installed = ofKind.filter((p) => p.available);
  const fallback = installed.find((p) => p.id === lastProfile)?.id ?? installed[0]?.id ?? null;
  const profileId = picked[tab] ?? fallback;
  const profile = ofKind.find((p) => p.id === profileId) ?? null;
  // A typed path may end in "/" from completion; the server wants the folder itself.
  const cwd = tab === "ssh" || !folder ? undefined : folder.replace(/(.)\/+$/, "$1");

  const start = useMutation({
    mutationFn: () => api.sessions.create({ profile: profileId ?? undefined, cwd }),
    onSuccess: (session) => {
      if (profileId) rememberStart(profileId, cwd ?? lastFolder);
      setOpen(false);
      nav.forward(`/s/${encodeURIComponent(session.id)}`);
    },
  });

  const close = () => setSheetOpen(false);
  const errorText =
    start.error instanceof ApiRequestError
      ? `Couldn't start ${profile?.name ?? "the session"}: ${sentence(start.error.message)}`
      : start.isError
        ? `Couldn't start ${profile?.name ?? "the session"}. Check the connection and try again.`
        : null;

  return (
    <Sheet open={open} onDismiss={close} onClosed={() => setOpen(false)} labelledBy="new-session-title" size="page" wideWidth={520}>
      <div className="flex min-h-0 flex-1 flex-col">
        <SheetHeader id="new-session-title" title="New session" onCancel={close} />
        <div className="min-h-0 flex-1 overflow-y-auto overscroll-contain pb-6">
          <Segmented label="Kind" className="mx-4 mt-1" options={TABS} value={tab} onChange={(next) => { setTab(next); start.reset(); }} />
          {tab === "ssh" ? (
            <div className="mt-6">
              <HostPicker hosts={ofKind} selected={profileId} onSelect={(id) => setPicked({ ...picked, ssh: id })} />
            </div>
          ) : (
            <>
              <section className="mt-6">
                <SectionHeader>{tab === "agent" ? "Agent" : "Shell"}</SectionHeader>
                <ProfileList profiles={ofKind} selected={profileId} onSelect={(id) => setPicked({ ...picked, [tab]: id })} />
              </section>
              <FolderPicker value={folder} onChange={setFolder} />
            </>
          )}
        </div>
        <div className="shrink-0 border-t border-border px-4 pt-3 pb-[calc(var(--safe-bottom)+0.75rem)]">
          {errorText && (
            <InlineError alert className="mb-3">
              {withCode(errorText)}
            </InlineError>
          )}
          <Button variant="primary" size="large" className="w-full" disabled={!profileId} pending={start.isPending} onClick={() => start.mutate()}>
            Start
          </Button>
        </div>
      </div>
    </Sheet>
  );
}
