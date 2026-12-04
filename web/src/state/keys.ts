import { create } from "zustand";
import { withCtrl } from "../lib/keys";

/** `latched`: the next key is sent with Ctrl. `locked` (double tap): every key, until Ctrl is tapped again. */
export type CtrlMode = "off" | "latched" | "locked";

export const DOUBLE_TAP_MS = 300;

interface KeysState {
  ctrl: CtrlMode;
  lastCtrlTap: number;
  tapCtrl: (now: number) => void;
  /** Applies Ctrl to a key on its way to the PTY and releases a latch. */
  modify: (data: string) => string;
  reset: () => void;
}

export const useKeys = create<KeysState>()((set, get) => ({
  ctrl: "off",
  lastCtrlTap: 0,
  tapCtrl: (now) => {
    const { ctrl, lastCtrlTap } = get();
    if (ctrl === "latched" && now - lastCtrlTap < DOUBLE_TAP_MS) set({ ctrl: "locked", lastCtrlTap: now });
    else if (ctrl === "off") set({ ctrl: "latched", lastCtrlTap: now });
    else set({ ctrl: "off", lastCtrlTap: now });
  },
  modify: (data) => {
    const { ctrl } = get();
    if (ctrl === "off") return data;
    if (ctrl === "latched") set({ ctrl: "off" });
    return withCtrl(data);
  },
  reset: () => set({ ctrl: "off", lastCtrlTap: 0 }),
}));
