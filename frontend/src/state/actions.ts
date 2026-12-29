import { backend as defaultBackend, type Backend } from "../ipc";
import { errorMessage, type ConnEvent, type PromptReply, type Session, type Settings, type ShellKind, type TransferChoice, type X11State, type HostStats } from "../ipc/types";
import { DEFAULT_FONTS, FONT_LIMITS, normalizeSettings, LAYOUT_IDS } from "./settings";
import { moveStyles } from "../theme/tags";
import { displayNow } from "../demoMode";
import { leaf, leafIds, neighbor, removeLeaf, setRatio, splitLeaf, type Direction } from "./paneTree";
import { cloneTree, snapshotTab, type TabSnapshot } from "./tabSnapshots";
import { initialState, type ConfirmRequest, selectActiveTab, selectFilesPath, selectFocusedLeaf, useApp, type ConnRecord, type LeafInfo, type LogEntry, type Tab } from "./store";

// All feature logic that talks to the backend lives here. Panels call these
// functions; layouts only arrange panels.

/** Where terminal bytes go. Implemented by src/terminal/registry.ts with xterm.js; tests use a fake. */
export interface TerminalHost {
  create(
    leafId: string,
    handlers: { onInput(data: string): void; onResize(cols: number, rows: number): void; onTitle(title: string): void },
  ): { cols: number; rows: number };
  write(leafId: string, bytes: Uint8Array): void;
  writeText(leafId: string, text: string): void;
  paste(leafId: string, text: string): void;
  dispose(leafId: string): void;
  focus(leafId: string): void;
  /** Selected text of a terminal, "" if none. */
  selection?(leafId: string): string;
  /** Whether the remote side turned on bracketed paste (pasted text is then not run line by line). */
  bracketedPaste?(leafId: string): boolean;
}

const nullHost: TerminalHost = {
  create: () => ({ cols: 80, rows: 24 }),
  write: () => undefined,
  writeText: () => undefined,
  paste: () => undefined,
  dispose: () => undefined,
  focus: () => undefined,
};

let be: Backend = defaultBackend;
let term: TerminalHost = nullHost;

/** The configured backend, for feature modules that live outside this file (state/remoteEdit.ts). */
export function currentBackend(): Backend {
  return be;
}

export function configure(opts: { backend?: Backend; terminalHost?: TerminalHost }): void {
  if (opts.backend) be = opts.backend;
  if (opts.terminalHost) term = opts.terminalHost;
}

export function resetForTests(): void {
  earlyCwd.clear();
  confirmQueue = [];
  useApp.setState(initialState(), true);
}

const earlyCwd = new Map<string, { path: string; reachable: boolean }>();

let seq = 0;
const uid = (p: string) => `${p}${++seq}`;
const enc = new TextEncoder();
const get = useApp.getState;
const set = useApp.setState;

// ---- small helpers --------------------------------------------------------

/** Terminal titles are server-controlled: strip control characters and bound the length; rendered as text only. */
export function cleanTitle(t: string): string {
  // eslint-disable-next-line no-control-regex
  return visibleText(t.replace(/[\x00-\x1f\x7f-\x9f]/g, "")).trim().slice(0, 200);
}

/**
 * Display form of untrusted names (remote files, titles, imported sessions): bidirectional
 * overrides and invisible characters become a visible U+FFFD, so "invoice<RLO>fdp.exe" cannot
 * pose as "invoiceexe.pdf". Use only for display; operations keep the real name.
 */
export function visibleText(s: string): string {
  return s.replace(/[\u200b-\u200f\u202a-\u202e\u2066-\u2069\ufeff]/g, "\ufffd");
}

export function log(text: string, level: LogEntry["level"] = "info"): void {
  set((s) => ({ log: [...s.log.slice(-499), { ts: displayNow(), level, text }] }));
}

export function toast(text: string, level: "info" | "error" = "info"): void {
  set({ toast: { text, level } });
  setTimeout(() => {
    if (get().toast?.text === text) set({ toast: null });
  }, 4000);
}

function patchConn(key: string, patch: Partial<ConnRecord>): void {
  set((s) => {
    const c = s.connections[key];
    return c ? { connections: { ...s.connections, [key]: { ...c, ...patch } } } : {};
  });
}

function patchLeaf(id: string, patch: Partial<LeafInfo>): void {
  set((s) => {
    const l = s.leaves[id];
    return l ? { leaves: { ...s.leaves, [id]: { ...l, ...patch } } } : {};
  });
}

function patchTab(id: string, fn: (t: Tab) => Tab): void {
  set((s) => ({ tabs: s.tabs.map((t) => (t.id === id ? fn(t) : t)) }));
}

/** Questions waiting for the open one; an agent or a link can ask at any time. */
let confirmQueue: ConfirmRequest[] = [];
let confirmSeq = 0;

/** `signal` withdraws the question, which then counts as a no. */
export function confirm(title: string, message: string, confirmLabel = "OK", danger = false, signal?: AbortSignal): Promise<boolean> {
  return new Promise((resolve) => {
    if (signal?.aborted) return resolve(false);
    let answered = false;
    const request: ConfirmRequest = {
      id: ++confirmSeq,
      queued: get().confirm !== null,
      title,
      message,
      confirmLabel,
      danger,
      resolve: (ok) => {
        if (answered) return;
        answered = true;
        if (get().confirm === request) set({ confirm: confirmQueue.shift() ?? null });
        else confirmQueue = confirmQueue.filter((r) => r !== request);
        resolve(ok);
      },
    };
    signal?.addEventListener("abort", () => request.resolve(false), { once: true });
    if (request.queued) confirmQueue.push(request);
    else set({ confirm: request });
  });
}

// ---- startup, settings, sessions ----------------------------------------

export async function init(): Promise<void> {
  set({ backendKind: be.kind });
  try {
    const [settings, sessions, localShells] = await Promise.all([be.settingsGet(), be.sessionsList(), be.localShellList().catch(() => [])]);
    set({ settings: normalizeSettings(settings), sessions, localShells, ready: true });
    log(be.kind === "mock" ? "Running with the in-browser mock backend." : "Backend ready.");
  } catch (e) {
    set({ ready: true });
    log(`Could not load settings: ${errorMessage(e)}`, "error");
  }
}

export async function listFonts() {
  return be.fontsList();
}

