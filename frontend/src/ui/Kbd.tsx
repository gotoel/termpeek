import { useCallback } from "react";
import { displayChord } from "../keys/chord";
import { PLATFORM } from "../keys/platform";
import { shortcutLabel } from "../state/commands";
import { useApp } from "../state/store";

// The only place that renders <kbd>. Hints come from the keybinding registry,
// so they follow the user's rebinding; tests/kbd-hints.test.ts fails on any
// hard-coded chord elsewhere.

/** Display string of a command's current shortcut, re-rendering when bindings change. */
export function useShortcut(commandId: string): string | undefined {
  const overrides = useApp((s) => s.settings.keybindings);
  return shortcutLabel(commandId, overrides);
}

/** Returns a function that appends the current shortcut to a tooltip: "Split right (Ctrl+Shift+D)". */
export function useShortcutTitle(): (label: string, commandId: string) => string {
  const overrides = useApp((s) => s.settings.keybindings);
  return useCallback(
    (label: string, commandId: string) => {
      const k = shortcutLabel(commandId, overrides);
      return k ? `${label} (${k})` : label;
    },
    [overrides],
  );
}

type Props = { className?: string } & ({ command: string; chord?: never } | { chord: string; command?: never });

/**
 * A keyboard hint. `command` shows that command's current shortcut (nothing if
 * unbound); `chord` is for fixed keys that are not app commands, such as Escape
 * closing a dialog.
 */
export function Kbd({ command, chord, className }: Props) {
  const overrides = useApp((s) => s.settings.keybindings);
  const text = command ? shortcutLabel(command, overrides) : displayChord(chord!, PLATFORM);
  if (!text) return null;
  return <kbd className={className}>{text}</kbd>;
}

/** Several chords as separate keycaps (shortcut editor rows). */
export function KbdList({ chords }: { chords: string[] }) {
  return (
    <>
      {chords.map((c) => (
        <kbd key={c}>{displayChord(c, PLATFORM)}</kbd>
      ))}
    </>
  );
}

/** A keycap for a shortcut string already resolved from the registry (menus pass `shortcutLabel`). */
export function KeyHint({ text }: { text: string }) {
  return <kbd>{text}</kbd>;
}
