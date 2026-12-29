import { useState, type FormEvent } from "react";
import type { Snippet } from "../../ipc/types";
import { closeDialog } from "../../state/actions";
import { deleteSnippet, fillSnippet, insertSnippet, looksSecret, saveSnippet, sendSnippet, snippetVariables } from "../../state/snippets";
import { selectFocusedLeaf, useApp } from "../../state/store";
import { Dialog } from "../../ui/Dialog";
import { Icon, IconButton } from "../../ui/Icon";

const blank: Snippet = { id: "", title: "", command: "", run: false };

/** Saved commands: pick one for the focused terminal, or edit the list. */
export function SnippetsDialog() {
  const snippets = useApp((s) => s.settings.snippets);
  const canInsert = useApp((s) => selectFocusedLeaf(s)?.status === "live");
  const [editing, setEditing] = useState<Snippet | null>(snippets.length === 0 ? blank : null);
  if (editing) return <SnippetEditor key={editing.id} snippet={editing} onDone={() => setEditing(null)} />;
  const pick = (s: Snippet) => {
    closeDialog();
    insertSnippet(s);
  };
  return (
    <Dialog
      title="Snippets"
      onClose={closeDialog}
      width={560}
      footer={
        <button type="button" className="btn" onClick={() => setEditing(blank)}>
          New snippet
        </button>
      }
    >
      {snippets.length === 0 && <p className="muted">No snippets yet.</p>}
      <ul className="snippet-list">
        {snippets.map((s) => (
          <li key={s.id}>
            <button type="button" className="snippet-pick" disabled={!canInsert} title={canInsert ? undefined : "Open a terminal first"} onClick={() => pick(s)}>
              <span className="snippet-title">{s.title}</span>
              <span className="snippet-cmd">{s.command}</span>
            </button>
            {s.run && <span className="tag">runs at once</span>}
            <IconButton icon="edit" label={`Edit ${s.title}`} size={14} onClick={() => setEditing(s)} />
            <IconButton icon="trash" label={`Delete ${s.title}`} size={14} onClick={() => void deleteSnippet(s.id)} />
          </li>
        ))}
      </ul>
    </Dialog>
  );
}

function SnippetEditor({ snippet, onDone }: { snippet: Snippet; onDone: () => void }) {
  const [s, setS] = useState(snippet);
  const upd = (p: Partial<Snippet>) => setS((cur) => ({ ...cur, ...p }));
  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (!s.title.trim() || !s.command.trim()) return;
    void saveSnippet(s).then(onDone);
  };
  return (
    <Dialog title={snippet.id ? `Edit ${snippet.title}` : "New snippet"} onClose={closeDialog} width={560}>
      <form className="form" onSubmit={submit} autoComplete="off">
        <label className="field">
          <span>Name</span>
          <input data-autofocus value={s.title} maxLength={100} onChange={(e) => upd({ title: e.target.value })} required />
        </label>
        <label className="field">
          <span>Command</span>
          <textarea className="mono" rows={5} spellCheck={false} maxLength={4000} value={s.command} placeholder="journalctl -u {{service}} -f" onChange={(e) => upd({ command: e.target.value })} required />
        </label>
        <p className="field-note">
          Write <code>{"{{name}}"}</code> where you want to be asked for a value.
        </p>
        <label className="check">
          <input type="checkbox" checked={s.run} onChange={(e) => upd({ run: e.target.checked })} />
          Run right away instead of waiting for Enter
        </label>
        {looksSecret(s.command) && (
          <p className="warn-text" role="alert">
            <Icon name="warning" size={13} /> This looks like it contains a password or token. Snippets are saved as plain text; use {"{{password}}"} to type it each time.
          </p>
        )}
        <div className="form-actions">
          <button type="button" className="btn" onClick={onDone}>
            Cancel
          </button>
          <button type="submit" className="btn btn-primary">
            Save
          </button>
        </div>
      </form>
    </Dialog>
  );
}

/** Asks for the {{…}} values, showing the finished command. Values are not stored. */
export function SnippetValues({ snippetId }: { snippetId: string }) {
  const s = useApp((st) => st.settings.snippets.find((x) => x.id === snippetId));
  const [values, setValues] = useState<Record<string, string>>({});
  if (!s) return null;
  const submit = (e: FormEvent) => {
    e.preventDefault();
    closeDialog();
    sendSnippet(s, fillSnippet(s.command, values));
  };
  const hidden = (name: string) => /pass|secret|token|key/i.test(name);
  const shown = Object.fromEntries(Object.entries(values).map(([k, v]) => [k, hidden(k) ? "•".repeat(v.length) : v]));
  return (
    <Dialog title={s.title} onClose={closeDialog} width={480}>
      <form className="form" onSubmit={submit} autoComplete="off">
        {snippetVariables(s.command).map((name, i) => (
          <label key={name} className="field">
            <span>{name}</span>
            <input data-autofocus={i === 0 ? "" : undefined} type={hidden(name) ? "password" : "text"} spellCheck={false} value={values[name] ?? ""} onChange={(e) => setValues((v) => ({ ...v, [name]: e.target.value }))} />
          </label>
        ))}
        <pre className="paste-preview">{fillSnippet(s.command, shown)}</pre>
        <div className="form-actions">
          <button type="button" className="btn" onClick={closeDialog}>
            Cancel
          </button>
          <button type="submit" className="btn btn-primary">
            {s.run ? "Run" : "Insert"}
          </button>
        </div>
      </form>
    </Dialog>
  );
}
