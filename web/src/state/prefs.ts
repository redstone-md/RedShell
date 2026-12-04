import { create } from "zustand";
import { persist } from "zustand/middleware";
import type { NotificationEvents } from "../api/types";

export type Appearance = "system" | "dark" | "light";

export const FONT_SIZE = { min: 10, max: 20, initial: 13 } as const;

interface Prefs {
  appearance: Appearance;
  /** Terminal font size in px, per device. */
  fontSize: number;
  screenReader: boolean;
  /** The key bar in the wide layout with a hardware keyboard, where it is hidden by default. */
  keyBarOnDesktop: boolean;
  /** New session defaults: the profile and folder used last. */
  lastProfile: string | null;
  lastFolder: string | null;
  /** Events this device is notified of (all on by default). */
  notify: NotificationEvents;
  setAppearance: (appearance: Appearance) => void;
  setFontSize: (size: number) => void;
  setScreenReader: (on: boolean) => void;
  toggleKeyBarOnDesktop: () => void;
  rememberStart: (profile: string, folder: string | null) => void;
  setNotify: (notify: NotificationEvents) => void;
}

const clampFont = (size: number) => Math.min(FONT_SIZE.max, Math.max(FONT_SIZE.min, Math.round(size)));

/** Device preferences, kept in localStorage under `redshell:prefs` (public/theme-init.js reads it too). */
export const usePrefs = create<Prefs>()(
  persist(
    (set) => ({
      appearance: "system",
      fontSize: FONT_SIZE.initial,
      screenReader: false,
      keyBarOnDesktop: false,
      lastProfile: null,
      lastFolder: null,
      notify: { approvals: true, input: true, finished: true, failed: true },
      setAppearance: (appearance) => set({ appearance }),
      setFontSize: (size) => set({ fontSize: clampFont(size) }),
      setScreenReader: (screenReader) => set({ screenReader }),
      toggleKeyBarOnDesktop: () => set((state) => ({ keyBarOnDesktop: !state.keyBarOnDesktop })),
      rememberStart: (lastProfile, lastFolder) => set({ lastProfile, lastFolder }),
      setNotify: (notify) => set({ notify }),
    }),
    {
      name: "redshell:prefs",
      partialize: ({ appearance, fontSize, screenReader, keyBarOnDesktop, lastProfile, lastFolder, notify }) => ({
        appearance,
        fontSize,
        screenReader,
        keyBarOnDesktop,
        lastProfile,
        lastFolder,
        notify,
      }),
    },
  ),
);

const THEME_COLOR = { dark: "#0f0b0b", light: "#fefcfc" } as const;
const systemDark = () => window.matchMedia("(prefers-color-scheme: dark)");

/** Applies the appearance to `<html class="dark">` and the theme-color meta tags. */
function applyAppearance(appearance: Appearance): void {
  const dark = appearance === "dark" || (appearance === "system" && systemDark().matches);
  document.documentElement.classList.toggle("dark", dark);
  for (const meta of document.querySelectorAll<HTMLMetaElement>('meta[name="theme-color"]')) {
    if (appearance === "system") {
      meta.content = meta.media.includes("dark") ? THEME_COLOR.dark : THEME_COLOR.light;
    } else {
      meta.content = THEME_COLOR[appearance];
    }
  }
}

/** Keeps the document's theme in step with the preference and, for "system", with the OS. */
export function syncAppearance(): void {
  applyAppearance(usePrefs.getState().appearance);
  usePrefs.subscribe((state, previous) => {
    if (state.appearance !== previous.appearance) applyAppearance(state.appearance);
  });
  systemDark().addEventListener("change", () => {
    applyAppearance(usePrefs.getState().appearance);
  });
}
