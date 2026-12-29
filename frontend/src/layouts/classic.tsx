import { useState } from "react";
import { RemoteFiles } from "../panels/RemoteFiles";
import { PaneGrid, BroadcastToggle } from "../panels/PaneGrid";
import { LocalShellMenu } from "../panels/LocalShellMenu";
import { QuickConnect } from "../panels/QuickConnect";
import { SessionTree } from "../panels/SessionTree";
import { StatusItems } from "../panels/StatusItems";
import { TabStrip } from "../panels/TabStrip";
import { Transfers } from "../panels/Transfers";
import { Tunnels } from "../panels/Tunnels";
import { runCommand } from "../state/commands";
import { selectActiveTab, selectFocusedConn, selectHasTunnels, useApp } from "../state/store";
import { Icon, type IconName } from "../ui/Icon";
import { Menu } from "../ui/Menu";
import { LOCAL_SHELLS_ITEM, menuFrom } from "../ui/commandMenu";
import { Kbd } from "../ui/Kbd";
import "./classic.css";

// Classic: menu bar, labelled toolbar, sidebar with
// a rotated tab rail, tab strip, split grid with a MultiExec footer.

type SideView = "sessions" | "files" | "tunnels" | "transfers";

const RAIL: { id: SideView; label: string; icon: IconName }[] = [
  { id: "sessions", label: "Sessions", icon: "palette" },
  { id: "files", label: "Files", icon: "folder" },
  { id: "transfers", label: "Transfers", icon: "transfer" },
  { id: "tunnels", label: "Tunnels", icon: "tunnel" },
];

function ToolButton({ icon, label, title, onClick }: { icon: IconName; label: string; title: string; onClick: () => void }) {
  return (
    <button type="button" className="c-tb" title={title} onClick={onClick}>
      <Icon name={icon} size={18} />
      <span>{label}</span>
    </button>
  );
}

export function ClassicLayout() {
  const tab = useApp(selectActiveTab);
  const conn = useApp(selectFocusedConn);
  const hasTunnels = useApp(selectHasTunnels);
  const home: SideView = tab?.kind === "ssh" ? "files" : "sessions";
  const [picked, setView] = useState<SideView>(home);
  const [seenTab, setSeenTab] = useState(tab?.id);
  // Each SSH tab brings up its own files, as in MobaXterm; other tabs bring back the
  // session list. Tunnels and Transfers stay put: they are not about one tab.
  if (tab?.id !== seenTab) {
    setSeenTab(tab?.id);
    if (picked === "sessions" || picked === "files") setView(home);
  }
  const view = picked === "tunnels" && !hasTunnels ? home : picked;
  const title = { sessions: "Sessions", files: conn ? `SFTP: ${conn.label}` : "SFTP", tunnels: "Tunnels", transfers: "Transfers" }[view];

  return (
    <div className="classic">
      <nav className="c-menubar" aria-label="Menu">
        <Menu label="Terminal" items={() => menuFrom(["terminal.local", LOCAL_SHELLS_ITEM, "separator", "pane.splitRight", "pane.splitDown", "pane.close", "separator", "pane.find", "pane.broadcast"])} />
        <Menu label="Sessions" items={() => menuFrom(["session.new", "session.quick", "session.import", "session.openShared"])} />
        <Menu label="View" items={() => menuFrom(["view.settings", "view.keybindings", "view.palette", "separator", "layout.next", "layout.classic", "layout.editor", "layout.native", "layout.rail"])} />
      </nav>

      <div className="c-toolbar" role="toolbar" aria-label="Main toolbar">
        <ToolButton icon="terminal" label="Session" title="New session" onClick={() => runCommand("session.new")} />
        <ToolButton icon="bolt" label="Quick" title="Quick connect" onClick={() => runCommand("session.quick")} />
        <div className="c-tb-split">
          <ToolButton icon="server" label="Local" title="New local terminal (default shell)" onClick={() => runCommand("terminal.local")} />
          <LocalShellMenu className="c-tb-caret" />
        </div>
        <div className="c-tb-sep" />
        <ToolButton icon="splitRight" label="Split" title="Split the focused pane" onClick={() => runCommand("pane.splitRight")} />
      </div>

      <div className="c-body">
        <aside className="c-side" aria-label="Sidebar">
          <div className="c-qc">
            <QuickConnect />
          </div>
          <div className="c-side-main">
            <div className="c-rail" role="tablist" aria-label="Sidebar panels" aria-orientation="vertical">
              {RAIL.filter((r) => r.id !== "tunnels" || hasTunnels).map((r) => (
                <button key={r.id} type="button" role="tab" aria-selected={view === r.id} className={view === r.id ? "on" : undefined} title={r.label} onClick={() => setView(r.id)}>
                  <Icon name={r.icon} size={14} />
                  <span>{r.label}</span>
                </button>
              ))}
            </div>
            <section className="c-panel" role="tabpanel" aria-label={title}>
              <div className="c-panel-head">
                <h2>{title}</h2>
              </div>
              <div className="c-panel-body">
                {/* Kept mounted: the view changes with every tab, and the filter and folded folders must survive that. */}
                <div className="c-keep" hidden={view !== "sessions"}>
                  <SessionTree />
                </div>
                {view === "files" && <RemoteFiles compactColumns />}
                {view === "tunnels" && <Tunnels variant="list" />}
                {view === "transfers" && <Transfers />}
              </div>
            </section>
          </div>
        </aside>

        <main className="c-main">
          <TabStrip />
          <div className="c-view">
            <PaneGrid />
          </div>
          <div className="c-foot">
            <BroadcastToggle />
            <Kbd command="pane.broadcast" className="c-hint" />
            <span className="c-foot-acts">
              <button type="button" className="icon-btn" aria-label="Split right" title="Split right" onClick={() => runCommand("pane.splitRight")}>
                <Icon name="splitRight" size={15} />
              </button>
              <button type="button" className="icon-btn" aria-label="Split down" title="Split down" onClick={() => runCommand("pane.splitDown")}>
                <Icon name="splitDown" size={15} />
              </button>
            </span>
          </div>
        </main>
      </div>

      <footer className="c-status">
        <StatusItems />
      </footer>
    </div>
  );
}
