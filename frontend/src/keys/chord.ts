// Chord strings: parsing, canonical formatting, display, and the rules that
// keep app shortcuts from stealing keys the shell needs.
//
// Canonical (stored) form, as in settings.keybindings (docs/ipc.md):
//   modifiers in the order Ctrl, Alt, Shift, Meta, then one key, joined by "+".
//   Keys: A-Z, 0-9, F1-F24, Tab Enter Escape Space Backspace Delete Insert Home
//   End PageUp PageDown Left Right Up Down, and the punctuation ` - = [ ] \ ; ' , . /
//   Examples: "Ctrl+Shift+D", "Ctrl+Alt+Left", "Meta+K", "F11".
// Default chords may use "Mod", which means Meta (Cmd) on macOS and Ctrl elsewhere;
// it is resolved before anything is stored or displayed.

export type Platform = "mac" | "other";
export type Chord = { ctrl: boolean; alt: boolean; shift: boolean; meta: boolean; key: string };

const NAMED = ["Tab", "Enter", "Escape", "Space", "Backspace", "Delete", "Insert", "Home", "End", "PageUp", "PageDown", "Left", "Right", "Up", "Down"];
const PUNCT = ["`", "-", "=", "[", "]", "\\", ";", "'", ",", ".", "/"];

const KEY_ALIASES: Record<string, string> = {
  esc: "Escape",
  return: "Enter",
  arrowleft: "Left",
  arrowright: "Right",
  arrowup: "Up",
  arrowdown: "Down",
  del: "Delete",
  ins: "Insert",
  pgup: "PageUp",
  pgdn: "PageDown",
  spacebar: "Space",
  comma: ",",
  period: ".",
  slash: "/",
  backslash: "\\",
  minus: "-",
  equal: "=",
  backquote: "`",
  semicolon: ";",
  quote: "'",
  bracketleft: "[",
  bracketright: "]",
};

const MOD_ALIASES: Record<string, keyof Omit<Chord, "key">> = {
  ctrl: "ctrl",
  control: "ctrl",
  alt: "alt",
  option: "alt",
  opt: "alt",
  shift: "shift",
  meta: "meta",
  cmd: "meta",
  command: "meta",
  super: "meta",
  win: "meta",
};

/** The canonical key name for a token, or null if it is not a bindable key. */
export function normalizeKey(token: string): string | null {
  const t = token.trim();
  if (t.length === 1) {
    if (/[a-z0-9]/i.test(t)) return t.toUpperCase();
    return PUNCT.includes(t) ? t : null;
  }
  const lower = t.toLowerCase();
  if (KEY_ALIASES[lower]) return KEY_ALIASES[lower];
  const f = /^f([1-9]|1[0-9]|2[0-4])$/.exec(lower);
  if (f) return `F${f[1]}`;
  return NAMED.find((n) => n.toLowerCase() === lower) ?? null;
}

/** Replaces the "Mod" token of a default chord with the platform's primary modifier. */
export function resolveMod(spec: string, platform: Platform): string {
  return spec
    .split("+")
    .map((p) => (p.trim().toLowerCase() === "mod" ? (platform === "mac" ? "Meta" : "Ctrl") : p))
    .join("+");
}

/** Parses a chord string (case and modifier order do not matter). Returns null if invalid. */
export function parseChord(s: string): Chord | null {
  if (typeof s !== "string" || s.length === 0 || s.length > 40) return null;
  // "Ctrl++" is not supported; "+" is spelled "=" with Shift.
  const parts = s.split("+").map((p) => p.trim());
  if (parts.some((p) => p === "")) return null;
  const c: Chord = { ctrl: false, alt: false, shift: false, meta: false, key: "" };
  for (let i = 0; i < parts.length; i++) {
    const p = parts[i]!;
    const mod = MOD_ALIASES[p.toLowerCase()];
    if (i < parts.length - 1) {
      if (!mod || c[mod]) return null;
      c[mod] = true;
    } else {
      if (mod) return null;
      const key = normalizeKey(p);
      if (!key) return null;
      c.key = key;
    }
  }
  return c;
}

export function formatChord(c: Chord): string {
  const out: string[] = [];
  if (c.ctrl) out.push("Ctrl");
  if (c.alt) out.push("Alt");
  if (c.shift) out.push("Shift");
  if (c.meta) out.push("Meta");
  out.push(c.key);
  return out.join("+");
}

/** Canonical form of a chord string, or null if it does not parse. */
export function normalizeChord(s: string): string | null {
  const c = parseChord(s);
  return c ? formatChord(c) : null;
}

const CODE_KEYS: Record<string, string> = {
  Backquote: "`",
  Minus: "-",
  Equal: "=",
  BracketLeft: "[",
  BracketRight: "]",
  Backslash: "\\",
  Semicolon: ";",
  Quote: "'",
  Comma: ",",
  Period: ".",
  Slash: "/",
  NumpadEnter: "Enter",
  ArrowLeft: "Left",
  ArrowRight: "Right",
  ArrowUp: "Up",
  ArrowDown: "Down",
};

export type KeyLike = Pick<KeyboardEvent, "key" | "code" | "ctrlKey" | "altKey" | "shiftKey" | "metaKey">;

