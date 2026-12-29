import type { LocalShell } from "../ipc/types";

// Pure helpers for the local shell picker: one palette command and one menu
// entry per detected shell. The plain "New local terminal" command (and
// Ctrl+Shift+T) keeps opening the default, first shell.

export const SHELL_COMMAND_PREFIX = "terminal.local.";

export const shellCommandId = (shellId: string) => `${SHELL_COMMAND_PREFIX}${shellId}`;

export type ShellCommand = { id: string; label: string; group: string; run: () => void };

/** Palette commands, one per shell, in the backend's order (default shell first). Unbound by design. */
export function shellCommands(shells: LocalShell[], open: (shellId: string) => void): ShellCommand[] {
  return shells.map((sh) => ({
    id: shellCommandId(sh.id),
    label: `Local terminal: ${sh.name}`,
    group: "Tabs and panes",
    run: () => open(sh.id),
  }));
}

export type ShellMenuEntry = { label: string; onSelect: () => void; disabled?: boolean } | "separator";

/** Dropdown entries for the "new local terminal" split buttons: the shells by name, the default marked. */
export function shellMenuItems(shells: LocalShell[], open: (shellId: string) => void): ShellMenuEntry[] {
  if (shells.length === 0) return [{ label: "No local shell found", onSelect: () => undefined, disabled: true }];
  return shells.map((sh, i) => ({ label: i === 0 ? `${sh.name} (default)` : sh.name, onSelect: () => open(sh.id) }));
}
