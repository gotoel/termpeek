import { useEffect, useState, type FormEvent } from "react";
import type { Prompt } from "../../ipc/types";
import { answerPrompt, openExternal, toast } from "../../state/actions";
import { useApp, type PendingPrompt } from "../../state/store";
import { Dialog } from "../../ui/Dialog";
import { Icon } from "../../ui/Icon";

/** Shows the oldest pending connection prompt (host key, password, passphrase, keyboard-interactive). */
export function Prompts() {
  const head = useApp((s) => s.prompts[0]);
  if (!head) return null;
  // key: a fresh component (and fresh, empty fields) per prompt.
  return <PromptDialog key={head.promptId} p={head} />;
}

function copy(text: string) {
  void navigator.clipboard?.writeText(text).then(
    () => toast("Copied"),
    () => toast("Could not copy", "error"),
  );
}

function PromptDialog({ p }: { p: PendingPrompt }) {
  const pr = p.prompt;
  switch (pr.kind) {
    case "hostKeyUnknown":
      return <HostKeyUnknown p={p} pr={pr} />;
    case "hostKeyChanged":
      return <HostKeyChanged p={p} pr={pr} />;
    case "password":
    case "passphrase":
      return <SecretPrompt p={p} pr={pr} />;
    case "interactive":
      return <InteractivePrompt p={p} pr={pr} />;
  }
}

/** Which hop is asking: with jump hosts several hosts authenticate in turn (IPC: every prompt carries `hop`). */
function HopLine({ p }: { p: PendingPrompt }) {
  return (
    <p className="prompt-hop muted">
      <Icon name="hop" size={13} /> <span className="mono">{p.prompt.hop}</span>
      {p.label && !p.prompt.hop.startsWith(p.label) ? <> · connecting to {p.label}</> : null}
    </p>
  );
}

function Fingerprint({ value }: { value: string }) {
  return (
    <div className="fingerprint">
      <code>{value}</code>
      <button type="button" className="btn btn-small" onClick={() => copy(value)}>
        Copy
      </button>
    </div>
  );
}

/** Trust buttons stay disabled briefly so a keypress meant for something else cannot trust a key. */
const TRUST_DELAY_MS = 700;

function HostKeyUnknown({ p, pr }: { p: PendingPrompt; pr: Extract<Prompt, { kind: "hostKeyUnknown" }> }) {
  const reject = () => void answerPrompt(p.promptId, { kind: "reject" });
  const [armed, setArmed] = useState(false);
  useEffect(() => {
    const t = setTimeout(() => setArmed(true), TRUST_DELAY_MS);
    return () => clearTimeout(t);
  }, []);
  return (
    <Dialog
      title="Unknown host key"
      onClose={reject}
      footer={
        <>
          <button type="button" className="btn" data-autofocus onClick={reject}>
            Cancel
          </button>
          <button type="button" className="btn" disabled={!armed} onClick={() => void answerPrompt(p.promptId, { kind: "accept", remember: false })}>
            Connect once
          </button>
          <button type="button" className="btn btn-primary" disabled={!armed} onClick={() => void answerPrompt(p.promptId, { kind: "accept", remember: true })}>
            Trust and remember
          </button>
        </>
      }
    >
      <HopLine p={p} />
      <p>
        This is the first connection to{" "}
        <strong>
          {pr.host}:{pr.port}
        </strong>
        {p.label !== pr.host ? ` (for ${p.label})` : ""}. Check the fingerprint with the server's administrator before trusting it.
      </p>
      <dl className="kv-list">
        <dt>Key type</dt>
        <dd className="mono">{pr.keyType}</dd>
        <dt>Fingerprint</dt>
        <dd>
          <Fingerprint value={pr.fingerprint} />
        </dd>
      </dl>
    </Dialog>
  );
}

function HostKeyChanged({ p, pr }: { p: PendingPrompt; pr: Extract<Prompt, { kind: "hostKeyChanged" }> }) {
  const close = () => void answerPrompt(p.promptId, { kind: "reject" });
  return (
    <Dialog
      title="Host key has changed: connection blocked"
      className="dialog-danger"
      onClose={close}
      footer={
        <button type="button" className="btn btn-primary" data-autofocus onClick={close}>
          Close
        </button>
      }
    >
      <HopLine p={p} />
      <div className="danger-callout" role="alert">
        <Icon name="shieldAlert" size={20} />
        <p>
          The key presented by{" "}
          <strong>
            {pr.host}:{pr.port}
          </strong>{" "}
          does not match the one you trusted before. Someone may be intercepting the connection, or the server was reinstalled.
        </p>
      </div>
      <dl className="kv-list">
        <dt>Key type</dt>
        <dd className="mono">{pr.keyType}</dd>
        <dt>Presented</dt>
        <dd>
          <Fingerprint value={pr.fingerprint} />
        </dd>
        <dt>Known</dt>
        <dd>
          <Fingerprint value={pr.knownFingerprint} />
        </dd>
      </dl>
      <p className="muted">
        There is no way to accept this key from here. If the change is expected, confirm the new fingerprint with the server's administrator, then remove the old entry from your
        known_hosts file and connect again.
      </p>
    </Dialog>
  );
}

