import { useEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { errorMessage, type FileEntry } from "../ipc/types";
import {
  copyText,
  deleteFiles,
  downloadFiles,
  goToTerminalFolder,
  listFiles,
  makeFolder,
  navigateFiles,
  refreshFiles,
  renameFile,
  setFollow,
  uploadFiles,
  visibleText,
} from "../state/actions";
import { closeEdit, editRemoteFile, setDropTarget, subscribeDrops, uploadEdit, useRemoteEdits } from "../state/remoteEdit";
import { selectFilesFollow, selectFilesPath, selectFocusedConn, selectFocusedLeaf, useApp } from "../state/store";
import { openContextMenu } from "../ui/ContextMenu";
import { Icon, IconButton } from "../ui/Icon";
import type { MenuItem } from "../ui/Menu";
import { formatBytes, formatMode, formatTime } from "./common";

const parentOf = (p: string) => {
  if (p === "/" || !p.startsWith("/")) return p;
  const i = p.replace(/\/$/, "").lastIndexOf("/");
  return i <= 0 ? "/" : p.slice(0, i);
};

const sortEntries = (list: FileEntry[]) =>
  [...list].sort((a, b) => {
    const da = a.kind === "dir" ? 0 : 1;
    const db = b.kind === "dir" ? 0 : 1;
    return da - db || a.name.localeCompare(b.name, undefined, { numeric: true, sensitivity: "base" });
  });

/**
 * SFTP browser bound to the focused pane's connection. With "Follow terminal
 * folder" on, it shows the focused pane's current directory as reported by
 * cwd events.
 */
export function RemoteFiles({ compactColumns = false }: { compactColumns?: boolean }) {
  const conn = useApp(selectFocusedConn);
  const leaf = useApp(selectFocusedLeaf);
  const path = useApp(selectFilesPath);
  const follow = useApp(selectFilesFollow);
  const revision = useApp((s) => s.filesRevision);
  const [listing, setListing] = useState<{ key: string; path: string; entries: FileEntry[] } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [sel, setSel] = useState<Set<string>>(() => new Set());
  const [pathInput, setPathInput] = useState("");
  const [editing, setEditing] = useState<{ mode: "rename"; name: string } | { mode: "mkdir" } | null>(null);
  const [editValue, setEditValue] = useState("");
  const [showPerms, setShowPerms] = useState(false);

  const connKey = conn?.key ?? null;
  const connected = conn?.state === "connected";
  const listRef = useRef<HTMLDivElement>(null);
  const dropHover = useRemoteEdits((s) => s.dropHover);

  useEffect(() => {
    if (!connKey || !connected || !path) return;
    let cancelled = false;
    setLoading(true);
    listFiles(connKey, path)
      .then((r) => {
        if (cancelled) return;
        setListing({ key: connKey, path: r.path, entries: sortEntries(r.entries) });
        setError(null);
        setSel(new Set());
      })
      .catch((e) => {
        if (!cancelled) setError(errorMessage(e));
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [connKey, connected, path, revision]);

  const shownPath = listing && listing.key === connKey ? listing.path : (path ?? "");
  useEffect(() => setPathInput(shownPath), [shownPath]);

  // Files dragged in from the OS upload into the folder shown here (Rust hands over a token, never paths).
  useEffect(() => {
    void subscribeDrops();
  }, []);
  useEffect(() => {
    if (!connKey || !connected || !shownPath) return;
    setDropTarget({
      connKey,
      dir: shownPath,
      contains: (x, y) => {
        const r = listRef.current?.getBoundingClientRect();
        return !!r && r.width > 0 && x >= r.left && x <= r.right && y >= r.top && y <= r.bottom;
      },
    });
    return () => setDropTarget(null);
  }, [connKey, connected, shownPath]);

  const entries = useMemo(() => (listing && listing.key === connKey ? listing.entries : []), [listing, connKey]);

  if (!conn) {
    return (
      <div className="remote-files empty">
        <p className="empty-note">Focus an SSH terminal to browse its files.</p>
      </div>
    );
  }

  const go = navigateFiles;
  const open = (e: FileEntry) => {
    if (e.kind === "dir" || e.kind === "symlink") go(shownPath === "/" ? `/${e.name}` : `${shownPath}/${e.name}`);
    else void editRemoteFile(conn.key, shownPath, e.name);
  };
  const selected = entries.filter((e) => sel.has(e.name));
  const pick = (name: string, additive: boolean) =>
    setSel((prev) => {
      if (!additive) return new Set([name]);
      const next = new Set(prev);
      if (next.has(name)) next.delete(name);
      else next.add(name);
      return next;
    });

  const commitEdit = () => {
    const v = editValue.trim();
    if (editing?.mode === "mkdir" && v) void makeFolder(conn.key, shownPath, v);
    if (editing?.mode === "rename" && v && v !== editing.name) void renameFile(conn.key, shownPath, editing.name, v);
    setEditing(null);
    setEditValue("");
  };

  const onRowKey = (e: KeyboardEvent<HTMLDivElement>, entry: FileEntry) => {
    if (e.key === "Enter") open(entry);
    else if (e.key === "Delete") void deleteFiles(conn.key, shownPath, [entry.name], entry.kind === "dir");
    else if (e.key === "F2") {
      startRename(entry.name);
    } else if (e.key === "Backspace") go(parentOf(shownPath));
    else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      const rows = Array.from(e.currentTarget.parentElement?.querySelectorAll<HTMLElement>(".file-row") ?? []);
      rows[rows.indexOf(e.currentTarget) + (e.key === "ArrowDown" ? 1 : -1)]?.focus();
    } else return;
    e.preventDefault();
  };

  const pathOf = (name: string) => `${shownPath.replace(/\/$/, "")}/${name}`;
  const startMkdir = () => {
    setEditing({ mode: "mkdir" });
    setEditValue("");
  };
  const startRename = (name: string) => {
    setEditing({ mode: "rename", name });
    setEditValue(name);
  };

  /** For the clicked row, or the whole selection when the row is part of it. */
  const fileMenu = (e: FileEntry): MenuItem[] => {
    const group = sel.has(e.name) && selected.length > 1 ? selected : [e];
    const names = group.map((x) => x.name);
    const one = group.length === 1;
    const n = one ? "" : ` ${group.length} items`;
    return [
      ...(one ? [{ label: e.kind === "file" ? "Edit in your editor" : "Open", onSelect: () => open(e) }] : []),
      { label: `Download${n}`, onSelect: () => void downloadFiles(conn.key, shownPath, names) },
      "separator",
      ...(one ? [{ label: "Rename", onSelect: () => startRename(e.name) }] : []),
      { label: one ? "Copy path" : "Copy paths", onSelect: () => copyText(names.map(pathOf).join("\n"), one ? "Path copied" : "Paths copied") },
      "separator",
      { label: `Delete${n}…`, danger: true, onSelect: () => void deleteFiles(conn.key, shownPath, names, group.some((x) => x.kind === "dir")) },
    ];
  };
  const listMenu = (): MenuItem[] => [
    { label: "Upload files…", disabled: !connected, onSelect: () => void uploadFiles(conn.key, shownPath) },
    { label: "New folder", disabled: !connected, onSelect: startMkdir },
    "separator",
    { label: "Refresh", disabled: !connected, onSelect: refreshFiles },
    { label: "Copy folder path", onSelect: () => copyText(shownPath, "Path copied") },
  ];

  const syncState = !follow ? "paused" : !leaf?.cwd ? "waiting" : leaf.cwdReachable ? "in sync" : "unreachable";

  return (
    <div className={`remote-files${showPerms ? " perms" : ""}${compactColumns ? " compact" : ""}`}>
      <div className="files-toolbar" role="toolbar" aria-label="File actions">
        <IconButton icon="up" label="Parent folder" onClick={() => go(parentOf(shownPath))} disabled={!connected} />
        <IconButton icon="refresh" label="Refresh" onClick={refreshFiles} disabled={!connected} />
        <IconButton icon="upload" label="Upload files" onClick={() => void uploadFiles(conn.key, shownPath)} disabled={!connected} />
        <IconButton
          icon="download"
          label="Download selected"
          onClick={() => void downloadFiles(conn.key, shownPath, selected.map((e) => e.name))}
          disabled={!connected || selected.length === 0}
        />
        <IconButton
          icon="file"
          label="Edit selected file in your editor"
          onClick={() => {
            const e = selected[0];
            if (e) void editRemoteFile(conn.key, shownPath, e.name);
          }}
          disabled={!connected || selected.length !== 1 || selected[0]?.kind !== "file"}
        />
        <IconButton
          icon="folderPlus"
          label="New folder"
          onClick={startMkdir}
          disabled={!connected}
        />
        <IconButton
          icon="edit"
          label="Rename selected"
          disabled={!connected || selected.length !== 1}
          onClick={() => {
            const e = selected[0];
            if (e) startRename(e.name);
          }}
        />
        <IconButton
          icon="trash"
          label="Delete selected"
          disabled={!connected || selected.length === 0}
          onClick={() => void deleteFiles(conn.key, shownPath, selected.map((e) => e.name), selected.some((e) => e.kind === "dir"))}
        />
        <IconButton
          icon="copy"
          label="Copy path"
          onClick={() => copyText(selected.length === 1 ? pathOf(selected[0]!.name) : shownPath, "Path copied")}
        />
        <IconButton icon="crosshair" label="Go to terminal folder" onClick={goToTerminalFolder} disabled={!leaf?.cwd} />
        <IconButton icon="more" label={showPerms ? "Hide permissions column" : "Show permissions column"} pressed={showPerms} onClick={() => setShowPerms((v) => !v)} />
      </div>
      <form
        className="path-field"
        onSubmit={(e) => {
          e.preventDefault();
          if (pathInput.trim()) go(pathInput.trim());
        }}
      >
        <input value={pathInput} onChange={(e) => setPathInput(e.target.value)} aria-label="Remote path" spellCheck={false} />
      </form>
      <label className="follow">
        <input type="checkbox" checked={follow} onChange={(e) => setFollow(e.target.checked)} />
        <span>Follow terminal folder</span>
        <span className={`sync-state ${syncState.replace(" ", "-")}`}>{syncState}</span>
      </label>
      <div className="file-head" aria-hidden="true">
        <span>Name</span>
        <span>Size</span>
        <span className="col-mod">Modified</span>
        <span className="col-perm">Permissions</span>
      </div>
      <div
        ref={listRef}
        className={`file-list${dropHover ? " drop-target" : ""}`}
        role="listbox"
        aria-label={`Files in ${shownPath}`}
        aria-multiselectable="true"
        aria-busy={loading}
        onContextMenu={(ev) => !(ev.target instanceof HTMLInputElement) && openContextMenu(ev, listMenu())}
        style={dropHover ? { outline: "2px dashed var(--accent)", outlineOffset: -3, background: "var(--bg-hover)" } : undefined}
        title={dropHover ? `Drop to upload to ${shownPath}` : undefined}
      >
        {editing?.mode === "mkdir" && (
          <div className="file-row editing">
            <Icon name="folder" size={15} className="ficon dir" />
            <input
              autoFocus
              aria-label="New folder name"
              value={editValue}
              onChange={(e) => setEditValue(e.target.value)}
              onBlur={commitEdit}
              onKeyDown={(e) => {
                if (e.key === "Enter") commitEdit();
                if (e.key === "Escape") setEditing(null);
              }}
            />
          </div>
        )}
        {error && <p className="empty-note error-text">{error}</p>}
        {!error && !connected && <p className="empty-note">Not connected.</p>}
        {entries.map((e) => {
          const isEditing = editing?.mode === "rename" && editing.name === e.name;
          return (
            <div
              key={e.name}
              className={`file-row ${e.kind}${sel.has(e.name) ? " sel" : ""}`}
              role="option"
              aria-selected={sel.has(e.name)}
              tabIndex={0}
              onClick={(ev) => pick(e.name, ev.ctrlKey || ev.metaKey)}
              onDoubleClick={() => open(e)}
              onContextMenu={(ev) => {
                if (isEditing) return;
                if (!sel.has(e.name)) pick(e.name, false);
                openContextMenu(ev, fileMenu(e));
              }}
              onKeyDown={(ev) => !isEditing && onRowKey(ev, e)}
              title={e.linkTarget ? `${e.name} -> ${e.linkTarget}` : e.name}
            >
              <Icon name={e.kind === "dir" ? "folder" : e.kind === "symlink" ? "link" : "file"} size={15} className={`ficon ${e.kind}`} />
              {isEditing ? (
                <input
                  autoFocus
                  aria-label={`Rename ${e.name}`}
                  value={editValue}
                  onChange={(ev) => setEditValue(ev.target.value)}
                  onBlur={commitEdit}
                  onClick={(ev) => ev.stopPropagation()}
                  onKeyDown={(ev) => {
                    ev.stopPropagation();
                    if (ev.key === "Enter") commitEdit();
                    if (ev.key === "Escape") setEditing(null);
                  }}
                />
              ) : (
                <span className="fname">{visibleText(e.name)}</span>
              )}
              <span className="fsize">{e.kind === "file" ? formatBytes(e.size) : ""}</span>
              <span className="fmod col-mod">{formatTime(e.modified)}</span>
              <span className="fperm col-perm">{formatMode(e.mode)}</span>
            </div>
          );
        })}
        {connected && !error && !loading && entries.length === 0 && listing && <p className="empty-note">Empty folder.</p>}
      </div>
    </div>
  );
}

/** Files open in the system editor, with upload-now and stop-editing actions. Shown in the Transfers panel. */
export function ActiveEdits() {
  const edits = useRemoteEdits((s) => s.edits);
  const connections = useApp((s) => s.connections);
  const list = Object.values(edits);
  if (list.length === 0) return null;
  return (
    <ul className="active-edits" aria-label="Files being edited">
      {list.map((e) => (
        <li key={e.editId} className="xfer">
          <span className="xfer-name mono" title={`${e.remotePath} on ${e.host}`}>
            <Icon name="file" size={13} /> {visibleText(e.name)} (editing on {connections[e.connKey]?.label ?? e.host})
          </span>
          <span className="xfer-state muted">{e.uploads > 0 ? `${e.uploads} upload${e.uploads === 1 ? "" : "s"}` : "Open"}</span>
          <span className="xfer-acts">
            <button type="button" className="btn btn-small" onClick={() => void uploadEdit(e.editId)}>
              Upload now
            </button>
            <IconButton icon="x" label={`Stop editing ${e.name}`} size={14} onClick={() => void closeEdit(e.editId)} />
          </span>
        </li>
      ))}
    </ul>
  );
}
