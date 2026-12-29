# Interface contract (frontend and Rust)

Every command, event and shared type. Change this file together with the code. Rust serializes with
`serde(rename_all = "camelCase")`; unions are `{ "kind": "...", ... }`.

No command ever returns a password, passphrase or private key ([security-requirements.md](security-requirements.md)
S1, S14). Ids are UUID strings made by Rust; an unknown id fails with `notFound`.

Adding a command touches `src-tauri/src/lib.rs`, `src-tauri/build.rs`,
`src-tauri/capabilities/default.json`, this file, and `backend.ts`, `tauri.ts`, `types.ts` and
`mock/index.ts` in `frontend/src/ipc/`. Tests fail if one of the Rust lists is missed.

## Shared types

```ts
type Id = string;                       // uuid
type AppError = { code: ErrorCode; message: string };   // message is user-safe, never contains secrets
type ErrorCode = "notFound" | "invalidInput" | "authFailed" | "hostKeyRejected" | "hostKeyChanged"
               | "network" | "timeout" | "permissionDenied" | "alreadyExists" | "cancelled"
               | "unsupported" | "storeUnavailable" | "internal";

type AuthConfig =
  | { kind: "agent" }
  | { kind: "key"; keyPath: string; certPath?: string; credentialId?: Id }   // credentialId = saved passphrase; certPath set = OpenSSH certificate auth (there is no separate "cert" kind)
  | { kind: "password"; credentialId?: Id }                                  // absent = prompt every time
  | { kind: "interactive" };

type Forward = { id: Id; kind: "local" | "remote" | "dynamic";
                 bindHost: string; bindPort: number;          // bindHost defaults to 127.0.0.1
                 targetHost?: string; targetPort?: number;    // absent for dynamic
                 autoStart: boolean;
                 allowNonLoopback?: boolean };                // must be true for a bindHost other than loopback (docs/security-requirements.md S8); the UI warns before setting it

type Session = { id: Id; name: string; folder: string;        // folder: "/"-separated path, "" = root
                 host: string; port: number; user: string; auth: AuthConfig;
                 jump: Id[];                                   // session ids, first hop first
                 forwards: Forward[];
                 env: "production" | "staging" | "dev" | null;
                 followCwd: boolean; x11: boolean; agentForward: boolean; legacyAlgos: boolean;
                 startupCommand?: string;
                 icon?: string; color?: string };              // names from a fixed list or of a custom icon, not URLs or CSS

type Settings = { layout: "classic" | "editor" | "native" | "rail";
                  theme: string;                               // theme id, or "auto"
                  autoDark: string; autoLight: string;         // theme ids used when theme = "auto"
                  terminalTheme: string | null;                // null = follow theme
                  fonts: { ui: string | null;            // family name; null = the layout's default
                           terminal: string | null;      // null = default (JetBrains Mono, bundled)
                           uiSize: number;               // px, 11-18, default 13
                           terminalSize: number;         // px, 8-32, default 14
                           terminalLineHeight: number;   // 1.0-2.0, default 1.2
                           terminalLetterSpacing: number;// px, -1 to 4, default 0
                           ligatures: boolean;           // default false
                           boldIsBright: boolean };      // default false
                  cursor: { style: "bar" | "block" | "underline"; blink: boolean };   // default bar, blinking
                  scrollback: number;
                  copyOnSelect: boolean; rightClickPaste: boolean;
                  keybindings: Record<string, string | null> };   // command id -> chord such as "Ctrl+Shift+D"; only overrides of the defaults are stored; null = unbound. Rust validates ids and chord syntax and bounds the map size.
// Also in Settings:
//   folderStyles: Record<string, { icon?: string; color?: string }>   folder path -> look
//   customIcons: Record<string, { name: string; data: string }>   icon name -> image; at most 64, PNG data URLs only, 32 KiB each
//   highlights: { enabled: boolean; rules: { words: string[]; color: string }[] }
//   snippets: { id: Id; title: string; command: string; run: boolean }[]   plain text on disk, never a secret
//   restoreTabs: boolean (default true); serverStats: boolean (default true)
//   sessionLogs: { enabled: boolean (default false); keepDays: number (default 14) }
//   agentControl: { enabled: boolean (default false); ask: boolean (default true) }

type FileEntry = { name: string; kind: "file" | "dir" | "symlink" | "other";
                   size: number; modified: number | null;      // unix seconds
                   mode: number | null; linkTarget?: string };
```

## Commands (`invoke`), all return `Result<T, AppError>`

Sessions and settings (termpeek-store)
- `sessions_list() -> Session[]`
- `session_save(session: Session) -> Session` (empty id creates)
  `session_save` ignores any `auth.credentialId` sent by the frontend and keeps the stored one; only `credential_set`/`credential_clear` change credentials, so the UI cannot point one session at another's secret.
