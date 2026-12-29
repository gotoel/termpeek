import { allCommands, commandDef } from "../state/commands";
import { setPalette } from "../state/actions";
import { useApp } from "../state/store";
import { buildKeymap, type Overrides } from "./bindings";
import { chordFromEvent, formatChord, isTerminalSafe, type KeyLike } from "./chord";
import { PLATFORM } from "./platform";

// Turns key presses into commands. Two entry points:
//  - terminals: xterm's attachCustomKeyEventHandler calls handleKey(e, "terminal");
//    only terminal-safe chords are taken, everything else reaches the shell untouched;
//  - everything else: one window keydown listener calls handleKey(e, "app").

let keymapFor: Overrides | null = null;
let keymap = new Map<string, string>();
function currentKeymap(): Map<string, string> {
  const o = useApp.getState().settings.keybindings;
  if (o !== keymapFor) {
    keymap = buildKeymap(allCommands(), o, PLATFORM);
    keymapFor = o;
  }
  return keymap;
}

let suspended = 0;
/** Stops all shortcut handling (while the shortcut editor records a chord). Returns the undo. */
export function suspendShortcuts(): () => void {
  suspended++;
  let done = false;
  return () => {
    if (!done) suspended--;
    done = true;
  };
}

function isEditable(t: EventTarget | null): boolean {
  if (typeof HTMLElement === "undefined" || !(t instanceof HTMLElement)) return false;
  if (t.isContentEditable) return true;
  if (t instanceof HTMLTextAreaElement || t instanceof HTMLSelectElement) return true;
  if (t instanceof HTMLInputElement) return !["checkbox", "radio", "button", "submit", "range", "color"].includes(t.type);
  return false;
}

type KeyEventLike = KeyLike & { type: string; isComposing?: boolean; target: EventTarget | null; preventDefault(): void; stopPropagation(): void };

/** Which command a key press would run here, without running it. Exported for tests. */
export function resolveKey(e: KeyEventLike, where: "terminal" | "app"): string | null {
  if (suspended > 0 || e.type !== "keydown" || e.isComposing) return null;
  const chord = chordFromEvent(e);
  if (!chord) return null;
  const id = currentKeymap().get(formatChord(chord));
  if (!id) return null;
  const def = commandDef(id);
  if (!def) return null;
  const safe = isTerminalSafe(chord);
  if (where === "terminal") {
    if (!safe) return null; // the shell owns it
  } else {
    if (def.terminalOnly) return null;
    if (!safe && isEditable(e.target)) return null; // text fields keep Ctrl+A, Ctrl+K and so on
  }
  const s = useApp.getState();
  // Modal dialogs own the keyboard, except that the palette chord still toggles the palette.
  const modal = s.dialog || s.prompts.length > 0 || s.confirm || s.pasteConfirm;
  if (modal && id !== "view.palette") return null;
  if (def.available && !def.available(s)) return null;
  return id;
}

/** Runs the bound command, if any. Returns true when the key was consumed. */
export function handleKey(e: KeyEventLike, where: "terminal" | "app"): boolean {
  const id = resolveKey(e, where);
  if (!id) return false;
  e.preventDefault();
  e.stopPropagation();
  if (id !== "view.palette" && useApp.getState().paletteOpen) setPalette(false);
  commandDef(id)!.run();
  return true;
}

/** True if the event target is inside an xterm instance (whose own handler decides). */
export function inTerminal(t: EventTarget | null): boolean {
  return typeof Element !== "undefined" && t instanceof Element && !!t.closest(".xterm");
}