export async function updateSettings(patch: Partial<Settings>): Promise<void> {
  const next = { ...get().settings, ...patch };
  set({ settings: next });
  try {
    await be.settingsSet(next);
  } catch (e) {
    toast(`Settings not saved: ${errorMessage(e)}`, "error");
  }
}

export async function refreshSessions(): Promise<void> {
  set({ sessions: await be.sessionsList() });
}

export async function saveSession(s: Session): Promise<Session> {
  const saved = await be.sessionSave(s);
  await refreshSessions();
  return saved;
}

export async function deleteSession(id: string): Promise<void> {
  const s = get().sessions.find((x) => x.id === id);
  if (!s) return;
  if (!(await confirm("Delete session", `Delete the saved session "${s.name}"? Open connections stay open.`, "Delete", true))) return;
  await be.sessionDelete(id);
  await refreshSessions();
}

/** A copy next to the original. The saved secret belongs to the original, so the copy asks for its own. */
export async function duplicateSession(id: string): Promise<void> {
  const s = get().sessions.find((x) => x.id === id);
  if (!s) return;
  const auth = { ...s.auth };
  if ("credentialId" in auth) delete auth.credentialId;
  try {
    const saved = await saveSession({ ...structuredClone(s), id: "", name: `${s.name} (copy)`, auth, forwards: s.forwards.map((f) => ({ ...f, id: "" })) });
    selectSession(saved.id);
  } catch (e) {
    toast(errorMessage(e), "error");
  }
}

export async function renameFolder(from: string, to: string): Promise<void> {
  try {
    await be.folderRename(from, to);
    const styles = get().settings.folderStyles;
    if (Object.keys(styles).some((p) => p === from || p.startsWith(`${from}/`))) await updateSettings({ folderStyles: moveStyles(styles, from, to) });
    await refreshSessions();
  } catch (e) {
    toast(errorMessage(e), "error");
  }
}

export function copyText(text: string, done: string): void {
  void navigator.clipboard
    ?.writeText(text)
    .then(() => toast(done))
    .catch(() => toast("Could not copy to the clipboard.", "error"));
}

export function setContextMenu(m: ReturnType<typeof get>["contextMenu"]): void {
  set({ contextMenu: m });
}

export function selectSession(id: string | null): void {
  set({ selectedSessionId: id });
}

export function openDialog(d: AppStateDialog): void {
  set({ dialog: d, paletteOpen: false });
}
type AppStateDialog = NonNullable<ReturnType<typeof get>["dialog"]>;

export function closeDialog(): void {
  set({ dialog: null });
}

export function setPalette(open: boolean): void {
  set({ paletteOpen: open });
}

// ---- connections ------------------------------------------------------------

function authLabel(s: Session): string {
  switch (s.auth.kind) {
    case "agent":
      return "Key via agent";
    case "key":
      return `Key file ${s.auth.keyPath.split(/[\\/]/).pop() ?? ""}`;
    case "password":
      return "Password";
    case "interactive":
      return "Keyboard-interactive";
  }
}

/** Why X11 is not forwarded although the session asks for it. The terminal works either way. */
export const X11_PROBLEMS: Partial<Record<X11State, string>> = {
  noServer: "X11 is not forwarded: no X server is running on this computer.",
  refused: "X11 is not forwarded: the server refused (X11Forwarding is off, or xauth is missing there).",
};

function handleEvent(key: string, ev: ConnEvent): void {
  const conn = get().connections[key];
  const label = conn?.label ?? key;
  switch (ev.kind) {
    case "state": {
      const patch: Partial<ConnRecord> = { state: ev.state, hop: ev.hop, reason: ev.reason };
      if (ev.state === "connected") patch.connectedAt = displayNow();
      if (ev.state === "disconnected") patch.x11 = undefined;
      patchConn(key, patch);
      const where = ev.hop && ev.hop !== label ? `${ev.hop} (for ${label})` : label;
      if (ev.state === "connecting") log(`Connecting to ${where}`);
      else if (ev.state === "authenticating") log(`Authenticating to ${where}`);
      else if (ev.state === "connected") log(`${label}: connected`);
      else log(`${label}: disconnected${ev.reason ? ` (${ev.reason})` : ""}`, "warn");
      break;
    }
    case "prompt":
      set((s) => ({ prompts: [...s.prompts, { promptId: ev.promptId, connKey: key, label, prompt: ev.prompt }] }));
      break;
    case "cwd": {
      const leafId = get().paneToLeaf[ev.paneId];
      if (leafId) patchLeaf(leafId, { cwd: ev.path, cwdReachable: ev.reachable });
      // The shell can report its folder before shell_open has returned the pane id.
      else earlyCwd.set(ev.paneId, { path: ev.path, reachable: ev.reachable });
      break;
    }
    case "forward": {
      const c = get().connections[key];
      if (!c) break;
      const prev = c.forwards[ev.status.forwardId];
      if (prev?.state !== ev.status.state) {
        if (ev.status.state === "error") log(`${label}: tunnel failed: ${ev.status.error ?? "unknown error"}`, "error");
        else if (ev.status.state === "active") log(`${label}: tunnel listening`);
      }
      patchConn(key, { forwards: { ...c.forwards, [ev.status.forwardId]: ev.status } });
      break;
    }
    case "transfer": {
      const prev = get().transfers[ev.transfer.transferId];
      set((s) => ({ transfers: { ...s.transfers, [ev.transfer.transferId]: { ...ev.transfer, connKey: key } } }));
      if (prev?.state !== "done" && ev.transfer.state === "done") {
        log(`${ev.transfer.direction === "upload" ? "Uploaded" : "Downloaded"} ${ev.transfer.name}`);
        if (ev.transfer.direction === "upload") set((s) => ({ filesRevision: s.filesRevision + 1 }));
      }
      break;
    }
    case "title": {
      const leafId = get().paneToLeaf[ev.paneId];
      const title = cleanTitle(ev.title);
      if (leafId && title) patchLeaf(leafId, { title });
      break;
    }
    case "x11": {
      patchConn(key, { x11: ev.state });
      const problem = X11_PROBLEMS[ev.state];
      if (problem) {
        log(`${label}: ${problem}`, "warn");
        toast(problem);
      } else {
        log(`${label}: X11 forwarding ${ev.state === "active" ? "on" : "off"}`);
      }
      break;
    }
    case "connInfo": {
      const { kind: _k, ...info } = ev;
      patchConn(key, { connInfo: info });
      break;
    }
  }
}

