import { describe, expect, it } from "vitest";
import { buildKeymap, defaultChords } from "../src/keys/bindings";
import { isTerminalSafe } from "../src/keys/chord";
import { activePreset, PRESETS, presetPatch } from "../src/keys/presets";
import { allCommands } from "../src/state/commands";

describe("shortcut presets", () => {
  const defs = allCommands();
  const ids = new Set(defs.map((d) => d.id));

  it("only name existing commands", () => {
    for (const p of PRESETS) for (const id of Object.keys(p.keybindings)) expect(ids.has(id), `${p.id}: ${id}`).toBe(true);
  });

  it("chords are terminal-safe and do not clash with each other or the defaults", () => {
    for (const p of PRESETS) {
      for (const platform of ["other", "mac"] as const) {
        const map = buildKeymap(defs, p.keybindings, platform);
        for (const [id, chord] of Object.entries(p.keybindings)) {
          expect(chord && isTerminalSafe(chord), `${p.id}: ${chord}`).toBe(true);
          expect(map.get(chord!), `${p.id} ${platform}: ${chord} taken by another command`).toBe(id);
        }
      }
    }
  });

  it("is recognised after applying, and anything else is custom", () => {
    expect(activePreset({})).toBe("default");
    expect(activePreset(presetPatch("mobaxterm").keybindings!)).toBe("mobaxterm");
    expect(activePreset({ "view.palette": "Ctrl+Shift+K" })).toBeNull();
  });

  it("MobaXterm also turns on its mouse behaviour", () => {
    expect(presetPatch("mobaxterm")).toMatchObject({ copyOnSelect: true, rightClickPaste: true });
    expect(presetPatch("default")).toMatchObject({ keybindings: {}, copyOnSelect: false, rightClickPaste: false });
  });
});

describe("default keymap", () => {
  const defs = allCommands();
  const bound = (platform: "other" | "mac") => defs.filter((d) => defaultChords(d, platform).length > 0).map((d) => d.id);

  it("stays small on Windows and Linux", () => {
    expect(bound("other").sort()).toEqual(
      ["font.zoomIn", "font.zoomOut", "font.zoomReset", "pane.close", "pane.find", "tab.next", "tab.prev", "terminal.copy", "terminal.local", "terminal.paste", "view.fullscreen", "view.palette", "view.settings"].sort(),
    );
  });

  it("adds the iTerm2 split and pane-focus keys on macOS only", () => {
    const mac = bound("mac");
    for (const id of ["pane.splitRight", "pane.splitDown", "pane.focusLeft", "pane.focusRight"]) expect(mac).toContain(id);
  });
});