/** The chord a keydown event represents, or null for a bare modifier or an unbindable key. */
export function chordFromEvent(e: KeyLike): Chord | null {
  if (["Control", "Shift", "Alt", "Meta", "AltGraph", "OS", "CapsLock", "Dead", "Unidentified", "Process"].includes(e.key)) return null;
  let key: string | null = null;
  // Letters by their meaning (layout aware); everything else by physical key,
  // so Shift+1 is "Shift+1" and not "!", and Option+B on macOS is "Alt+B".
  if (e.key.length === 1 && /[a-z]/i.test(e.key)) key = e.key.toUpperCase();
  else if (e.code) {
    const m = /^(?:Key([A-Z])|Digit([0-9])|Numpad([0-9]))$/.exec(e.code);
    if (m) key = m[1] ?? m[2] ?? m[3] ?? null;
    else key = CODE_KEYS[e.code] ?? normalizeKey(e.code);
  }
  if (!key) key = e.key === " " ? "Space" : normalizeKey(e.key);
  if (!key) return null;
  return { ctrl: e.ctrlKey, alt: e.altKey, shift: e.shiftKey, meta: e.metaKey, key };
}

export function eventChord(e: KeyLike): string | null {
  const c = chordFromEvent(e);
  return c ? formatChord(c) : null;
}

const KEY_DISPLAY: Record<string, string> = { Left: "←", Right: "→", Up: "↑", Down: "↓", Escape: "Esc", Delete: "Del", PageUp: "PgUp", PageDown: "PgDn" };

/** Human-readable chord for this platform: Cmd and Option on macOS. */
export function displayChord(s: string, platform: Platform): string {
  const c = parseChord(resolveMod(s, platform));
  if (!c) return s;
  const out: string[] = [];
  if (c.ctrl) out.push("Ctrl");
  if (c.alt) out.push(platform === "mac" ? "Option" : "Alt");
  if (c.shift) out.push("Shift");
  if (c.meta) out.push(platform === "mac" ? "Cmd" : "Super");
  out.push(KEY_DISPLAY[c.key] ?? c.key);
  return out.join("+");
}

const isFKey = (k: string) => /^F\d+$/.test(k);

/**
 * Chords every mainstream terminal takes despite the shell seeing them
 * (Windows Terminal, GNOME Terminal, WezTerm, PuTTY): clipboard on
 * Ctrl+Insert / Shift+Insert, tab switching on Ctrl+PgUp/PgDn, font zoom on
 * Ctrl+= / Ctrl+- / Ctrl+0, settings on Ctrl+, (Windows Terminal, Warp). Users expect them to work inside a terminal.
 */
const CONVENTIONAL = new Set(["Ctrl+Insert", "Shift+Insert", "Ctrl+PageUp", "Ctrl+PageDown", "Ctrl+=", "Ctrl+-", "Ctrl+0", "Ctrl+,"]);

/**
 * True if a chord may be taken by the app while a terminal has focus.
 * Allowed: Ctrl+Shift+key, Ctrl+Alt+key, F-keys, Ctrl+Tab style combinations,
 * Cmd/Super chords (never sent to the shell) and the conventional terminal
 * chords above. Everything else (plain Ctrl+letter, Alt+letter, Alt+arrows,
 * bare keys) belongs to the shell.
 */
export function isTerminalSafe(c: Chord | string): boolean {
  const ch = typeof c === "string" ? parseChord(c) : c;
  if (!ch) return false;
  if (isFKey(ch.key) || ch.meta) return true;
  if (ch.ctrl && (ch.shift || ch.alt)) return true;
  if (ch.ctrl && ch.key === "Tab") return true;
  return CONVENTIONAL.has(formatChord(ch));
}

/** Shell keys named in the shortcut editor's explanation. */
export const SHELL_KEY_EXAMPLES = ["Ctrl+K", "Alt+B"];

const CTRL_USES: Record<string, string> = {
  A: "start of line",
  B: "back one character",
  C: "interrupt (SIGINT)",
  D: "end of input / delete character",
  E: "end of line",
  F: "forward one character",
  G: "cancel",
  H: "backspace",
  I: "tab completion",
  J: "newline",
  K: "kill to end of line",
  L: "clear screen",
  M: "Enter",
  N: "next history entry",
  O: "run and fetch next history entry",
  P: "previous history entry",
  Q: "resume output",
  R: "reverse history search",
  S: "forward search / stop output",
  T: "transpose characters",
  U: "kill to start of line",
  V: "insert next key literally",
  W: "delete previous word",
  X: "prefix key (Ctrl+X Ctrl+E edits the command)",
  Y: "paste the killed text",
  Z: "suspend the program",
  "[": "Escape",
  "\\": "quit (SIGQUIT)",
  "]": "telnet escape",
  "/": "undo",
};
const ALT_USES: Record<string, string> = {
  B: "back one word",
  F: "forward one word",
  D: "delete next word",
  ".": "insert last argument",
  Backspace: "delete previous word",
  U: "uppercase word",
  L: "lowercase word",
  C: "capitalise word",
  T: "transpose words",
  Left: "move one word left",
  Right: "move one word right",
};

/**
 * What a focused terminal would lose if the app took this chord, or null if
 * the chord is terminal-safe. Used for the warning in the shortcut editor.
 */
export function terminalShadow(c: Chord | string): string | null {
  const ch = typeof c === "string" ? parseChord(c) : c;
  if (!ch || isTerminalSafe(ch)) return null;
  const arrows = ["Left", "Right", "Up", "Down"];
  if (ch.ctrl && !ch.alt) return CTRL_USES[ch.key] ? `${CTRL_USES[ch.key]} in shells` : "a control key used by shells and full-screen programs";
  if (ch.alt && !ch.ctrl) {
    if (ALT_USES[ch.key]) return `${ALT_USES[ch.key]} in shells`;
    if (arrows.includes(ch.key)) return "word movement in shells and pane switching in tmux";
    return "a Meta key used by readline, Emacs and other terminal programs";
  }
  return "typed into the terminal";
}
