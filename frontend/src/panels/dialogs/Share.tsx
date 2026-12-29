import { useState, type FormEvent } from "react";
import { errorMessage, type ImportPreview, type ImportResult, type ShareExported } from "../../ipc/types";
import { closeDialog, copyText, shareApi, visibleText } from "../../state/actions";
import { useApp } from "../../state/store";
import { Dialog } from "../../ui/Dialog";
import { Icon } from "../../ui/Icon";

/** Saves connections to an encrypted file and shows the code that opens it. */
export function ShareDialog({ sessionIds, name }: { sessionIds: string[]; name: string }) {
  const [withUsers, setWithUsers] = useState(true);
  const [done, setDone] = useState<ShareExported | null>(null);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const save = async () => {
    setBusy(true);
    setErr(null);
    try {
      setDone(await shareApi.export(sessionIds, withUsers));
    } catch (e) {
      setErr(errorMessage(e));
    }
    setBusy(false);
  };
  if (done) {
    return (
      <Dialog title="Send the file and the code" onClose={closeDialog} width={480}>
        <div className="form">
          <p>
            {done.count} {done.count === 1 ? "connection was" : "connections were"} saved. The other person needs this code to open the file:
          </p>
          <p className="share-code">
            <code>{done.code}</code>
            <button type="button" className="btn btn-small" onClick={() => copyText(done.code, "Code copied")}>
              Copy
            </button>
          </p>
          <p>Send the code another way than the file, for example by phone. It is shown only now and cannot be recovered.</p>
          <div className="form-actions">
            <button type="button" className="btn btn-primary" onClick={closeDialog}>
              Done
            </button>
          </div>
        </div>
      </Dialog>
    );
  }
  return (
    <Dialog title={`Share ${name}`} onClose={closeDialog} width={480}>
      <div className="form">
        <p>
          Saves {sessionIds.length === 1 ? "this connection" : `these ${sessionIds.length} connections`} to an encrypted file that another Termpeek user can open. Folder names, labels, tunnels and the jump hosts they need are included.
        </p>
        <p>Passwords, keys and startup commands are never included.</p>
        <label className="check">
          <input type="checkbox" checked={withUsers} onChange={(e) => setWithUsers(e.target.checked)} />
          Include user names
        </label>
        {err && (
          <p className="error-text" role="alert">
            {err}
          </p>
        )}
        <div className="form-actions">
          <button type="button" className="btn" onClick={closeDialog}>
            Cancel
          </button>
          <button type="button" className="btn btn-primary" disabled={busy || sessionIds.length === 0} onClick={() => void save()}>
            Save file…
          </button>
        </div>
      </div>
    </Dialog>
  );
}