async function establish(key: string, start: (onEvent: (e: ConnEvent) => void) => Promise<{ connectionId: string }>): Promise<boolean> {
  try {
    const { connectionId } = await start((e) => handleEvent(key, e));
    patchConn(key, { connectionId, state: "connected", connectedAt: get().connections[key]?.connectedAt ?? displayNow() });
    try {
      const statuses = await be.forwardsStatus(connectionId);
      const c = get().connections[key];
      if (c) patchConn(key, { forwards: { ...Object.fromEntries(statuses.map((st) => [st.forwardId, st])), ...c.forwards } });
    } catch {
      /* status is also pushed as events */
    }
    return true;
  } catch (e) {
    patchConn(key, { state: "failed", reason: errorMessage(e) });
    // Drop any prompts left over from this attempt.
    set((s) => ({ prompts: s.prompts.filter((p) => p.connKey !== key) }));
    log(`${get().connections[key]?.label ?? key}: ${errorMessage(e)}`, "error");
    toast(errorMessage(e), "error");
    return false;
  }
}

/** Ignored if the connection was replaced while the answer was on its way. */
export function setHostStats(key: string, connectionId: string, hostInfo: HostStats): void {
  if (get().connections[key]?.connectionId === connectionId) patchConn(key, { hostInfo });
}

export async function openLogsFolder(): Promise<void> {
  await be.logsOpenFolder().catch((e: unknown) => toast(errorMessage(e), "error"));
}

/** Connects a saved session and opens a tab for it. False if it did not connect. */
export async function connectSession(sessionId: string, opts: { background?: boolean; onTab?: (tabId: string) => void } = {}): Promise<boolean> {
  const s = get().sessions.find((x) => x.id === sessionId);
  if (!s) return false;
  const key = `conn:${sessionId}`;
  const existing = get().connections[key];
  if (existing && (existing.state === "connecting" || existing.state === "authenticating")) return false;
  if (existing?.state === "connected" && existing.connectionId) {
    const tabId = openTab("ssh", key, s.name, undefined, opts.background);
    opts.onTab?.(tabId);
    return true;
  }
  set((st) => ({ connections: { ...st.connections, [key]: sessionRecord(s) } }));
  if (!(await establish(key, (onEvent) => be.connect(sessionId, onEvent)))) return false;
  // Restored tabs that were clicked while this was connecting.
  for (const l of Object.values(get().leaves)) {
    if (l.connKey === key && l.status === "exited" && !l.paneId && !get().tabs.find((t) => t.id === l.tabId)?.asleep) void openShellInLeaf(l.id);
  }
  const tabId = openTab("ssh", key, s.name, undefined, opts.background);
  opts.onTab?.(tabId);
  return true;
}

function sessionRecord(s: Session): ConnRecord {
  const route = [...s.jump.map((id) => get().sessions.find((x) => x.id === id)?.name ?? "jump host"), s.name];
  return {
    key: `conn:${s.id}`,
    sessionId: s.id,
    label: s.name,
    host: s.host,
    user: s.user,
    port: s.port,
    route,
    authLabel: authLabel(s),
    env: s.env,
    connectionId: null,
    state: "connecting",
    connectedAt: null,
    forwards: {},
  };
}

const QUICK_TARGET = /^(?:([^@\s]+)@)?(\[[0-9a-fA-F:.]+\]|[^:\s]+)(?::(\d+))?$/;

function quickRecord(target: string): ConnRecord | null {
  const m = QUICK_TARGET.exec(target);
  if (!m) return null;
  return {
    key: uid("quick:"),
    sessionId: null,
    label: m[2]!,
    host: m[2]!,
    user: m[1] ?? "",
    port: m[3] ? Number(m[3]) : 22,
    route: [m[2]!],
    authLabel: "Default methods",
    env: null,
    connectionId: null,
    state: "connecting",
    connectedAt: null,
    forwards: {},
  };
}

export async function quickConnect(target: string): Promise<void> {
  const t = target.trim();
  if (!t) return;
  const rec = quickRecord(t);
  if (!rec) {
    toast("Use user@host or user@host:port.", "error");
    return;
  }
  const { key } = rec;
  set((st) => ({ connections: { ...st.connections, [key]: rec } }));
  if (await establish(key, (onEvent) => be.quickConnect(t, onEvent))) openTab("ssh", key, rec.label);
}

/** Sessions connected at the same time when a folder is opened. */
const OPEN_AT_ONCE = 4;
/** Above this many, opening a folder asks first. */
const OPEN_ASK_ABOVE = 8;

export const sessionsInFolder = (path: string) => get().sessions.filter((s) => s.folder === path || s.folder.startsWith(`${path}/`));

/** Connects every session in a folder and its subfolders that has no open tab, a few at a time. */
export async function openFolder(path: string): Promise<void> {
  const isOpen = (id: string) => get().connections[`conn:${id}`]?.state === "connected" && get().tabs.some((t) => t.connKey === `conn:${id}`);
  const todo = sessionsInFolder(path).filter((s) => !isOpen(s.id));
  const name = visibleText(path.slice(path.lastIndexOf("/") + 1));
  if (todo.length === 0) {
    toast(`Everything in ${name} is already open.`);
    return;
  }
  if (todo.length > OPEN_ASK_ABOVE && !(await confirm("Open the whole folder?", `This connects to ${todo.length} servers in ${name}.`, `Open ${todo.length}`))) return;
  let batch = todo;
  let shown = false;
  while (batch.length > 0) {
    log(`Opening ${batch.length} session${batch.length === 1 ? "" : "s"} from ${name}`);
    const queue = [...batch];
    const failed: Session[] = [];
    await Promise.all(
      Array.from({ length: Math.min(OPEN_AT_ONCE, queue.length) }, async () => {
        for (let s = queue.shift(); s; s = queue.shift()) {
          if (!(await connectSession(s.id, { background: true }))) failed.push(s);
          else if (!shown) {
            // The first one to connect is shown; the rest open behind it.
            shown = true;
            const t = get().tabs.find((x) => x.connKey === `conn:${s!.id}`);
            if (t) activateTab(t.id);
          }
        }
      }),
    );
    if (failed.length === 0) return;
    const names = failed.slice(0, 6).map((s) => visibleText(s.name)).join(", ") + (failed.length > 6 ? ` and ${failed.length - 6} more` : "");
    const all = failed.length === batch.length;
    if (!(await confirm(all ? "Nothing connected" : `${failed.length} did not connect`, `Could not connect to ${names}. The log has the reasons.`, "Try again"))) return;
    batch = failed;
  }
}

