import { openLocalShell } from "../state/actions";
import { commandDef, getCommands } from "../state/commands";
import { shellMenuItems } from "../state/localShells";
import { useApp } from "../state/store";
import type { MenuItem } from "./Menu";

/** Expands to one entry per local shell inside a `menuFrom` list. */
export const LOCAL_SHELLS_ITEM = "terminal.local.shells";

/** The local shells by name for a "new local terminal" dropdown (first = default). Call when the menu opens. */
export function localShellItems(): MenuItem[] {
  return shellMenuItems(useApp.getState().localShells, (id) => void openLocalShell(id));
}

/**
 * Builds menu items from command ids, with labels and shortcuts from the
 * command registry; commands not available right now are shown disabled.
 * Call it when the menu opens so labels and shortcuts are current.
 */
export function menuFrom(ids: (string | "separator")[]): MenuItem[] {
  const available = new Map(getCommands().map((c) => [c.id, c]));
  return ids.flatMap((id): MenuItem[] => {
    if (id === "separator") return ["separator"];
    if (id === LOCAL_SHELLS_ITEM) return localShellItems();
    const c = available.get(id);
    if (!c) return [{ label: commandDef(id)?.label ?? id, onSelect: () => undefined, disabled: true }];
    return [{ label: c.label, onSelect: c.run, shortcut: c.shortcut }];
  });
}