/** Opens such a file: choose it, enter the code, choose what to add. */
export function ShareImportDialog() {
  const [token, setToken] = useState<string | null>(null);
  const [code, setCode] = useState("");
  const [preview, setPreview] = useState<ImportPreview | null>(null);
  const [checked, setChecked] = useState<Set<string>>(() => new Set());
  const [user, setUser] = useState("");
  const [result, setResult] = useState<ImportResult | null>(null);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const existing = useApp((s) => s.sessions);

  const run = async (work: () => Promise<void>) => {
    setBusy(true);
    setErr(null);
    await work().catch((e: unknown) => setErr(errorMessage(e)));
    setBusy(false);
  };
  const pick = () =>
    run(async () => {
      const r = await shareApi.pick();
      if (r) setToken(r.token);
    });
  const open = (e: FormEvent) => {
    e.preventDefault();
    void run(async () => {
      const p = await shareApi.preview(token!, code);
      setCode("");
      setPreview(p);
      setChecked(new Set(p.candidates.filter((c) => c.supported).map((c) => c.id)));
    });
  };
  const needUser = !!preview?.candidates.some((c) => checked.has(c.id) && !c.user);
  const add = (e: FormEvent) => {
    e.preventDefault();
    void run(async () => setResult(await shareApi.commit(token!, [...checked], user.trim())));
  };
  const have = (host: string, port: number) => existing.some((s) => s.host.toLowerCase() === host.toLowerCase() && s.port === port);

  return (
    <Dialog title="Open shared connections" onClose={closeDialog} width={560}>
      {result ? (
        <div className="form">
          <p>
            Added {result.imported} {result.imported === 1 ? "connection" : "connections"}
            {result.skipped ? `, skipped ${result.skipped}` : ""}.
          </p>
          {result.warnings.length > 0 && (
            <ul className="imp-warnings">
              {result.warnings.map((w) => (
                <li key={w} className="imp-warning">
                  <Icon name="info" size={13} /> {w}
                </li>
              ))}
            </ul>
          )}
          <div className="form-actions">
            <button type="button" className="btn btn-primary" onClick={closeDialog}>
              Close
            </button>
          </div>
        </div>
      ) : preview ? (
        <form className="form" onSubmit={add}>
          <p>Only add servers from someone you trust: Termpeek signs in to them with your keys and passwords.</p>
          <ul className="imp-tree">
            {preview.candidates.map((c) => (
              <li key={c.id}>
                <label className={`imp-row${c.supported ? "" : " unsupported"}`}>
                  <input
                    type="checkbox"
                    checked={checked.has(c.id)}
                    disabled={!c.supported}
                    onChange={(e) =>
                      setChecked((prev) => {
                        const next = new Set(prev);
                        if (e.target.checked) next.add(c.id);
                        else next.delete(c.id);
                        return next;
                      })
                    }
                  />
                  <Icon name="server" size={14} />
                  <span>{visibleText(c.folder ? `${c.folder}/${c.name}` : c.name)}</span>
                  <span className="muted mono">
                    {c.user ? `${visibleText(c.user)}@` : ""}
                    {visibleText(c.host)}
                    {c.port !== 22 ? `:${c.port}` : ""}
                  </span>
                  {have(c.host, c.port) && <span className="tag">you have this server</span>}
                </label>
                {c.warnings.map((w) => (
                  <p key={w} className="imp-warning">
                    <Icon name="warning" size={13} /> {w}
                  </p>
                ))}
              </li>
            ))}
          </ul>
          {needUser && (
            <label className="field">
              <span>Your user name, where the file has none</span>
              <input value={user} spellCheck={false} onChange={(e) => setUser(e.target.value)} required />
            </label>
          )}
          <div className="form-actions">
            <button type="button" className="btn" onClick={closeDialog}>
              Cancel
            </button>
            <button type="submit" className="btn btn-primary" disabled={busy || checked.size === 0 || (needUser && !user.trim())}>
              Add {checked.size}
            </button>
          </div>
        </form>
      ) : token ? (
        <form className="form" autoComplete="off" onSubmit={open}>
          <label className="field">
            <span>Code from the person who sent the file</span>
            <input autoFocus className="mono" spellCheck={false} value={code} placeholder="XXXX-XXXX-XXXX-XXXX-XXXX" onChange={(e) => setCode(e.target.value)} required />
          </label>
          <div className="form-actions">
            <button type="button" className="btn" disabled={busy} onClick={() => void pick()}>
              Other file…
            </button>
            <button type="submit" className="btn btn-primary" disabled={busy || !code.trim()}>
              {busy ? "Opening…" : "Open"}
            </button>
          </div>
        </form>
      ) : (
        <div className="form">
          <p>Choose the .termpeek file you received. You also need the code that belongs to it.</p>
          <div className="form-actions">
            <button type="button" className="btn btn-primary" data-autofocus disabled={busy} onClick={() => void pick()}>
              Choose file…
            </button>
          </div>
        </div>
      )}
      {err && (
        <p className="error-text" role="alert">
          {err}
        </p>
      )}
    </Dialog>
  );
}