export async function disconnect(key: string): Promise<void> {
  const c = get().connections[key];
  if (!c?.connectionId) return;
  await be.disconnect(c.connectionId);
  patchConn(key, { state: "disconnected", connectionId: null });
}

/** Reconnects a dropped connection and reopens a shell in each of its exited panes (no silent loops: user-initiated only). */
export async function reconnect(key: string): Promise<void> {
  const c = get().connections[key];
  if (!c) return;
  patchConn(key, { state: "connecting", reason: undefined });
  const ok = await establish(key, (onEvent) =>
    c.sessionId ? be.connect(c.sessionId, onEvent) : be.quickConnect(`${c.user ? c.user + "@" : ""}${c.host}:${c.port}`, onEvent),
  );
  if (!ok) return;
  // Sleeping tabs of this connection wake with it: their panes open below.
  set((s) => ({ tabs: s.tabs.map((t) => (t.connKey === key && t.asleep ? { ...t, asleep: false } : t)) }));
  for (const l of Object.values(get().leaves)) {
    if (l.connKey === key && l.status !== "live" && l.status !== "opening") {
      if (l.paneId) term.writeText(l.id, "\r\n\x1b[90m--- reconnected ---\x1b[0m\r\n");
      void openShellInLeaf(l.id);
    }
  }
}

export async function answerPrompt(promptId: string, reply: PromptReply): Promise<void> {
  set((s) => ({ prompts: s.prompts.filter((p) => p.promptId !== promptId) }));
  try {
    await be.promptReply(promptId, reply);
  } catch (e) {
    toast(errorMessage(e), "error");
  }
}

// ---- tabs and panes -----------------------------------------------------------

function newLeaf(tabId: string, kind: "ssh" | "local", connKey: string | null, title: string, shellId?: string): LeafInfo {
  return { id: uid("leaf"), tabId, kind, connKey, shellId, paneId: null, title, cwd: null, cwdReachable: true, status: "opening", cols: 80, rows: 24 };
}

/** Adds a tab at the end, or in place of the active tab when that is a blank new tab. */
function placeTab(s: ReturnType<typeof get>, tab: Tab): Tab[] {
  const blank = s.tabs.findIndex((t) => t.id === s.activeTabId && t.kind === "new");
  return blank < 0 ? [...s.tabs, tab] : s.tabs.map((t, i) => (i === blank ? tab : t));
}

/** A blank tab with the ways to open something (panels/NewTabPage.tsx). */
export function openNewTab(): void {
  const id = uid("tab");
  const leafId = uid("leaf");
  const tab: Tab = { id, title: "New tab", kind: "new", connKey: null, tree: leaf(leafId), focusedLeaf: leafId, broadcast: false };
  set((s) => ({ tabs: [...s.tabs, tab], activeTabId: id }));
}

/** `background` adds the tab without leaving the current one. */
export function openTab(kind: "ssh" | "local", connKey: string | null, title: string, shellId?: string, background = false): string {
  const tabId = uid("tab");
  const l = newLeaf(tabId, kind, connKey, title, shellId);
  const tab: Tab = { id: tabId, title, kind, connKey, tree: leaf(l.id), focusedLeaf: l.id, broadcast: false };
  if (background && get().activeTabId) {
    set((s) => ({ tabs: [...s.tabs, tab], leaves: { ...s.leaves, [l.id]: l } }));
    void openShellInLeaf(l.id);
    return tabId;
  }
  set((s) => ({ tabs: placeTab(s, tab), activeTabId: tabId, leaves: { ...s.leaves, [l.id]: l } }));
  void openShellInLeaf(l.id);
  term.focus(l.id); // the new terminal gets the keyboard, not the quick-connect box or session list
  return tabId;
}

export async function openLocalShell(shellId?: string): Promise<void> {
  let shells = get().localShells;
  if (shells.length === 0) {
    shells = await be.localShellList().catch(() => []);
    set({ localShells: shells });
  }
  const sh = shells.find((x) => x.id === shellId) ?? shells[0];
  if (!sh) {
    toast("No local shell found.", "error");
    return;
  }
  openTab("local", null, sh.name, sh.id);
}

// ---- tabs that come back -----------------------------------------------------

/**
 * Puts a remembered tab back, asleep: its panes are there but nothing is opened until
 * wakeTab. Returns the tab id, or null if what it showed no longer exists.
 */
export function openSnapshot(snap: TabSnapshot): string | null {
  const s = get();
  let connKey: string | null = null;
  if (snap.kind === "ssh") {
    const session = s.sessions.find((x) => x.id === snap.sessionId);
    const rec = session ? sessionRecord(session) : !snap.sessionId && snap.target ? quickRecord(snap.target) : null;
    if (!rec) return null;
    connKey = rec.key;
    if (!s.connections[connKey]) set((st) => ({ connections: { ...st.connections, [rec.key]: { ...rec, state: "disconnected" } } }));
  }
  const ids = new Map<string, string>();
  const tree = cloneTree(snap.tree, uid, ids);
  if (!tree) return null;
  const tabId = uid("tab");
  const leaves: Record<string, LeafInfo> = {};
  for (const [old, id] of ids) {
    const shell = s.localShells.find((x) => x.name === snap.shells[old]) ?? s.localShells[0];
    if (snap.kind === "local" && !shell) return null;
    const l = newLeaf(tabId, snap.kind, connKey, snap.title, snap.kind === "local" ? shell!.id : undefined);
    leaves[id] = { ...l, id, status: "exited" };
  }
  const focusedLeaf = ids.get(snap.focused) ?? leafIds(tree)[0]!;
  const tab: Tab = { id: tabId, title: cleanTitle(snap.title) || "Terminal", renamed: snap.renamed, kind: snap.kind, connKey, tree, focusedLeaf, broadcast: false, asleep: true };
  set((st) => ({ tabs: [...st.tabs, tab], leaves: { ...st.leaves, ...leaves } }));
  // The terminals exist before the panes are drawn, so they have an element to attach.
  for (const id of Object.keys(leaves)) createTerminal(id);
  return tabId;
}

