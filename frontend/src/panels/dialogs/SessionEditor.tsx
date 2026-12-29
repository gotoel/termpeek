import { useState, type FormEvent } from "react";
import { errorMessage, type AuthConfig, type Forward, type Session } from "../../ipc/types";
import { clearCredential, closeDialog, deleteSession, saveSession, toast } from "../../state/actions";
import { useApp } from "../../state/store";
import { Dialog } from "../../ui/Dialog";
import { Icon, IconButton } from "../../ui/Icon";
import { StylePicker } from "../../ui/StylePicker";

const blank = (folder = ""): Session => ({
  id: "",
  name: "",
  folder,
  host: "",
  port: 22,
  user: "",
  auth: { kind: "agent" },
  jump: [],
  forwards: [],
  env: null,
  followCwd: true,
  x11: false,
  agentForward: false,
  legacyAlgos: false,
});

const isLoopback = (h: string) => h === "127.0.0.1" || h === "localhost" || h === "::1";

export function SessionEditor({ sessionId, folder }: { sessionId: string | null; folder?: string }) {
  const sessions = useApp((s) => s.sessions);
  const original = sessionId ? sessions.find((s) => s.id === sessionId) : undefined;
  const [s, setS] = useState<Session>(() => (original ? structuredClone(original) : blank(folder)));
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const upd = (p: Partial<Session>) => setS((cur) => ({ ...cur, ...p }));
  const folders = [...new Set(sessions.map((x) => x.folder).filter(Boolean))].sort();
  const jumpCandidates = sessions.filter((x) => x.id !== s.id && !s.jump.includes(x.id));

  const setAuthKind = (kind: AuthConfig["kind"]) => {
    if (kind === "key") upd({ auth: { kind, keyPath: s.auth.kind === "key" ? s.auth.keyPath : "~/.ssh/id_ed25519" } });
    else if (kind === "password") upd({ auth: { kind } });
    else upd({ auth: { kind } });
  };

  const setFwd = (i: number, p: Partial<Forward>) => upd({ forwards: s.forwards.map((f, j) => (j === i ? { ...f, ...p } : f)) });

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    if (!s.name.trim() || !s.host.trim()) {
      setErr("Name and host are required.");
      return;
    }
    if (!Number.isInteger(s.port) || s.port < 1 || s.port > 65535) {
      setErr("Port must be between 1 and 65535.");
      return;
    }
    setBusy(true);
    try {
      await saveSession({ ...s, name: s.name.trim(), host: s.host.trim(), user: s.user.trim(), folder: s.folder.trim().replace(/^\/+|\/+$/g, "") });
      closeDialog();
    } catch (e2) {
      setErr(errorMessage(e2));
    } finally {
      setBusy(false);
    }
  };

  const savedCred = (s.auth.kind === "password" || s.auth.kind === "key") && s.auth.credentialId;

  return (
    <Dialog title={original ? `Edit ${original.name}` : "New session"} onClose={closeDialog} width={620}>
      <form className="form session-form" onSubmit={(e) => void submit(e)} autoComplete="off">
        <div className="grid-2">
          <label className="field">
            <span>Name</span>
            <input data-autofocus value={s.name} onChange={(e) => upd({ name: e.target.value })} required />
          </label>
          <label className="field">
            <span>Folder</span>
            <input list="folder-list" value={s.folder} onChange={(e) => upd({ folder: e.target.value })} placeholder="e.g. Production/EU" />
            <datalist id="folder-list">
              {folders.map((f) => (
                <option key={f} value={f} />
              ))}
            </datalist>
          </label>
          <label className="field">
            <span>Host</span>
            <input value={s.host} onChange={(e) => upd({ host: e.target.value })} spellCheck={false} required />
          </label>
          <div className="grid-2 tight">
            <label className="field">
              <span>Port</span>
              <input type="number" min={1} max={65535} value={s.port} onChange={(e) => upd({ port: Number(e.target.value) })} />
            </label>
            <label className="field">
              <span>User</span>
              <input value={s.user} onChange={(e) => upd({ user: e.target.value })} spellCheck={false} />
            </label>
          </div>
        </div>

        <fieldset>
          <legend>Icon and color</legend>
          <StylePicker value={s} onChange={({ icon, color }) => upd({ icon, color })} inherit="Same as folder" />
        </fieldset>

        <fieldset>
          <legend>Authentication</legend>
          <div className="seg" role="radiogroup" aria-label="Authentication method">
            {(["agent", "key", "interactive", "password"] as const).map((k) => (
              <button key={k} type="button" role="radio" aria-checked={s.auth.kind === k} className={s.auth.kind === k ? "on" : ""} onClick={() => setAuthKind(k)}>
                {{ agent: "SSH agent", key: "Key file", interactive: "Keyboard-interactive", password: "Password" }[k]}
              </button>
            ))}
          </div>
          {s.auth.kind === "key" && (
            <div className="grid-2">
              <label className="field">
                <span>Private key path</span>
                <input
                  value={s.auth.keyPath}
                  spellCheck={false}
                  onChange={(e) => upd({ auth: { ...(s.auth as Extract<AuthConfig, { kind: "key" }>), keyPath: e.target.value } })}
                />
              </label>
              <label className="field">
                <span>Certificate (optional)</span>
                <input
                  value={s.auth.certPath ?? ""}
                  spellCheck={false}
                  placeholder="id_ed25519-cert.pub"
                  onChange={(e) => upd({ auth: { ...(s.auth as Extract<AuthConfig, { kind: "key" }>), certPath: e.target.value || undefined } })}
                />
              </label>
            </div>
          )}
          {s.auth.kind === "password" && <p className="muted">You are asked for the password when connecting. Tick "Save" in that prompt to keep it in the system credential store.</p>}
          {savedCred && original && (
            <p className="row-gap">
              <Icon name="lock" size={14} /> A secret is saved in the system credential store.
              <button
                type="button"
                className="btn btn-small"
                onClick={() =>
                  void clearCredential(original.id).then(() => {
                    upd({ auth: { ...s.auth, credentialId: undefined } as AuthConfig });
                    toast("Saved secret removed");
                  })
                }
              >
                Forget it
              </button>
            </p>
          )}
        </fieldset>

        <fieldset>
          <legend>Connect through</legend>
          {s.jump.length === 0 && <p className="muted">Direct connection.</p>}
          <ol className="jump-list">
            {s.jump.map((id, i) => {
              const hop = sessions.find((x) => x.id === id);
              return (
                <li key={id}>
                  <Icon name="hop" size={14} />
                  <span>{hop?.name ?? "missing session"}</span>
                  <IconButton icon="chevUp" label="Move earlier" size={13} disabled={i === 0} onClick={() => upd({ jump: s.jump.map((x, j) => (j === i - 1 ? id : j === i ? s.jump[i - 1]! : x)) })} />
                  <IconButton icon="x" label={`Remove ${hop?.name ?? "hop"}`} size={13} onClick={() => upd({ jump: s.jump.filter((x) => x !== id) })} />
                </li>
              );
            })}
          </ol>
          {jumpCandidates.length > 0 && (
            <select
              aria-label="Add jump host"
              value=""
              onChange={(e) => {
                if (e.target.value) upd({ jump: [...s.jump, e.target.value] });
              }}
            >
              <option value="">Add a jump host…</option>
              {jumpCandidates.map((x) => (
                <option key={x.id} value={x.id}>
                  {x.name} ({x.user}@{x.host})
                </option>
              ))}
            </select>
          )}
        </fieldset>

        <fieldset>
          <legend>Port forwarding</legend>
          {s.forwards.map((f, i) => (
            <div key={f.id || i} className="fwd-row">
              <select aria-label="Forward type" value={f.kind} onChange={(e) => setFwd(i, { kind: e.target.value as Forward["kind"] })}>
                <option value="local">Local</option>
                <option value="remote">Remote</option>
                <option value="dynamic">Dynamic (SOCKS)</option>
              </select>
              <input aria-label="Bind address" className="mono" value={f.bindHost} onChange={(e) => setFwd(i, { bindHost: e.target.value })} />
              <input aria-label="Bind port" type="number" min={1} max={65535} value={f.bindPort} onChange={(e) => setFwd(i, { bindPort: Number(e.target.value) })} />
              {f.kind !== "dynamic" ? (
                <>
                  <input aria-label="Target host" className="mono" value={f.targetHost ?? ""} placeholder="target host" onChange={(e) => setFwd(i, { targetHost: e.target.value })} />
                  <input aria-label="Target port" type="number" min={1} max={65535} value={f.targetPort ?? ""} onChange={(e) => setFwd(i, { targetPort: Number(e.target.value) })} />
                </>
              ) : (
                <span className="muted span-2">SOCKS5 proxy</span>
              )}
              <label className="check small" title="Start when the session connects">
                <input type="checkbox" checked={f.autoStart} onChange={(e) => setFwd(i, { autoStart: e.target.checked })} />
                Auto
              </label>
              <IconButton icon="trash" label="Remove forward" size={14} onClick={() => upd({ forwards: s.forwards.filter((_, j) => j !== i) })} />
              {!isLoopback(f.bindHost) && (
                <p className="warn-text span-all">
                  <Icon name="warning" size={13} /> Binding to {f.bindHost || "all interfaces"} lets other machines on the network use this tunnel.
                </p>
              )}
            </div>
          ))}
          <button
            type="button"
            className="btn btn-small"
            onClick={() => upd({ forwards: [...s.forwards, { id: "", kind: "local", bindHost: "127.0.0.1", bindPort: 8080, targetHost: "localhost", targetPort: 80, autoStart: false }] })}
          >
            Add forward
          </button>
        </fieldset>

        <fieldset>
          <legend>Options</legend>
          <div className="grid-2">
            <label className="field">
              <span>Environment</span>
              <select value={s.env ?? ""} onChange={(e) => upd({ env: (e.target.value || null) as Session["env"] })}>
                <option value="">None</option>
                <option value="production">Production</option>
                <option value="staging">Staging</option>
                <option value="dev">Dev</option>
              </select>
            </label>
            <label className="field">
              <span>Startup command</span>
              <input className="mono" value={s.startupCommand ?? ""} placeholder="Runs in each new terminal" title="Runs in every new terminal of this session. Saved as plain text, so leave passwords out." onChange={(e) => upd({ startupCommand: e.target.value || undefined })} />
            </label>
          </div>
          <label className="check">
            <input type="checkbox" checked={s.followCwd} onChange={(e) => upd({ followCwd: e.target.checked })} />
            File browser follows the terminal folder
          </label>
          <label className="check">
            <input type="checkbox" checked={s.x11} onChange={(e) => upd({ x11: e.target.checked })} />
            X11 forwarding <span className="warn-text">(a compromised server can read the keystrokes and screen of your X11 apps)</span>
          </label>
          <label className="check">
            <input type="checkbox" checked={s.legacyAlgos} onChange={(e) => upd({ legacyAlgos: e.target.checked })} />
            Allow legacy algorithms <span className="warn-text">(weak: only for old devices)</span>
          </label>
        </fieldset>

        {err && (
          <p className="error-text" role="alert">
            {err}
          </p>
        )}
        <div className="form-actions">
          {original && (
            <button
              type="button"
              className="btn btn-danger-ghost push-left"
              onClick={() =>
                void deleteSession(original.id).then(() => {
                  if (!useApp.getState().sessions.some((x) => x.id === original.id)) closeDialog();
                })
              }
            >
              Delete
            </button>
          )}
          <button type="button" className="btn" onClick={closeDialog}>
            Cancel
          </button>
          <button type="submit" className="btn btn-primary" disabled={busy}>
            Save
          </button>
        </div>
      </form>
    </Dialog>
  );
}
