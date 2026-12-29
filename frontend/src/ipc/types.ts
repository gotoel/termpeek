// Types mirroring docs/ipc.md (version 0). Keep in sync with that file; once
// the Rust side generates TS bindings (specta / ts-rs), replace this file with
// the generated one and keep the names.

export type Id = string;

export type ErrorCode =
  | "notFound"
  | "invalidInput"
  | "authFailed"
  | "hostKeyRejected"
  | "hostKeyChanged"
  | "network"
  | "timeout"
  | "permissionDenied"
  | "alreadyExists"
  | "cancelled"
  | "unsupported"
  | "storeUnavailable"
  | "internal";

export type AppError = { code: ErrorCode; message: string };

export type AuthConfig =
  | { kind: "agent" }
  | { kind: "key"; keyPath: string; certPath?: string; credentialId?: Id }
  | { kind: "password"; credentialId?: Id }
  | { kind: "interactive" };

export type ForwardKind = "local" | "remote" | "dynamic";

export type Forward = {
  id: Id;
  kind: ForwardKind;
  bindHost: string;
  bindPort: number;
  targetHost?: string;
  targetPort?: number;
  autoStart: boolean;
};

export type EnvTag = "production" | "staging" | "dev" | null;

export type Session = {
  id: Id;
  name: string;
  folder: string;
  host: string;
  port: number;
  user: string;
  auth: AuthConfig;
  jump: Id[];
  forwards: Forward[];
  env: EnvTag;
  followCwd: boolean;
  x11: boolean;
  agentForward: boolean;
  legacyAlgos: boolean;
  startupCommand?: string;
  /** Icon and colour names (theme/tags.ts); absent = the folder's. */
  icon?: string;
  color?: string;
};

export type LayoutId = "classic" | "editor" | "native" | "rail";

export type Settings = {
  layout: LayoutId;
  theme: string;
  autoDark: string;
  autoLight: string;
  terminalTheme: string | null;
  fonts: FontSettings;
  cursor: CursorSettings;
  scrollback: number;
  copyOnSelect: boolean;
  rightClickPaste: boolean;
  /** Command id -> chord such as "Ctrl+Shift+D"; only overrides of the defaults; null = unbound. */
  keybindings: Record<string, string | null>;
  /** Folder path -> icon and colour names. */
  folderStyles: Record<string, { icon?: string; color?: string }>;
  /** Icon name -> picture the user added (theme/customIcons.ts). */
  customIcons: Record<string, CustomIcon>;
  highlights: Highlights;
  snippets: Snippet[];
  /** Bring back the open tabs at the next start. */
  restoreTabs: boolean;
  /** Show load, memory and disk of the connected server. */
  serverStats: boolean;
  sessionLogs: { enabled: boolean; keepDays: number };
  /** Control by AI agents over MCP. `ask`: confirm the first time an agent opens a server. */
  agentControl: { enabled: boolean; ask: boolean };
};

/** `data` is a small PNG as a data: URL. */
export type CustomIcon = { name: string; data: string };

/** Words shown in a colour in terminals (whole words, any case). */
export type HighlightRule = { words: string[]; color: string };
export type Highlights = { enabled: boolean; rules: HighlightRule[] };

/** A saved command; `run` also presses Enter. Plain text on disk: never a secret. */
export type Snippet = { id: string; title: string; command: string; run: boolean };

export type FontSettings = {
  /** Family name; null = the layout's default. */
  ui: string | null;
  /** Family name; null = JetBrains Mono (bundled). */
  terminal: string | null;
  uiSize: number;
  terminalSize: number;
  terminalLineHeight: number;
  terminalLetterSpacing: number;
  ligatures: boolean;
  boldIsBright: boolean;
};

export type CursorSettings = { style: "bar" | "block" | "underline"; blink: boolean };

export type FontInfo = { family: string; monospace: boolean; bundled: boolean };

export type FileEntry = {
  name: string;
  kind: "file" | "dir" | "symlink" | "other";
  size: number;
  modified: number | null;
  mode: number | null;
  linkTarget?: string;
};

export type ConnState = "connecting" | "authenticating" | "connected" | "disconnected";

/** Every prompt carries `hop`, the host:port being authenticated. */
export type Prompt = PromptBody & { hop: string };

export type PromptBody =
  | { kind: "hostKeyUnknown"; host: string; port: number; keyType: string; fingerprint: string }
  | {
      kind: "hostKeyChanged";
      host: string;
      port: number;
      keyType: string;
      fingerprint: string;
      knownFingerprint: string;
    }
  | { kind: "password"; host: string; user: string; canSave: boolean }
  | { kind: "passphrase"; keyPath: string; canSave: boolean }
  | {
      kind: "interactive";
      name: string;
      instructions: string;
      fields: { prompt: string; echo: boolean }[];
    };