/** Connects (if needed) and opens the shells of a tab that came back asleep. */
export async function wakeTab(tabId: string): Promise<void> {
  const t = get().tabs.find((x) => x.id === tabId);
  if (!t?.asleep) return;
  patchTab(tabId, (x) => ({ ...x, asleep: false }));
  term.focus(t.focusedLeaf);
  const conn = t.connKey ? get().connections[t.connKey] : undefined;
  if (conn && conn.state !== "connected") {
    if (conn.state !== "connecting" && conn.state !== "authenticating") await reconnect(conn.key);
    return;
  }
  for (const id of leafIds(t.tree)) void openShellInLeaf(id);
}

export function reopenClosedTab(): void {
  const closed = [...get().closedTabs];
  // Skips tabs whose session has been deleted since.
  for (let snap = closed.pop(); snap; snap = closed.pop()) {
    set({ closedTabs: [...closed] });
    const id = openSnapshot(snap);
    if (id) {
      set({ activeTabId: id });
      void wakeTab(id);
      return;
    }
  }
  toast("No closed tab to reopen.");
}

function rememberClosed(tab: Tab): void {
  const snap = snapshotTab(get(), tab);
  if (snap) set((s) => ({ closedTabs: [...s.closedTabs.slice(-19), snap] }));
}

export function setRenamingTab(tabId: string | null): void {
  set({ renamingTab: tabId });
}

/** An empty name goes back to the session's own. */
export function renameTab(tabId: string, name: string): void {
  const title = cleanTitle(name).slice(0, 80);
  set({ renamingTab: null });
  patchTab(tabId, (t) => {
    if (title) return title === t.title ? t : { ...t, title, renamed: true };
    const s = get();
    const own = t.connKey ? s.connections[t.connKey]?.label : s.localShells.find((x) => x.id === s.leaves[t.focusedLeaf]?.shellId)?.name;
    return { ...t, title: own ?? t.title, renamed: false };
  });
}

/** Moves a tab to position `to`; the others keep their order. */
export function moveTab(tabId: string, to: number): void {
  set((s) => {
    const from = s.tabs.findIndex((t) => t.id === tabId);
    const at = Math.min(s.tabs.length - 1, Math.max(0, to));
    if (from < 0 || from === at) return {};
    const tabs = [...s.tabs];
    tabs.splice(at, 0, ...tabs.splice(from, 1));
    return { tabs };
  });
}

export function moveActiveTab(delta: 1 | -1): void {
  const { tabs, activeTabId } = get();
  const i = tabs.findIndex((t) => t.id === activeTabId);
  if (i >= 0 && tabs[i + delta]) moveTab(activeTabId!, i + delta);
}

function createTerminal(leafId: string): { cols: number; rows: number } {
  return term.create(leafId, {
    onInput: (data) => paneInput(leafId, data),
    onResize: (cols, rows) => paneResized(leafId, cols, rows),
    // SSH panes get their title from the backend's `title` event (sanitised in Rust);
    // local panes have no event channel, so xterm's own title change is used.
    onTitle: (title) => {
      if (get().leaves[leafId]?.kind !== "local") return;
      const t = cleanTitle(title);
      if (t) patchLeaf(leafId, { title: t });
    },
  });
}

/** Folder tracking and startup command of each terminal, while they are being typed. */
const setups = new Map<string, Promise<void>>();

/** The pane id once the terminal is open and nothing of ours is being typed in it; null if it did not open. */
export async function terminalReady(leafId: string): Promise<string | null> {
  await new Promise<void>((resolve) => {
    const opening = () => get().leaves[leafId]?.status === "opening";
    if (!opening()) return resolve();
    const unsub = useApp.subscribe(() => {
      if (opening()) return;
      unsub();
      resolve();
    });
  });
  await Promise.resolve();
  await setups.get(leafId)?.catch(() => undefined);
  const l = get().leaves[leafId];
  return l?.status === "live" ? l.paneId : null;
}

/** Marks a terminal as an AI agent's, or as the user's again. */
export function markAgentPane(leafId: string, agent: string | null): void {
  patchLeaf(leafId, { agent: agent ?? undefined });
}

async function openShellInLeaf(leafId: string): Promise<void> {
  const l = get().leaves[leafId];
  if (!l) return;
  patchLeaf(leafId, { status: "opening", error: undefined, agent: undefined });
  const size = createTerminal(leafId);
  const onData = (bytes: Uint8Array) => {
    if (bytes.length === 0) {
      const cur = get().leaves[leafId];
      if (cur?.status === "live") {
        patchLeaf(leafId, { status: "exited" });
        term.writeText(leafId, "\r\n\x1b[90m[session ended]\x1b[0m\r\n");
      }
      return;
    }
    term.write(leafId, bytes);
  };
  try {
    let paneId: string;
    if (l.kind === "local") {
      paneId = (await be.localShellOpen(l.shellId ?? "", size.cols, size.rows, onData)).paneId;
    } else {
      const conn = l.connKey ? get().connections[l.connKey] : undefined;
      if (!conn?.connectionId) throw new Error("Not connected");
      paneId = (await be.shellOpen(conn.connectionId, size.cols, size.rows, onData)).paneId;
    }
    set((s) => ({ paneToLeaf: { ...s.paneToLeaf, [paneId]: leafId } }));
    const early = earlyCwd.get(paneId);
    earlyCwd.delete(paneId);
    patchLeaf(leafId, { paneId, status: "live", cols: size.cols, rows: size.rows, ...(early ? { cwd: early.path, cwdReachable: early.reachable } : {}) });
    setups.set(
      leafId,
      trackFolder(leafId).then(() => runStartupCommand(leafId, paneId)),
    );
  } catch (e) {
    patchLeaf(leafId, { status: "error", error: errorMessage(e) });
    term.writeText(leafId, `\r\n\x1b[31m${errorMessage(e)}\x1b[0m\r\n`);
  }
}

export function activateTab(tabId: string): void {
  set({ activeTabId: tabId });
  const t = get().tabs.find((x) => x.id === tabId);
  if (t) term.focus(t.focusedLeaf);
}

export function focusLeaf(leafId: string): void {
  const l = get().leaves[leafId];
  if (!l) return;
  patchTab(l.tabId, (t) => (t.focusedLeaf === leafId ? t : { ...t, focusedLeaf: leafId }));
  if (get().activeTabId !== l.tabId) set({ activeTabId: l.tabId });
}

