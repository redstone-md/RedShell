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
  /** Text for the single polite live region. */
  announcement: string;
  showToast: (toast: Omit<Toast, "id">) => void;
  dismissToast: (id: number) => void;
  showBanner: (banner: Omit<Banner, "id">) => void;
  dismissBanner: (id: number) => void;
  setNewSessionOpen: (open: boolean) => void;
  announce: (text: string) => void;
}

let nextId = 1;

const TOAST_MS = 4000;
const TOAST_WITH_ACTION_MS = 6000;
const BANNER_MS = 6000;

/** One toast and one banner at a time; each newer one replaces the last and times itself out. */
export const useUi = create<UiState>()((set, get) => ({
  toast: null,
  banner: null,
  newSessionOpen: false,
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
  announce: (announcement) => set({ announcement }),
}));

export const toast = (text: string, tone: Toast["tone"] = "plain", action?: Toast["action"]) =>
  useUi.getState().showToast({ text, tone, action });
