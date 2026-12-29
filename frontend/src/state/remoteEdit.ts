import { create } from "zustand";
import { errorMessage, isAppError, type DropEvent, type RemoteEditEvent, type RemoteEditInfo } from "../ipc/types";
import { confirm, connectionIdFor, currentBackend, joinPath, log, toast } from "./actions";
import { useApp } from "./store";

// Two file features of the SFTP browser (docs/design.md, "Files and folder tracking"), kept out of actions.ts:
//
// 1. Edit a remote file: Rust downloads it to a private temp copy and opens it
//    in the system's default app; when the copy is saved, Rust sends `changed`
//    and we ask "Upload changes to <path> on <host>?". The local path never
//    reaches the webview, only an editId.
// 2. Drag files from the OS onto the remote file list: Rust turns the dropped
//    paths into a single-use upload token and sends it with the bare names and
//    the drop position. If the drop landed on the file list we upload with that
//    token; otherwise we ignore it and the token expires unused.

export type ActiveEdit = RemoteEditInfo & { connKey: string; uploads: number };

/** Where a drop uploads to: the visible remote file list. */
export type DropTarget = {
  connKey: string;
  dir: string;
  /** Whether a point in CSS pixels (window coordinates) is over the list. */
  contains(x: number, y: number): boolean;
};

type RemoteEditState = {
  edits: Record<string, ActiveEdit>;
  /** A drag from the OS is over the file list. */
  dropHover: boolean;
};

export const useRemoteEdits = create<RemoteEditState>()(() => ({ edits: {}, dropHover: false }));

const set = useRemoteEdits.setState;
const get = useRemoteEdits.getState;

let dropTarget: DropTarget | null = null;
let dropSubscribed: Promise<void> | null = null;
/** Edits with a change waiting for (or showing) the upload question. */
const pendingAsk = new Set<string>();
let askChain: Promise<void> = Promise.resolve();

export function resetRemoteEditsForTests(): void {
  set({ edits: {}, dropHover: false }, true);
  dropTarget = null;
  dropSubscribed = null;
  pendingAsk.clear();
  askChain = Promise.resolve();
}

// ---- edit ------------------------------------------------------------------

/** Opens a remote file in the system editor (download to a private temp copy). */
export async function editRemoteFile(connKey: string, dir: string, name: string): Promise<ActiveEdit | null> {
  try {
    const info = await currentBackend().remoteEditOpen(connectionIdFor(connKey), joinPath(dir, name), onEditEvent);
    const edit: ActiveEdit = { ...info, connKey, uploads: get().edits[info.editId]?.uploads ?? 0 };
    set((s) => ({ edits: { ...s.edits, [info.editId]: edit } }));
    log(`Editing ${info.remotePath} on ${hostOf(edit)}; save in your editor to upload the changes.`);
    return edit;
  } catch (e) {
    toast(errorMessage(e), "error");
    return null;
  }
}

function hostOf(e: ActiveEdit): string {
  return e.host || useApp.getState().connections[e.connKey]?.label || "the server";
}

function onEditEvent(ev: RemoteEditEvent): void {
  if (ev.kind === "closed") {
    const e = get().edits[ev.editId];
    pendingAsk.delete(ev.editId);
    set((s) => {
      const { [ev.editId]: _gone, ...rest } = s.edits;
      return { edits: rest };
    });
    if (e) log(`Stopped editing ${e.remotePath}: ${ev.reason}`);
    return;
  }
  // One question per edit at a time; further saves while it is open are covered by it.
  if (!get().edits[ev.editId] || pendingAsk.has(ev.editId)) return;
  pendingAsk.add(ev.editId);
  askChain = askChain.then(() => askUpload(ev.editId)).catch(() => undefined);
}

