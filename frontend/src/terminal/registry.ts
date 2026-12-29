import { FitAddon } from "@xterm/addon-fit";
import { SearchAddon } from "@xterm/addon-search";
import { WebLinksAddon } from "@xterm/addon-web-links";
import { Terminal, type ITheme } from "@xterm/xterm";
import type { TerminalHost } from "../state/actions";
import { createHighlighter, type Highlighter, type HighlightStyle } from "./highlight";
import { HostPool } from "./hostPool";
import { enableWebgl } from "./renderer";

// Terminals live here, outside React. Each pane gets one persistent host
// element holding its xterm instance. React components only "attach" that
// element into their slot and "detach" it back to a hidden parking area, so
// layout switches and split changes never recreate a terminal or lose
// scrollback (docs/design.md, "Layouts and themes").

export type TerminalPrefs = {
  theme: ITheme;
  /** Validated CSS font-family list with a generic fallback (src/theme/fonts.ts). */
  fontFamily: string;
  /** The first family, used to wait for the font before measuring cells. */
  fontLoadName: string;
  fontSize: number;
  lineHeight: number;
  letterSpacing: number;
  boldIsBright: boolean;
  cursorStyle: "bar" | "block" | "underline";
  cursorBlink: boolean;
  scrollback: number;
  copyOnSelect: boolean;
  rightClickPaste: boolean;
  highlights: HighlightStyle[];
};

/** Resolves once the font is usable (or after a short timeout), so xterm measures the right cell size. */
async function fontReady(name: string, size: number): Promise<void> {
  if (typeof document === "undefined" || !document.fonts) return;
  await Promise.race([
    Promise.all([document.fonts.load(`${size}px "${name}"`), document.fonts.load(`700 ${size}px "${name}"`)]),
    new Promise((r) => setTimeout(r, 1500)),
  ]).catch(() => undefined);
}

type Entry = {
  term: Terminal;
  fit: FitAddon;
  search: SearchAddon;
  host: HTMLElement;
  ro: ResizeObserver | null;
  fitTimer: number | null;
  disposers: (() => void)[];
  /** focus() was asked for before the terminal was on screen; done on attach. */
  wantFocus?: boolean;
  highlighter: Highlighter;
};

export type RegistryCallbacks = {
  openLink(url: string): void;
  requestPaste(leafId: string, text: string): void;
  /** App shortcut handling for keys typed into a terminal; true = consumed, the shell never sees it. */
  handleKey(leafId: string, ev: KeyboardEvent): boolean;
};

const isHttpUrl = (u: string) => /^https?:\/\//i.test(u);