export function moveFocus(dir: Direction): void {
  const tab = selectActiveTab(get());
  if (!tab) return;
  const next = neighbor(tab.tree, tab.focusedLeaf, dir);
  if (next) {
    focusLeaf(next);
    term.focus(next);
  }
}

export function splitPane(leafId: string, dir: "row" | "col"): void {
  const l = get().leaves[leafId];
  if (!l) return;
  if (l.kind === "ssh") {
    const conn = l.connKey ? get().connections[l.connKey] : undefined;
    if (conn?.state !== "connected") {
      toast("Reconnect before splitting this pane.", "error");
      return;
    }
  }
  const tab = get().tabs.find((t) => t.id === l.tabId);
  if (!tab) return;
  const nl = newLeaf(tab.id, l.kind, l.connKey, tab.title, l.shellId);
  set((s) => ({
    leaves: { ...s.leaves, [nl.id]: nl },
    tabs: s.tabs.map((t) => (t.id === tab.id ? { ...t, tree: splitLeaf(t.tree, leafId, dir, nl.id, uid("split")), focusedLeaf: nl.id } : t)),
  }));
  void openShellInLeaf(nl.id);
  term.focus(nl.id); // type straight into the new pane (a clicked split button must not keep the keyboard)
}

export function splitFocused(dir: "row" | "col"): void {
  const l = selectFocusedLeaf(get());
  if (l) splitPane(l.id, dir);
}

/**
 * MobaXterm-style tiling of a single-pane tab: two side by side, two stacked,
 * or a 2x2 grid. Never closes panes (that would end sessions), so a tab that
 * already has several panes is left alone.
 */
export function tileActiveTab(shape: "2v" | "2h" | "4"): void {
  const tab = selectActiveTab(get());
  if (!tab) return;
  if (leafIds(tab.tree).length > 1) {
    toast("This tab already has several panes.");
    return;
  }
  const first = tab.focusedLeaf;
  const focusedNow = () => get().tabs.find((t) => t.id === tab.id)?.focusedLeaf;
  if (shape === "2h") return splitPane(first, "col");
  splitPane(first, "row");
  const second = focusedNow();
  if (shape === "2v" || !second || second === first) return;
  splitPane(first, "col");
  splitPane(second, "col");
  focusLeaf(first);
}

const FONT_STEP = 1;

/** Terminal font zoom: +1 / -1 px, or 0 to reset to the default size. */
export function zoomTerminalFont(delta: 1 | -1 | 0): void {
  const fonts = get().settings.fonts;
  const [min, max] = FONT_LIMITS.terminalSize;
  const size = delta === 0 ? DEFAULT_FONTS.terminalSize : Math.min(max, Math.max(min, fonts.terminalSize + delta * FONT_STEP));
  if (size !== fonts.terminalSize) void updateSettings({ fonts: { ...fonts, terminalSize: size } });
}

export function toggleFullscreen(): void {
  void be.toggleFullscreen().catch((e) => toast(`Could not change full screen: ${errorMessage(e)}`, "error"));
}

/** The active tab once `tabId` is gone: the next tab, else the previous one. */
function activeAfterClosing(s: ReturnType<typeof get>, tabId: string): string | null {
  if (s.activeTabId !== tabId) return s.activeTabId;
  const i = s.tabs.findIndex((x) => x.id === tabId);
  return s.tabs[i + 1]?.id ?? s.tabs[i - 1]?.id ?? null;
}

export function closePane(leafId: string): void {
  const l = get().leaves[leafId];
  if (!l) return;
  const tab = get().tabs.find((t) => t.id === l.tabId);
  if (tab && leafIds(tab.tree).length === 1 && !closingWholeTab) rememberClosed(tab);
  if (l.paneId) void be.paneClose(l.paneId).catch(() => undefined);
  setups.delete(leafId);
  term.dispose(leafId);
  set((s) => {
    const { [leafId]: _gone, ...leaves } = s.leaves;
    const { [leafId]: _manual, ...filesManual } = s.filesManual;
    const paneToLeaf = Object.fromEntries(Object.entries(s.paneToLeaf).filter(([, v]) => v !== leafId));
    const tabs: Tab[] = [];
    let activeTabId = s.activeTabId;
    for (const t of s.tabs) {
      if (t.id !== l.tabId) {
        tabs.push(t);
        continue;
      }
      const tree = removeLeaf(t.tree, leafId);
      if (!tree) {
        activeTabId = activeAfterClosing(s, t.id);
        continue;
      }
      const ids = leafIds(tree);
      tabs.push({ ...t, tree, focusedLeaf: ids.includes(t.focusedLeaf) ? t.focusedLeaf : ids[0]! });
    }
    return { leaves, paneToLeaf, tabs, activeTabId, filesManual };
  });
}

export function closeFocusedPane(): void {
  const l = selectFocusedLeaf(get());
  if (l) closePane(l.id);
  else closeActiveTab(); // a blank new tab has no pane
}

export function closeTab(tabId: string): void {
  const t = get().tabs.find((x) => x.id === tabId);
  if (!t) return;
  if (t.kind === "new") {
    set((s) => ({ tabs: s.tabs.filter((x) => x.id !== tabId), activeTabId: activeAfterClosing(s, tabId) }));
    return;
  }
  rememberClosed(t);
  closingWholeTab = true;
  for (const id of leafIds(t.tree)) closePane(id);
  closingWholeTab = false;
}

/** closeTab already remembered the tab with all its panes. */
let closingWholeTab = false;

export function closeOtherTabs(tabId: string): void {
  for (const t of get().tabs) if (t.id !== tabId) closeTab(t.id);
  activateTab(tabId);
}

export function closeActiveTab(): void {
  const id = get().activeTabId;
  if (id) closeTab(id);
}

/** Activates the next (+1) or previous (-1) tab, wrapping around. */
export function cycleTab(delta: 1 | -1): void {
  const { tabs, activeTabId } = get();
  if (tabs.length === 0) return;
  const i = tabs.findIndex((t) => t.id === activeTabId);
  const next = tabs[(i + delta + tabs.length) % tabs.length]!;
  activateTab(next.id);
}

export function cycleLayout(): void {
  const cur = LAYOUT_IDS.indexOf(get().settings.layout);
  void updateSettings({ layout: LAYOUT_IDS[(cur + 1) % LAYOUT_IDS.length]! });
}

export function copyFromTerminal(): void {
  const l = selectFocusedLeaf(get());
  const text = l ? (term.selection?.(l.id) ?? "") : "";
  if (!text) return;
  void navigator.clipboard?.writeText(text).catch(() => toast("Could not copy to the clipboard.", "error"));
}

