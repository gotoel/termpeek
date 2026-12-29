import { useMemo, useState, type KeyboardEvent } from "react";
import type { Session } from "../ipc/types";
import { connectSession, openDialog, renameFolder, selectSession, visibleText } from "../state/actions";
import { fuzzyMatch } from "../state/fuzzy";
import { useApp } from "../state/store";
import { autoStyles } from "../theme/autoStyle";
import { inheritedColor, tagColor, tagIcon, tagVar } from "../theme/tags";
import { openContextMenu } from "../ui/ContextMenu";
import { folderMenu, sessionListMenu, sessionMenu } from "../ui/contextMenus";
import { Icon, IconButton } from "../ui/Icon";
import { TagGlyph } from "../ui/TagGlyph";

type FolderNode = { path: string; name: string; folders: FolderNode[]; sessions: Session[] };

function buildTree(sessions: Session[]): FolderNode {
  const root: FolderNode = { path: "", name: "", folders: [], sessions: [] };
  for (const s of sessions) {
    let node = root;
    for (const part of s.folder.split("/").filter(Boolean)) {
      const path = node.path ? `${node.path}/${part}` : part;
      let child = node.folders.find((f) => f.name === part);
      if (!child) {
        child = { path, name: part, folders: [], sessions: [] };
        node.folders.push(child);
      }
      node = child;
    }
    node.sessions.push(s);
  }
  return root;
}

const count = (f: FolderNode): number => f.sessions.length + f.folders.reduce((n, c) => n + count(c), 0);

/**
 * Saved sessions in folders, with filter. Double-click or Enter connects.
 * `colorful`: folders without a picked look get a colour and icon of their own.
 */
