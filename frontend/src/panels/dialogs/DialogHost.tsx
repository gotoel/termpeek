import { useEffect, useState } from "react";
import { closeDialog, resolvePaste } from "../../state/actions";
import { useApp, type ConfirmRequest } from "../../state/store";
import { Dialog } from "../../ui/Dialog";
import { Icon } from "../../ui/Icon";
import { QuickConnect } from "../QuickConnect";
import { Settings } from "./Settings";
import { FolderStyleDialog } from "./FolderStyleDialog";
import { ImportWizard } from "./ImportWizard";
import { Prompts } from "./Prompts";
import { ShareDialog, ShareImportDialog } from "./Share";
import { SnippetsDialog, SnippetValues } from "./Snippets";
import { SessionEditor } from "./SessionEditor";

/** Renders whichever dialogs are open. Mounted once by the app, outside any layout. */
export function DialogHost() {
  const dialog = useApp((s) => s.dialog);
  return (
    <>
      {dialog?.kind === "settings" && <Settings key={dialog.section ?? "appearance"} initial={dialog.section} />}
      {dialog?.kind === "sessionEditor" && <SessionEditor sessionId={dialog.sessionId} folder={dialog.folder} />}
      {dialog?.kind === "folderStyle" && <FolderStyleDialog path={dialog.path} />}
      {dialog?.kind === "snippets" && <SnippetsDialog />}
      {dialog?.kind === "snippetValues" && <SnippetValues key={dialog.snippetId} snippetId={dialog.snippetId} />}
      {dialog?.kind === "share" && <ShareDialog sessionIds={dialog.sessionIds} name={dialog.name} />}
      {dialog?.kind === "shareImport" && <ShareImportDialog />}
      {dialog?.kind === "import" && <ImportWizard />}
      {dialog?.kind === "quickConnect" && (
        <Dialog title="Quick connect" onClose={closeDialog} width={440}>
          <QuickConnect autoFocus onDone={closeDialog} />
        </Dialog>
      )}
      <PasteConfirm />
      <ConfirmDialog />
      <Prompts />
    </>
  );
}

function ConfirmDialog() {
  const c = useApp((s) => s.confirm);
  // A new question is a new dialog: focus goes back to Cancel.
  return c && <Question key={c.id} c={c} />;
}

function Question({ c }: { c: ConfirmRequest }) {
  const [ready, setReady] = useState(!c.queued);
  useEffect(() => {
    if (ready) return;
    const t = setTimeout(() => setReady(true), 600);
    return () => clearTimeout(t);
  }, [ready]);
  return (
    <Dialog
      title={c.title}
      onClose={() => c.resolve(false)}
      width={420}
      footer={
        <>
          <button type="button" className="btn" data-autofocus onClick={() => c.resolve(false)}>
            Cancel
          </button>
          <button type="button" className={`btn ${c.danger ? "btn-danger" : "btn-primary"}`} disabled={!ready} onClick={() => c.resolve(true)}>
            {c.confirmLabel}
          </button>
        </>
      }
    >
      <p>{c.message}</p>
    </Dialog>
  );
}

function PasteConfirm() {
  const p = useApp((s) => s.pasteConfirm);
  if (!p) return null;
  const lines = p.text.replace(/[\r\n]+$/, "").split(/\r\n|\r|\n/);
  const runs = /[\r\n]$/.test(p.text);
  return (
    <Dialog
      title={lines.length > 1 ? "Paste multiple lines?" : p.panes > 1 ? "Paste into every pane?" : "Paste and run?"}
      onClose={() => resolvePaste(false)}
      width={560}
      footer={
        <>
          <button type="button" className="btn" data-autofocus onClick={() => resolvePaste(false)}>
            Cancel
          </button>
          <button type="button" className="btn btn-primary" onClick={() => resolvePaste(true)}>
            {lines.length > 1 ? `Paste ${lines.length} lines` : "Paste"}
            {p.panes > 1 ? ` into ${p.panes} panes` : ""}
          </button>
        </>
      }
    >
      <p>
        <Icon name="warning" size={14} />{" "}
        {lines.length > 1 || runs ? "Each line may run as a command as soon as it is pasted." : "Check the text before pasting."}
        {p.panes > 1 && ` "Type in all panes" is on: it goes to all ${p.panes} panes of this tab.`}
      </p>
      {p.removed > 0 && (
        <p className="muted">
          {p.removed} hidden control character{p.removed === 1 ? " was" : "s were"} removed from the clipboard text.
        </p>
      )}
      <pre className="paste-preview">{lines.slice(0, 40).join("\n")}{lines.length > 40 ? `\n… ${lines.length - 40} more lines` : ""}</pre>
    </Dialog>
  );
}
