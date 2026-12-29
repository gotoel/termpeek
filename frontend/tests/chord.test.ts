import { describe, expect, it } from "vitest";
import { buildKeymap, defaultChords, effectiveChords, findConflict, withBinding, withBindingReplacing, withReset, type BindingDef } from "../src/keys/bindings";
import { chordFromEvent, displayChord, eventChord, isTerminalSafe, normalizeChord, parseChord, resolveMod, terminalShadow } from "../src/keys/chord";

const ev = (key: string, code: string, mods: Partial<Record<"ctrlKey" | "altKey" | "shiftKey" | "metaKey", boolean>> = {}) => ({
  key,
  code,
  ctrlKey: false,
  altKey: false,
  shiftKey: false,
  metaKey: false,
  ...mods,
});

describe("chord parsing and formatting", () => {
  it("normalises case, aliases and modifier order", () => {
    expect(normalizeChord("shift+ctrl+d")).toBe("Ctrl+Shift+D");
    expect(normalizeChord("Cmd+Option+k")).toBe("Alt+Meta+K");
    expect(normalizeChord("control + alt + ArrowLeft")).toBe("Ctrl+Alt+Left");
    expect(normalizeChord("ctrl+esc")).toBe("Ctrl+Escape");
    expect(normalizeChord("f5")).toBe("F5");
    expect(normalizeChord("Ctrl+Shift+comma")).toBe("Ctrl+Shift+,");
    expect(normalizeChord("Ctrl+Tab")).toBe("Ctrl+Tab");
  });

  it("rejects malformed chords", () => {
    for (const bad of ["", "Ctrl+", "Ctrl+Ctrl+A", "Ctrl+Shift", "Hyper+A", "Ctrl+F25", "Ctrl++", "A+B", "Ctrl+é"]) expect(parseChord(bad), bad).toBeNull();
  });

  it("resolves Mod per platform", () => {
    expect(resolveMod("Mod+Shift+P", "mac")).toBe("Meta+Shift+P");
    expect(resolveMod("Mod+Shift+P", "other")).toBe("Ctrl+Shift+P");
  });

  it("displays Cmd and Option on macOS", () => {
    expect(displayChord("Meta+Shift+P", "mac")).toBe("Shift+Cmd+P");
    expect(displayChord("Ctrl+Alt+Left", "mac")).toBe("Ctrl+Option+←");
    expect(displayChord("Ctrl+Alt+Left", "other")).toBe("Ctrl+Alt+←");
    expect(displayChord("Escape", "other")).toBe("Esc");
    expect(displayChord("Mod+K", "mac")).toBe("Cmd+K");
  });

  it("reads chords from key events by meaning for letters and by position otherwise", () => {
    expect(eventChord(ev("P", "KeyP", { ctrlKey: true, shiftKey: true }))).toBe("Ctrl+Shift+P");
    expect(eventChord(ev("!", "Digit1", { ctrlKey: true, shiftKey: true }))).toBe("Ctrl+Shift+1");
    expect(eventChord(ev("<", "Comma", { ctrlKey: true, shiftKey: true }))).toBe("Ctrl+Shift+,");
    expect(eventChord(ev("∫", "KeyB", { altKey: true }))).toBe("Alt+B"); // macOS Option+B
    expect(eventChord(ev("ArrowLeft", "ArrowLeft", { ctrlKey: true, altKey: true }))).toBe("Ctrl+Alt+Left");
    expect(eventChord(ev("Tab", "Tab", { ctrlKey: true }))).toBe("Ctrl+Tab");
    expect(chordFromEvent(ev("Control", "ControlLeft", { ctrlKey: true }))).toBeNull();
    expect(chordFromEvent(ev("Shift", "ShiftLeft", { shiftKey: true }))).toBeNull();
  });
});

describe("terminal safety", () => {
  it("allows only chords the shell does not use", () => {
    for (const ok of ["Ctrl+Shift+P", "Ctrl+Alt+Left", "F11", "Shift+F3", "Ctrl+Tab", "Ctrl+Shift+Tab", "Meta+K"]) expect(isTerminalSafe(ok), ok).toBe(true);
    for (const bad of ["Ctrl+K", "Ctrl+W", "Ctrl+R", "Alt+B", "Alt+F", "Alt+Left", "Ctrl+Left", "A", "Shift+A", "Ctrl+.", "Ctrl+[", "Tab"]) expect(isTerminalSafe(bad), bad).toBe(false);
  });

  it("allows the chords every mainstream terminal takes anyway", () => {
    for (const ok of ["Ctrl+Insert", "Shift+Insert", "Ctrl+PageUp", "Ctrl+PageDown", "Ctrl+=", "Ctrl+-", "Ctrl+0", "Ctrl+,"]) expect(isTerminalSafe(ok), ok).toBe(true);
    for (const bad of ["Insert", "Alt+Insert", "PageUp", "Ctrl+1", "Ctrl+9"]) expect(isTerminalSafe(bad), bad).toBe(false);
  });

  it("explains what a shadowed chord does in a shell", () => {
    expect(terminalShadow("Ctrl+K")).toMatch(/kill to end of line/);
    expect(terminalShadow("Alt+B")).toMatch(/back one word/);
    expect(terminalShadow("Alt+Right")).toMatch(/word/);
    expect(terminalShadow("Ctrl+Shift+K")).toBeNull();
  });
});

describe("keymap overrides", () => {
  const defs: BindingDef[] = [
    { id: "palette", defaults: ["Mod+Shift+P", "Mod+K"] },
    { id: "split", defaults: ["Mod+Shift+D"] },
    { id: "copy", defaults: ["Ctrl+Shift+C"], macDefaults: ["Mod+C"] },
    { id: "unbound" },
  ];

  it("applies platform defaults", () => {
    expect(defaultChords(defs[0]!, "other")).toEqual(["Ctrl+Shift+P", "Ctrl+K"]);
    expect(defaultChords(defs[0]!, "mac")).toEqual(["Shift+Meta+P", "Meta+K"]);
    expect(defaultChords(defs[2]!, "mac")).toEqual(["Meta+C"]);
  });

  it("stores only differences from the defaults", () => {
    let o = withBinding(defs, {}, "other", "split", "ctrl+shift+x");
    expect(o).toEqual({ split: "Ctrl+Shift+X" });
    o = withBinding(defs, o, "other", "split", "Ctrl+Shift+D");
    expect(o).toEqual({});
    o = withBinding(defs, o, "other", "unbound", null);
    expect(o).toEqual({});
    o = withBinding(defs, o, "other", "split", null);
    expect(o).toEqual({ split: null });
    expect(effectiveChords(defs[1]!, o, "other")).toEqual([]);
    expect(withReset(o, "split")).toEqual({});
    // an override replaces every default chord
    expect(effectiveChords(defs[0]!, { palette: "F1" }, "other")).toEqual(["F1"]);
  });

  it("detects conflicts and replaces the other binding", () => {
    expect(findConflict(defs, {}, "other", "ctrl+shift+d", "unbound")).toBe("split");
    expect(findConflict(defs, {}, "other", "ctrl+shift+d", "split")).toBeUndefined();
    const o = withBindingReplacing(defs, {}, "other", "unbound", "Ctrl+K");
    expect(o).toEqual({ unbound: "Ctrl+K", palette: "Ctrl+Shift+P" });
    const map = buildKeymap(defs, o, "other");
    expect(map.get("Ctrl+K")).toBe("unbound");
    expect(map.get("Ctrl+Shift+P")).toBe("palette");
  });
});
