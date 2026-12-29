import { describe, expect, it } from "vitest";
import { remoteFsSpec } from "../src/ipc/mock/data";
import { FakeFs } from "../src/ipc/mock/fakeFs";
import { FakeShell } from "../src/ipc/mock/fakeShell";

// A tiny terminal model with xterm.js cursor rules (auto-wrap with a pending
// wrap state at the right margin, BS clamps to the last column, CUU, ED,
// colours ignored). Enough to check where the mock shell leaves the cursor.
class Screen {
  rows: string[][] = [[]];
  x = 0;
  y = 0;
  constructor(public cols: number) {}
  private row(y: number) {
    while (this.rows.length <= y) this.rows.push([]);
    return this.rows[y]!;
  }
  write(s: string) {
    for (let i = 0; i < s.length; i++) {
      const ch = s[i]!;
      if (ch === "\x1b") {
        // eslint-disable-next-line no-control-regex
        const m = /^\x1b\[([0-9;?]*)([A-Za-z~])/.exec(s.slice(i));
        if (!m) continue;
        i += m[0].length - 1;
        const n = Number(m[1]) || 1;
        if (m[2] === "A") {
          this.y = Math.max(0, this.y - n);
          this.x = Math.min(this.x, this.cols - 1);
        } else if (m[2] === "J") {
          const r = this.row(this.y);
          r.length = Math.min(r.length, Math.min(this.x, this.cols));
          this.rows.length = this.y + 1;
        } else if (m[2] === "H") {
          this.x = 0;
          this.y = 0;
        }
      } else if (ch === "\r") this.x = 0;
      else if (ch === "\n") this.y++;
      else if (ch === "\b") {
        this.x = Math.min(this.x, this.cols - 1);
        if (this.x > 0) this.x--;
      } else if (ch >= " ") {
        if (this.x >= this.cols) {
          this.x = 0;
          this.y++;
        }
        this.row(this.y)[this.x] = ch;
        this.x++;
      }
    }
  }
  /** Where the cursor is drawn: in the pending-wrap state xterm draws it over the last cell. */
  get drawn() {
    return { x: Math.min(this.x, this.cols - 1), y: this.y, pending: this.x >= this.cols };
  }
  text(y: number) {
    return (this.rows[y] ?? []).map((c) => c ?? " ").join("");
  }
}

function setup(cols: number, startDir = "/srv/app/releases/current") {
  const screen = new Screen(cols);
  const fs = new FakeFs(remoteFsSpec("deploy"), "/home/deploy");
  const shell = new FakeShell({ user: "deploy", host: "app-prod-01", fs, shellNo: 1, startDir, cols, write: (t) => screen.write(t), onExit: () => undefined });
  shell.start();
  return { screen, shell };
}

/** Text of the prompt line(s) and where the cursor should be: right after the last character. */
function expectCursorAfterText(screen: Screen, expected: string) {
  const startRow = screen.rows.findIndex((r) => r.join("").startsWith("[0]"));
  const lines = screen.rows.slice(startRow).map((_, i) => screen.text(startRow + i));
  expect(lines.join("").trimEnd()).toBe(expected.trimEnd());
  const len = expected.length;
  const d = screen.drawn;
  expect(d.pending, "cursor must not be left over the last character").toBe(false);
  expect({ x: d.x, y: d.y - startRow }).toEqual({ x: len % screen.cols, y: Math.floor(len / screen.cols) });
}

describe("mock shell line editing in a narrow pane", () => {
  const prompt = "[0] deploy@app-prod-01:/srv/app/releases/current$ ";

  it("keeps the cursor after the prompt when the prompt wraps", () => {
    for (const cols of [20, 30, 41, 51, prompt.length]) {
      const { screen } = setup(cols);
      expectCursorAfterText(screen, prompt);
    }
  });

  it("echoes typed text across the margin and backspaces back over it", () => {
    for (const cols of [20, 30, 47]) {
      const { screen, shell } = setup(cols);
      let typed = "";
      for (const ch of "ls -l /var/log/app/production.log") {
        shell.input(ch);
        typed += ch;
        expectCursorAfterText(screen, prompt + typed);
      }
      for (let i = 0; i < 20; i++) {
        shell.input("\x7f");
        typed = typed.slice(0, -1);
        expectCursorAfterText(screen, prompt + typed);
      }
    }
  });

  it("redraws the prompt after a resize, as xterm leaves the cursor line unreflowed", () => {
    for (const [from, to] of [
      [80, 39],
      [80, 33],
      [39, 80],
      [30, 47],
    ] as const) {
      const { screen, shell } = setup(from);
      shell.input("cat REVISION\r");
      for (const ch of "ls -l") shell.input(ch);
      // xterm.js on resize: other lines reflow, the cursor line keeps its old rows, the cursor x is clamped.
      const narrow = new Screen(to);
      narrow.rows = screen.rows.map((r) => [...r]);
      narrow.y = screen.y;
      narrow.x = Math.min(screen.x, to - 1);
      const revisionRow = narrow.rows.findIndex((r) => r.join("").startsWith("9f3c2e1"));
      const keep = narrow.rows.slice(0, revisionRow + 1).map((r) => r.join(""));
      (shell as unknown as { o: { write: (t: string) => void } }).o.write = (t) => narrow.write(t);
      shell.resize(10); // a transient width on the way
      shell.resize(to);
      shell.settleResize();
      expect(narrow.rows.slice(0, revisionRow + 1).map((r) => r.join("")), `${from}->${to}`).toEqual(keep);
      const prompt1 = "[1] deploy@app-prod-01:/srv/app/releases/current$ ";
      const startRow = narrow.rows.findIndex((r) => r.join("").startsWith("[1]"));
      const text = prompt1 + "ls -l";
      expect(narrow.rows.slice(startRow).map((_, i) => narrow.text(startRow + i)).join(""), `${from}->${to}`).toBe(text);
      expect({ x: narrow.drawn.x, y: narrow.drawn.y - startRow }, `${from}->${to}`).toEqual({ x: text.length % to, y: Math.floor(text.length / to) });
      // and editing keeps working at the new width
      shell.input("\x7f\x7f\x7f");
      expect({ x: narrow.drawn.x, y: narrow.drawn.y - startRow }).toEqual({ x: (text.length - 3) % to, y: Math.floor((text.length - 3) / to) });
    }
  });

  it("passes control and Meta keys through and records them", () => {
    const { shell } = setup(80);
    shell.input("\x0b\x17\x12\x1bb\x1bf\x1b[1;3D\x1b[1;3C");
    expect(shell.receivedKeys).toEqual(["^K", "^W", "^R", "M-b", "M-f", "M-Left", "M-Right"]);
  });

  it("prints no wall-clock text in its banner", () => {
    const out: string[] = [];
    const fs = new FakeFs(remoteFsSpec("deploy"), "/home/deploy");
    new FakeShell({ user: "deploy", host: "h", fs, shellNo: 1, write: (t) => out.push(t), onExit: () => undefined }).start();
    expect(out.join("")).not.toMatch(/\d\d:\d\d/);
  });
});
