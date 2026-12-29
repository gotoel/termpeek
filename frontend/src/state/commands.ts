import type { LayoutId } from "../ipc/types";
import { effectiveChords, type BindingDef } from "../keys/bindings";
import { displayChord } from "../keys/chord";
import { PLATFORM } from "../keys/platform";
import { THEMES } from "../theme/themes";
import * as A from "./actions";
import { insertSnippet } from "./snippets";
import { shellCommands } from "./localShells";
import { selectActiveTab, selectFocusedConn, selectFocusedLeaf, useApp, type AppState } from "./store";

// The single registry of app commands. The command palette, menus, tooltips,
// keyboard hints and the shortcut editor all read from here, and the key
// dispatcher (src/keys/dispatch.ts) runs commands by id.
//
// Default chords must be terminal-safe (src/keys/chord.ts isTerminalSafe):
// Ctrl+Shift+key, Ctrl+Alt+key, F-keys, Ctrl+Tab, or Cmd on macOS. A second,
// non-safe default (palette Ctrl+K) is allowed: such chords only fire when
// focus is outside terminals and text fields, so the shell keeps them.

export type Category = "General" | "Sessions" | "Tabs and panes" | "Terminal" | "View" | "Themes";
export const CATEGORIES: Category[] = ["General", "Sessions", "Tabs and panes", "Terminal", "View", "Themes"];

export type CommandDef = BindingDef & {
  label: string;
  category: Category;
  /** Only runs from a focused terminal (copy, paste). */
  terminalOnly?: boolean;
  /** Hidden from the palette and ignored by shortcuts when false. */
  available?: (s: AppState) => boolean;
  /** Context-dependent label for the palette and menus. */
  liveLabel?: (s: AppState) => string;
  run: () => void;
};

/** What the palette and menus show: an available command with its current label and chord. */
export type Command = { id: string; label: string; group: string; shortcut?: string; run: () => void };

const LAYOUTS: { id: LayoutId; name: string }[] = [
  { id: "classic", name: "Classic" },
  { id: "editor", name: "Editor" },
  { id: "native", name: "Native" },
  { id: "rail", name: "Rail" },
];

const hasLeaf = (s: AppState) => !!selectFocusedLeaf(s);
const hasTabs = (s: AppState) => s.tabs.length > 0;
const multiTabs = (s: AppState) => s.tabs.length > 1;