export function createRegistry(callbacks: RegistryCallbacks, initial: TerminalPrefs) {
  let prefs = initial;
  const pool = new HostPool<Entry>(() => {
    const host = document.createElement("div");
    host.className = "term-host";
    return host;
  });
  const entries = new Map<string, Entry>();

  function scheduleFit(e: Entry) {
    if (e.fitTimer !== null) window.clearTimeout(e.fitTimer);
    e.fitTimer = window.setTimeout(() => {
      e.fitTimer = null;
      if (!e.host.isConnected || e.host.clientWidth === 0 || e.host.clientHeight === 0) return;
      try {
        e.fit.fit();
      } catch {
        /* not measurable yet */
      }
    }, 40);
  }

  const host: TerminalHost & {
    attach(leafId: string, slot: HTMLElement): void;
    detach(leafId: string, slot: HTMLElement): void;
    setPrefs(p: TerminalPrefs): void;
    search(leafId: string, q: string, dir: "next" | "prev"): boolean;
    selection(leafId: string): string;
    /** Mock/debug only: the active buffer as text plus the cursor (for browser checks). */
    debugBuffer(leafId: string): { cols: number; rows: number; cursorX: number; cursorY: number; lines: string[] } | null;
    clearSearch(leafId: string): void;
    has(leafId: string): boolean;
    createdCount(): number;
  } = {
    create(leafId, h) {
      const existing = entries.get(leafId);
      if (existing) return { cols: existing.term.cols, rows: existing.term.rows };

      const term = new Terminal({
        fontFamily: prefs.fontFamily,
        fontSize: prefs.fontSize,
        lineHeight: prefs.lineHeight,
        letterSpacing: prefs.letterSpacing,
        drawBoldTextInBrightColors: prefs.boldIsBright,
        scrollback: prefs.scrollback,
        theme: prefs.theme,
        cursorStyle: prefs.cursorStyle,
        cursorBlink: prefs.cursorBlink,
        cursorWidth: 2,
        // Unfocused panes show a hollow, non-blinking outline (xterm only blinks the focused terminal).
        cursorInactiveStyle: "outline",
        allowProposedApi: true,
        // No window manipulation or report sequences that could echo
        // attacker-controlled data back as input (docs/security-requirements.md S10).
        windowOptions: {},
        // Bracketed paste stays honoured when the remote shell enables it.
        ignoreBracketedPasteMode: false,
        // OSC 8 hyperlinks: only http(s), only on Ctrl/Cmd+click (as in most terminals), and the
        // real target is shown on hover: a server can make link text say anything.
        linkHandler: {
          allowNonHttpProtocols: false,
          activate: (ev, uri) => openIfAllowed(ev, uri),
          hover: (_ev, uri) => showLinkTarget(uri),
          leave: () => showLinkTarget(null),
        },
      });
      const fit = new FitAddon();
      const search = new SearchAddon();
      term.loadAddon(fit);
      term.loadAddon(search);
      term.loadAddon(
        new WebLinksAddon((ev, uri) => openIfAllowed(ev, uri), {
          hover: (_ev, uri) => showLinkTarget(uri),
          leave: () => showLinkTarget(null),
        }),
      );

      const el = pool.acquire(leafId);
      function openIfAllowed(ev: MouseEvent, uri: string) {
        if (ev.button === 0 && (ev.ctrlKey || ev.metaKey) && isHttpUrl(uri)) callbacks.openLink(uri);
      }
      function showLinkTarget(uri: string | null) {
        el.title = uri ? `${uri}\nCtrl+click to open` : "";
      }
      term.open(el);
      enableWebgl(term);

      const disposers: (() => void)[] = [];
      // Bound app chords are taken here; every other key goes to the shell untouched.
      term.attachCustomKeyEventHandler((ev) => !callbacks.handleKey(leafId, ev));
      // OSC 52 (clipboard write) is swallowed: never touches the clipboard.
      const osc52 = term.parser.registerOscHandler(52, () => true);
      disposers.push(() => osc52.dispose());
      const d1 = term.onData((d) => h.onInput(d));
      const d2 = term.onResize(({ cols, rows }) => h.onResize(cols, rows));
      const d3 = term.onTitleChange((t) => h.onTitle(t));
      const d4 = term.onSelectionChange(() => {
        if (prefs.copyOnSelect && term.hasSelection()) void navigator.clipboard?.writeText(term.getSelection()).catch(() => undefined);
      });
      disposers.push(() => [d1, d2, d3, d4].forEach((d) => d.dispose()));

      // Paste goes through the app so multi-line text can be confirmed first.
      const onPaste = (ev: ClipboardEvent) => {
        const text = ev.clipboardData?.getData("text/plain") ?? "";
        ev.preventDefault();
        ev.stopImmediatePropagation();
        callbacks.requestPaste(leafId, text);
      };
      el.addEventListener("paste", onPaste, true);
      disposers.push(() => el.removeEventListener("paste", onPaste, true));

      const onContext = (ev: MouseEvent) => {
        if (!prefs.rightClickPaste) return;
        ev.preventDefault();
        void navigator.clipboard
          ?.readText()
          .then((t) => callbacks.requestPaste(leafId, t))
          .catch(() => undefined);
      };
      el.addEventListener("contextmenu", onContext);
      disposers.push(() => el.removeEventListener("contextmenu", onContext));

      const highlighter = createHighlighter(term, prefs.highlights);
      disposers.push(() => highlighter.dispose());

      const entry: Entry = { highlighter, term, fit, search, host: el, ro: null, fitTimer: null, disposers };
      entries.set(leafId, entry);
      pool.setValue(leafId, entry);
      try {
        fit.fit();
      } catch {
        /* parked; fitted on attach */
      }
      return { cols: term.cols, rows: term.rows };
    },

    attach(leafId, slot) {
      const e = entries.get(leafId);
      pool.attach(leafId, slot);
      if (!e) return;
      e.ro?.disconnect();
      e.ro = new ResizeObserver(() => scheduleFit(e));
      e.ro.observe(slot);
      scheduleFit(e);
      if (e.wantFocus) {
        e.wantFocus = false;
        requestAnimationFrame(() => e.term.focus());
      }
    },

    detach(leafId, slot) {
      const e = entries.get(leafId);
      if (e && pool.isIn(leafId, slot)) {
        e.ro?.disconnect();
        e.ro = null;
      }
      pool.detach(leafId, slot);
    },

    write(leafId, bytes) {
      entries.get(leafId)?.term.write(bytes);
    },
    writeText(leafId, text) {
      entries.get(leafId)?.term.write(text);
    },
    bracketedPaste(leafId) {
      return entries.get(leafId)?.term.modes.bracketedPasteMode ?? false;
    },
    paste(leafId, text) {
      // term.paste applies bracketed-paste wrapping when the remote asked for it.
      entries.get(leafId)?.term.paste(text);
    },
    focus(leafId) {
      const e = entries.get(leafId);
      if (!e) return;
      if (!e.host.isConnected || e.host.closest(".term-parking")) {
        e.wantFocus = true; // a new pane: take the keyboard once it is mounted
        return;
      }
      requestAnimationFrame(() => e.term.focus());
    },
    dispose(leafId) {
      const e = entries.get(leafId);
      if (!e) return;
      e.ro?.disconnect();
      if (e.fitTimer !== null) window.clearTimeout(e.fitTimer);
      e.disposers.forEach((d) => d());
      e.term.dispose();
      entries.delete(leafId);
      pool.release(leafId);
    },
    setPrefs(p) {
      const prev = prefs;
      prefs = p;
      for (const e of entries.values()) {
        const o = e.term.options;
        o.theme = p.theme;
        o.scrollback = p.scrollback;
        o.cursorStyle = p.cursorStyle;
        o.cursorBlink = p.cursorBlink;
        o.drawBoldTextInBrightColors = p.boldIsBright;
        e.highlighter.setRules(p.highlights);
      }
      const metrics = (x: TerminalPrefs) => [x.fontFamily, x.fontSize, x.lineHeight, x.letterSpacing].join("|");
      if (metrics(prev) === metrics(p)) return;
      // Wait for the font so xterm measures the new cell size, then refit every terminal.
      void fontReady(p.fontLoadName, p.fontSize).then(() => {
        if (prefs !== p) return; // superseded by a newer change
        for (const e of entries.values()) {
          const o = e.term.options;
          o.fontFamily = p.fontFamily;
          o.fontSize = p.fontSize;
          o.lineHeight = p.lineHeight;
          o.letterSpacing = p.letterSpacing;
          scheduleFit(e);
        }
      });
    },
    debugBuffer(leafId) {
      const e = entries.get(leafId);
      if (!e) return null;
      const b = e.term.buffer.active;
      const lines: string[] = [];
      for (let y = 0; y < b.length; y++) lines.push(b.getLine(y)?.translateToString(true) ?? "");
      return { cols: e.term.cols, rows: e.term.rows, cursorX: b.cursorX, cursorY: b.cursorY + b.baseY, lines };
    },
    selection(leafId) {
      return entries.get(leafId)?.term.getSelection() ?? "";
    },
    search(leafId, q, dir) {
      const e = entries.get(leafId);
      if (!e || !q) return false;
      const opts = { caseSensitive: false, incremental: dir === "next" };
      return dir === "next" ? e.search.findNext(q, opts) : e.search.findPrevious(q, opts);
    },
    clearSearch(leafId) {
      entries.get(leafId)?.search.clearDecorations();
    },
    has(leafId) {
      return entries.has(leafId);
    },
    createdCount() {
      return pool.createdCount;
    },
  };
  return host;
}

export type Registry = ReturnType<typeof createRegistry>;

let current: Registry | null = null;
export function setRegistry(r: Registry): void {
  current = r;
}
export function registry(): Registry {
  if (!current) throw new Error("Terminal registry not initialised");
  return current;
}