export function SessionTree({ showToolbar = true, colorful = false }: { showToolbar?: boolean; colorful?: boolean }) {
  const sessions = useApp((s) => s.sessions);
  const selected = useApp((s) => s.selectedSessionId);
  const connections = useApp((s) => s.connections);
  const styles = useApp((s) => s.settings.folderStyles);
  const customIcons = useApp((s) => s.settings.customIcons);
  const [filter, setFilter] = useState("");
  const [collapsed, setCollapsed] = useState<Set<string>>(() => new Set());

  const [renaming, setRenaming] = useState<{ path: string; value: string } | null>(null);

  const commitRename = () => {
    if (!renaming) return;
    const { path, value } = renaming;
    const name = value.trim().replace(/^\/+|\/+$/g, "");
    const to = path.slice(0, path.lastIndexOf("/") + 1) + name;
    setRenaming(null);
    if (name && to !== path) void renameFolder(path, to);
  };

  const jumpIds = useMemo(() => new Set(sessions.flatMap((s) => s.jump)), [sessions]);
  const byId = useMemo(() => new Map(sessions.map((s) => [s.id, s])), [sessions]);
  const visible = useMemo(
    () => (filter.trim() ? sessions.filter((s) => fuzzyMatch(filter, `${s.name} ${s.user}@${s.host} ${s.folder}`)) : sessions),
    [sessions, filter],
  );
  const tree = useMemo(() => buildTree(visible), [visible]);

  const auto = useMemo(() => (colorful ? autoStyles(sessions.map((s) => s.folder), styles) : null), [colorful, sessions, styles]);
  const folderColor = (path: string) => (auto ? auto.get(path)?.color : inheritedColor(path, styles));
  const isImage = (name: string | undefined) => !!name && Object.hasOwn(customIcons, name);

  const toggle = (path: string) =>
    setCollapsed((prev) => {
      const next = new Set(prev);
      if (next.has(path)) next.delete(path);
      else next.add(path);
      return next;
    });

  const onRowKey = (e: KeyboardEvent<HTMLElement>, s: Session) => {
    if (e.key === "Enter") {
      e.preventDefault();
      void connectSession(s.id);
    } else if (e.key === "F2") {
      e.preventDefault();
      openDialog({ kind: "sessionEditor", sessionId: s.id });
    } else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      const rows = Array.from(e.currentTarget.closest(".session-tree")?.querySelectorAll<HTMLElement>(".tree-row") ?? []);
      const i = rows.indexOf(e.currentTarget);
      rows[i + (e.key === "ArrowDown" ? 1 : -1)]?.focus();
    }
  };

  const renderFolder = (f: FolderNode, depth: number) => {
    const isClosed = collapsed.has(f.path) && !filter;
    const color = tagVar(folderColor(f.path));
    const picked = styles[f.path]?.icon;
    const icon = tagIcon(picked) ?? auto?.get(f.path)?.icon;
    const folderIcon = (closed: boolean) => (
      <span className="folder-icon" style={{ color }}>
        <TagGlyph name={picked} fallback={icon && icon !== "folder" ? icon : closed ? "folder" : "folderOpen"} size={colorful ? 20 : 16} />
      </span>
    );
    return (
      <div key={f.path} role="group">
        {renaming?.path === f.path ? (
          <div className="tree-row folder" style={{ paddingLeft: 6 + depth * 14 }}>
            <Icon name="chevDown" size={12} className="chev" />
            {folderIcon(false)}
            <input
              autoFocus
              className="tree-rename"
              aria-label={`Rename folder ${f.name}`}
              value={renaming.value}
              onFocus={(e) => e.target.select()}
              onChange={(e) => setRenaming({ path: f.path, value: e.target.value })}
              onBlur={commitRename}
              onKeyDown={(e) => {
                if (e.key === "Enter") commitRename();
                if (e.key === "Escape") setRenaming(null);
              }}
            />
          </div>
        ) : (
          <button
            type="button"
            className={`tree-row folder${isClosed ? " closed" : ""}`}
            style={{ paddingLeft: 6 + depth * 14 }}
            aria-expanded={!isClosed}
            onClick={() => toggle(f.path)}
            onContextMenu={(e) =>
              openContextMenu(
                e,
                folderMenu(f.path, isClosed, () => toggle(f.path), () => setRenaming({ path: f.path, value: f.name })),
              )
            }
            onKeyDown={(e) => {
              if (e.key === "ArrowDown" || e.key === "ArrowUp") {
                e.preventDefault();
                const rows = Array.from(e.currentTarget.closest(".session-tree")?.querySelectorAll<HTMLElement>(".tree-row") ?? []);
                rows[rows.indexOf(e.currentTarget) + (e.key === "ArrowDown" ? 1 : -1)]?.focus();
              }
            }}
          >
            <Icon name="chevDown" size={12} className="chev" />
            {folderIcon(isClosed)}
            <span className="name">{visibleText(f.name)}</span>
            <span className="meta">{count(f)}</span>
          </button>
        )}
        {!isClosed && (
          <>
            {f.folders.map((c) => renderFolder(c, depth + 1))}
            {f.sessions.map((s) => renderSession(s, depth + 1))}
          </>
        )}
      </div>
    );
  };

  const renderSession = (s: Session, depth: number) => {
    const c = connections[`conn:${s.id}`];
    const live = c?.state === "connected";
    const busy = c?.state === "connecting" || c?.state === "authenticating";
    const color = tagVar(tagColor(s.color) ?? folderColor(s.folder));
    const icon = tagIcon(s.icon) ?? (isImage(s.icon) ? "server" : jumpIds.has(s.id) ? "hop" : undefined);
    const via = s.jump.map((id) => byId.get(id)?.name).filter(Boolean);
    return (
      <div
        key={s.id}
        role="treeitem"
        aria-selected={selected === s.id}
        tabIndex={0}
        className={`tree-row host${selected === s.id ? " sel" : ""}`}
        style={{ paddingLeft: 10 + depth * 14 }}
        onClick={() => selectSession(s.id)}
        onDoubleClick={() => void connectSession(s.id)}
        onContextMenu={(e) => {
          selectSession(s.id);
          openContextMenu(e, sessionMenu(s));
        }}
        onKeyDown={(e) => onRowKey(e, s)}
        title={`${s.user}@${s.host}:${s.port}`}
      >
        <span className="host-icon" style={{ color }}>
          {icon ? <TagGlyph name={s.icon} fallback={icon} size={15} /> : <span className={`host-dot${live ? " ring" : busy ? " ring busy" : ""}`} role={live || busy ? "img" : undefined} aria-label={busy ? "Connecting" : live ? "Connected" : undefined} />}
          {icon && (live || busy) && <span className={`live ${busy ? "busy" : ""}`} aria-label={busy ? "Connecting" : "Connected"} />}
        </span>
        <span className="host-text">
          <span className="name">{visibleText(s.name)}</span>
          <span className="sub">
            {s.user && `${s.user}@`}
            {s.host}
            {s.port !== 22 && `:${s.port}`}
          </span>
        </span>
        {via.length > 0 && <span className="note">via {via.join(", ")}</span>}
        {jumpIds.has(s.id) && <span className="tag">jump host</span>}
        <span className="row-acts">
          <IconButton icon="play" label={`Connect to ${s.name}`} size={13} onClick={() => void connectSession(s.id)} />
          <IconButton icon="edit" label={`Edit ${s.name}`} size={13} onClick={() => openDialog({ kind: "sessionEditor", sessionId: s.id })} />
        </span>
      </div>
    );
  };

  return (
    <div className="session-tree">
      {showToolbar && (
        <div className="panel-toolbar">
          <label className="filter">
            <Icon name="search" size={14} />
            <input value={filter} onChange={(e) => setFilter(e.target.value)} placeholder="Filter sessions" aria-label="Filter sessions" />
          </label>
          <IconButton icon="plus" label="New session" onClick={() => openDialog({ kind: "sessionEditor", sessionId: null })} />
        </div>
      )}
      <div className="tree" role="tree" aria-label="Saved sessions" onContextMenu={(e) => !(e.target instanceof HTMLInputElement) && openContextMenu(e, sessionListMenu())}>
        {tree.folders.map((f) => renderFolder(f, 0))}
        {tree.sessions.map((s) => renderSession(s, 0))}
        {visible.length === 0 && <p className="empty-note">{filter ? "No sessions match." : "No saved sessions yet."}</p>}
      </div>
    </div>
  );
}
