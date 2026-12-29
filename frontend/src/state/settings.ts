import type { CursorSettings, FontSettings, Highlights, LayoutId, Settings, Snippet } from "../ipc/types";
import { isIconImage } from "../theme/customIcons";

// Defaults and normalisation for Settings (docs/ipc.md). Anything read from
// the backend goes through normalizeSettings, so a settings file written by an
// older version (no fonts, cursor or keybindings) still loads.

/** Every layout, in the order "next layout" goes through them. */
export const LAYOUT_IDS: LayoutId[] = ["classic", "editor", "native", "rail"];

export const DEFAULT_FONTS: FontSettings = {
  ui: null,
  terminal: null,
  uiSize: 13,
  terminalSize: 14,
  terminalLineHeight: 1.2,
  terminalLetterSpacing: 0,
  ligatures: false,
  boldIsBright: false,
};

export const DEFAULT_CURSOR: CursorSettings = { style: "bar", blink: true };

export const DEFAULT_HIGHLIGHTS: Highlights = {
  enabled: true,
  rules: [
    { words: ["error", "errors", "failed", "failure", "fatal", "denied"], color: "red" },
    { words: ["warning", "warnings", "warn", "deprecated"], color: "yellow" },
    { words: ["success", "succeeded", "passed"], color: "green" },
  ],
};

export const DEFAULT_SETTINGS: Settings = {
  layout: "classic",
  theme: "auto",
  autoDark: "classic-dark",
  autoLight: "classic-light",
  terminalTheme: null,
  fonts: DEFAULT_FONTS,
  cursor: DEFAULT_CURSOR,
  scrollback: 10000,
  copyOnSelect: false,
  rightClickPaste: false,
  keybindings: {},
  folderStyles: {},
  customIcons: {},
  highlights: DEFAULT_HIGHLIGHTS,
  snippets: [],
  restoreTabs: true,
  serverStats: true,
  sessionLogs: { enabled: false, keepDays: 14 },
  agentControl: { enabled: false, ask: true },
};

export const FONT_LIMITS = {
  uiSize: [11, 18],
  terminalSize: [8, 32],
  terminalLineHeight: [1, 2],
  terminalLetterSpacing: [-1, 4],
} as const;

const num = (v: unknown, [lo, hi]: readonly [number, number], dflt: number) =>
  typeof v === "number" && Number.isFinite(v) ? Math.min(hi, Math.max(lo, v)) : dflt;

export function normalizeFonts(raw: unknown): FontSettings {
  const f = (raw && typeof raw === "object" ? raw : {}) as Partial<Record<keyof FontSettings, unknown>>;
  const str = (v: unknown) => (typeof v === "string" && v.trim() ? v.trim() : null);
  return {
    ui: str(f.ui),
    terminal: str(f.terminal),
    uiSize: num(f.uiSize, FONT_LIMITS.uiSize, DEFAULT_FONTS.uiSize),
    terminalSize: num(f.terminalSize, FONT_LIMITS.terminalSize, DEFAULT_FONTS.terminalSize),
    terminalLineHeight: num(f.terminalLineHeight, FONT_LIMITS.terminalLineHeight, DEFAULT_FONTS.terminalLineHeight),
    terminalLetterSpacing: num(f.terminalLetterSpacing, FONT_LIMITS.terminalLetterSpacing, DEFAULT_FONTS.terminalLetterSpacing),
    ligatures: typeof f.ligatures === "boolean" ? f.ligatures : DEFAULT_FONTS.ligatures,
    boldIsBright: typeof f.boldIsBright === "boolean" ? f.boldIsBright : DEFAULT_FONTS.boldIsBright,
  };
}

function normalizeHighlights(raw: unknown): Highlights {
  const h = (raw && typeof raw === "object" ? raw : null) as Partial<Highlights> | null;
  if (!h || !Array.isArray(h.rules)) return DEFAULT_HIGHLIGHTS;
  return {
    enabled: h.enabled !== false,
    rules: h.rules.filter((r) => r && typeof r.color === "string" && Array.isArray(r.words)).map((r) => ({ color: r.color, words: r.words.filter((w) => typeof w === "string") })),
  };
}

const isSnippet = (x: unknown): x is Snippet => {
  const s = x as Partial<Snippet> | null;
  return !!s && typeof s.id === "string" && typeof s.title === "string" && typeof s.command === "string";
};

export function normalizeSettings(raw: Partial<Settings> | null | undefined): Settings {
  const r = (raw ?? {}) as Partial<Settings> & { fontSize?: unknown };
  const cursor = (r.cursor ?? {}) as Partial<CursorSettings>;
  const fonts = normalizeFonts(r.fonts ?? (typeof r.fontSize === "number" ? { terminalSize: r.fontSize } : undefined));
  const kb: Record<string, string | null> = {};
  if (r.keybindings && typeof r.keybindings === "object") {
    for (const [k, v] of Object.entries(r.keybindings)) if (typeof v === "string" || v === null) kb[k] = v;
  }
  return {
    layout: r.layout && LAYOUT_IDS.includes(r.layout) ? r.layout : DEFAULT_SETTINGS.layout,
    theme: typeof r.theme === "string" ? r.theme : DEFAULT_SETTINGS.theme,
    autoDark: typeof r.autoDark === "string" ? r.autoDark : DEFAULT_SETTINGS.autoDark,
    autoLight: typeof r.autoLight === "string" ? r.autoLight : DEFAULT_SETTINGS.autoLight,
    terminalTheme: typeof r.terminalTheme === "string" ? r.terminalTheme : null,
    fonts,
    cursor: {
      style: cursor.style === "block" || cursor.style === "underline" || cursor.style === "bar" ? cursor.style : DEFAULT_CURSOR.style,
      blink: typeof cursor.blink === "boolean" ? cursor.blink : DEFAULT_CURSOR.blink,
    },
    scrollback: typeof r.scrollback === "number" ? r.scrollback : DEFAULT_SETTINGS.scrollback,
    copyOnSelect: !!r.copyOnSelect,
    rightClickPaste: !!r.rightClickPaste,
    keybindings: kb,
    folderStyles: r.folderStyles && typeof r.folderStyles === "object" ? r.folderStyles : {},
    customIcons: Object.fromEntries(Object.entries(r.customIcons ?? {}).filter(([, i]) => isIconImage(i))),
    highlights: normalizeHighlights(r.highlights),
    snippets: Array.isArray(r.snippets) ? r.snippets.filter(isSnippet) : [],
    restoreTabs: r.restoreTabs !== false,
    serverStats: r.serverStats !== false,
    // Both stay off unless the file says on in so many words.
    sessionLogs: { enabled: r.sessionLogs?.enabled === true, keepDays: num(r.sessionLogs?.keepDays, [1, 365], 14) },
    agentControl: { enabled: r.agentControl?.enabled === true, ask: r.agentControl?.ask !== false },
  };
}