export function pasteIntoTerminal(): void {
  const l = selectFocusedLeaf(get());
  if (!l) return;
  void navigator.clipboard
    ?.readText()
    .then((t) => requestPaste(l.id, t))
    .catch(() => toast("Could not read the clipboard.", "error"));
}

export function resizeSplit(tabId: string, splitId: string, ratio: number): void {
  patchTab(tabId, (t) => ({ ...t, tree: setRatio(t.tree, splitId, ratio) }));
}

export function toggleBroadcast(tabId?: string): void {
  const id = tabId ?? get().activeTabId;
  if (!id || get().tabs.find((t) => t.id === id)?.kind === "new") return;
  patchTab(id, (t) => ({ ...t, broadcast: !t.broadcast }));
  const t = get().tabs.find((x) => x.id === id);
  log(`Type in all panes ${t?.broadcast ? "ON" : "off"} for ${t?.title ?? "tab"}`, t?.broadcast ? "warn" : "info");
  // Back to the terminal, so the next keys typed go to the panes and not to the switch.
  if (t && id === get().activeTabId) term.focus(t.focusedLeaf);
}

export function paneInput(leafId: string, data: string): void {
  const s = get();
  const l = s.leaves[leafId];
  if (!l) return;
  const tab = s.tabs.find((t) => t.id === l.tabId);
  const targets = tab?.broadcast ? leafIds(tab.tree).map((id) => s.leaves[id]).filter((x): x is LeafInfo => !!x) : [l];
  const bytes = enc.encode(data);
  for (const t of targets) {
    if (t.paneId && t.status === "live") void be.paneWrite(t.paneId, bytes).catch(() => undefined);
  }
}

function paneResized(leafId: string, cols: number, rows: number): void {
  const l = get().leaves[leafId];
  if (!l) return;
  if (l.cols !== cols || l.rows !== rows) patchLeaf(leafId, { cols, rows });
  if (l.paneId) void be.paneResize(l.paneId, cols, rows).catch(() => undefined);
}

/**
 * Clipboard text is untrusted (a web page can swap it while you copy). Remove ESC and the
 * other C0/C1 control characters except tab and line breaks: an embedded ESC[201~ would end
 * bracketed paste early and run the rest as typed input.
 */
export function sanitizePaste(text: string): string {
  // eslint-disable-next-line no-control-regex
  return text.replace(/[\x00-\x08\x0b\x0c\x0e-\x1f\x7f-\x9f]/g, "");
}

/** Pastes into a pane, asking first whenever the paste could run commands (docs/security-requirements.md S10). */
export function requestPaste(leafId: string, raw: string): void {
  if (!raw) return;
  const text = sanitizePaste(raw);
  if (!text) return;
  const removed = raw.length - text.length;
  const s = get();
  const l = s.leaves[leafId];
  const tab = l ? s.tabs.find((t) => t.id === l.tabId) : undefined;
  const panes = tab?.broadcast ? leafIds(tab.tree).length : 1;
  const inner = text.replace(/[\r\n]+$/, "");
  const multiLine = /[\r\n]/.test(inner);
  // A single trailing newline runs the line at once unless the shell is in bracketed-paste mode.
  const runsOnPaste = inner.length !== text.length && !(term.bracketedPaste?.(leafId) ?? false);
  if (multiLine || runsOnPaste || removed > 0 || panes > 1) set({ pasteConfirm: { leafId, text, removed, panes } });
  else term.paste(leafId, text);
}

export function resolvePaste(ok: boolean): void {
  const p = get().pasteConfirm;
  set({ pasteConfirm: null });
  if (p && ok) term.paste(p.leafId, p.text);
  if (p) term.focus(p.leafId);
}

export function focusTerminal(leafId: string): void {
  term.focus(leafId);
}

export function setFindOpen(leafId: string | null): void {
  set({ findOpenFor: leafId });
}

export async function enableShellIntegration(leafId: string, shell?: ShellKind, quiet = false): Promise<void> {
  const l = get().leaves[leafId];
  if (!l?.paneId) return;
  try {
    await be.shellIntegrationEnable(l.paneId, shell);
    if (!quiet) toast("Shell integration enabled for this pane.");
  } catch (e) {
    if (quiet) log(`Folder tracking is off for ${l.title}: ${errorMessage(e)}`, "warn");
    else toast(errorMessage(e), "error");
  }
}

// ---- folder tracking (docs/design.md, "Files and folder tracking") -------------------------------------------------

/**
 * A pane just opened a shell. SSH panes track their folder unless the saved session has
 * that switched off. Failure (sh, ash, a menu shell) is logged, not shown: the file
 * browser still works, it just does not follow `cd`.
 */
async function trackFolder(leafId: string): Promise<void> {
  const l = get().leaves[leafId];
  if (l?.kind !== "ssh") return;
  const conn = l.connKey ? get().connections[l.connKey] : undefined;
  const session = conn?.sessionId ? get().sessions.find((x) => x.id === conn.sessionId) : undefined;
  if (session?.followCwd === false) return;
  await enableShellIntegration(leafId, undefined, true);
}

/**
 * Runs the saved session's startup command in a shell that just opened, after folder
 * tracking is set up so the two never mix on one line. It goes to this pane only, whether
 * or not "Type in all panes" is on, and shows in the terminal like anything typed.
 */
async function runStartupCommand(leafId: string, paneId: string): Promise<void> {
  const l = get().leaves[leafId];
  // The pane may have closed, or been reconnected, while tracking was being set up.
  if (l?.kind !== "ssh" || l.paneId !== paneId || l.status !== "live") return;
  const conn = l.connKey ? get().connections[l.connKey] : undefined;
  const command = get().sessions.find((x) => x.id === conn?.sessionId)?.startupCommand?.trim();
  if (!command) return;
  try {
    await be.paneWrite(paneId, enc.encode(`${command}\r`));
  } catch (e) {
    log(`${l.title}: the startup command was not sent: ${errorMessage(e)}`, "warn");
  }
}

export function openExternal(url: string): void {
  let parsed: URL;
  try {
    parsed = new URL(url);
  } catch {
    return;
  }
  if (parsed.protocol !== "http:" && parsed.protocol !== "https:") return;
  log(`Opening link ${parsed.href}`);
  void be.openExternal(parsed.href).catch((e) => toast(errorMessage(e), "error"));
}

