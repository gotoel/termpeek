import type { Session } from "../ipc/types";
import {
  closeOtherTabs,
  closePane,
  closeTab,
  connectSession,
  copyFromTerminal,
  copyText,
  deleteSession,
  disconnect,
  duplicateSession,
  openFolder,
  reopenClosedTab,
  sessionsInFolder,
  setRenamingTab,
  openDialog,
  openLocalShell,
  openTab,
  pasteIntoTerminal,
  reconnect,
  setFindOpen,
  splitPane,
} from "../state/actions";
import { shortcutLabel } from "../state/commands";
import { useApp, type Tab } from "../state/store";
import { registry } from "../terminal/registry";
import { LOCAL_SHELLS_ITEM, menuFrom } from "./commandMenu";
import type { MenuItem } from "./Menu";

// What a right-click offers, per kind of thing clicked. Built when the menu opens.
// File rows build theirs in panels/RemoteFiles.tsx, next to the actions they share.

export function sessionMenu(s: Session): MenuItem[] {
  const c = useApp.getState().connections[`conn:${s.id}`];
  const live = c?.state === "connected";
  return [
    { label: live ? "Open another terminal" : "Connect", onSelect: () => void connectSession(s.id) },
    ...(live ? [{ label: "Disconnect", onSelect: () => void disconnect(c.key) }] : []),
    "separator",
    { label: "Edit…", onSelect: () => openDialog({ kind: "sessionEditor", sessionId: s.id }) },
    { label: "Duplicate", onSelect: () => void duplicateSession(s.id) },
    { label: "Share…", onSelect: () => openDialog({ kind: "share", sessionIds: [s.id], name: s.name }) },
    { label: "Copy address", onSelect: () => copyText(s.user ? `${s.user}@${s.host}` : s.host, "Address copied") },
    "separator",
    { label: "Delete…", danger: true, onSelect: () => void deleteSession(s.id) },
  ];
}

export function folderMenu(path: string, closed: boolean, onToggle: () => void, onRename: () => void): MenuItem[] {
  return [
    { label: `Open all (${sessionsInFolder(path).length})`, onSelect: () => void openFolder(path) },
    { label: closed ? "Expand" : "Collapse", onSelect: onToggle },
    "separator",
    { label: "New session in this folder…", onSelect: () => openDialog({ kind: "sessionEditor", sessionId: null, folder: path }) },
    { label: "Rename folder", onSelect: onRename },
    { label: "Icon and color…", onSelect: () => openDialog({ kind: "folderStyle", path }) },
    { label: "Share folder…", onSelect: () => openDialog({ kind: "share", sessionIds: sessionsInFolder(path).map((s) => s.id), name: path.slice(path.lastIndexOf("/") + 1) }) },
  ];
}

export const sessionListMenu = (): MenuItem[] => menuFrom(["session.new", "session.quick", "separator", "session.import", "session.openShared"]);

export const newTabMenu = (): MenuItem[] => menuFrom(["terminal.local", LOCAL_SHELLS_ITEM, "separator", "session.quick", "view.palette"]);

/** Reconnect or Disconnect, whichever applies to the connection of a tab or pane. */
function connectionItems(connKey: string | null): MenuItem[] {
  const c = connKey ? useApp.getState().connections[connKey] : undefined;
  if (!c) return [];
  if (c.state === "connected") return [{ label: "Disconnect", onSelect: () => void disconnect(c.key) }];
  return [{ label: "Reconnect", disabled: c.state === "connecting" || c.state === "authenticating", onSelect: () => void reconnect(c.key) }];
}

export function tabMenu(t: Tab): MenuItem[] {
  const s = useApp.getState();
  const items: MenuItem[] = [];
  if (t.kind === "ssh") {
    const connected = !!t.connKey && s.connections[t.connKey]?.state === "connected";
    items.push({ label: "Duplicate tab", disabled: !connected, onSelect: () => void openTab("ssh", t.connKey, t.title) }, ...connectionItems(t.connKey), "separator");
  } else if (t.kind === "local") {
    items.push({ label: "Duplicate tab", onSelect: () => void openLocalShell(s.leaves[t.focusedLeaf]?.shellId) }, "separator");
  }
  if (t.kind !== "new") items.push({ label: "Rename tab…", onSelect: () => setRenamingTab(t.id) });
  items.push({ label: "Reopen closed tab", disabled: s.closedTabs.length === 0, onSelect: reopenClosedTab }, "separator");
  items.push({ label: "Close tab", onSelect: () => closeTab(t.id) }, { label: "Close other tabs", disabled: s.tabs.length < 2, onSelect: () => closeOtherTabs(t.id) });
  return items;
}

/** The pane is focused by the mouse press that opened this, so the focused-pane commands apply to it. */
export function paneMenu(leafId: string): MenuItem[] {
  const conn = connectionItems(useApp.getState().leaves[leafId]?.connKey ?? null);
  return [
    { label: "Copy", shortcut: shortcutLabel("terminal.copy"), disabled: !registry().selection(leafId), onSelect: copyFromTerminal },
    { label: "Paste", shortcut: shortcutLabel("terminal.paste"), onSelect: pasteIntoTerminal },
    { label: "Find…", shortcut: shortcutLabel("pane.find"), onSelect: () => setFindOpen(leafId) },
    "separator",
    { label: "Snippets…", onSelect: () => openDialog({ kind: "snippets" }) },
    "separator",
    { label: "Split right", shortcut: shortcutLabel("pane.splitRight"), onSelect: () => splitPane(leafId, "row") },
    { label: "Split down", shortcut: shortcutLabel("pane.splitDown"), onSelect: () => splitPane(leafId, "col") },
    "separator",
    ...conn,
    { label: "Close pane", shortcut: shortcutLabel("pane.close"), onSelect: () => closePane(leafId) },
  ];
}
