import { DEMO_MODE } from "../../demoMode";
import type { FakeFs } from "./fakeFs";

// A scripted fake shell for the mock backend. It echoes input, keeps a line
// buffer and understands a handful of commands. The prompt shows a command
// counter: because the shell lives in the mock backend (not in a React
// component), the counter only keeps growing across layout switches and
// splits if the terminal was not recreated. That makes remounts visible.

const ESC = "\x1b";
const C = {
  reset: `${ESC}[0m`,
  green: `${ESC}[32m`,
  blue: `${ESC}[34m`,
  boldBlue: `${ESC}[1;34m`,
  cyan: `${ESC}[36m`,
  yellow: `${ESC}[33m`,
  red: `${ESC}[31m`,
  dim: `${ESC}[90m`,
  boldGreen: `${ESC}[1;32m`,
};

export type FakeShellOptions = {
  user: string;
  host: string;
  fs: FakeFs;
  shellNo: number;
  startDir?: string;
  /** Terminal width; the line editor needs it to redraw input that wraps. */
  cols?: number;
  /** Quiet time before redrawing after resizes (default 40 ms). */
  resizeSettleMs?: number;
  /** Time source; the mock passes a frozen clock in demo mode. */
  clock?: () => Date;
  write: (text: string) => void;
  onCwd?: (path: string) => void;
  onExit: () => void;
};

let shellCounter = 0;
export function nextShellNo(): number {
  shellCounter += 1;
  return shellCounter;
}

function fmtSize(n: number): string {
  return String(n).padStart(9, " ");
}

export class FakeShell {
  private line = "";
  private cwd: string;
  private commands = 0;
  private history: string[] = [];
  private histIdx = 0;
  private pasting = false;
  private escBuf = "";
  private readonly startedAt: Date;
  private exited = false;
  private cols: number;
  /** Width the current prompt line was drawn with (differs from `cols` only while a resize settles). */
  private drawnCols: number;
  private resizeTimer: ReturnType<typeof setTimeout> | null = null;
  private promptLen = 0;
  /** Control and Meta keys received, newest last (the `keys` command prints them). */
  private keyLog: string[] = [];
  private readonly now: () => Date;

  constructor(private o: FakeShellOptions) {
    this.cwd = o.startDir ?? o.fs.home;
    this.cols = Math.max(1, o.cols ?? 80);
    this.drawnCols = this.cols;
    this.now = o.clock ?? (() => new Date());
    this.startedAt = this.now();
  }

  /** Keys that never print, as received (for the shortcut pass-through check). */
  get receivedKeys(): readonly string[] {
    return this.keyLog;
  }

  private noteKey(name: string): void {
    this.keyLog.push(name);
    if (this.keyLog.length > 40) this.keyLog.shift();
  }

  /** Row of the cursor relative to the prompt's first row, for `p` cells of prompt plus input. */
  private rowOf(p: number): number {
    return Math.floor(p / this.cols);
  }

  /**
   * After output that ends exactly at the right margin the terminal is in its
   * "pending wrap" state with the cursor drawn over the last character. Like
   * readline, step onto the next row so the cursor sits after the text.
   */
  private fixMargin(): void {
    const p = this.promptLen + this.line.length;
    if (p > 0 && p % this.cols === 0) this.o.write(" \r");
  }

  /** Reprints prompt and input from the prompt's first row (after edits that remove text, or a resize). */
  private redraw(cursorCells: number): void {
    const up = this.rowOf(cursorCells);
    this.o.write("\r" + (up > 0 ? `${ESC}[${up}A` : "") + `${ESC}[J`);
    this.prompt();
    this.o.write(this.line);
    this.fixMargin();
  }

  /**
   * The pane was resized. xterm.js does not reflow the line holding the
   * cursor (its `reflowCursorLine` option is off, because real shells redraw
   * their own prompt on SIGWINCH). Without a redraw the prompt stays cut at
   * the new width with the cursor parked over a character. So, like readline:
   * wait for the burst of resize notices to settle (they arrive after the
   * terminal applied them, sometimes through transient widths), then go back
   * up the rows the prompt occupied at the width it was drawn with, clear, and
   * draw it again at the new width.
   */
  resize(cols: number): void {
    const next = Math.max(1, Math.floor(cols));
    if (this.exited) return;
    if (this.resizeTimer === null) this.drawnCols = this.cols;
    this.cols = next;
    if (this.resizeTimer !== null) clearTimeout(this.resizeTimer);
    this.resizeTimer = setTimeout(() => this.settleResize(), this.o.resizeSettleMs ?? 40);
  }

  /** Redraws prompt and input after a resize burst (exposed for tests through resizeSettleMs = 0). */
  settleResize(): void {
    if (this.resizeTimer !== null) clearTimeout(this.resizeTimer);
    this.resizeTimer = null;
    if (this.exited || this.drawnCols === this.cols) return;
    const p = this.promptLen + this.line.length;
    const up = Math.floor(p / this.drawnCols);
    this.drawnCols = this.cols;
    this.o.write("\r" + (up > 0 ? `${ESC}[${up}A` : "") + `${ESC}[J`);
    this.prompt();
    this.o.write(this.line);
    this.fixMargin();
  }

