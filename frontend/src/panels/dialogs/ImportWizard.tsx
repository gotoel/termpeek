import { useEffect, useState } from "react";
import { errorMessage, type ImportCandidate, type ImportPreview, type ImportResult } from "../../ipc/types";
import { closeDialog, importApi, visibleText } from "../../state/actions";
import { Dialog } from "../../ui/Dialog";
import { Icon } from "../../ui/Icon";

type Step = "source" | "preview" | "passwords" | "done";

/** Candidates grouped by their MobaXterm folder, folders in first-seen order. */
function byFolder(cands: ImportCandidate[]): { folder: string; items: ImportCandidate[] }[] {
  const out = new Map<string, ImportCandidate[]>();
  for (const c of cands) out.set(c.folder, [...(out.get(c.folder) ?? []), c]);
  return [...out].map(([folder, items]) => ({ folder, items }));
}

/** MobaXterm import: pick or detect a file, preview with checkboxes and warnings, choose password handling. */
export function ImportWizard() {
  const [step, setStep] = useState<Step>("source");
  const [detected, setDetected] = useState<{ token: string; path: string }[] | null>(null);
  const [token, setToken] = useState<string | null>(null);
  const [preview, setPreview] = useState<ImportPreview | null>(null);
  const [checked, setChecked] = useState<Set<string>>(() => new Set());
  const [pwMode, setPwMode] = useState<"skip" | "decrypt">("skip");
  const [master, setMaster] = useState("");
  const [result, setResult] = useState<ImportResult | null>(null);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);

  useEffect(() => {
    importApi
      .detect()
      .then(setDetected)
      .catch(() => setDetected([]));
  }, []);

  const load = async (t: string) => {
    setBusy(true);
    setErr(null);
    try {
      const p = await importApi.preview(t);
      setToken(t);
      setPreview(p);
      setChecked(new Set(p.candidates.filter((n) => n.supported).map((n) => n.id)));
      setStep("preview");
    } catch (e) {
      setErr(errorMessage(e));
    } finally {
      setBusy(false);
    }
  };

  const pick = async () => {
    try {
      const r = await importApi.pick();
      if (r) await load(r.token);
    } catch (e) {
      setErr(errorMessage(e));
    }
  };

  const commit = async () => {
    if (!token) return;
    setBusy(true);
    setErr(null);
    const decrypt = pwMode === "decrypt" && !!preview && preview.savedPasswords > 0 && preview.canDecrypt;
    const passwords = decrypt ? ({ mode: "decrypt", masterPassword: master } as const) : ({ mode: "skip" } as const);
    setMaster("");
    try {
      setResult(await importApi.commit(token, [...checked], passwords));
      setStep("done");
    } catch (e) {
      setErr(errorMessage(e));
    } finally {
      setBusy(false);
    }
  };

  const toggle = (items: ImportCandidate[], on: boolean) => {
    setChecked((prev) => {
      const next = new Set(prev);
      for (const s of items) {
        if (!s.supported) continue;
        if (on) next.add(s.id);
        else next.delete(s.id);
      }
      return next;
    });
  };

  const renderCandidate = (n: ImportCandidate, depth: number) => (
    <li key={n.id}>
      <label className={`imp-row${n.supported ? "" : " unsupported"}`} style={{ paddingLeft: depth * 16 }}>
        <input type="checkbox" checked={checked.has(n.id)} disabled={!n.supported} onChange={(e) => toggle([n], e.target.checked)} />
        <Icon name="server" size={14} />
        <span>{visibleText(n.name)}</span>
        <span className="muted mono">
          {n.user ? `${n.user}@` : ""}
          {n.host}
          {n.port !== 22 ? `:${n.port}` : ""}
        </span>
        {!n.supported && <span className="tag">not supported</span>}
      </label>
      {n.warnings.map((w) => (
        <p key={w} className="imp-warning" style={{ paddingLeft: depth * 16 + 24 }}>
          <Icon name="warning" size={13} /> {w}
        </p>
      ))}
    </li>
  );

  const renderGroup = (g: { folder: string; items: ImportCandidate[] }) => {
    if (!g.folder) return g.items.map((n) => renderCandidate(n, 0));
    const ok = g.items.filter((s) => s.supported);
    const all = ok.length > 0 && ok.every((s) => checked.has(s.id));
    return (
      <li key={`f:${g.folder}`}>
        <label className="imp-row folder">
          <input type="checkbox" checked={all} disabled={ok.length === 0} onChange={(e) => toggle(g.items, e.target.checked)} />
          <Icon name="folder" size={14} />
          <span>{g.folder}</span>
        </label>
        <ul>{g.items.map((n) => renderCandidate(n, 1))}</ul>
      </li>
    );
  };

  return (
    <Dialog title="Import sessions" onClose={closeDialog} width={620}>
      <ol className="steps" aria-label="Import steps">
        {(["source", "preview", "passwords", "done"] as Step[]).map((s, i) => (
          <li key={s} className={s === step ? "on" : undefined} aria-current={s === step ? "step" : undefined}>
            {i + 1}. {{ source: "Source", preview: "Choose sessions", passwords: "Passwords", done: "Done" }[s]}
          </li>
        ))}
      </ol>

      {step === "source" && (
        <div className="form">
          <p>Import saved sessions from MobaXterm (MobaXterm.ini or an exported .mxtsessions file). The file is only read; nothing is changed.</p>
          {detected === null && <p className="muted">Looking for MobaXterm settings…</p>}
          {detected && detected.length > 0 && (
            <div className="detected">
              <h3 className="group-label">Found on this computer</h3>
              {detected.map((d) => (
                <button key={d.token} type="button" className="btn detected-item" disabled={busy} onClick={() => void load(d.token)}>
                  <Icon name="file" size={14} />
                  <span className="mono">{d.path}</span>
                </button>
              ))}
            </div>
          )}
          {detected && detected.length === 0 && <p className="muted">No MobaXterm settings found in the usual places.</p>}
          <div className="form-actions">
            <button type="button" className="btn btn-primary" disabled={busy} onClick={() => void pick()}>
              Choose file…
            </button>
          </div>
        </div>
      )}

      {step === "preview" && preview && (
        <div className="form">
          <p className="muted">Sessions of types that are not supported yet are listed but cannot be selected.</p>
          {preview.warnings.map((w) => (
            <p key={w} className="imp-warning">
              <Icon name="warning" size={13} /> {w}
            </p>
          ))}
          <ul className="imp-tree">{byFolder(preview.candidates).map(renderGroup)}</ul>
          <div className="form-actions">
            <button type="button" className="btn" onClick={() => setStep("source")}>
              Back
            </button>
            <button type="button" className="btn btn-primary" disabled={checked.size === 0} onClick={() => setStep("passwords")}>
              Next
            </button>
          </div>
        </div>
      )}

      {step === "passwords" && (
        <form
          className="form"
          autoComplete="off"
          onSubmit={(e) => {
            e.preventDefault();
            void commit();
          }}
        >
          {preview && preview.savedPasswords === 0 && <p>This file has no saved passwords. You are asked once when you first connect and can save it then.</p>}
          {preview && preview.savedPasswords > 0 && !preview.canDecrypt && (
            <p>
              This file has {preview.savedPasswords} saved passwords, but they cannot be imported here (demo mode, or a build without password import). You are asked
              once when you first connect and can save it then.
            </p>
          )}
          {preview && preview.savedPasswords > 0 && preview.canDecrypt && (
            <>
              <p>
                This file has {preview.savedPasswords} saved passwords, encrypted with your MobaXterm master password. Termpeek checks the master password against all
                of them together; if it is wrong, nothing is imported.
              </p>
              <label className="radio">
                <input type="radio" name="pw" checked={pwMode === "skip"} onChange={() => setPwMode("skip")} />
                <span>
                  <b>Skip passwords.</b> You are asked once when you first connect and can save it then.
                </span>
              </label>
              <label className="radio">
                <input type="radio" name="pw" checked={pwMode === "decrypt"} onChange={() => setPwMode("decrypt")} />
                <span>
                  <b>Decrypt with my master password.</b> Passwords go straight into the system credential store and are never shown. The master password is not
                  stored.
                </span>
              </label>
              {pwMode === "decrypt" && (
                <label className="field">
                  <span>MobaXterm master password</span>
                  <input type="password" value={master} onChange={(e) => setMaster(e.target.value)} autoComplete="off" data-autofocus />
                </label>
              )}
            </>
          )}
          <div className="form-actions">
            <button type="button" className="btn" onClick={() => setStep("preview")}>
              Back
            </button>
            <button type="submit" className="btn btn-primary" disabled={busy || (pwMode === "decrypt" && !!preview?.savedPasswords && preview.canDecrypt && !master)}>
              Import {checked.size} sessions
            </button>
          </div>
        </form>
      )}

      {step === "done" && !result && (
        <div className="form">
          <p>Ready to import {checked.size} sessions.</p>
          <div className="form-actions">
            <button type="button" className="btn btn-primary" disabled={busy} onClick={() => void commit()}>
              Import
            </button>
          </div>
        </div>
      )}

      {step === "done" && result && (
        <div className="form">
          <p>
            <Icon name="check" size={16} /> Imported {result.imported} sessions{result.skipped ? `, skipped ${result.skipped}` : ""}. They are in the "Imported" folder.
          </p>
          {result.warnings.length > 0 && (
            <ul className="imp-warnings">
              {result.warnings.map((w) => (
                <li key={w} className="imp-warning">
                  <Icon name="warning" size={13} /> {w}
                </li>
              ))}
            </ul>
          )}
          <div className="form-actions">
            <button type="button" className="btn btn-primary" data-autofocus onClick={closeDialog}>
              Close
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