function SecretPrompt({ p, pr }: { p: PendingPrompt; pr: Extract<Prompt, { kind: "password" | "passphrase" }> }) {
  const [value, setValue] = useState("");
  const [save, setSave] = useState(false);
  const cancel = () => {
    setValue("");
    void answerPrompt(p.promptId, { kind: "reject" });
  };
  const submit = (e: FormEvent) => {
    e.preventDefault();
    const v = value;
    // Clear the field before handing the secret over; the store never sees it.
    setValue("");
    void answerPrompt(p.promptId, { kind: "secret", value: v, save });
  };
  const isPw = pr.kind === "password";
  return (
    <Dialog title={isPw ? "Password" : "Key passphrase"} onClose={cancel}>
      <form onSubmit={submit} autoComplete="off" className="form">
        <HopLine p={p} />
        <p>
          {isPw ? (
            <>
              Password for{" "}
              <strong>
                {pr.user}@{pr.host}
              </strong>
            </>
          ) : (
            <>
              Passphrase for <span className="mono">{pr.keyPath}</span>
            </>
          )}
        </p>
        <input
          type="password"
          data-autofocus
          aria-label={isPw ? "Password" : "Passphrase"}
          value={value}
          onChange={(e) => setValue(e.target.value)}
          autoComplete="off"
          spellCheck={false}
        />
        {pr.canSave && (
          <label className="check">
            <input type="checkbox" checked={save} onChange={(e) => setSave(e.target.checked)} />
            Save in the system credential store
          </label>
        )}
        <div className="form-actions">
          <button type="button" className="btn" onClick={cancel}>
            Cancel
          </button>
          <button type="submit" className="btn btn-primary">
            Continue
          </button>
        </div>
      </form>
    </Dialog>
  );
}

const URL_RE = /https?:\/\/[^\s<>"']+[^\s<>"'.,;:!?)]/g;
const CODE_RE = /\b(?=[A-Z0-9-]*\d)(?=[A-Z0-9-]*[A-Z])[A-Z0-9]{3,}(?:-[A-Z0-9]{3,})+\b|\b[A-Z0-9]{8,}\b/g;

function InteractivePrompt({ p, pr }: { p: PendingPrompt; pr: Extract<Prompt, { kind: "interactive" }> }) {
  const [values, setValues] = useState<string[]>(() => pr.fields.map(() => ""));
  const urls = [...new Set(pr.instructions.match(URL_RE) ?? [])];
  const codes = [...new Set(pr.instructions.replace(URL_RE, " ").match(CODE_RE) ?? [])];
  const cancel = () => {
    setValues(pr.fields.map(() => ""));
    void answerPrompt(p.promptId, { kind: "reject" });
  };
  const submit = (e: FormEvent) => {
    e.preventDefault();
    const v = values;
    setValues(pr.fields.map(() => ""));
    void answerPrompt(p.promptId, { kind: "answers", values: v });
  };
  return (
    <Dialog title={pr.name || "Sign-in"} onClose={cancel} width={520}>
      <form onSubmit={submit} autoComplete="off" className="form">
        <HopLine p={p} />
        <p className="muted">Server {p.label} asks:</p>
        {pr.instructions && <p className="instructions">{pr.instructions}</p>}
        {(urls.length > 0 || codes.length > 0) && (
          <div className="copy-chips">
            {urls.map((u) => (
              <div key={u} className="chip">
                <span className="mono">{u}</span>
                <button type="button" className="btn btn-small" onClick={() => openExternal(u)}>
                  Open
                </button>
                <button type="button" className="btn btn-small" onClick={() => copy(u)}>
                  Copy
                </button>
              </div>
            ))}
            {codes.map((c) => (
              <div key={c} className="chip">
                <span className="mono code">{c}</span>
                <button type="button" className="btn btn-small" onClick={() => copy(c)}>
                  Copy code
                </button>
              </div>
            ))}
          </div>
        )}
        {pr.fields.map((f, i) => (
          <label key={i} className="field">
            <span>{f.prompt.trim()}</span>
            <input
              type={f.echo ? "text" : "password"}
              data-autofocus={i === 0 ? "" : undefined}
              value={values[i] ?? ""}
              onChange={(e) => setValues((vs) => vs.map((x, j) => (j === i ? e.target.value : x)))}
              autoComplete="off"
              spellCheck={false}
            />
          </label>
        ))}
        <div className="form-actions">
          <button type="button" className="btn" onClick={cancel}>
            Cancel
          </button>
          <button type="submit" className="btn btn-primary">
            Continue
          </button>
        </div>
      </form>
    </Dialog>
  );
}
