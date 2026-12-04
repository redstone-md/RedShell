import { create } from "zustand";

export interface Toast {
  id: number;
  text: string;
  tone: "plain" | "done" | "error";
  action?: { label: string; run: () => void };
}

/** A banner for attention from another session (§3.11). */
export interface Banner {
  id: number;
  session: string;
  agent: string | null;
  title: string;
  sessionTitle: string;
}

interface UiState {
  toast: Toast | null;
  banner: Banner | null;
  newSessionOpen: boolean;
  /** The bottom chrome of the open session (composer, key bar): toasts sit 12px above it. */
  toastAnchor: HTMLElement | null;
  /** Text for the single polite live region. */
  announcement: string;
  showToast: (toast: Omit<Toast, "id">) => void;
  dismissToast: (id: number) => void;
  showBanner: (banner: Omit<Banner, "id">) => void;
  dismissBanner: (id: number) => void;
  setNewSessionOpen: (open: boolean) => void;
  /** A ref callback for the session's bottom chrome. */
  setToastAnchor: (element: HTMLElement | null) => void;
  announce: (text: string) => void;
}

let nextId = 1;

const TOAST_MS = 4000;
const TOAST_WITH_ACTION_MS = 6000;
const BANNER_MS = 6000;

/** Transient UI: at most one toast and one banner, each dismissed after a few seconds. */
export const useUi = create<UiState>()((set, get) => ({
  toast: null,
  banner: null,
  newSessionOpen: false,
  toastAnchor: null,
  announcement: "",
  showToast: (toast) => {
    const id = nextId++;
    set({ toast: { ...toast, id } });
    setTimeout(() => get().dismissToast(id), toast.action ? TOAST_WITH_ACTION_MS : TOAST_MS);
  },
  dismissToast: (id) => set((state) => (state.toast?.id === id ? { toast: null } : state)),
  showBanner: (banner) => {
    const id = nextId++;
    set({ banner: { ...banner, id } });
    setTimeout(() => get().dismissBanner(id), BANNER_MS);
  },
  dismissBanner: (id) => set((state) => (state.banner?.id === id ? { banner: null } : state)),
  setNewSessionOpen: (newSessionOpen) => set({ newSessionOpen }),
  setToastAnchor: (toastAnchor) => set({ toastAnchor }),
  announce: (announcement) => set({ announcement }),
}));

export const toast = (text: string, tone: Toast["tone"] = "plain", action?: Toast["action"]) =>
  useUi.getState().showToast({ text, tone, action });