- `session_delete(id)`, `folder_rename(from, to)` (merges into an existing folder), `folder_delete(path)`
  Opening a sessions file written by a newer app version fails with `unsupported`; a corrupt file is backed up and reported, never overwritten.
- `settings_get() -> Settings`, `settings_set(settings: Settings)`
- `tabs_load() -> string | null`, `tabs_save(data: string)`: the open tabs, as JSON written and read by the frontend (`tabs.json`, bounded). Names, session ids and split layout; never terminal contents.
- `logs_open_folder()` opens the session log folder in the file manager.
- `credential_set(sessionId, secret: string) -> Id` (the only inbound secret path), `credential_clear(sessionId)`

Connections and terminals (termpeek-core)
- `connect(sessionId, events: Channel<ConnEvent>) -> { connectionId }`. Reuses a live connection for the same session.
- `quick_connect(target: string, events) -> { connectionId }` where target is `user@host[:port]`.
- `disconnect(connectionId)`
- `prompt_reply(promptId, reply: PromptReply)` answers a `prompt` event. Prompt ids are single-use. Replying `accept` to `hostKeyChanged` fails with `permissionDenied`; a reply of the wrong kind cancels the prompt.
- `conn_stats(connectionId) -> HostStats`: load, memory and disk of a Linux server, read with one fixed read-only command.
- `shell_open(connectionId, cols, rows, data: Channel<ArrayBuffer>) -> { paneId }`
- `local_shell_list() -> { id, name, path }[]`, `local_shell_open(shellId, cols, rows, data) -> { paneId }`
- `pane_write(paneId, data: number[])` (v0; a raw-bytes variant may replace it later if typing latency needs it), `pane_resize(paneId, cols, rows)`, `pane_close(paneId)`
- `shell_integration_enable(paneId, shell?: "bash" | "zsh" | "fish")` sends the OSC 7 prompt hook (docs/design.md, "Files and folder tracking"); when `shell` is absent Rust detects the login shell.

Files (termpeek-core)
- `sftp_list(connectionId, path) -> { path: string /* canonical */, entries: FileEntry[], truncated: boolean }`
- `sftp_mkdir(connectionId, path)`, `sftp_rename(connectionId, from, to)`, `sftp_delete(connectionId, path, recursive)`
- `pick_upload_files() -> { token: Id; names: string[] } | null` and `pick_download_dir() -> { token: Id; label: string } | null` open native dialogs from Rust. A token is single-use and maps to real paths held in Rust; the frontend never sees or supplies a local path.
- `sftp_upload(connectionId, pickToken, remoteDir) -> transferId[]`
- `drop_subscribe(events: Channel<DropEvent>)`: files dropped on the window from the OS. Rust turns the dropped paths into a single-use upload token owned by the window and sends `{ token, names, x, y }` (names and CSS-pixel position only, never paths); enter/over/leave events carry positions only. The frontend passes the token to `sftp_upload` when the drop landed on the remote file list, otherwise it expires. (The built-in `tauri://drag-drop` events carry full paths, which is why `core:event:default` is not granted.)
- `remote_edit_open(connectionId, remotePath, events: Channel<EditEvent>) -> { editId }`: downloads a regular text file (at most 10 MiB, no NUL bytes in the first 8 KiB, not an executable type) into a private temp folder and opens it with the system's default app. Events: `changed` (the local copy was saved), `closed`. The local path never reaches the webview.
- `remote_edit_upload(editId, force)`: uploads the local copy back over the remote file (after the user confirmed in the UI). Without `force` it fails with `alreadyExists` if the file changed on the server since it was opened.
- `remote_edit_close(editId)`: stops watching and deletes the temp folder (also done on disconnect, window close and app exit). At most 32 edits at once.
- `sftp_download(connectionId, remotePaths: string[], pickToken) -> transferId[]`
- `transfer_cancel(transferId)`, `transfer_resolve(transferId, choice: "overwrite" | "skip" | "rename")`

Misc
- `fonts_list() -> { family: string; monospace: boolean; bundled: boolean }[]` installed font families (names only; Rust enumerates, bounded count and name length). Family names are applied as CSS font-family values after validation (letters, digits, spaces, hyphens, bounded length); font files are never loaded from a user-supplied path or URL.
- `open_external(url)` opens a link in the system browser. Rust accepts only `http:` and `https:` URLs of bounded length and rejects everything else.

Tunnels
- `forward_start(connectionId, forwardId) -> ForwardStatus`, `forward_stop(connectionId, forwardId)`, `forwards_status(connectionId) -> ForwardStatus[]`

Import (termpeek-import)
- `import_pick_file() -> { token } | null` native dialog (null on cancel); `import_detect() -> { token, path }[]` finds MobaXterm.ini in standard places, and lists `~/.ssh/config` when present.
- `import_preview(token) -> ImportPreview` where `ImportPreview = { candidates: ImportCandidate[]; warnings: string[] }` and `ImportCandidate = { id: string; name: string; folder: string; host: string; port: number; user: string; supported: boolean; warnings: string[] }`. No secrets. `supported: false` marks types not imported yet (RDP, VNC, telnet).
- `import_commit(token, selectedIds: string[], passwords: { mode: "skip" } | { mode: "decrypt"; masterPassword: string })   /* decrypt is refused unless the build has the feature AND a master-password verifier is available; unverified results are never saved */ -> { imported, skipped, warnings }`

