import { describe, expect, it } from "vitest";
import { contrast } from "../src/theme/contrast";
import { THEMES, type UiTokens } from "../src/theme/themes";

// docs/design.md, "Layouts and themes": a theme that fails 4.5:1 does not ship. This runs in `npm test`.

const MIN = 4.5;
const SURFACES: (keyof UiTokens)[] = ["bgApp", "bgPanel", "bgRaised", "bgWell", "bgHover", "bgSelected"];
const TEXT_LEVELS: (keyof UiTokens)[] = ["text", "textMuted", "textDim"];
const STATUS_FG: (keyof UiTokens)[] = ["accentFg", "ok", "warn", "err", "envProd", "envStaging", "envDev"];

function failures(): string[] {
  const out: string[] = [];
  const check = (theme: string, what: string, fg: string, bg: string) => {
    const r = contrast(fg, bg);
    if (r < MIN) out.push(`${theme}: ${what} ${fg} on ${bg} = ${r.toFixed(2)}`);
  };
  for (const t of THEMES) {
    const u = t.ui;
    for (const s of SURFACES) for (const lvl of TEXT_LEVELS) check(t.id, `${lvl} on ${s}`, u[lvl], u[s]);
    for (const s of ["bgApp", "bgPanel", "bgRaised", "bgWell"] as const) for (const f of STATUS_FG) check(t.id, `${f} on ${s}`, u[f], u[s]);
    check(t.id, "accentText on accent", u.accentText, u.accent);
    check(t.id, "statusText on statusBg", u.statusText, u.statusBg);
    check(t.id, "broadcastText on broadcast", u.broadcastText, u.broadcast);
    check(t.id, "paneHeadText on paneHead", u.paneHeadText, u.paneHead);
    check(t.id, "paneHeadDim on paneHead", u.paneHeadDim, u.paneHead);
    const term = t.terminal;
    expect(term.ansi, `${t.id} has 16 ANSI colours`).toHaveLength(16);
    check(t.id, "terminal foreground", term.foreground, term.background);
    check(t.id, "terminal foreground on selection", term.foreground, term.selection);
    term.ansi.forEach((c, i) => check(t.id, `ANSI ${i}`, c, term.background));
    // Block cursor: the covered character is drawn in cursorAccent on the cursor colour.
    check(t.id, "cursorAccent on cursor", term.cursorAccent, term.cursor);
    // Bar and underline cursors must stand out from the background (non-text contrast, 3:1).
    if (contrast(term.cursor, term.background) < 3) out.push(`${t.id}: cursor ${term.cursor} on ${term.background} below 3:1`);
  }
  return out;
}

describe("theme contrast", () => {
  it("ships at least a dark and a light theme per layout plus extras", () => {
    const ids = THEMES.map((t) => t.id);
    for (const id of ["classic-dark", "classic-light", "editor-dark", "editor-light", "native-dark", "native-light"]) expect(ids).toContain(id);
    expect(THEMES.length).toBeGreaterThanOrEqual(8);
    expect(new Set(ids).size).toBe(ids.length);
  });

  it("every text level, status colour and ANSI colour reaches 4.5:1", () => {
    expect(failures()).toEqual([]);
  });
});
