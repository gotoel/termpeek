import type { ITheme } from "@xterm/xterm";
import type { Settings } from "../ipc/types";
import type { TerminalPrefs } from "../terminal/registry";
import { monoFontFamily, terminalFontName } from "./fonts";
import { TAG_COLOR_NAMES } from "./tags";
import { resolveTheme, tagHex, themeById, type TerminalColors, type Theme, type UiTokens } from "./themes";

const kebab = (s: string) => s.replace(/[A-Z]/g, (m) => "-" + m.toLowerCase());

export type ResolvedAppearance = { theme: Theme; terminal: TerminalColors };

export function resolveAppearance(settings: Settings, prefersDark: boolean): ResolvedAppearance {
  const theme = resolveTheme(settings.theme, settings.autoDark, settings.autoLight, prefersDark);
  const terminal = themeById(settings.terminalTheme)?.terminal ?? theme.terminal;
  return { theme, terminal };
}

/** Writes theme tokens as CSS custom properties on the root element. */
export function applyAppearance(root: HTMLElement, a: ResolvedAppearance): void {
  const s = root.style;
  for (const [k, v] of Object.entries(a.theme.ui) as [keyof UiTokens, string][]) s.setProperty(`--${kebab(k)}`, v);
  const t = a.terminal;
  s.setProperty("--term-bg", t.background);
  s.setProperty("--term-fg", t.foreground);
  s.setProperty("--term-cursor", t.cursor);
  s.setProperty("--term-selection", t.selection);
  for (const n of TAG_COLOR_NAMES) s.setProperty(`--tag-${n}`, tagHex(a.theme, n));
  t.ansi.forEach((c, i) => s.setProperty(`--ansi-${i}`, c));
  root.dataset.mode = a.theme.mode;
  root.dataset.theme = a.theme.id;
  root.style.colorScheme = a.theme.mode;
}

export function xtermTheme(t: TerminalColors): ITheme {
  const [black, red, green, yellow, blue, magenta, cyan, white, bBlack, bRed, bGreen, bYellow, bBlue, bMagenta, bCyan, bWhite] = t.ansi;
  return {
    background: t.background,
    foreground: t.foreground,
    cursor: t.cursor,
    cursorAccent: t.cursorAccent,
    selectionBackground: t.selection,
    black, red, green, yellow, blue, magenta, cyan, white,
    brightBlack: bBlack, brightRed: bRed, brightGreen: bGreen, brightYellow: bYellow,
    brightBlue: bBlue, brightMagenta: bMagenta, brightCyan: bCyan, brightWhite: bWhite,
  };
}

/** The terminal theme's own version of a colour, so highlights fit and stay readable. */
export const HIGHLIGHT_ANSI = { red: 9, yellow: 11, green: 10, cyan: 14, blue: 12, pink: 13 } as const;
const highlightColor = (name: string, t: TerminalColors) => t.ansi[Object.hasOwn(HIGHLIGHT_ANSI, name) ? HIGHLIGHT_ANSI[name as keyof typeof HIGHLIGHT_ANSI] : 11]!;

/** Everything the terminal registry needs from settings, in one place. */
export function terminalPrefs(settings: Settings, a: ResolvedAppearance): TerminalPrefs {
  const f = settings.fonts;
  return {
    theme: xtermTheme(a.terminal),
    fontFamily: monoFontFamily(f),
    fontLoadName: terminalFontName(f),
    fontSize: f.terminalSize,
    lineHeight: f.terminalLineHeight,
    letterSpacing: f.terminalLetterSpacing,
    boldIsBright: f.boldIsBright,
    cursorStyle: settings.cursor.style,
    cursorBlink: settings.cursor.blink,
    scrollback: settings.scrollback,
    copyOnSelect: settings.copyOnSelect,
    rightClickPaste: settings.rightClickPaste,
    highlights: settings.highlights.enabled ? settings.highlights.rules.map((r) => ({ words: r.words, color: highlightColor(r.color, a.terminal) })) : [],
  };
}
