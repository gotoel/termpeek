import { readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative, sep } from "node:path";
import { describe, expect, it } from "vitest";
import { normalizeSettings } from "../src/state/settings";
import { fontChoices, isValidFamily, monoFontFamily, uiFontFamily } from "../src/theme/fonts";

const SRC = join(__dirname, "..", "src");
function files(dir: string): string[] {
  return readdirSync(dir).flatMap((f) => {
    const p = join(dir, f);
    return statSync(p).isDirectory() ? files(p) : /\.(ts|tsx|css)$/.test(f) ? [p] : [];
  });
}
const all = files(SRC).map((p) => ({ rel: relative(SRC, p).split(sep).join("/"), text: readFileSync(p, "utf8") }));

describe("fonts come from one module", () => {
  it("no font-family is declared outside src/theme/fonts.ts", () => {
    const offenders: string[] = [];
    for (const f of all) {
      if (f.rel === "theme/fonts.ts") continue;
      f.text.split("\n").forEach((line, i) => {
        const where = `${f.rel}:${i + 1}: ${line.trim()}`;
        // CSS: font-family / font shorthand must use the custom properties.
        const css = /(?:^|[\s;{])(font-family|font)\s*:\s*([^;]+)/.exec(line);
        if (css && f.rel.endsWith(".css") && css[2]!.trim() !== "inherit" && !/var\(--(font|preview)-/.test(css[2]!)) offenders.push(where);
        // Defining the font variables anywhere else.
        if (/--font-(ui|mono)\s*:/.test(line)) offenders.push(where);
        // TS/TSX: fontFamily literals (inline styles, xterm options).
        if (/fontFamily\s*:\s*["'`]/.test(line)) offenders.push(where);
      });
    }
    expect(offenders).toEqual([]);
  });
});

describe("font settings", () => {
  it("validates family names", () => {
    for (const ok of ["Inter", "JetBrains Mono", "Atkinson Hyperlegible Mono", "Fira Code 2"]) expect(isValidFamily(ok), ok).toBe(true);
    for (const bad of ["", " Inter", "Inter ", '"Inter"', "a;b", "url(x)", "x".repeat(65), "Inter, serif", "-apple-system"]) expect(isValidFamily(bad), bad).toBe(false);
  });

  it("always ends with a generic fallback and ignores invalid names", () => {
    expect(monoFontFamily({ terminal: null })).toBe('"JetBrains Mono", monospace');
    expect(monoFontFamily({ terminal: "Fira Code" })).toBe('"Fira Code", "JetBrains Mono", monospace');
    expect(monoFontFamily({ terminal: "x; } body { color: red" })).toBe('"JetBrains Mono", monospace');
    expect(uiFontFamily({ ui: null }, "classic")).toBe('"Inter", sans-serif');
    expect(uiFontFamily({ ui: null }, "native")).toMatch(/^"Segoe UI Variable Text".*system-ui.*"Inter", sans-serif$/);
    expect(uiFontFamily({ ui: "Ubuntu" }, "editor")).toBe('"Ubuntu", "Inter", sans-serif');
  });

  it("lists bundled fonts first and only monospace ones for the terminal", () => {
    const list = fontChoices(
      [
        { family: "Ubuntu", monospace: false, bundled: false },
        { family: "Fira Code", monospace: true, bundled: false },
        { family: "bad;name", monospace: true, bundled: false },
        { family: "JetBrains Mono", monospace: true, bundled: false },
      ],
      true,
    );
    expect(list.map((f) => f.family)).toEqual(["JetBrains Mono", "Cascadia Code", "Atkinson Hyperlegible Mono", "Fira Code"]);
  });

  it("migrates and clamps stored settings", () => {
    const s = normalizeSettings({ fontSize: 16, layout: "native" } as never);
    expect(s.fonts.terminalSize).toBe(16);
    expect(s.fonts.uiSize).toBe(13);
    expect(s.cursor).toEqual({ style: "bar", blink: true });
    expect(s.keybindings).toEqual({});
    expect(normalizeSettings({ fonts: { uiSize: 40, terminalLineHeight: 0.2 } } as never).fonts).toMatchObject({ uiSize: 18, terminalLineHeight: 1 });
  });
});
