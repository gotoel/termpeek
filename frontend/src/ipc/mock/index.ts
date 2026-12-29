import type { Backend, ConnEventHandler, PaneDataHandler } from "../backend";
import type {
  AppError,
  ConnEvent,
  DropEvent,
  ErrorCode,
  ForwardStatus,
  Id,
  ImportCandidate,
  ImportPreview,
  PromptBody,
  PromptReply,
  RemoteEditEvent,
  RemoteEditInfo,
  Session,
  Settings,
  TransferStatus, AgentEvent, OpenRequest } from "../types";
import { DEMO_EPOCH, LOCAL_FS_SPEC, MOCK_CERT_SECONDS_LEFT, MOCK_FIRST_CONNECT, MOCK_FONTS, MOCK_LOCAL_SHELLS, MOCK_SESSIONS, MOCK_SETTINGS, UPLOAD_CANDIDATES, remoteFsSpec } from "./data";
import { FakeFs, FsError } from "./fakeFs";
import { FakeShell, nextShellNo } from "./fakeShell";

// In-browser fake of the Rust backend. Everything is in memory; nothing
// touches the network or disk. `timeScale` 0 makes it run without delays
// (used by the unit tests).
//
// Deterministic for scripted demo recordings (docs/development.md, "Demo recordings"):
// ids come from a counter, host stats and tunnel counters follow fixed
// sequences, and nothing uses Math.random. With `demo` set (?demo=1) the
// clock is frozen too: `date`, `uptime` and new file times show a fixed time.

export type MockOptions = { timeScale?: number; demo?: boolean };

type Conn = {
  id: Id;
  session: Session;
  onEvent: ConnEventHandler;
  fs: FakeFs;
  forwards: Map<Id, ForwardStatus>;
  timers: Set<ReturnType<typeof setInterval>>;
  panes: Set<Id>;
  alive: boolean;
};

type Pane = { id: Id; shell: FakeShell; conn: Conn | null; onData: PaneDataHandler; cols: number; rows: number };

/** Test hooks on the mock (not part of Backend). */
export type MockDebug = {
  conns: Map<Id, Conn>;
  panes: Map<Id, Pane>;
  /** Simulates saving the local copy of an edit in the editor. */
  saveEdit(editId: Id): void;
  /** Simulates somebody else changing the file on the server while it is being edited. */
  changeOnServer(editId: Id): void;
  /** Simulates dropping local files at (x, y); returns the minted token, or null if no subscriber. */
  drop(names: string[], x: number, y: number): Id | null;
  /** Simulates the pointer moving over the window during a drag (or leaving it with null). */
  dragOver(pos: { x: number; y: number } | null): void;
  edits: Map<Id, MockEdit>;
  /** Simulates a link or command. */
  openRequest(r: OpenRequest): void;
  /** Simulates an agent asking for a terminal, or typing in one. Answers land in `agentReplies`. */
  agent(e: AgentEvent): void;
  agentReplies: { requestId: Id; paneId: Id | null; error: string | null }[];
  agentRevoked: (Id | null)[];
};

type MockEdit = RemoteEditInfo & { conn: Conn; onEvent: (e: RemoteEditEvent) => void; savedSize: number; changedOnServer?: boolean };

const EXEC_EXT = /\.(exe|com|bat|cmd|scr|msi|ps1|vbs|js|jar|sh|app|lnk|desktop|py)$/i;

type Transfer = TransferStatus & { conn: Conn; remotePath: string; timer?: ReturnType<typeof setInterval> };

const err = (code: ErrorCode, message: string): AppError => ({ code, message });

let idSeq = 0;
const newId = (prefix: string) => `${prefix}-${(++idSeq).toString(36).padStart(4, "0")}`;

/** Fixed pseudo-random sequence (no Math.random), so recordings repeat exactly. */
const WAVE = [12, 18, 15, 27, 22, 9, 14, 31, 24, 17, 11, 20];

const enc = new TextEncoder();
const dec = new TextDecoder();

function clone<T>(v: T): T {
  return structuredClone(v);
}

function fakeFingerprint(seed: string): string {
  let h = 2166136261;
  const out: number[] = [];
  for (let i = 0; i < 32; i++) {
    h ^= seed.charCodeAt(i % seed.length) + i;
    h = Math.imul(h, 16777619) >>> 0;
    out.push(h & 0xff);
  }
  return "SHA256:" + btoa(String.fromCharCode(...out)).replace(/=+$/, "");
}

