import { Channel, invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import type { Backend, ConnEventHandler, PaneDataHandler } from "./backend";
import type { ConnEvent, DownloadPick, DropEvent, RemoteEditEvent, RemoteEditInfo, FileEntry, FontInfo, UploadPick, ForwardStatus, HostStats, ImportPreview, ImportResult, LocalShell, Session, Settings, AgentEvent, AgentInfo, OpenRequest, ShareExported } from "./types";

// Argument names are camelCase; Tauri maps them to the snake_case Rust
// parameters. Command names are exactly those in docs/ipc.md.

function connChannel(onEvent: ConnEventHandler): Channel<ConnEvent> {
  const ch = new Channel<ConnEvent>();
  ch.onmessage = onEvent;
  return ch;
}

function eventChannel<T>(onEvent: (e: T) => void): Channel<T> {
  const ch = new Channel<T>();
  ch.onmessage = onEvent;
  return ch;
}

function dataChannel(onData: PaneDataHandler): Channel<ArrayBuffer | number[]> {
  const ch = new Channel<ArrayBuffer | number[]>();
  ch.onmessage = (msg) => {
    if (msg instanceof ArrayBuffer) onData(new Uint8Array(msg));
    else if (Array.isArray(msg)) onData(Uint8Array.from(msg));
  };
  return ch;
}

export const tauriBackend: Backend = {
  kind: "tauri",

  sessionsList: () => invoke<Session[]>("sessions_list"),
  sessionSave: (session) => invoke<Session>("session_save", { session }),
  sessionDelete: (id) => invoke("session_delete", { id }),
  folderRename: (from, to) => invoke("folder_rename", { from, to }),
  folderDelete: (path) => invoke("folder_delete", { path }),
  settingsGet: () => invoke<Settings>("settings_get"),
  settingsSet: (settings) => invoke("settings_set", { settings }),
  shareExport: (sessionIds, withUsers) => invoke<ShareExported | null>("share_export", { sessionIds, withUsers }),
  sharePickFile: () => invoke<{ token: string } | null>("share_pick_file"),
  sharePreview: (token, code) => invoke<ImportPreview>("share_preview", { token, code }),
  shareCommit: (token, selectedIds, user) => invoke<ImportResult>("share_commit", { token, selectedIds, user }),
  openRequestsSubscribe: (onEvent) => invoke("open_requests_subscribe", { events: eventChannel<OpenRequest>(onEvent) }),
  agentSubscribe: (onEvent) => invoke("agent_subscribe", { events: eventChannel<AgentEvent>(onEvent) }),
  agentReply: (requestId, paneId, error) => invoke("agent_reply", { requestId, paneId, error }),
  agentInfo: () => invoke<AgentInfo>("agent_info"),
  agentRevoke: (paneId) => invoke("agent_revoke", { paneId }),
  connStats: (connectionId) => invoke<HostStats>("conn_stats", { connectionId }),
  logsOpenFolder: () => invoke("logs_open_folder"),
  tabsLoad: () => invoke<string | null>("tabs_load"),
  tabsSave: (data) => invoke("tabs_save", { data }),
  credentialSet: (sessionId, secret) => invoke<string>("credential_set", { sessionId, secret }),
  credentialClear: (sessionId) => invoke("credential_clear", { sessionId }),

  connect: (sessionId, onEvent) => invoke("connect", { sessionId, events: connChannel(onEvent) }),
  quickConnect: (target, onEvent) => invoke("quick_connect", { target, events: connChannel(onEvent) }),
  disconnect: (connectionId) => invoke("disconnect", { connectionId }),
  promptReply: (promptId, reply) => invoke("prompt_reply", { promptId, reply }),
  shellOpen: (connectionId, cols, rows, onData) =>
    invoke("shell_open", { connectionId, cols, rows, data: dataChannel(onData) }),
  localShellList: () => invoke<LocalShell[]>("local_shell_list"),
  localShellOpen: (shellId, cols, rows, onData) =>
    invoke("local_shell_open", { shellId, cols, rows, data: dataChannel(onData) }),
  // pane_write takes `data: number[]` in IPC v0.
  paneWrite: (paneId, data) => invoke("pane_write", { paneId, data: Array.from(data) }),
  paneResize: (paneId, cols, rows) => invoke("pane_resize", { paneId, cols, rows }),
  paneClose: (paneId) => invoke("pane_close", { paneId }),
  shellIntegrationEnable: (paneId, shell) => invoke("shell_integration_enable", shell ? { paneId, shell } : { paneId }),

  sftpList: (connectionId, path) => invoke<{ path: string; entries: FileEntry[] }>("sftp_list", { connectionId, path }),
  sftpMkdir: (connectionId, path) => invoke("sftp_mkdir", { connectionId, path }),
  sftpRename: (connectionId, from, to) => invoke("sftp_rename", { connectionId, from, to }),
  sftpDelete: (connectionId, path, recursive) => invoke("sftp_delete", { connectionId, path, recursive }),
  pickUploadFiles: () => invoke<UploadPick | null>("pick_upload_files"),
  pickDownloadDir: () => invoke<DownloadPick | null>("pick_download_dir"),
  sftpUpload: (connectionId, pickToken, remoteDir) => invoke<string[]>("sftp_upload", { connectionId, pickToken, remoteDir }),
  sftpDownload: (connectionId, remotePaths, pickToken) =>
    invoke<string[]>("sftp_download", { connectionId, remotePaths, pickToken }),
  transferCancel: (transferId) => invoke("transfer_cancel", { transferId }),
  transferResolve: (transferId, choice) => invoke("transfer_resolve", { transferId, choice }),
  dropSubscribe: (onEvent) => invoke("drop_subscribe", { events: eventChannel<DropEvent>(onEvent) }),

  remoteEditOpen: (connectionId, remotePath, onEvent) =>
    invoke<RemoteEditInfo>("remote_edit_open", { connectionId, remotePath, events: eventChannel<RemoteEditEvent>(onEvent) }),
  remoteEditUpload: (editId, force) => invoke<string[]>("remote_edit_upload", { editId, force }),
  remoteEditClose: (editId) => invoke("remote_edit_close", { editId }),

  forwardStart: (connectionId, forwardId) => invoke("forward_start", { connectionId, forwardId }),
  forwardStop: (connectionId, forwardId) => invoke("forward_stop", { connectionId, forwardId }),
  forwardsStatus: (connectionId) => invoke<ForwardStatus[]>("forwards_status", { connectionId }),

  importPickFile: () => invoke<{ token: string } | null>("import_pick_file"),
  importDetect: () => invoke<{ token: string; path: string }[]>("import_detect"),
  importPreview: (token) => invoke<ImportPreview>("import_preview", { token }),
  importCommit: (token, selectedIds, passwords) => invoke<ImportResult>("import_commit", { token, selectedIds, passwords }),

  fontsList: () => invoke<FontInfo[]>("fonts_list"),
  openExternal: (url) => invoke("open_external", { url }),
  toggleFullscreen: async () => {
    const w = getCurrentWindow();
    await w.setFullscreen(!(await w.isFullscreen()));
  },
};
