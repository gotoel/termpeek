import { beforeEach, describe, expect, it } from "vitest";
import { createMockBackend } from "../src/ipc/mock";
import { defaultChords } from "../src/keys/bindings";
import { isTerminalSafe } from "../src/keys/chord";
import { resolveKey } from "../src/keys/dispatch";
import * as A from "../src/state/actions";
import { allCommands } from "../src/state/commands";
import { useApp } from "../src/state/store";

const key = (key: string, code: string, mods: Partial<Record<"ctrlKey" | "altKey" | "shiftKey" | "metaKey", boolean>> = {}) => ({
  type: "keydown",
  key,
  code,
  ctrlKey: false,
  altKey: false,
  shiftKey: false,
  metaKey: false,
  target: null,
  preventDefault: () => undefined,
  stopPropagation: () => undefined,
  ...mods,
});

const host: A.TerminalHost = {
  create: () => ({ cols: 80, rows: 24 }),
  write: () => undefined,
  writeText: () => undefined,
  paste: () => undefined,
  dispose: () => undefined,
  focus: () => undefined,
};
const flush = async (n = 20) => {
  for (let i = 0; i < n; i++) await new Promise((r) => setTimeout(r, 0));
};

describe("default keybindings", () => {
  for (const platform of ["other", "mac"] as const) {
    it(`have unique ids and no duplicate chords (${platform})`, () => {
      const ids = allCommands().map((c) => c.id);
      expect(new Set(ids).size).toBe(ids.length);
      const seen = new Map<string, string>();
      for (const c of allCommands())
        for (const ch of defaultChords(c, platform)) {
          expect(seen.get(ch), `${ch} is bound to ${seen.get(ch)} and ${c.id}`).toBeUndefined();
          seen.set(ch, c.id);
        }
    });

    it(`are terminal-safe: every command's primary chord can be used in a terminal (${platform})`, () => {
      for (const c of allCommands()) {
        const [primary] = defaultChords(c, platform);
        if (primary) expect(isTerminalSafe(primary), `${c.id}: ${primary}`).toBe(true);
      }
    });
  }

  it("stay a modest set", () => {
    expect(allCommands().filter((c) => c.defaults?.length).length).toBeLessThanOrEqual(22);
  });
});

describe("key dispatch", () => {
  beforeEach(async () => {
    A.resetForTests();
    A.configure({ backend: createMockBackend({ timeScale: 0 }), terminalHost: host });
    await A.init();
    await A.connectSession("s-app-staging-01");
    await flush();
  });

  it("leaves shell keys to a focused terminal", () => {
    for (const [k, code, mods] of [
      ["k", "KeyK", { ctrlKey: true }],
      ["w", "KeyW", { ctrlKey: true }],
      ["r", "KeyR", { ctrlKey: true }],
      ["b", "KeyB", { altKey: true }],
      ["f", "KeyF", { altKey: true }],
      ["ArrowLeft", "ArrowLeft", { altKey: true }],
      ["ArrowRight", "ArrowRight", { altKey: true }],
    ] as const)
      expect(resolveKey(key(k, code, mods), "terminal"), `${code}`).toBeNull();
  });

  it("takes bound terminal-safe chords in a terminal", () => {
    expect(resolveKey(key("P", "KeyP", { ctrlKey: true, shiftKey: true }), "terminal")).toBe("view.palette");
    expect(resolveKey(key("F11", "F11"), "terminal")).toBe("view.fullscreen");
    expect(resolveKey(key("=", "Equal", { ctrlKey: true }), "terminal")).toBe("font.zoomIn");
    expect(resolveKey(key("Insert", "Insert", { shiftKey: true }), "terminal")).toBe("terminal.paste");
    expect(resolveKey(key("C", "KeyC", { ctrlKey: true, shiftKey: true }), "terminal")).toBe("terminal.copy");
  });

  it("leaves Ctrl+K, Ctrl+Alt+arrows and Alt+arrows unbound by default", () => {
    for (const where of ["app", "terminal"] as const) {
      expect(resolveKey(key("k", "KeyK", { ctrlKey: true }), where)).toBeNull();
      expect(resolveKey(key("ArrowLeft", "ArrowLeft", { ctrlKey: true, altKey: true }), where)).toBeNull();
      expect(resolveKey(key("ArrowLeft", "ArrowLeft", { altKey: true }), where)).toBeNull();
    }
    expect(resolveKey(key("C", "KeyC", { ctrlKey: true, shiftKey: true }), "app")).toBeNull(); // copy is terminal-only
  });

  it("follows user overrides instantly", async () => {
    await A.updateSettings({ keybindings: { "view.palette": "Ctrl+Shift+K", "pane.splitRight": null } });
    expect(resolveKey(key("P", "KeyP", { ctrlKey: true, shiftKey: true }), "terminal")).toBeNull();
    expect(resolveKey(key("K", "KeyK", { ctrlKey: true, shiftKey: true }), "terminal")).toBe("view.palette");
    expect(resolveKey(key("D", "KeyD", { ctrlKey: true, shiftKey: true }), "terminal")).toBeNull();
    expect(useApp.getState().settings.keybindings).toEqual({ "view.palette": "Ctrl+Shift+K", "pane.splitRight": null });
  });

  it("is quiet while a modal dialog is open, except for the palette", () => {
    A.openDialog({ kind: "settings" });
    expect(resolveKey(key("D", "KeyD", { ctrlKey: true, shiftKey: true }), "app")).toBeNull();
    expect(resolveKey(key("P", "KeyP", { ctrlKey: true, shiftKey: true }), "app")).toBe("view.palette");
  });
});