/** Resolves when no other confirm dialog is open (there is one confirm slot). */
function confirmSlotFree(): Promise<void> {
  if (!useApp.getState().confirm) return Promise.resolve();
  return new Promise((resolve) => {
    const unsub = useApp.subscribe((s) => {
      if (!s.confirm) {
        unsub();
        resolve();
      }
    });
  });
}

async function askUpload(editId: string): Promise<void> {
  await confirmSlotFree();
  const e = get().edits[editId];
  if (!e || !pendingAsk.has(editId)) return;
  // "Cancel" ignores this save; the next save asks again.
  const ok = await confirm("Upload changes?", `Upload changes to ${e.remotePath} on ${hostOf(e)}?`, "Upload");
  pendingAsk.delete(editId);
  if (ok) await uploadEdit(editId);
}

/**
 * Uploads the edited copy over the remote file (the user confirmed). If someone else changed
 * the file on the server since it was opened, asks again before replacing their version.
 */
export async function uploadEdit(editId: string, force = false): Promise<void> {
  const e = get().edits[editId];
  if (!e) return;
  try {
    await currentBackend().remoteEditUpload(editId, force);
    set((s) => (s.edits[editId] ? { edits: { ...s.edits, [editId]: { ...s.edits[editId]!, uploads: s.edits[editId]!.uploads + 1 } } } : {}));
    log(`Uploading changes to ${e.remotePath}`);
  } catch (err) {
    if (!force && isAppError(err) && err.code === "alreadyExists") {
      await confirmSlotFree();
      const ok = await confirm("Overwrite the newer file?", `${err.message} Uploading replaces that version with yours.`, "Overwrite", true);
      if (ok) await uploadEdit(editId, true);
      else log(`Kept the server's version of ${e.remotePath}; your copy stays open.`, "warn");
      return;
    }
    toast(errorMessage(err), "error");
  }
}

/** Ends an edit; Rust deletes the temp copy. */
export async function closeEdit(editId: string): Promise<void> {
  pendingAsk.delete(editId);
  set((s) => {
    const { [editId]: _gone, ...rest } = s.edits;
    return { edits: rest };
  });
  await currentBackend()
    .remoteEditClose(editId)
    .catch(() => undefined); // already gone (connection closed)
}

// ---- drag and drop from the OS ----------------------------------------------

/** Starts receiving OS drag-and-drop events (once per app run). */
export function subscribeDrops(): Promise<void> {
  if (!dropSubscribed) {
    dropSubscribed = currentBackend()
      .dropSubscribe(onDropEvent)
      .catch((e) => {
        dropSubscribed = null;
        log(`Drag and drop unavailable: ${errorMessage(e)}`, "warn");
      });
  }
  return dropSubscribed;
}

/** The file list registers itself as the drop target while it is shown; null when it goes away. */
export function setDropTarget(t: DropTarget | null): void {
  dropTarget = t;
  if (!t && get().dropHover) set({ dropHover: false });
}

function over(x: number, y: number): boolean {
  return !!dropTarget && dropTarget.contains(x, y);
}

export function onDropEvent(ev: DropEvent): void {
  switch (ev.kind) {
    case "enter":
    case "over": {
      const hover = over(ev.x, ev.y);
      if (hover !== get().dropHover) set({ dropHover: hover });
      return;
    }
    case "leave":
      if (get().dropHover) set({ dropHover: false });
      return;
    case "drop": {
      set({ dropHover: false });
      const t = dropTarget;
      // Not over the list: ignore; the single-use token expires in Rust.
      if (!t || !t.contains(ev.x, ev.y)) return;
      void uploadDropped(t.connKey, t.dir, ev.token, ev.names);
    }
  }
}

async function uploadDropped(connKey: string, dir: string, token: string, names: string[]): Promise<void> {
  try {
    await currentBackend().sftpUpload(connectionIdFor(connKey), token, dir);
    log(`Uploading ${names.length === 1 ? names[0] : `${names.length} items`} to ${dir}`);
  } catch (e) {
    toast(errorMessage(e), "error");
  }
}
