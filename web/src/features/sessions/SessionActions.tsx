import { useMutation } from "@tanstack/react-query";
import { Copy, Pencil, SquareX } from "lucide-react";
import { useState } from "react";
import { useApi } from "../../api/queries";
import type { SessionInfo } from "../../api/types";
import { Confirm } from "../../components/Dialog";
import type { MenuItem } from "../../components/Menu";
import { sessionTitle } from "../../lib/sessions";
import { toast } from "../../state/ui";
import { RenameDialog } from "./RenameDialog";

type Open = "rename" | "end" | null;

/** Rename, Copy path and End session: the menu items and the dialogs they open. */
export function useSessionActions(session: SessionInfo, onEnded?: () => void) {
  const api = useApi();
  const [open, setOpen] = useState<Open>(null);

  const rename = useMutation({
    mutationFn: (next: string) => api.sessions.rename(session.id, { name: next.trim() || null }),
    onSuccess: () => setOpen(null),
  });
  const end = useMutation({
    mutationFn: () => api.sessions.kill(session.id),
    onSuccess: () => {
      setOpen(null);
      onEnded?.();
    },
  });

  const items: MenuItem[] = [
    {
      label: "Rename",
      icon: <Pencil />,
      onSelect: () => {
        rename.reset();
        setOpen("rename");
      },
    },
    ...(session.cwd
      ? [
          {
            label: "Copy path",
            icon: <Copy />,
            onSelect: () => {
              const path = session.cwd ?? "";
              navigator.clipboard.writeText(path).then(
                () => toast("Path copied", "done"),
                () => toast("Couldn't copy the path.", "error"),
              );
            },
          },
        ]
      : []),
    {
      label: "End session",
      icon: <SquareX />,
      destructive: true,
      onSelect: () => {
        end.reset();
        setOpen("end");
      },
    },
  ];

  const dialogs =
    open === "rename" ? (
      <RenameDialog
        initial={sessionTitle(session)}
        placeholder={session.title}
        pending={rename.isPending}
        failed={rename.isError}
        onSave={(next) => rename.mutate(next)}
        onCancel={() => setOpen(null)}
      />
    ) : open === "end" ? (
      <Confirm
        title={`End ${sessionTitle(session)}?`}
        body="The program is stopped and the session is removed from every device."
        confirmLabel="End session"
        pending={end.isPending}
        error={end.isError ? "Couldn't end the session. Try again." : null}
        onConfirm={() => end.mutate()}
        onCancel={() => setOpen(null)}
      />
    ) : null;

  return { items, dialogs };
}
