import type {
  ConnEvent,
  DownloadPick,
  DropEvent,
  RemoteEditEvent,
  RemoteEditInfo,
  FontInfo,
  FileEntry,
  ForwardStatus,
  Id,
  ImportPasswords,
  ImportPreview,
  ImportResult,
  LocalShell,
  PromptReply,
  Session,
  Settings,
  ShellKind,
  TransferChoice,
  UploadPick, HostStats, AgentEvent, AgentInfo, OpenRequest, ShareExported } from "./types";

export type ConnEventHandler = (event: ConnEvent) => void;
/** Raw terminal bytes. A zero-length chunk means the pane exited. */
export type PaneDataHandler = (bytes: Uint8Array) => void;

/**
 * The one typed seam between the UI and the Rust side (docs/ipc.md).
 * Every command and event in that file has a method here. Nothing outside
 * src/ipc may call Tauri directly.
 */
export interface Backend {
  readonly kind: "tauri" | "mock";

  // Sessions and settings
  sessionsList(): Promise<Session[]>;
  sessionSave(session: Session): Promise<Session>;
  sessionDelete(id: Id): Promise<void>;
  folderRename(from: string, to: string): Promise<void>;
  folderDelete(path: string): Promise<void>;
  settingsGet(): Promise<Settings>;
  settingsSet(settings: Settings): Promise<void>;
  /** Saves an encrypted file with these connections (asks where); null if cancelled. */
  shareExport(sessionIds: Id[], withUsers: boolean): Promise<ShareExported | null>;
  sharePickFile(): Promise<{ token: Id } | null>;
  sharePreview(token: Id, code: string): Promise<ImportPreview>;
  /** `user` is used for connections that came without a user name. */
  shareCommit(token: Id, selectedIds: string[], user: string): Promise<ImportResult>;
  openRequestsSubscribe(onEvent: (r: OpenRequest) => void): Promise<void>;
  agentSubscribe(onEvent: (e: AgentEvent) => void): Promise<void>;
  /** The terminal opened for an agent, or why there is none. */
  agentReply(requestId: Id, paneId: Id | null, error: string | null): Promise<void>;
  agentInfo(): Promise<AgentInfo>;
  /** Takes one terminal back from its agent, or all of them. */
  agentRevoke(paneId: Id | null): Promise<void>;
  /** Load, memory and disk of a connected server; fails where it cannot be read (not Linux). */
  connStats(connectionId: Id): Promise<HostStats>;
  /** Shows the session logs in the file manager. */
  logsOpenFolder(): Promise<void>;
  /** The remembered tabs as JSON (state/tabRestore.ts), kept next to the settings; null if none. */
  tabsLoad(): Promise<string | null>;
  tabsSave(data: string): Promise<void>;
  /** The only inbound secret path. The caller must drop `secret` right after. */
  credentialSet(sessionId: Id, secret: string): Promise<Id>;
  credentialClear(sessionId: Id): Promise<void>;

  // Connections and terminals
  connect(sessionId: Id, onEvent: ConnEventHandler): Promise<{ connectionId: Id }>;
  quickConnect(target: string, onEvent: ConnEventHandler): Promise<{ connectionId: Id }>;
  disconnect(connectionId: Id): Promise<void>;
  promptReply(promptId: Id, reply: PromptReply): Promise<void>;
  shellOpen(connectionId: Id, cols: number, rows: number, onData: PaneDataHandler): Promise<{ paneId: Id }>;
  localShellList(): Promise<LocalShell[]>;
  localShellOpen(shellId: Id, cols: number, rows: number, onData: PaneDataHandler): Promise<{ paneId: Id }>;
  paneWrite(paneId: Id, data: Uint8Array): Promise<void>;
  paneResize(paneId: Id, cols: number, rows: number): Promise<void>;
  paneClose(paneId: Id): Promise<void>;
  /** `shell` absent = Rust detects the login shell. */
  shellIntegrationEnable(paneId: Id, shell?: ShellKind): Promise<void>;

  // Files
  sftpList(connectionId: Id, path: string): Promise<{ path: string; entries: FileEntry[] }>;
  sftpMkdir(connectionId: Id, path: string): Promise<void>;
  sftpRename(connectionId: Id, from: string, to: string): Promise<void>;
  sftpDelete(connectionId: Id, path: string, recursive: boolean): Promise<void>;
  /** Native file dialog run by Rust. The single-use token stands for the chosen paths, which stay in Rust; null if cancelled. */
  pickUploadFiles(): Promise<UploadPick | null>;
  /** Native folder dialog run by Rust; `label` is for display only. Null if cancelled. */
  pickDownloadDir(): Promise<DownloadPick | null>;
  sftpUpload(connectionId: Id, pickToken: Id, remoteDir: string): Promise<Id[]>;
  sftpDownload(connectionId: Id, remotePaths: string[], pickToken: Id): Promise<Id[]>;
  transferCancel(transferId: Id): Promise<void>;
  transferResolve(transferId: Id, choice: TransferChoice): Promise<void>;
  /** Receive OS drag-and-drop events for this window (latest subscription wins). */
  dropSubscribe(onEvent: (e: DropEvent) => void): Promise<void>;

  // Remote edit (download to a private temp copy, open in the system editor, upload on confirm)
  remoteEditOpen(connectionId: Id, remotePath: string, onEvent: (e: RemoteEditEvent) => void): Promise<RemoteEditInfo>;
  /**
   * Uploads the edited copy over the remote file; returns the transfer ids. Fails with
   * `alreadyExists` if the file changed on the server since it was opened, unless `force`.
   */
  remoteEditUpload(editId: Id, force: boolean): Promise<Id[]>;
  /** Ends the edit and deletes the temp copy. */
  remoteEditClose(editId: Id): Promise<void>;

  // Tunnels
  forwardStart(connectionId: Id, forwardId: Id): Promise<void>;
  forwardStop(connectionId: Id, forwardId: Id): Promise<void>;
  forwardsStatus(connectionId: Id): Promise<ForwardStatus[]>;

  // Import
  importPickFile(): Promise<{ token: string } | null>;
  importDetect(): Promise<{ token: string; path: string }[]>;
  importPreview(token: string): Promise<ImportPreview>;
  importCommit(token: string, selectedIds: string[], passwords: ImportPasswords): Promise<ImportResult>;

  // Misc
  /** Installed font family names (bounded list from Rust). */
  fontsList(): Promise<FontInfo[]>;
  /** Opens an http(s) URL in the system browser. Rust re-validates the scheme. */
  openExternal(url: string): Promise<void>;
  /** Toggles the app window's full-screen state (Tauri window API, not a command). */
  toggleFullscreen(): Promise<void>;
}
