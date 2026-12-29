import type { IDecoration, IMarker, Terminal } from "@xterm/xterm";

// Colours chosen words in the visible part of a terminal. The output itself is
// not changed: xterm draws the colour as a decoration on top, so copying and
// searching see exactly what the server sent.
//
// Output is untrusted (docs/security-requirements.md S10): only plain words are matched, only on the
// rows on screen, and at most MAX_MARKS at once.

export type HighlightStyle = { words: string[]; color: string };
export type Match = { start: number; length: number; color: string };

const MAX_MARKS = 400;
const SCAN_DELAY_MS = 80;

const escape = (w: string) => w.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

export type Matcher = (line: string) => Match[];

/** Whole words in any case; "error" is not found in "terror" or "error_count". Earlier rules win. */
export function buildMatcher(rules: HighlightStyle[]): Matcher | null {
  const color = new Map<string, string>();
  for (const r of rules) for (const w of r.words) if (w.trim() && !color.has(w.trim().toLowerCase())) color.set(w.trim().toLowerCase(), r.color);
  if (color.size === 0) return null;
  // Longest first, so "access denied" beats "denied".
  const words = [...color.keys()].sort((a, b) => b.length - a.length);
  const re = new RegExp(`(?<![\\p{L}\\p{N}_])(?:${words.map(escape).join("|")})(?![\\p{L}\\p{N}_])`, "giu");
  return (line) => Array.from(line.matchAll(re), (m) => ({ start: m.index, length: m[0].length, color: color.get(m[0].toLowerCase())! })).filter((m) => m.color);
}

export type Highlighter = { setRules(rules: HighlightStyle[]): void; dispose(): void };

export function createHighlighter(term: Terminal, initial: HighlightStyle[]): Highlighter {
  let key = "";
  let match: Matcher | null = null;
  let timer: ReturnType<typeof setTimeout> | null = null;
  const marks = new Map<string, { marker: IMarker; deco: IDecoration; at: string }>();

  const clear = () => {
    for (const m of marks.values()) {
      m.deco.dispose();
      m.marker.dispose();
    }
    marks.clear();
  };

  const scan = () => {
    timer = null;
    const buf = term.buffer.active;
    // Full-screen programs (vim, htop) draw their own colours, and xterm has no markers there.
    if (!match || buf.type !== "normal") {
      clear();
      return;
    }
    const wanted = new Map<string, { line: number; m: Match }>();
    for (let y = buf.viewportY; y < Math.min(buf.length, buf.viewportY + term.rows) && wanted.size < MAX_MARKS; y++) {
      const row = buf.getLine(y);
      if (!row) continue;
      // `columns[i]` is the cell where character i starts (wide characters take two cells).
      const columns: number[] = [];
      let text = "";
      for (let x = 0; x < row.length; x++) {
        const cell = row.getCell(x);
        if (!cell || cell.getWidth() === 0) continue;
        const ch = cell.getChars() || " ";
        for (let i = 0; i < ch.length; i++) columns.push(x);
        text += ch;
      }
      for (const m of match(text)) {
        const start = columns[m.start]!;
        const end = columns[m.start + m.length - 1]! + 1;
        wanted.set(`${y}:${start}:${end - start}:${m.color}`, { line: y, m: { start, length: end - start, color: m.color } });
      }
    }
    // Keep what is still right, so a busy terminal does not flicker.
    for (const [k, mk] of marks) {
      const now = `${mk.marker.line}:${mk.at}`;
      if (mk.marker.isDisposed || now !== k || !wanted.has(now)) {
        marks.delete(k);
        if (!mk.marker.isDisposed && wanted.has(now) && !marks.has(now)) {
          marks.set(now, mk); // the scrollback was trimmed: same text, new line number
          continue;
        }
        mk.deco.dispose();
        mk.marker.dispose();
      }
    }
    const cursor = buf.baseY + buf.cursorY;
    for (const [k, w] of wanted) {
      if (marks.has(k)) continue;
      const marker = term.registerMarker(w.line - cursor);
      if (!marker) continue;
      const deco = term.registerDecoration({ marker, x: w.m.start, width: w.m.length, foregroundColor: w.m.color, layer: "top" });
      if (!deco) {
        marker.dispose();
        continue;
      }
      marks.set(k, { marker, deco, at: `${w.m.start}:${w.m.length}:${w.m.color}` });
    }
  };

  const schedule = () => {
    if (match) timer ??= setTimeout(scan, SCAN_DELAY_MS);
  };
  const subs = [
    term.onWriteParsed(schedule),
    term.onScroll(schedule),
    term.onResize(() => {
      clear(); // rows wrap differently now
      schedule();
    }),
    term.buffer.onBufferChange(schedule),
  ];

  const api: Highlighter = {
    setRules(rules) {
      const k = JSON.stringify(rules);
      if (k === key) return;
      key = k;
      match = buildMatcher(rules);
      clear();
      schedule();
    },
    dispose() {
      if (timer) clearTimeout(timer);
      subs.forEach((s) => s.dispose());
      clear();
    },
  };
  api.setRules(initial);
  return api;
}