  start(): void {
    // Enable bracketed paste, like bash does.
    this.o.write(`${ESC}[?2004h`);
    // No wall-clock text: demo recordings must be identical run to run.
    if (DEMO_MODE) this.o.write("Last login: Fri Dec 18 08:47:10 2026 from 10.0.0.5\r\n");
    else this.o.write(`${C.dim}Mock shell #${this.o.shellNo} on ${this.o.host}. Type 'help'.${C.reset}\r\n`);
    this.o.onCwd?.(this.cwd);
    this.prompt();
  }

  private prompt(): void {
    const shown = this.cwd === this.o.fs.home ? "~" : this.cwd.startsWith(this.o.fs.home + "/") ? "~" + this.cwd.slice(this.o.fs.home.length) : this.cwd;
    const plain = `[${this.commands}] ${this.o.user}@${this.o.host}:${shown}$ `;
    this.promptLen = plain.length;
    this.o.write(`${C.dim}[${this.commands}]${C.reset} ${C.green}${this.o.user}@${this.o.host}${C.reset}:${C.blue}${shown}${C.reset}$ `);
    if (this.promptLen % this.cols === 0) this.o.write(" \r");
  }

  input(data: string): void {
    if (this.exited) return;
    let i = 0;
    while (i < data.length) {
      if (this.escBuf) {
        this.escBuf += data[i];
        i++;
        const second = this.escBuf[1];
        // ESC + key that is not CSI/SS3 is a Meta (Alt) key: Alt+B arrives as "\x1bb".
        if (this.escBuf.length === 2 && second !== "[" && second !== "O") {
          this.handleMeta(second!);
          this.escBuf = "";
          // eslint-disable-next-line no-control-regex
        } else if (/^\x1b\[[0-9;?]*[A-Za-z~]$/.test(this.escBuf) || /^\x1bO[A-Za-z]$/.test(this.escBuf) || this.escBuf.length > 12) {
          this.handleEscape(this.escBuf);
          this.escBuf = "";
        }
        continue;
      }
      const ch = data[i]!;
      i++;
      if (ch === ESC) {
        this.escBuf = ch;
        continue;
      }
      if (ch === "\r" || ch === "\n") {
        if (ch === "\n" && !this.pasting && data[i - 2] === "\r") continue;
        this.o.write("\r\n");
        this.run(this.line);
        this.line = "";
        if (this.exited) return;
      } else if (ch === "\x7f" || ch === "\b") {
        if (this.line.length > 0) {
          const before = this.promptLen + this.line.length;
          this.line = this.line.slice(0, -1);
          // A plain "\b \b" cannot step back across a wrapped row; redraw instead.
          if (this.rowOf(before) === this.rowOf(this.promptLen + this.line.length) && before % this.cols !== 0) this.o.write("\b \b");
          else this.redraw(before);
        }
      } else if (ch === "\x17") {
        // Ctrl+W: delete the previous word, like readline.
        this.noteKey("^W");
        const before = this.promptLen + this.line.length;
        this.line = this.line.replace(/\S*\s*$/, "");
        this.redraw(before);
      } else if (ch === "\x15") {
        this.noteKey("^U");
        const before = this.promptLen + this.line.length;
        this.line = "";
        this.redraw(before);
      } else if (ch === "\x03") {
        this.o.write("^C\r\n");
        this.line = "";
        this.prompt();
      } else if (ch === "\x0c") {
        this.o.write(`${ESC}[2J${ESC}[H`);
        this.prompt();
        this.o.write(this.line);
      } else if (ch === "\x04") {
        if (this.line === "") this.run("exit");
      } else if (ch >= " ") {
        this.line += ch;
        this.o.write(ch);
        this.fixMargin();
      } else {
        // Other control keys (Ctrl+K, Ctrl+R, Ctrl+A, ...) are recorded; the cursor is always at the end of the line here.
        this.noteKey("^" + String.fromCharCode(ch.charCodeAt(0) + 64));
      }
    }
  }

  private handleMeta(key: string): void {
    this.noteKey(key === "\x7f" ? "M-Backspace" : `M-${key}`);
  }

  private handleEscape(seq: string): void {
    if (seq === `${ESC}[200~`) this.pasting = true;
    else if (seq === `${ESC}[201~`) this.pasting = false;
    else if (seq === `${ESC}[A` || seq === `${ESC}[B`) {
      if (this.history.length === 0) return;
      this.histIdx = Math.max(0, Math.min(this.history.length, this.histIdx + (seq === `${ESC}[A` ? -1 : 1)));
      const before = this.promptLen + this.line.length;
      this.line = this.history[this.histIdx] ?? "";
      this.redraw(before);
    } else {
      // Modified arrows and the like: ESC[1;3D is Alt+Left, ESC[1;5C is Ctrl+Right.
      // eslint-disable-next-line no-control-regex
      const m = /^\x1b\[1;(\d)([ABCD])$/.exec(seq);
      const arrow = m ? { A: "Up", B: "Down", C: "Right", D: "Left" }[m[2] as "A"] : undefined;
      const mod = m ? ({ "3": "M-", "5": "C-", "7": "C-M-", "2": "S-" } as Record<string, string>)[m[1]!] : undefined;
      this.noteKey(arrow && mod ? `${mod}${arrow}` : seq.replace(ESC, "ESC"));
    }
  }

  private out(text: string): void {
    this.o.write(text.replace(/\r?\n/g, "\r\n"));
  }

  private run(raw: string): void {
    const cmdline = raw.trim();
    if (cmdline) {
      this.commands += 1;
      this.history.push(cmdline);
    }
    this.histIdx = this.history.length;
    const [cmd = "", ...args] = cmdline.split(/\s+/);
    const fs = this.o.fs;
    switch (cmd) {
      case "":
        break;
      case "help":
        this.out(
          "Commands: ls [-l] [path], cd [path], pwd, cat <file>, echo, whoami, hostname,\n" +
            "date, uptime, history, stats, keys, clear, exit.\n" +
            "Links like https://example.com/docs open in your browser only when clicked.\n",
        );
        break;
      case "pwd":
        this.out(this.cwd + "\n");
        break;
      case "whoami":
        this.out(this.o.user + "\n");
        break;
      case "hostname":
        this.out(this.o.host + "\n");
        break;
      case "date":
        this.out(this.now().toUTCString() + "\n");
        break;
      case "keys":
        this.out((this.keyLog.length ? `received: ${this.keyLog.join(" ")}` : "no control keys received") + "\n");
        break;
      case "echo":
        this.out(args.join(" ") + "\n");
        break;
      case "clear":
        this.o.write(`${ESC}[2J${ESC}[3J${ESC}[H`);
        break;
      case "uptime": {
        const now = this.now();
        const s = Math.floor((now.getTime() - this.startedAt.getTime()) / 1000);
        this.out(` ${now.toISOString().slice(11, 19)} up ${Math.floor(s / 60)} min ${s % 60} s, load average: 0.42, 0.38, 0.31\n`);
        break;
      }
      case "stats":
        this.out(`shell #${this.o.shellNo}: ${this.commands} commands\n`);
        break;
      case "history":
        this.history.forEach((h, n) => this.out(`${String(n + 1).padStart(5)}  ${h}\n`));
        break;
      case "cd": {
        const target = fs.resolve(this.cwd, args[0] ?? "~");
        if (!fs.isDir(target)) {
          this.out(`${C.red}cd: ${args[0] ?? "~"}: No such file or directory${C.reset}\n`);
          break;
        }
        this.cwd = target;
        this.o.onCwd?.(this.cwd);
        break;
      }
      case "ls":
      case "ll": {
        const long = cmd === "ll" || args.some((a) => a.startsWith("-") && a.includes("l"));
        const pathArg = args.find((a) => !a.startsWith("-"));
        const target = fs.resolve(this.cwd, pathArg ?? ".");
        try {
          const entries = fs.list(target).sort((a, b) => a.name.localeCompare(b.name));
          if (long) {
            this.out(`total ${entries.length * 4}\n`);
            for (const e of entries) {
              const perm = e.kind === "dir" ? "drwxr-xr-x" : e.kind === "symlink" ? "lrwxrwxrwx" : "-rw-r--r--";
              const name =
                e.kind === "dir"
                  ? `${C.boldBlue}${e.name}${C.reset}`
                  : e.kind === "symlink"
                    ? `${C.cyan}${e.name}${C.reset} -> ${e.linkTarget ?? ""}`
                    : e.name.endsWith(".sh")
                      ? `${C.boldGreen}${e.name}${C.reset}`
                      : e.name;
              this.out(`${perm} 1 ${this.o.user} ${this.o.user} ${fmtSize(e.size)} Dec 18 09:12 ${name}\n`);
            }
          } else {
            const names = entries
              .filter((e) => !e.name.startsWith("."))
              .map((e) => (e.kind === "dir" ? `${C.boldBlue}${e.name}${C.reset}` : e.kind === "symlink" ? `${C.cyan}${e.name}${C.reset}` : e.name));
            if (names.length) this.out(names.join("  ") + "\n");
          }
        } catch {
          this.out(`${C.red}ls: cannot access '${pathArg ?? "."}': No such file or directory${C.reset}\n`);
        }
        break;
      }
      case "cat": {
        if (!args[0]) break;
        const content = fs.read(fs.resolve(this.cwd, args[0]));
        if (content === undefined) this.out(`${C.red}cat: ${args[0]}: No such file${C.reset}\n`);
        else this.out(content.endsWith("\n") ? content : content + "\n");
        break;
      }
      case "exit":
      case "logout":
        this.out("logout\n");
        this.exited = true;
        this.o.onExit();
        return;
      default:
        this.out(`${cmd}: command not found\n`);
    }
    this.prompt();
  }
}