function defs(): CommandDef[] {
  const list: CommandDef[] = [
    // General
    { id: "view.palette", label: "Command palette", category: "General", defaults: ["Mod+Shift+P"], run: () => A.setPalette(!useApp.getState().paletteOpen) },
    { id: "view.settings", label: "Settings…", category: "General", defaults: ["Mod+,"], run: () => A.openDialog({ kind: "settings", section: "appearance" }) },
    { id: "view.fonts", label: "Settings: fonts…", category: "General", run: () => A.openDialog({ kind: "settings", section: "fonts" }) },
    { id: "view.terminalSettings", label: "Settings: terminal…", category: "General", run: () => A.openDialog({ kind: "settings", section: "terminal" }) },
    { id: "view.agents", label: "Settings: AI agents…", category: "General", run: () => A.openDialog({ kind: "settings", section: "agents" }) },
    { id: "view.keybindings", label: "Settings: keyboard shortcuts…", category: "General", run: () => A.openDialog({ kind: "settings", section: "keys" }) },

    // Sessions
    { id: "session.new", label: "New session…", category: "Sessions", run: () => A.openDialog({ kind: "sessionEditor", sessionId: null }) },
    { id: "session.quick", label: "Quick connect…", category: "Sessions", run: () => A.openDialog({ kind: "quickConnect" }) },
    { id: "session.openShared", label: "Open shared connections…", category: "Sessions", run: () => A.openDialog({ kind: "shareImport" }) },
    { id: "session.import", label: "Import sessions from MobaXterm…", category: "Sessions", run: () => A.openDialog({ kind: "import" }) },
    {
      id: "conn.disconnect",
      label: "Disconnect current session",
      category: "Sessions",
      available: (s) => selectFocusedConn(s)?.state === "connected",
      liveLabel: (s) => `Disconnect ${selectFocusedConn(s)?.label ?? ""}`,
      run: () => {
        const c = selectFocusedConn(useApp.getState());
        if (c) void A.disconnect(c.key);
      },
    },
    {
      id: "conn.reconnect",
      label: "Reconnect current session",
      category: "Sessions",
      available: (s) => {
        const c = selectFocusedConn(s);
        return !!c && c.state !== "connected" && c.state !== "connecting" && c.state !== "authenticating";
      },
      liveLabel: (s) => `Reconnect ${selectFocusedConn(s)?.label ?? ""}`,
      run: () => {
        const c = selectFocusedConn(useApp.getState());
        if (c) void A.reconnect(c.key);
      },
    },

    // Tabs and panes
    { id: "tab.new", label: "New tab", category: "Tabs and panes", run: () => A.openNewTab() },
    { id: "terminal.local", label: "New local terminal", category: "Tabs and panes", defaults: ["Ctrl+Shift+T"], macDefaults: ["Mod+T"], run: () => void A.openLocalShell() },
    { id: "tab.next", label: "Next tab", category: "Tabs and panes", defaults: ["Ctrl+Tab", "Ctrl+PageDown"], macDefaults: ["Ctrl+Tab", "Mod+Shift+]"], available: multiTabs, run: () => A.cycleTab(1) },
    { id: "tab.prev", label: "Previous tab", category: "Tabs and panes", defaults: ["Ctrl+Shift+Tab", "Ctrl+PageUp"], macDefaults: ["Ctrl+Shift+Tab", "Mod+Shift+["], available: multiTabs, run: () => A.cycleTab(-1) },
    { id: "tab.moveLeft", label: "Move tab left", category: "Tabs and panes", available: multiTabs, run: () => A.moveActiveTab(-1) },
    { id: "tab.moveRight", label: "Move tab right", category: "Tabs and panes", available: multiTabs, run: () => A.moveActiveTab(1) },
    { id: "tab.rename", label: "Rename tab", category: "Tabs and panes", available: hasTabs, run: () => A.setRenamingTab(useApp.getState().activeTabId) },
    { id: "tab.reopen", label: "Reopen closed tab", category: "Tabs and panes", available: (s) => s.closedTabs.length > 0, run: () => A.reopenClosedTab() },
    { id: "tab.close", label: "Close tab", category: "Tabs and panes", available: hasTabs, run: () => A.closeActiveTab() },
    { id: "pane.splitRight", label: "Split pane right", category: "Tabs and panes", macDefaults: ["Mod+D"], available: hasLeaf, run: () => A.splitFocused("row") },
    { id: "pane.splitDown", label: "Split pane down", category: "Tabs and panes", macDefaults: ["Mod+Shift+D"], available: hasLeaf, run: () => A.splitFocused("col") },
    { id: "pane.tile2v", label: "Tile: two panes side by side", category: "Tabs and panes", available: hasLeaf, run: () => A.tileActiveTab("2v") },
    { id: "pane.tile2h", label: "Tile: two panes stacked", category: "Tabs and panes", available: hasLeaf, run: () => A.tileActiveTab("2h") },
    { id: "pane.tile4", label: "Tile: four panes", category: "Tabs and panes", available: hasLeaf, run: () => A.tileActiveTab("4") },
    { id: "pane.close", label: "Close pane", category: "Tabs and panes", defaults: ["Ctrl+Shift+W"], macDefaults: ["Mod+W"], available: hasTabs, run: () => A.closeFocusedPane() },
    { id: "pane.focusLeft", label: "Focus pane on the left", category: "Tabs and panes", macDefaults: ["Mod+Alt+Left"], available: hasLeaf, run: () => A.moveFocus("left") },
    { id: "pane.focusRight", label: "Focus pane on the right", category: "Tabs and panes", macDefaults: ["Mod+Alt+Right"], available: hasLeaf, run: () => A.moveFocus("right") },
    { id: "pane.focusUp", label: "Focus pane above", category: "Tabs and panes", macDefaults: ["Mod+Alt+Up"], available: hasLeaf, run: () => A.moveFocus("up") },
    { id: "pane.focusDown", label: "Focus pane below", category: "Tabs and panes", macDefaults: ["Mod+Alt+Down"], available: hasLeaf, run: () => A.moveFocus("down") },
    {
      id: "pane.broadcast",
      label: "Type in all panes of this tab",
      category: "Tabs and panes",
      available: hasLeaf,
      liveLabel: (s) => (selectActiveTab(s)?.broadcast ? "Turn off typing in all panes" : "Type in all panes of this tab"),
      run: () => A.toggleBroadcast(),
    },

    // Terminal
    {
      id: "pane.find",
      label: "Find in terminal",
      category: "Terminal",
      defaults: ["Ctrl+Shift+F"],
      macDefaults: ["Mod+F"],
      available: hasLeaf,
      run: () => {
        const l = selectFocusedLeaf(useApp.getState());
        if (l) A.setFindOpen(l.id);
      },
    },
    { id: "terminal.copy", label: "Copy selection", category: "Terminal", defaults: ["Ctrl+Shift+C", "Ctrl+Insert"], macDefaults: ["Mod+C"], terminalOnly: true, available: hasLeaf, run: () => A.copyFromTerminal() },
    { id: "terminal.paste", label: "Paste", category: "Terminal", defaults: ["Ctrl+Shift+V", "Shift+Insert"], macDefaults: ["Mod+V"], terminalOnly: true, available: hasLeaf, run: () => A.pasteIntoTerminal() },
    {
      id: "terminal.shellIntegration",
      label: "Track this terminal's folder in the file browser",
      category: "Terminal",
      available: (s) => selectFocusedLeaf(s)?.kind === "ssh",
      run: () => {
        const l = selectFocusedLeaf(useApp.getState());
        if (l) void A.enableShellIntegration(l.id);
      },
    },

    {
      id: "terminal.snippets",
      label: "Snippets…",
      category: "Terminal",
      run: () => A.openDialog({ kind: "snippets" }),
    },

    // View
    { id: "layout.next", label: "Switch to the next layout", category: "View", run: () => A.cycleLayout() },
    { id: "view.fullscreen", label: "Toggle full screen", category: "View", defaults: ["F11"], macDefaults: ["Ctrl+Meta+F"], run: () => A.toggleFullscreen() },
    { id: "font.zoomIn", label: "Terminal font: larger", category: "View", defaults: ["Mod+="], run: () => A.zoomTerminalFont(1) },
    { id: "font.zoomOut", label: "Terminal font: smaller", category: "View", defaults: ["Mod+-"], run: () => A.zoomTerminalFont(-1) },
    { id: "font.zoomReset", label: "Terminal font: default size", category: "View", defaults: ["Mod+0"], run: () => A.zoomTerminalFont(0) },
  ];
  for (const l of LAYOUTS) list.push({ id: `layout.${l.id}`, label: `Layout: ${l.name}`, category: "View", run: () => void A.updateSettings({ layout: l.id }) });
  list.push({ id: "theme.auto", label: "Theme: Auto (follow system)", category: "Themes", run: () => void A.updateSettings({ theme: "auto" }) });
  for (const t of THEMES) list.push({ id: `theme.${t.id}`, label: `Theme: ${t.name}`, category: "Themes", run: () => void A.updateSettings({ theme: t.id }) });
  return list;
}

