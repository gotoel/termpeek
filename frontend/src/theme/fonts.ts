import type { FontInfo, FontSettings, LayoutId } from "../ipc/types";

// The one module that turns font settings into CSS. It sets custom properties
// on the root element; every stylesheet uses var(--font-ui), var(--font-mono),
// var(--font-size-ui) and var(--ui-scale) and never names a family itself
// (tests/fonts.test.ts enforces this).
//
// Fonts are bundled files (@fontsource packages imported in main.tsx) or
// installed system families by name. Nothing is loaded from a URL or a path.

/** Families shipped with the app, listed first in the pickers. */
export const BUNDLED_FONTS: FontInfo[] = [
  { family: "Inter", monospace: false, bundled: true },
  { family: "JetBrains Mono", monospace: true, bundled: true },
  { family: "Cascadia Code", monospace: true, bundled: true },
  { family: "Atkinson Hyperlegible Mono", monospace: true, bundled: true },
];

export const DEFAULT_TERMINAL_FONT = "JetBrains Mono";

/** Letters, digits, spaces and hyphens, 1-64 characters, not starting with a space or hyphen. */
export function isValidFamily(name: unknown): name is string {
  return typeof name === "string" && /^[A-Za-z0-9][A-Za-z0-9 -]{0,63}$/.test(name) && !/\s$/.test(name);
}

const quote = (f: string) => `"${f}"`;

// Default stacks. Native follows the operating system's UI face: Segoe UI
// Variable on Windows, San Francisco through system-ui on macOS, then Inter.
const UI_DEFAULT: Record<LayoutId, string[]> = {
  classic: ["Inter"],
  editor: ["Inter"],
  rail: ["Inter"],
  native: ["Segoe UI Variable Text", "Segoe UI Variable", "Segoe UI", "system-ui", "-apple-system", "Inter"],
};
const GENERIC = new Set(["system-ui", "-apple-system", "sans-serif", "monospace", "ui-monospace"]);

function stack(families: string[], generic: "sans-serif" | "monospace"): string {
  return [...families.map((f) => (GENERIC.has(f) ? f : quote(f))), generic].join(", ");
}

/** CSS font-family for interface text. An invalid name falls back to the layout default. */
export function uiFontFamily(fonts: Pick<FontSettings, "ui">, layout: LayoutId): string {
  if (isValidFamily(fonts.ui)) return stack([fonts.ui, ...UI_DEFAULT[layout].filter((f) => f !== fonts.ui)], "sans-serif");
  return stack(UI_DEFAULT[layout], "sans-serif");
}

/** The family name the terminal uses (validated), for font loading and display. */
export function terminalFontName(fonts: Pick<FontSettings, "terminal">): string {
  return isValidFamily(fonts.terminal) ? fonts.terminal : DEFAULT_TERMINAL_FONT;
}

/** CSS font-family for terminals and for paths, hostnames and ports in the interface. */
export function monoFontFamily(fonts: Pick<FontSettings, "terminal">): string {
  const name = terminalFontName(fonts);
  return stack(name === DEFAULT_TERMINAL_FONT ? [name] : [name, DEFAULT_TERMINAL_FONT], "monospace");
}

/** Writes the font custom properties on the root element. */
export function applyFonts(root: HTMLElement, fonts: FontSettings, layout: LayoutId): void {
  const s = root.style;
  s.setProperty("--font-ui", uiFontFamily(fonts, layout));
  s.setProperty("--font-mono", monoFontFamily(fonts));
  s.setProperty("--font-size-ui", `${fonts.uiSize}px`);
  // Unitless factor; stylesheets size secondary text and chrome as calc(Npx * var(--ui-scale)).
  s.setProperty("--ui-scale", String(Math.round((fonts.uiSize / 13) * 1000) / 1000));
}

/** Custom properties for a live preview element (the settings dialog), same validation as applyFonts. */
export function previewVars(kind: "ui" | "mono", family: string | null, layout: LayoutId, sizePx: number, extra: Record<string, string> = {}): Record<string, string> {
  const fam = kind === "ui" ? uiFontFamily({ ui: family }, layout) : monoFontFamily({ terminal: family });
  return { "--preview-font": fam, "--preview-size": `${sizePx}px`, ...extra };
}

/** Bundled fonts first, then valid installed families not already listed, de-duplicated. */
export function fontChoices(installed: FontInfo[], monospaceOnly: boolean): FontInfo[] {
  const seen = new Set<string>();
  const out: FontInfo[] = [];
  for (const f of [...BUNDLED_FONTS, ...installed]) {
    if (!isValidFamily(f.family) || seen.has(f.family.toLowerCase())) continue;
    if (monospaceOnly && !f.monospace) continue;
    seen.add(f.family.toLowerCase());
    out.push({ ...f, bundled: BUNDLED_FONTS.some((b) => b.family === f.family) });
  }
  return out;
}
