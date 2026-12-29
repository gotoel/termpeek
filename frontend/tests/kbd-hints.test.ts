import { readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative, sep } from "node:path";
import { describe, expect, it } from "vitest";

// Lint-style guard: every shortcut hint must come from the keybinding
// registry (src/state/commands.ts via src/ui/Kbd.tsx), so hints follow the
// user's rebinding. A chord spelled out anywhere else fails this test.

const SRC = join(__dirname, "..", "src");
function files(dir: string): string[] {
  return readdirSync(dir).flatMap((f) => {
    const p = join(dir, f);
    return statSync(p).isDirectory() ? files(p) : /\.(ts|tsx)$/.test(f) ? [p] : [];
  });
}
const all = files(SRC).map((p) => ({ rel: relative(SRC, p).split(sep).join("/"), text: readFileSync(p, "utf8") }));

// Where chords may be written: the chord module (parsing, examples), the registry (defaults) and the presets.
const CHORD_HOMES = new Set(["keys/chord.ts", "state/commands.ts", "keys/presets.ts"]);
const MOD = String.raw`(?:Ctrl|Control|Cmd|Command|Alt|Option|Shift|Meta|Super|Mod)`;
const CHORD = new RegExp(String.raw`\b${MOD}\s*[+ ]\s*(?:${MOD}\s*[+ ]\s*)*(?:[A-Z0-9]\b|F\d{1,2}\b|Tab|Enter|Esc|Escape|Space|Left|Right|Up|Down|Arrow\w+|[,./;'\[\]\\\x60=-])`);

describe("keyboard hints come from the registry", () => {
  it("only src/ui/Kbd.tsx renders <kbd>", () => {
    expect(all.filter((f) => f.rel !== "ui/Kbd.tsx" && /<kbd[\s>]/.test(f.text)).map((f) => f.rel)).toEqual([]);
  });

  it("no chord is hard-coded outside the chord module and the command registry", () => {
    const offenders: string[] = [];
    for (const f of all) {
      if (CHORD_HOMES.has(f.rel)) continue;
      f.text.split("\n").forEach((line, i) => {
        // Comments may talk about keys; code and markup may not spell them out.
        const code = /^\s*(\/\*|\*)/.test(line) ? "" : line.replace(/(^|\s)\/\/.*$/, "");
        if (CHORD.test(code)) offenders.push(`${f.rel}:${i + 1}: ${line.trim()}`);
      });
    }
    expect(offenders).toEqual([]);
  });

  it("the guard itself catches the usual spellings", () => {
    for (const s of ["<kbd>Ctrl K</kbd>", 'title="Ctrl+Shift+M"', 'shortcut: "Ctrl+K"', "Alt+Left", "Cmd+,", "Ctrl+Tab"]) expect(CHORD.test(s), s).toBe(true);
    for (const s of ["Shift the view", "Alt text", "Ctrl key"]) expect(CHORD.test(s), s).toBe(false);
  });
});
