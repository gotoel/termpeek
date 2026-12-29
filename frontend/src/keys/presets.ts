import type { Settings } from "../ipc/types";
import type { Overrides } from "./bindings";

// Shortcut presets. A preset is a set of overrides on top of the default
// keymap plus a few related settings, so applying one is just a settings
// write and "Reset" still means "back to Termpeek's defaults".

export type PresetId = "default" | "mobaxterm";

export type Preset = {
  id: PresetId;
  name: string;
  description: string;
  keybindings: Overrides;
  settings: Partial<Pick<Settings, "copyOnSelect" | "rightClickPaste">>;
};

export const PRESETS: Preset[] = [
  {
    id: "default",
    name: "Termpeek",
    description: "The shortcuts most terminals share: Ctrl+Shift+T, Ctrl+Shift+W, Ctrl+Shift+C/V, Ctrl+Tab. Everything else from menus and the palette.",
    keybindings: {},
    settings: { copyOnSelect: false, rightClickPaste: false },
  },
  {
    id: "mobaxterm",
    name: "MobaXterm",
    description: "MobaXterm's defaults: Ctrl+Alt+T new tab, Ctrl+Alt+Q close tab, Ctrl+Shift+Q quick connect, Ctrl+Alt+2/3/4 tiling, copy on select and right-click paste.",
    keybindings: {
      "terminal.local": "Ctrl+Alt+T",
      "tab.close": "Ctrl+Alt+Q",
      "session.quick": "Ctrl+Shift+Q",
      "session.new": "Ctrl+Shift+N",
      "pane.tile2v": "Ctrl+Alt+2",
      "pane.tile2h": "Ctrl+Alt+3",
      "pane.tile4": "Ctrl+Alt+4",
    },
    settings: { copyOnSelect: true, rightClickPaste: true },
  },
];

const sameOverrides = (a: Overrides, b: Overrides) => {
  const ka = Object.keys(a);
  return ka.length === Object.keys(b).length && ka.every((k) => Object.prototype.hasOwnProperty.call(b, k) && a[k] === b[k]);
};

/** The preset whose shortcuts match the current overrides, or null for a custom keymap. */
export function activePreset(overrides: Overrides): PresetId | null {
  return PRESETS.find((p) => sameOverrides(p.keybindings, overrides))?.id ?? null;
}

/** The settings patch that applies a preset (replaces all shortcut customisations). */
export function presetPatch(id: PresetId): Partial<Settings> {
  const p = PRESETS.find((x) => x.id === id)!;
  return { keybindings: { ...p.keybindings }, ...p.settings };
}