let cache: CommandDef[] | null = null;
/** Every command, available or not, in a stable order. */
export function allCommands(): CommandDef[] {
  return (cache ??= defs());
}

export const commandDef = (id: string) => allCommands().find((c) => c.id === id);

/** Effective chords of a command (canonical strings), from the current settings. */
export function chordsFor(id: string, overrides = useApp.getState().settings.keybindings): string[] {
  const d = commandDef(id);
  return d ? effectiveChords(d, overrides, PLATFORM) : [];
}

/** The display string of a command's first chord, or undefined if unbound. */
export function shortcutLabel(id: string, overrides = useApp.getState().settings.keybindings): string | undefined {
  const c = chordsFor(id, overrides)[0];
  return c ? displayChord(c, PLATFORM) : undefined;
}

export function getCommands(): Command[] {
  const s = useApp.getState();
  const fixed = allCommands()
    .filter((c) => !c.available || c.available(s))
    .map((c) => ({ id: c.id, label: c.liveLabel?.(s) ?? c.label, group: c.category, shortcut: shortcutLabel(c.id, s.settings.keybindings), run: c.run }));
  // One "Local terminal: <name>" per detected shell. They depend on the machine, so they are
  // not in the static registry (and have no shortcut or entry in the shortcut editor).
  const snippets = hasLeaf(s) ? s.settings.snippets.map((x) => ({ id: `snippet.${x.id}`, label: `Snippet: ${x.title}`, group: "Snippets", run: () => insertSnippet(x) })) : [];
  return [...fixed, ...snippets, ...shellCommands(s.localShells, (id) => void A.openLocalShell(id))];
}

export const commandById = (id: string) => getCommands().find((c) => c.id === id);

export function runCommand(id: string): boolean {
  const c = commandDef(id);
  if (!c || (c.available && !c.available(useApp.getState()))) return false;
  c.run();
  return true;
}
