import { beforeEach, describe, expect, it } from "vitest";
import { arrow, message, paste, withCtrl } from "../lib/keys";
import { DOUBLE_TAP_MS, useKeys } from "./keys";

describe("the Ctrl key", () => {
  beforeEach(() => useKeys.getState().reset());
  const { tapCtrl, modify } = useKeys.getState();

  it("latches for the next key only", () => {
    tapCtrl(1000);
    expect(useKeys.getState().ctrl).toBe("latched");
    expect(modify("c")).toBe("\x03");
    expect(useKeys.getState().ctrl).toBe("off");
    expect(modify("c")).toBe("c");
  });

  it("locks on a double tap until it is tapped again", () => {
    tapCtrl(1000);
    tapCtrl(1000 + DOUBLE_TAP_MS - 1);
    expect(useKeys.getState().ctrl).toBe("locked");
    expect(modify("a")).toBe("\x01");
    expect(modify("e")).toBe("\x05");
    tapCtrl(5000);
    expect(useKeys.getState().ctrl).toBe("off");
  });

  it("unlatches on a second tap that is too slow to be a double tap", () => {
    tapCtrl(1000);
    tapCtrl(1000 + DOUBLE_TAP_MS);
    expect(useKeys.getState().ctrl).toBe("off");
  });
});

describe("key encodings", () => {
  it("maps Ctrl+letters and the C0 punctuation to control characters", () => {
    expect(withCtrl("C")).toBe("\x03");
    expect(withCtrl("[")).toBe("\x1b");
    expect(withCtrl(" ")).toBe("\x00");
    expect(withCtrl("?")).toBe("\x7f");
    expect(withCtrl("1")).toBe("1");
    expect(withCtrl("\x1b[A")).toBe("\x1b[A");
  });

  it("sends SS3 arrows in application cursor mode", () => {
    expect(arrow("up", false)).toBe("\x1b[A");
    expect(arrow("left", true)).toBe("\x1bOD");
  });

  it("brackets pastes and multi-line messages only when the program asked", () => {
    expect(paste("x", true)).toBe("\x1b[200~x\x1b[201~");
    expect(paste("x", false)).toBe("x");
    expect(message("ls", true)).toBe("ls\r");
    expect(message("a\nb", true)).toBe("\x1b[200~a\nb\x1b[201~\r");
  });
});
