import { create } from "zustand";
import type { ConnInfo, ConnState, ForwardStatus, LocalShell, Prompt, Session, Settings, TransferStatus, X11State, HostStats } from "../ipc/types";
import type { MenuItem } from "../ui/Menu";
import type { PaneNode } from "./paneTree";
import { DEFAULT_SETTINGS } from "./settings";
import type { TabSnapshot } from "./tabSnapshots";

// App state. No secrets are ever stored here (docs/security-requirements.md S1): password and
// passphrase replies go straight from the dialog to the backend.

export type ConnRecord = {
  key: string;
  sessionId: string | null;
  label: string;
  host: string;
  user: string;
  port: number;
  route: string[]; // hop names, first hop first, target last
  authLabel: string;
  env: Session["env"];
  connectionId: string | null;
  state: ConnState | "failed";
  hop?: string;
  reason?: string;
  connectedAt: number | null;
  hostInfo?: HostStats;
  /** Verified route details from the backend's connInfo event. */
  connInfo?: ConnInfo;
  forwards: Record<string, ForwardStatus>;
  /** Reported by the backend once a shell asked for X11 forwarding. */
  x11?: X11State;
};

export type LeafInfo = {
  id: string;
  tabId: string;
  kind: "ssh" | "local";
  connKey: string | null;
  shellId?: string;
  paneId: string | null;
  title: string;
  cwd: string | null;
  cwdReachable: boolean;
  status: "opening" | "live" | "exited" | "error";
  error?: string;
  cols: number;
  rows: number;
  /** Name of the AI agent working in this terminal. */
  agent?: string;
};

export type Tab = {
  id: string;
  title: string;
  /** The user named it; the name stays whatever opens in it. */
  renamed?: boolean;
  /** Brought back from the last run and not connected yet: that happens when it is first shown. */
  asleep?: boolean;
  /** "new": a blank tab that offers what to open; it has no LeafInfo, and opening something replaces it. */
  kind: "ssh" | "local" | "new";
  connKey: string | null;
  tree: PaneNode;
  focusedLeaf: string;
  broadcast: boolean;
};

export type PendingPrompt = { promptId: string; connKey: string; label: string; prompt: Prompt };

export type SettingsSection = "appearance" | "fonts" | "terminal" | "agents" | "keys";

export type Dialog =
  | { kind: "settings"; section?: SettingsSection }
  | { kind: "sessionEditor"; sessionId: string | null; folder?: string }
  | { kind: "folderStyle"; path: string }
  | { kind: "snippets" }
  | { kind: "snippetValues"; snippetId: string }
  | { kind: "import" }
  | { kind: "share"; sessionIds: string[]; name: string }
  | { kind: "shareImport" }
  | { kind: "quickConnect" };

export type ConfirmRequest = {
  id: number;
  /** Took the place of another question: a second click meant for that one must not answer it. */
  queued: boolean;
  title: string;
  message: string;
  confirmLabel: string;
  danger?: boolean;
  resolve: (ok: boolean) => void;
};

export type LogEntry = { ts: number; level: "info" | "warn" | "error"; text: string };

export type TransferRecord = TransferStatus & { connKey: string };

export type AppState = {
  ready: boolean;
  backendKind: "tauri" | "mock";
  sessions: Session[];
  settings: Settings;
  localShells: LocalShell[];
  connections: Record<string, ConnRecord>;
  tabs: Tab[];
  activeTabId: string | null;
  /** Recently closed tabs, newest last. */
  closedTabs: TabSnapshot[];
  /** Tab whose name is being edited. */
  renamingTab: string | null;
  leaves: Record<string, LeafInfo>;
  paneToLeaf: Record<string, string>;
  prompts: PendingPrompt[];
  transfers: Record<string, TransferRecord>;
  log: LogEntry[];
  // files browser
  /** Per pane: the folder browsed by hand. A pane listed here does not follow its terminal's folder. */
  filesManual: Record<string, string>;
  filesRevision: number; // bump to make listings refresh
  // ui
  selectedSessionId: string | null;
  dialog: Dialog | null;
  paletteOpen: boolean;
  confirm: ConfirmRequest | null;
  /** removed: control characters stripped from the clipboard text; panes: how many panes receive it. */
  pasteConfirm: { leafId: string; text: string; removed: number; panes: number } | null;
  findOpenFor: string | null;
  contextMenu: { x: number; y: number; items: MenuItem[] } | null;
  toast: { text: string; level: "info" | "error" } | null;
  prefersDark: boolean;
};

export { DEFAULT_SETTINGS } from "./settings";

export const initialState = (): AppState => ({
  ready: false,
  backendKind: "mock",
  sessions: [],
  settings: DEFAULT_SETTINGS,
  localShells: [],
  connections: {},
  tabs: [],
  activeTabId: null,
  closedTabs: [],
  renamingTab: null,
  leaves: {},
  paneToLeaf: {},
  prompts: [],
  transfers: {},
  log: [],
  filesManual: {},
  filesRevision: 0,
  selectedSessionId: null,
  dialog: null,
  paletteOpen: false,
  confirm: null,
  pasteConfirm: null,
  findOpenFor: null,
  contextMenu: null,
  toast: null,
  prefersDark: typeof window !== "undefined" && typeof window.matchMedia === "function" ? window.matchMedia("(prefers-color-scheme: dark)").matches : true,
});

export const useApp = create<AppState>()(() => initialState());

// ---- selectors -------------------------------------------------------------

export const selectActiveTab = (s: AppState): Tab | undefined => s.tabs.find((t) => t.id === s.activeTabId);

export const selectFocusedLeaf = (s: AppState): LeafInfo | undefined => {
  const tab = selectActiveTab(s);
  return tab ? s.leaves[tab.focusedLeaf] : undefined;
};

export const selectFocusedConn = (s: AppState): ConnRecord | undefined => {
  const leaf = selectFocusedLeaf(s);
  return leaf?.connKey ? s.connections[leaf.connKey] : undefined;
};

/** The folder the remote file browser shows for the focused pane's connection. */
export const selectFilesPath = (s: AppState): string | null => {
  const leaf = selectFocusedLeaf(s);
  if (!leaf?.connKey) return null;
  return s.filesManual[leaf.id] ?? leaf.cwd ?? "~";
};

/** Whether the file browser follows the focused pane's folder. */
export const selectFilesFollow = (s: AppState): boolean => {
  const leaf = selectFocusedLeaf(s);
  return !leaf || !(leaf.id in s.filesManual);
};

/** Tunnels stay out of the interface until some saved session has a port forward. */
export const selectHasTunnels = (s: AppState): boolean => s.sessions.some((x) => x.forwards.length > 0);