export type PromptReply =
  | { kind: "accept"; remember: boolean }
  | { kind: "reject" }
  | { kind: "secret"; value: string; save: boolean }
  | { kind: "answers"; values: string[] };

export type ForwardStatus = {
  forwardId: Id;
  state: "stopped" | "starting" | "active" | "error";
  error?: string;
  bytesIn: number;
  bytesOut: number;
  connections: number;
};

export type TransferStatus = {
  transferId: Id;
  direction: "upload" | "download";
  name: string;
  bytesDone: number;
  bytesTotal: number | null;
  state: "queued" | "running" | "conflict" | "done" | "error" | "cancelled";
  error?: string;
};

export type ConnEvent =
  | { kind: "state"; state: ConnState; hop?: string; reason?: string }
  | { kind: "prompt"; promptId: Id; prompt: Prompt }
  | { kind: "cwd"; paneId: Id; path: string; reachable: boolean }
  | { kind: "forward"; status: ForwardStatus }
  | { kind: "transfer"; transfer: TransferStatus }
  | { kind: "title"; paneId: Id; title: string }
  | { kind: "x11"; state: X11State }
  | {
      kind: "connInfo";
      hops: ConnHop[];
      authMethod: string;
      certValidUntil?: number;
      legacyAlgos: boolean;
      /** Negotiated key exchange, e.g. mlkem768x25519-sha256 (empty if unknown). */
      kex: string;
      cipher: string;
      /** Key exchange is a post-quantum hybrid (ML-KEM or sntrup761). */
      postQuantum: boolean;
    };

/** Whether remote X11 apps can reach the local X server; sent only for sessions with X11 on. */
export type X11State = "active" | "off" | "noServer" | "refused";

export type ConnHop = { host: string; port: number; keyType: string; fingerprint: string };
export type ConnInfo = Omit<Extract<ConnEvent, { kind: "connInfo" }>, "kind">;

export type LocalShell = { id: Id; name: string; path: string };

export type ImportCandidate = {
  id: string;
  name: string;
  folder: string;
  host: string;
  port: number;
  user: string;
  supported: boolean;
  warnings: string[];
};

export type ImportPreview = {
  candidates: ImportCandidate[];
  warnings: string[];
  /** Encrypted saved passwords in the file (MobaXterm). */
  savedPasswords: number;
  /** Whether this build can decrypt them. */
  canDecrypt: boolean;
};

export type UploadPick = { token: Id; names: string[] };
export type DownloadPick = { token: Id; label: string };

/** `remote_edit_open` result. The local temp copy's path stays in Rust. */
export type RemoteEditInfo = { editId: Id; connectionId: Id; remotePath: string; name: string; host: string };

/** Events on an edit's channel: the local copy was saved, or the edit ended (connection closed). */
export type RemoteEditEvent = { kind: "changed"; editId: Id } | { kind: "closed"; editId: Id; reason: string };

/**
 * OS drag-and-drop over the window. x/y are CSS pixels from the window's top-left. A drop carries a
 * single-use upload token (like `pickUploadFiles`) and bare names, never paths.
 */
export type DropEvent =
  | { kind: "enter"; x: number; y: number; count: number }
  | { kind: "over"; x: number; y: number }
  | { kind: "leave" }
  | { kind: "drop"; token: Id; names: string[]; x: number; y: number };

export type ShellKind = "bash" | "zsh" | "fish";

export type ImportPasswords = { mode: "skip" } | { mode: "decrypt"; masterPassword: string };

export type ImportResult = { imported: number; skipped: number; warnings: string[] };

export type TransferChoice = "overwrite" | "skip" | "rename";

export function isAppError(e: unknown): e is AppError {
  return (
    typeof e === "object" &&
    e !== null &&
    typeof (e as { code?: unknown }).code === "string" &&
    typeof (e as { message?: unknown }).message === "string"
  );
}

export function errorMessage(e: unknown): string {
  if (isAppError(e)) return e.message;
  if (e instanceof Error) return e.message;
  return String(e);
}

/** What a server says about itself. Sizes in bytes, uptime in seconds, cpu in percent (absent on the first call). */
export type HostStats = { cpu?: number; load?: number; cores?: number; memUsed?: number; memTotal?: number; diskUsed?: number; diskTotal?: number; uptime?: number };

/** From the command line or an ssh:// link; `target` is user@host:port. */
export type OpenRequest = { kind: "connect"; target: string; sessionIds: Id[] } | { kind: "refused"; reason: string };

/** `code` opens the exported file; shown once. */
export type ShareExported = { code: string; count: number };

export type AgentEvent =
  | { kind: "open"; requestId: Id; agent: string; sessionId: Id }
  | { kind: "typed"; paneId: Id; agent: string; text: string }
  | { kind: "close"; paneId: Id }
  /** The agent no longer waits for this `open`. */
  | { kind: "cancel"; requestId: Id };

export type AgentInfo = { available: boolean; running: boolean; problem: string | null; program: string };