Sharing (`src-tauri/src/ipc/share.rs`)
- `share_export(sessionIds, withUsers) -> { code, count } | null`: asks where to save, writes an age file encrypted with a code made in Rust. The code is returned once and not stored. Jump hosts are included; passwords, keys, key paths and startup commands are not.
- `share_pick_file() -> { token } | null`, `share_preview(token, code) -> ImportPreview`, `share_commit(token, selectedIds, user) -> ImportResult`. `user` fills in entries shared without a user name.

Links and commands (`openreq.rs`)
- `open_requests_subscribe(events: Channel<OpenRequest>)`: `{ kind: "connect"; target: "user@host:port"; sessionIds: Id[] } | { kind: "refused"; reason }`, from `termpeek user@host`, ssh:// links and second starts. The UI must ask before connecting.

AI agents (`agent.rs`, `mcp.rs`; only while `agentControl.enabled`)
- `agent_subscribe(events: Channel<AgentEvent>)`: `{ kind: "open"; requestId; agent; sessionId }` (open a tab for it, after asking the user), `{ kind: "typed"; paneId; agent; text }`, `{ kind: "close"; paneId }`.
- `agent_reply(requestId, paneId | null, error | null)` answers `open`.
- `agent_info() -> { available, running, problem: string | null, program }`; `program` is what an agent starts with the argument `mcp`.
- `agent_revoke(paneId | null)`: Stop. Interrupts what the agent was running and takes the terminal back; null = all.

## Events

```ts
type ConnEvent =
  | { kind: "state"; state: "connecting" | "authenticating" | "connected" | "disconnected"; hop?: string; reason?: string }   // hop names the jump host concerned, including which hop dropped
  | { kind: "prompt"; promptId: Id; prompt: Prompt }
  | { kind: "cwd"; paneId: Id; path: string; reachable: boolean }
  | { kind: "title"; paneId: Id; title: string }               // from the terminal title sequence; bounded length, control characters stripped in Rust, rendered as text only; emitted for remote panes only
  | { kind: "forward"; status: ForwardStatus }
  | { kind: "transfer"; transfer: TransferStatus }
  | { kind: "x11"; state: "active" | "off" | "noServer" | "refused" }   // only for sessions with x11 on, when the state changes as shells open and end. active: the server forwards X11 for an open shell; off: the last such shell ended; noServer: no X server on this computer; refused: the SSH server said no. The shell opens in every case. Replayed when `connect` reuses a connection
  | { kind: "connInfo"; hops: { host: string; port: number; keyType: string; fingerprint: string }[];   // first hop first, target last
      authMethod: string; certValidUntil?: number; legacyAlgos: boolean };

// Every prompt also carries `hop: string` (the host:port being authenticated), so jump-host prompts are unambiguous.
type Prompt =
  | { kind: "hostKeyUnknown"; host: string; port: number; keyType: string; fingerprint: string }
  | { kind: "hostKeyChanged"; host: string; port: number; keyType: string; fingerprint: string; knownFingerprint: string } // informational; cannot be accepted from this dialog
  | { kind: "password"; host: string; user: string; canSave: boolean }
  | { kind: "passphrase"; keyPath: string; canSave: boolean }
  | { kind: "interactive"; name: string; instructions: string; fields: { prompt: string; echo: boolean }[] };

type PromptReply =
  | { kind: "accept"; remember: boolean }
  | { kind: "reject" }
  | { kind: "secret"; value: string; save: boolean }
  | { kind: "answers"; values: string[] };

type ForwardStatus = { forwardId: Id; state: "stopped" | "starting" | "active" | "error"; error?: string; boundPort?: number; bytesIn: number; bytesOut: number; connections: number };
type TransferStatus = { transferId: Id; direction: "upload" | "download"; name: string; bytesDone: number; bytesTotal: number | null;
                        state: "queued" | "running" | "conflict" | "done" | "skipped" | "error" | "cancelled"; error?: string;
                        filesDone?: number; skippedCount?: number;   // folder transfers; symlinks and unsafe names are skipped and counted
                        conflictName?: string };
```

Terminal output arrives on the per-pane `data` channel as raw bytes. Pane exit is a final zero-length message followed by channel close.

## Frontend rule

Only `frontend/src/ipc/` may call `invoke`. It exports one typed `Backend` interface with two implementations: `tauriBackend` (real) and `mockBackend` (in-browser fake with canned sessions, a scripted fake shell and fake file tree), selected by `window.__TAURI_INTERNALS__` presence. The mock lets the whole UI run with `npm run dev` in an ordinary browser.