export function createMockBackend(opts: MockOptions = {}): Backend & { _debug: MockDebug } {
  const scale = opts.timeScale ?? 1;
  const demo = !!opts.demo;
  let demoTick = 0;
  /** Wall clock, or a fixed clock that advances one second per reading in demo mode. */
  const clock = (): Date => (demo ? new Date((DEMO_EPOCH + demoTick++) * 1000) : new Date());
  const sleep = (ms: number) => new Promise<void>((r) => (scale === 0 ? queueMicrotask(r) : setTimeout(r, ms * scale)));
  const later = (ms: number, fn: () => void) => (scale === 0 ? queueMicrotask(fn) : setTimeout(fn, ms * scale));

  let sessions: Session[] = clone(MOCK_SESSIONS);
  let settings: Settings = clone(MOCK_SETTINGS);
  const answeredFirstConnect = new Set<string>();
  const knownQuickHosts = new Set<string>();
  const conns = new Map<Id, Conn>();
  const connBySession = new Map<Id, Conn>();
  const panes = new Map<Id, Pane>();
  const pendingPrompts = new Map<Id, (r: PromptReply) => void>();
  const transfers = new Map<Id, Transfer>();
  const credentials = new Map<Id, Id>();
  const uploadPicks = new Map<Id, string[]>();
  const downloadPicks = new Set<Id>();
  const edits = new Map<Id, MockEdit>();
  let tabs: string | null = null;
  let statsCalls = 0;
  let openSink: ((r: OpenRequest) => void) | null = null;
  let agentSink: ((e: AgentEvent) => void) | null = null;
  let dropSink: ((e: DropEvent) => void) | null = null;
  const nowSecs = () => Math.floor(clock().getTime() / 1000);
  const localFs = new FakeFs(LOCAL_FS_SPEC, "/home/you", nowSecs);
  const remoteFs = new Map<string, FakeFs>();

  function fsFor(s: Session): FakeFs {
    const key = `${s.user}@${s.host}`;
    let fs = remoteFs.get(key);
    if (!fs) {
      fs = new FakeFs(remoteFsSpec(s.user), `/home/${s.user}`, nowSecs);
      remoteFs.set(key, fs);
    }
    return fs;
  }

  function getConn(id: Id): Conn {
    const c = conns.get(id);
    if (!c || !c.alive) throw err("notFound", "Connection is not open");
    return c;
  }

  function ask(onEvent: ConnEventHandler, s: Session, prompt: PromptBody): Promise<PromptReply> {
    const promptId = newId("prompt");
    return new Promise((resolve) => {
      pendingPrompts.set(promptId, resolve);
      onEvent({ kind: "prompt", promptId, prompt: { ...prompt, hop: `${s.host}:${s.port}` } });
    });
  }

  async function authenticate(s: Session, onEvent: ConnEventHandler, hop?: string): Promise<void> {
    // A quick connect to a host the mock has not seen asks to trust its key once, like the real app.
    const quickFlow = s.id.startsWith("quick") && !knownQuickHosts.has(s.host) ? "hostKeyUnknown" : undefined;
    const flow = answeredFirstConnect.has(s.id) ? undefined : (MOCK_FIRST_CONNECT[s.id] ?? quickFlow);
    if (quickFlow) knownQuickHosts.add(s.host);
    onEvent({ kind: "state", state: "connecting", hop: hop ?? s.name });
    await sleep(350);
    if (flow === "hostKeyChanged") {
      const fp = fakeFingerprint(s.host + "new");
      await ask(onEvent, s, {
        kind: "hostKeyChanged",
        host: s.host,
        port: s.port,
        keyType: "ssh-ed25519",
        fingerprint: fp,
        knownFingerprint: fakeFingerprint(s.host),
      });
      onEvent({ kind: "state", state: "disconnected", reason: "Host key changed" });
      throw err("hostKeyChanged", `The host key for ${s.host} has changed. Connection refused.`);
    }
    if (flow === "hostKeyUnknown") {
      const r = await ask(onEvent, s, { kind: "hostKeyUnknown", host: s.host, port: s.port, keyType: "ssh-ed25519", fingerprint: fakeFingerprint(s.host) });
      if (r.kind !== "accept") {
        onEvent({ kind: "state", state: "disconnected", reason: "Host key rejected" });
        throw err("hostKeyRejected", "Host key was not accepted.");
      }
    }
    onEvent({ kind: "state", state: "authenticating", hop: hop ?? s.name });
    await sleep(300);
    if (flow === "password" || flow === "passphrase") {
      const prompt: PromptBody =
        flow === "password"
          ? { kind: "password", host: s.host, user: s.user, canSave: true }
          : { kind: "passphrase", keyPath: s.auth.kind === "key" ? s.auth.keyPath : "~/.ssh/id_ed25519", canSave: true };
      for (let attempt = 0; ; attempt++) {
        const r = await ask(onEvent, s, prompt);
        if (r.kind !== "secret") {
          onEvent({ kind: "state", state: "disconnected", reason: "Cancelled" });
          throw err("cancelled", "Sign-in cancelled.");
        }
        // The mock accepts anything except "wrong", to exercise the retry path.
        if (r.value !== "wrong") break;
        if (attempt >= 2) {
          onEvent({ kind: "state", state: "disconnected", reason: "Authentication failed" });
          throw err("authFailed", "Authentication failed.");
        }
      }
    }
    if (flow === "interactive") {
      const r = await ask(onEvent, s, {
        kind: "interactive",
        name: "Microsoft Entra ID",
        instructions: "To sign in, open https://microsoft.com/devicelogin and enter the code F7KQ-2MZP to authenticate. Then answer below.",
        fields: [
          { prompt: "Username: ", echo: true },
          { prompt: "Verification code: ", echo: false },
        ],
      });
      if (r.kind !== "answers") {
        onEvent({ kind: "state", state: "disconnected", reason: "Cancelled" });
        throw err("cancelled", "Sign-in cancelled.");
      }
    }
    if (flow) answeredFirstConnect.add(s.id);
  }

  async function openConnection(s: Session, onEvent: ConnEventHandler): Promise<{ connectionId: Id }> {
    const existing = connBySession.get(s.id);
    if (existing?.alive) return { connectionId: existing.id };
    for (const hopId of s.jump) {
      const hop = sessions.find((x) => x.id === hopId);
      if (!hop) throw err("notFound", "Jump host session not found");
      await authenticate(hop, onEvent, hop.name);
    }
    await authenticate(s, onEvent);
    const c: Conn = {
      id: newId("conn"),
      session: s,
      onEvent,
      fs: fsFor(s),
      forwards: new Map(s.forwards.map((f) => [f.id, { forwardId: f.id, state: "stopped", bytesIn: 0, bytesOut: 0, connections: 0 }])),
      timers: new Set(),
      panes: new Set(),
      alive: true,
    };
    conns.set(c.id, c);
    connBySession.set(s.id, c);
    onEvent({ kind: "state", state: "connected" });
    const route = [...s.jump.map((id) => sessions.find((x) => x.id === id)).filter((x): x is Session => !!x), s];
    onEvent({
      kind: "connInfo",
      hops: route.map((h) => ({ host: h.host, port: h.port, keyType: "ssh-ed25519", fingerprint: fakeFingerprint(h.host) })),
      authMethod: s.auth.kind === "key" ? "publickey (key file)" : s.auth.kind === "agent" ? "publickey (agent)" : s.auth.kind === "password" ? "password" : "keyboard-interactive",
      ...(s.auth.kind === "key" && s.auth.certPath
        ? { certValidUntil: (demo ? DEMO_EPOCH : Math.floor(Date.now() / 1000)) + MOCK_CERT_SECONDS_LEFT }
        : {}),
      legacyAlgos: s.legacyAlgos,
      kex: s.legacyAlgos ? "diffie-hellman-group14-sha1" : "mlkem768x25519-sha256",
      cipher: s.legacyAlgos ? "aes128-ctr" : "chacha20-poly1305@openssh.com",
      postQuantum: !s.legacyAlgos,
    });
    for (const f of s.forwards) if (f.autoStart) later(400, () => void startForward(c, f.id).catch(() => undefined));
    return { connectionId: c.id };
  }

  function emitForward(c: Conn, st: ForwardStatus) {
    c.forwards.set(st.forwardId, st);
    c.onEvent({ kind: "forward", status: { ...st } });
  }

  async function startForward(c: Conn, forwardId: Id) {
    const f = c.session.forwards.find((x) => x.id === forwardId);
    const st = c.forwards.get(forwardId);
    if (!f || !st) throw err("notFound", "Unknown forward");
    if (st.state === "active" || st.state === "starting") return;
    emitForward(c, { ...st, state: "starting", error: undefined });
    await sleep(300);
    if (f.bindPort < 1024 && f.bindHost === "127.0.0.1") {
      emitForward(c, { ...st, state: "error", error: `Permission denied binding 127.0.0.1:${f.bindPort}` });
      return;
    }
    emitForward(c, { ...st, state: "active", error: undefined, connections: 1 });
    if (scale === 0) return;
    let n = 0;
    const timer = setInterval(() => {
      const w = WAVE[n++ % WAVE.length]!;
      const cur = c.forwards.get(forwardId);
      if (!c.alive || !cur || cur.state !== "active") {
        clearInterval(timer);
        c.timers.delete(timer);
        return;
      }
      emitForward(c, {
        ...cur,
        bytesIn: cur.bytesIn + w * 3000,
        bytesOut: cur.bytesOut + w * 300,
        connections: 1 + (w % 3),
      });
    }, 1500);
    c.timers.add(timer);
  }

  function emitTransfer(t: Transfer) {
    const { conn, remotePath: _r, timer: _t, ...status } = t;
    conn.onEvent({ kind: "transfer", transfer: status });
  }

  function runTransfer(t: Transfer, onDone: () => void) {
    t.state = "running";
    emitTransfer(t);
    const total = t.bytesTotal ?? 1;
    const step = () => {
      if (t.state !== "running") return;
      t.bytesDone = Math.min(total, t.bytesDone + Math.max(1, Math.floor(total / 12)));
      if (t.bytesDone >= total) {
        t.state = "done";
        if (t.timer) clearInterval(t.timer);
        onDone();
      }
      emitTransfer(t);
    };
    if (scale === 0) {
      t.bytesDone = total;
      t.state = "done";
      onDone();
      emitTransfer(t);
      return;
    }
    t.timer = setInterval(step, 250);
  }

  /** Like the real backend: on with the first shell, off with the last. */
  function onX11(c: Conn, opened: boolean) {
    if (!c.session.x11 || !c.alive) return;
    if (opened && c.panes.size === 1) c.onEvent({ kind: "x11", state: "active" });
    if (!opened && c.panes.size === 0) c.onEvent({ kind: "x11", state: "off" });
  }

  function makePane(conn: Conn | null, user: string, host: string, fs: FakeFs, cols: number, rows: number, onData: PaneDataHandler, startDir?: string): Id {
    const id = newId("pane");
    const shell = new FakeShell({
      user,
      host,
      fs,
      shellNo: nextShellNo(),
      startDir,
      cols,
      clock,
      // A zero-length chunk means "pane exited" on the data channel, so never send empty output.
      write: (text) => {
        if (text) onData(enc.encode(text));
      },
      onCwd: conn
        ? (path) => {
            conn.onEvent({ kind: "cwd", paneId: id, path, reachable: true });
            conn.onEvent({ kind: "title", paneId: id, title: `${user}@${host}: ${path}` });
          }
        : undefined,
      onExit: () => {
        later(10, () => {
          onData(new Uint8Array(0));
          panes.delete(id);
          conn?.panes.delete(id);
          if (conn) onX11(conn, false);
        });
      },
    });
    panes.set(id, { id, shell, conn, onData, cols, rows });
    conn?.panes.add(id);
    later(30, () => shell.start());
    return id;
  }

  function importCandidates(): ImportCandidate[] {
    const c = (id: string, name: string, folder: string, host: string, user: string, port: number, supported: boolean, warnings: string[] = []): ImportCandidate => ({
      id,
      name,
      folder,
      host,
      port,
      user,
      supported,
      warnings,
    });
    return [
      c("imp-1", "acme-web-01", "Clients", "web01.acme.example", "ops", 22, true),
      c("imp-2", "acme-db", "Clients", "10.9.0.4", "ops", 22, true, ["Private key _ProfileDir_\\keys\\acme.ppk not found; choose a key after import."]),
      c("imp-3", "acme-rdp", "Clients", "10.9.0.20", "Administrator", 3389, false, ["RDP sessions are not imported yet."]),
      c("imp-4", "lab-gw", "Lab", "gw.lab.example", "root", 2222, true, []),
      c("imp-5", "lab-switch", "Lab", "10.0.0.2", "admin", 23, false, ["Telnet sessions are not imported yet."]),
    ];
  }

  const mock: Backend & { _debug: MockDebug } = {
    kind: "mock",
    _debug: {
      conns,
      panes,
      edits,
      openRequest: (r) => openSink?.(r),
      agent: (e) => agentSink?.(e),
      agentReplies: [],
      agentRevoked: [],
      saveEdit(editId) {
        const e = edits.get(editId);
        if (!e) return;
        e.savedSize += 17;
        e.onEvent({ kind: "changed", editId });
      },
      changeOnServer(editId) {
        const e = edits.get(editId);
        if (e) e.changedOnServer = true;
      },
      drop(names, x, y) {
        if (!dropSink) return null;
        const token = newId("pick");
        uploadPicks.set(
          token,
          names.map((n) => `/home/you/Desktop/${n}`),
        );
        dropSink({ kind: "drop", token, names, x, y });
        return token;
      },
      dragOver(pos) {
        dropSink?.(pos ? { kind: "over", ...pos } : { kind: "leave" });
      },
    },

    async sessionsList() {
      return clone(sessions);
    },
    async sessionSave(session) {
      const s = clone(session);
      if (!s.name.trim() || !s.host.trim()) throw err("invalidInput", "Name and host are required.");
      if (!s.id) s.id = newId("s");
      s.forwards = s.forwards.map((f) => (f.id ? f : { ...f, id: newId("f") }));
      const i = sessions.findIndex((x) => x.id === s.id);
      if (i >= 0) sessions[i] = s;
      else sessions.push(s);
      return clone(s);
    },
    async sessionDelete(id) {
      if (!sessions.some((s) => s.id === id)) throw err("notFound", "Session not found");
      sessions = sessions.filter((s) => s.id !== id);
    },
    async folderRename(from, to) {
      sessions = sessions.map((s) =>
        s.folder === from || s.folder.startsWith(from + "/") ? { ...s, folder: to + s.folder.slice(from.length) } : s,
      );
    },
    async folderDelete(path) {
      sessions = sessions.filter((s) => !(s.folder === path || s.folder.startsWith(path + "/")));
    },
    async settingsGet() {
      return clone(settings);
    },
    async settingsSet(next) {
      settings = clone(next);
    },
    async credentialSet(sessionId) {
      // The secret is intentionally not kept anywhere in the mock.
      const id = newId("cred");
      credentials.set(sessionId, id);
      return id;
    },
    async credentialClear(sessionId) {
      credentials.delete(sessionId);
    },

    async connect(sessionId, onEvent) {
      const s = sessions.find((x) => x.id === sessionId);
      if (!s) throw err("notFound", "Session not found");
      return openConnection(s, onEvent);
    },
    async quickConnect(target, onEvent) {
      const m = /^(?:([^@\s]+)@)?([A-Za-z0-9.-]+)(?::(\d{1,5}))?$/.exec(target.trim());
      if (!m) throw err("invalidInput", "Use user@host or user@host:port.");
      const s: Session = {
        id: newId("quick"),
        name: m[2]!,
        folder: "",
        host: m[2]!,
        port: m[3] ? Number(m[3]) : 22,
        user: m[1] ?? "you",
        auth: { kind: "agent" },
        jump: [],
        forwards: [],
        env: null,
        followCwd: true,
        x11: false,
        agentForward: false,
        legacyAlgos: false,
      };
      return openConnection(s, onEvent);
    },
    async disconnect(connectionId) {
      const c = conns.get(connectionId);
      if (!c) return;
      c.alive = false;
      c.timers.forEach((t) => clearInterval(t));
      for (const p of c.panes) {
        const pane = panes.get(p);
        pane?.onData(enc.encode("\r\n\x1b[33mConnection closed.\x1b[0m\r\n"));
        pane?.onData(new Uint8Array(0));
        panes.delete(p);
      }
      for (const [id, e] of edits) {
        if (e.conn === c) {
          edits.delete(id);
          e.onEvent({ kind: "closed", editId: id, reason: "connection closed" });
        }
      }
      conns.delete(connectionId);
      if (connBySession.get(c.session.id) === c) connBySession.delete(c.session.id);
      c.onEvent({ kind: "state", state: "disconnected", reason: "Disconnected by user" });
    },
    async promptReply(promptId, reply) {
      const resolve = pendingPrompts.get(promptId);
      if (!resolve) throw err("notFound", "Prompt is no longer pending");
      pendingPrompts.delete(promptId);
      resolve(reply);
    },
    async shellOpen(connectionId, cols, rows, onData) {
      const c = getConn(connectionId);
      const s = c.session;
      const paneId = makePane(c, s.user, s.name, c.fs, cols, rows, onData);
      if (s.x11) onX11(c, true);
      return { paneId };
    },
    async localShellList() {
      return clone(MOCK_LOCAL_SHELLS);
    },
    async localShellOpen(shellId, cols, rows, onData) {
      const sh = MOCK_LOCAL_SHELLS.find((x) => x.id === shellId);
      if (!sh) throw err("notFound", "Unknown shell");
      return { paneId: makePane(null, "you", "localhost", localFs, cols, rows, onData) };
    },
    async paneWrite(paneId, data) {
      const p = panes.get(paneId);
      if (!p) throw err("notFound", "Pane is closed");
      p.shell.input(dec.decode(data));
    },
    async paneResize(paneId, cols, rows) {
      const p = panes.get(paneId);
      if (!p) return;
      p.cols = cols;
      p.rows = rows;
      p.shell.resize(cols);
    },
    async paneClose(paneId) {
      const p = panes.get(paneId);
      if (!p) return;
      panes.delete(paneId);
      p.conn?.panes.delete(paneId);
      if (p.conn) onX11(p.conn, false);
    },
    async shellIntegrationEnable(paneId, shell) {
      if (!panes.has(paneId)) throw err("notFound", "Pane is closed");
      if (shell !== undefined && shell !== "bash" && shell !== "zsh" && shell !== "fish") throw err("invalidInput", "Unknown shell");
    },

    async sftpList(connectionId, path) {
      const c = getConn(connectionId);
      await sleep(80);
      const p = c.fs.resolve(c.fs.home, path || "~");
      try {
        const canonical = c.fs.canonical(p);
        return { path: canonical, entries: c.fs.list(canonical) };
      } catch (e) {
        if (e instanceof FsError) throw err(e.code, e.message);
        throw e;
      }
    },
    async sftpMkdir(connectionId, path) {
      const c = getConn(connectionId);
      try {
        c.fs.mkdir(c.fs.resolve("/", path));
      } catch (e) {
        if (e instanceof FsError) throw err(e.code, e.message);
        throw e;
      }
    },
    async sftpRename(connectionId, from, to) {
      const c = getConn(connectionId);
      try {
        c.fs.rename(c.fs.resolve("/", from), c.fs.resolve("/", to));
      } catch (e) {
        if (e instanceof FsError) throw err(e.code, e.message);
        throw e;
      }
    },
    async sftpDelete(connectionId, path, recursive) {
      const c = getConn(connectionId);
      try {
        c.fs.remove(c.fs.resolve("/", path), recursive);
      } catch (e) {
        if (e instanceof FsError) throw err(e.code, e.message);
        throw e;
      }
    },
    async pickUploadFiles() {
      // Like Rust, the mock keeps the local paths and hands out a single-use token.
      const token = newId("pick");
      uploadPicks.set(token, [...UPLOAD_CANDIDATES]);
      return { token, names: UPLOAD_CANDIDATES.map((p) => p.split("/").pop() ?? p) };
    },
    async pickDownloadDir() {
      const token = newId("pick");
      downloadPicks.add(token);
      return { token, label: "Downloads" };
    },
    async sftpUpload(connectionId, pickToken, remoteDir) {
      const c = getConn(connectionId);
      const localPaths = uploadPicks.get(pickToken);
      if (!localPaths) throw err("notFound", "Unknown or used pick token");
      uploadPicks.delete(pickToken);
      const dir = c.fs.resolve("/", remoteDir);
      return localPaths.map((lp) => {
        const name = lp.split("/").pop() ?? "file";
        const remotePath = c.fs.resolve(dir, name);
        const t: Transfer = {
          transferId: newId("xfer"),
          direction: "upload",
          name,
          bytesDone: 0,
          bytesTotal: localFs.size(lp) || 150_000,
          state: "queued",
          conn: c,
          remotePath,
        };
        transfers.set(t.transferId, t);
        later(50, () => {
          emitTransfer(t);
          if (c.fs.exists(remotePath)) {
            t.state = "conflict";
            emitTransfer(t);
          } else runTransfer(t, () => c.fs.writeFile(remotePath, t.bytesTotal ?? 0));
        });
        return t.transferId;
      });
    },
    async sftpDownload(connectionId, remotePaths, pickToken) {
      const c = getConn(connectionId);
      if (!downloadPicks.delete(pickToken)) throw err("notFound", "Unknown or used pick token");
      return remotePaths.map((rp) => {
        const abs = c.fs.resolve("/", rp);
        const t: Transfer = {
          transferId: newId("xfer"),
          direction: "download",
          name: abs.split("/").pop() ?? "file",
          bytesDone: 0,
          bytesTotal: c.fs.size(abs) || 4096,
          state: "queued",
          conn: c,
          remotePath: abs,
        };
        transfers.set(t.transferId, t);
        later(50, () => {
          emitTransfer(t);
          runTransfer(t, () => undefined);
        });
        return t.transferId;
      });
    },
    async dropSubscribe(onEvent) {
      dropSink = onEvent;
    },
    async remoteEditOpen(connectionId, remotePath, onEvent) {
      const c = getConn(connectionId);
      const abs = c.fs.resolve("/", remotePath);
      if (!c.fs.exists(abs)) throw err("notFound", `${remotePath} not found`);
      if (c.fs.isDir(abs)) throw err("invalidInput", "Only regular files can be edited.");
      const name = abs.split("/").pop() ?? "file";
      const ext = EXEC_EXT.exec(name);
      if (ext) throw err("unsupported", `${ext[0]} files are not opened for editing because the system would run them; download the file instead.`);
      if (c.fs.size(abs) > 10 * 1024 * 1024) throw err("unsupported", "Files over 10 MiB are not opened for editing; download the file instead.");
      for (const e of edits.values()) {
        if (e.conn === c && e.remotePath === abs) {
          e.onEvent = onEvent;
          return { editId: e.editId, connectionId, remotePath: abs, name, host: e.host };
        }
      }
      if (edits.size >= 32) throw err("permissionDenied", "At most 32 files can be edited at once; close some first.");
      const info: RemoteEditInfo = { editId: newId("edit"), connectionId, remotePath: abs, name, host: c.session.host };
      edits.set(info.editId, { ...info, conn: c, onEvent, savedSize: c.fs.size(abs) });
      return info;
    },
    async remoteEditUpload(editId, force) {
      const e = edits.get(editId);
      if (!e || !e.conn.alive) throw err("notFound", "edit not found");
      if (e.changedOnServer && !force) throw err("alreadyExists", `${e.name} changed on the server after you opened it.`);
      e.changedOnServer = false;
      const t: Transfer = {
        transferId: newId("xfer"),
        direction: "upload",
        name: e.name,
        bytesDone: 0,
        bytesTotal: e.savedSize || 1,
        state: "queued",
        conn: e.conn,
        remotePath: e.remotePath,
      };
      transfers.set(t.transferId, t);
      later(50, () => {
        emitTransfer(t);
        runTransfer(t, () => e.conn.fs.writeFile(e.remotePath, e.savedSize));
      });
      return [t.transferId];
    },
    async remoteEditClose(editId) {
      if (!edits.delete(editId)) throw err("notFound", "edit not found");
    },
    async transferCancel(transferId) {
      const t = transfers.get(transferId);
      if (!t) throw err("notFound", "Unknown transfer");
      if (t.state === "done") return;
      if (t.timer) clearInterval(t.timer);
      t.state = "cancelled";
      emitTransfer(t);
    },
    async transferResolve(transferId, choice) {
      const t = transfers.get(transferId);
      if (!t || t.state !== "conflict") throw err("notFound", "No conflict to resolve");
      if (choice === "skip") {
        t.state = "cancelled";
        t.error = "Skipped";
        emitTransfer(t);
        return;
      }
      if (choice === "rename") {
        const dot = t.remotePath.lastIndexOf(".");
        let n = 1;
        let candidate: string;
        do {
          candidate = dot > t.remotePath.lastIndexOf("/") ? `${t.remotePath.slice(0, dot)} (${n})${t.remotePath.slice(dot)}` : `${t.remotePath} (${n})`;
          n++;
        } while (t.conn.fs.exists(candidate));
        t.remotePath = candidate;
        t.name = candidate.split("/").pop() ?? t.name;
      }
      runTransfer(t, () => t.conn.fs.writeFile(t.remotePath, t.bytesTotal ?? 0));
    },

    async forwardStart(connectionId, forwardId) {
      await startForward(getConn(connectionId), forwardId);
    },
    async forwardStop(connectionId, forwardId) {
      const c = getConn(connectionId);
      const st = c.forwards.get(forwardId);
      if (!st) throw err("notFound", "Unknown forward");
      emitForward(c, { ...st, state: "stopped", error: undefined, connections: 0 });
    },
    async forwardsStatus(connectionId) {
      return [...getConn(connectionId).forwards.values()].map((s) => ({ ...s }));
    },

    async importPickFile() {
      return { token: "imp-picked" };
    },
    async importDetect() {
      return [{ token: "imp-detected", path: "C:\\Users\\you\\AppData\\Roaming\\MobaXterm\\MobaXterm.ini" }];
    },
    async importPreview(token): Promise<ImportPreview> {
      if (token !== "imp-picked" && token !== "imp-detected") throw err("notFound", "Unknown import token");
      await sleep(200);
      return { candidates: importCandidates(), warnings: [], savedPasswords: 3, canDecrypt: true };
    },
    async importCommit(token, selectedIds, passwords) {
      if (token !== "imp-picked" && token !== "imp-detected") throw err("notFound", "Unknown import token");
      await sleep(300);
      const chosen = importCandidates().filter((n) => selectedIds.includes(n.id) && n.supported);
      for (const n of chosen) {
        await mock.sessionSave({
          id: "",
          name: n.name,
          folder: `Imported/${n.folder}`,
          host: n.host,
          port: n.port,
          user: n.user,
          auth: { kind: passwords.mode === "decrypt" ? "password" : "agent" },
          jump: [],
          forwards: [],
          env: null,
          followCwd: true,
          x11: false,
          agentForward: false,
          legacyAlgos: false,
        });
      }
      const warnings = chosen.flatMap((n) => n.warnings);
      if (passwords.mode === "decrypt") warnings.push("Mock: passwords were not really decrypted.");
      return { imported: chosen.length, skipped: selectedIds.length - chosen.length, warnings };
    },

    async shareExport(sessionIds) {
      return { code: "7K2M-QX4T-9BWD-H3NP-5VRC", count: sessionIds.length };
    },
    async sharePickFile() {
      return { token: newId("share") };
    },
    async sharePreview(_token, code) {
      if (!/7K2M/i.test(code)) throw err("authFailed", "The code does not fit this file.");
      const c = (id: string, name: string, user: string) => ({ id, name, folder: "Team", host: `${name}.example.net`, port: 22, user, supported: true, warnings: [] });
      return { candidates: [c("0", "wiki", "deploy"), c("1", "build", "")], warnings: [], savedPasswords: 0, canDecrypt: false };
    },
    async shareCommit(_token, selectedIds) {
      return { imported: selectedIds.length, skipped: 0, warnings: [] };
    },
    async openRequestsSubscribe(onEvent) {
      openSink = onEvent;
    },
    async agentSubscribe(onEvent) {
      agentSink = onEvent;
    },
    async agentReply(requestId, paneId, error) {
      mock._debug.agentReplies.push({ requestId, paneId, error });
    },
    async agentInfo() {
      return { available: true, running: settings.agentControl.enabled, problem: null, program: "/home/you/.local/opt/termpeek/termpeek" };
    },
    async agentRevoke(paneId) {
      mock._debug.agentRevoked.push(paneId);
    },
    async connStats(connectionId) {
      const c = conns.get(connectionId);
      if (!c) throw err("notFound", "connection not found");
      const w = WAVE[statsCalls++ % WAVE.length]!;
      return { cpu: w, load: w / 20, cores: 4, memUsed: 9.2e9 + w * 2e7, memTotal: 16e9, diskUsed: 121e9, diskTotal: 250e9, uptime: 1_987_200 };
    },
    async logsOpenFolder() {},
    async tabsLoad() {
      return tabs;
    },
    async tabsSave(data) {
      tabs = data;
    },
    async fontsList() {
      return clone(MOCK_FONTS);
    },

    async openExternal(url) {
      if (!/^https?:\/\//i.test(url)) throw err("invalidInput", "Only http and https links can be opened.");
      // The mock never navigates or makes network requests; it only records the call.
      console.info(`[mock] openExternal(${url})`);
    },

    async toggleFullscreen() {
      if (typeof document === "undefined") return;
      if (document.fullscreenElement) await document.exitFullscreen();
      else await document.documentElement.requestFullscreen();
    },
  };
  return mock;
}

export type { ConnEvent };