// ---- files ---------------------------------------------------------------

export function connectionIdFor(connKey: string): string {
  const c = get().connections[connKey];
  if (!c?.connectionId || c.state !== "connected") throw new Error("Not connected");
  return c.connectionId;
}

export async function listFiles(connKey: string, path: string) {
  return be.sftpList(connectionIdFor(connKey), path);
}

/** Follow the terminal's folder, or stay where the browser is now. For the focused pane only. */
export function setFollow(on: boolean): void {
  const l = selectFocusedLeaf(get());
  const path = selectFilesPath(get());
  if (!l || !path) return;
  set((s) => {
    const { [l.id]: _old, ...rest } = s.filesManual;
    return { filesManual: on ? rest : { ...rest, [l.id]: path } };
  });
}

/** Manual navigation in the focused pane's browser; it stops following so the next `cd` does not yank the view away. */
export function navigateFiles(path: string): void {
  const l = selectFocusedLeaf(get());
  if (l) set((s) => ({ filesManual: { ...s.filesManual, [l.id]: path } }));
}

export function refreshFiles(): void {
  set((s) => ({ filesRevision: s.filesRevision + 1 }));
}

export function goToTerminalFolder(): void {
  const l = selectFocusedLeaf(get());
  if (!l?.connKey || !l.cwd) return;
  const { id, cwd } = l;
  set((s) => (id in s.filesManual ? { filesManual: { ...s.filesManual, [id]: cwd } } : {}));
}

export const joinPath = (dir: string, name: string) => (dir.endsWith("/") ? dir + name : `${dir}/${name}`);

export async function uploadFiles(connKey: string, remoteDir: string): Promise<void> {
  try {
    // The pick token stands for the chosen local files; their paths never reach the frontend.
    const pick = await be.pickUploadFiles();
    if (!pick || pick.names.length === 0) return;
    await be.sftpUpload(connectionIdFor(connKey), pick.token, remoteDir);
    log(`Uploading ${pick.names.length === 1 ? pick.names[0] : `${pick.names.length} files`} to ${remoteDir}`);
  } catch (e) {
    toast(errorMessage(e), "error");
  }
}

export async function downloadFiles(connKey: string, dir: string, names: string[]): Promise<void> {
  try {
    const pick = await be.pickDownloadDir();
    if (!pick) return;
    await be.sftpDownload(connectionIdFor(connKey), names.map((n) => joinPath(dir, n)), pick.token);
    log(`Downloading ${names.length === 1 ? names[0] : `${names.length} items`} to ${pick.label}`);
  } catch (e) {
    toast(errorMessage(e), "error");
  }
}

export async function makeFolder(connKey: string, dir: string, name: string): Promise<void> {
  if (!validName(name)) return toast("Folder names cannot contain / or be . or ..", "error");
  try {
    await be.sftpMkdir(connectionIdFor(connKey), joinPath(dir, name));
    refreshFiles();
  } catch (e) {
    toast(errorMessage(e), "error");
  }
}

export async function renameFile(connKey: string, dir: string, from: string, to: string): Promise<void> {
  if (!validName(to)) return toast("Names cannot contain / or be . or ..", "error");
  try {
    await be.sftpRename(connectionIdFor(connKey), joinPath(dir, from), joinPath(dir, to));
    refreshFiles();
  } catch (e) {
    toast(errorMessage(e), "error");
  }
}

export async function deleteFiles(connKey: string, dir: string, names: string[], hasDirs: boolean): Promise<void> {
  const what = names.length === 1 ? `"${names[0]}"` : `${names.length} items`;
  if (!(await confirm("Delete on server", `Permanently delete ${what} from ${dir}? This cannot be undone.`, "Delete", true))) return;
  try {
    for (const n of names) await be.sftpDelete(connectionIdFor(connKey), joinPath(dir, n), hasDirs);
    refreshFiles();
  } catch (e) {
    toast(errorMessage(e), "error");
  }
}

function validName(n: string): boolean {
  return n.length > 0 && n !== "." && n !== ".." && !n.includes("/") && !n.includes("\0");
}

export async function cancelTransfer(id: string): Promise<void> {
  await be.transferCancel(id).catch((e) => toast(errorMessage(e), "error"));
}

export async function resolveTransfer(id: string, choice: TransferChoice): Promise<void> {
  await be.transferResolve(id, choice).catch((e) => toast(errorMessage(e), "error"));
}

export function clearFinishedTransfers(): void {
  set((s) => ({
    transfers: Object.fromEntries(Object.entries(s.transfers).filter(([, t]) => t.state === "running" || t.state === "queued" || t.state === "conflict")),
  }));
}

// ---- tunnels -------------------------------------------------------------

export async function startForward(connKey: string, forwardId: string): Promise<void> {
  try {
    await be.forwardStart(connectionIdFor(connKey), forwardId);
  } catch (e) {
    toast(errorMessage(e), "error");
  }
}

export async function stopForward(connKey: string, forwardId: string): Promise<void> {
  try {
    await be.forwardStop(connectionIdFor(connKey), forwardId);
  } catch (e) {
    toast(errorMessage(e), "error");
  }
}

// ---- import --------------------------------------------------------------

export const shareApi = {
  export: (sessionIds: string[], withUsers: boolean) => be.shareExport(sessionIds, withUsers),
  pick: () => be.sharePickFile(),
  preview: (token: string, code: string) => be.sharePreview(token, code),
  commit: async (...args: Parameters<Backend["shareCommit"]>) => {
    const r = await be.shareCommit(...args);
    await refreshSessions();
    log(`Added ${r.imported} shared connections, skipped ${r.skipped}.`);
    return r;
  },
};

export const importApi = {
  detect: () => be.importDetect(),
  pick: () => be.importPickFile(),
  preview: (token: string) => be.importPreview(token),
  commit: async (...args: Parameters<Backend["importCommit"]>) => {
    const r = await be.importCommit(...args);
    await refreshSessions();
    log(`Imported ${r.imported} sessions, skipped ${r.skipped}.`);
    return r;
  },
};

/** Stores a secret for a session; the string is not kept by the caller after this. */
export async function saveCredential(sessionId: string, secret: string): Promise<string> {
  return be.credentialSet(sessionId, secret);
}

export async function clearCredential(sessionId: string): Promise<void> {
  await be.credentialClear(sessionId);
}
