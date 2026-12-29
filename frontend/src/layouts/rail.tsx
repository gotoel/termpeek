import { useState } from "react";
import { ConnectionInfo } from "../panels/ConnectionInfo";
import { LogView } from "../panels/LogView";
import { PaneGrid } from "../panels/PaneGrid";
import { RemoteFiles } from "../panels/RemoteFiles";
import { SessionTree } from "../panels/SessionTree";
import { StatusItems } from "../panels/StatusItems";
import { TabStrip } from "../panels/TabStrip";
import { Transfers, useRunningTransferCount } from "../panels/Transfers";
import { Tunnels, useActiveTunnelCount } from "../panels/Tunnels";
import { runCommand } from "../state/commands";
import { selectHasTunnels, useApp } from "../state/store";
import { Icon, IconButton, type IconName } from "../ui/Icon";
import { Menu } from "../ui/Menu";
import { LOCAL_SHELLS_ITEM, menuFrom } from "../ui/commandMenu";
import "./rail.css";

// Rail: a strip of icons, a tall session list in colour, and the files of the
// connected server below the terminal.

type Side = "sessions" | "connection";
type Dock = "files" | "transfers" | "tunnels" | "log";

const DOCK: Record<Dock, string> = { files: "Files", transfers: "Transfers", tunnels: "Tunnels", log: "Log" };

function RailButton({ icon, label, on, count, onClick }: { icon: IconName; label: string; on?: boolean; count?: number; onClick: () => void }) {
  return (
    <button type="button" className={`r-btn${on ? " on" : ""}`} aria-label={label} aria-pressed={on} title={label} onClick={onClick}>
      <Icon name={icon} size={20} />
      {!!count && <span className="r-badge">{count}</span>}
    </button>
  );
}

export function RailLayout() {
  const hasTunnels = useApp(selectHasTunnels);
  const [side, setSide] = useState<Side | null>("sessions");
  const [picked, setDock] = useState<Dock | null>("files");
  const dock = picked === "tunnels" && !hasTunnels ? "files" : picked;
  const tunnels = useActiveTunnelCount();
  const transfers = useRunningTransferCount();

  const toggleSide = (v: Side) => setSide((cur) => (cur === v ? null : v));
  const toggleDock = (v: Dock) => setDock((cur) => (cur === v ? null : v));
  const counts: Partial<Record<Dock, number>> = { transfers, tunnels };

  return (
    <div className="rail">
      <nav className="r-rail" aria-label="Views">
        <Menu
          className="r-menu"
          ariaLabel="Menu"
          buttonContent={<Icon name="terminal" size={22} />}
          items={() =>
            menuFrom([
              "session.new", "session.quick", "session.import", "session.openShared", "separator",
              "terminal.local", LOCAL_SHELLS_ITEM, "terminal.snippets", "separator",
              "pane.splitRight", "pane.splitDown", "pane.find", "pane.broadcast", "separator",
              "view.palette", "view.settings", "layout.classic", "layout.editor", "layout.native",
            ])
          }
        />
        <RailButton icon="sessions" label="Sessions" on={side === "sessions"} onClick={() => toggleSide("sessions")} />
        <RailButton icon="info" label="Connection" on={side === "connection"} onClick={() => toggleSide("connection")} />
        <span className="r-sep" />
        <RailButton icon="files" label="Files" on={dock === "files"} onClick={() => toggleDock("files")} />
        <RailButton icon="transfer" label="Transfers" on={dock === "transfers"} count={transfers} onClick={() => toggleDock("transfers")} />
        {hasTunnels && <RailButton icon="tunnel" label="Tunnels" on={dock === "tunnels"} count={tunnels} onClick={() => toggleDock("tunnels")} />}
        <span className="r-sep" />
        <RailButton icon="bolt" label="Quick connect" onClick={() => runCommand("session.quick")} />
        <RailButton icon="search" label="Search sessions and commands" onClick={() => runCommand("view.palette")} />
      </nav>

      {/* Hidden, not removed: the filter and the folded folders survive closing the panel. */}
      <aside className="r-side" hidden={!side} aria-label={side === "connection" ? "Connection" : "Sessions"}>
        <div className="r-keep" hidden={side === "connection"}>
          <SessionTree colorful />
        </div>
        {side === "connection" && (
          <div className="r-conn">
            <ConnectionInfo />
          </div>
        )}
      </aside>

      <main className="r-main">
        <div className="r-tabs">
          <TabStrip />
          <span className="r-tools">
            <IconButton icon="splitRight" label="Split right" onClick={() => runCommand("pane.splitRight")} />
            <IconButton icon="splitDown" label="Split down" onClick={() => runCommand("pane.splitDown")} />
            <IconButton icon="broadcast" label="Type in all panes" onClick={() => runCommand("pane.broadcast")} />
          </span>
        </div>
        <div className="r-panes">
          <PaneGrid />
        </div>
        {dock && (
          <section className="r-dock" aria-label={DOCK[dock]}>
            <div className="r-dtabs" role="tablist">
              {(Object.keys(DOCK) as Dock[])
                .filter((d) => d !== "tunnels" || hasTunnels)
                .map((d) => (
                  <button key={d} type="button" role="tab" aria-selected={dock === d} className={`r-dtab${dock === d ? " on" : ""}`} onClick={() => setDock(d)}>
                    {DOCK[d]}
                    {!!counts[d] && <span className="r-count">{counts[d]}</span>}
                  </button>
                ))}
              <IconButton icon="x" label="Close panel" size={14} className="r-dclose" onClick={() => setDock(null)} />
            </div>
            <div className="r-dbody" role="tabpanel">
              {dock === "files" && <RemoteFiles />}
              {dock === "transfers" && <Transfers />}
              {dock === "tunnels" && <Tunnels />}
              {dock === "log" && <LogView />}
            </div>
          </section>
        )}
      </main>

      <footer className="r-status">
        <StatusItems />
      </footer>
    </div>
  );
}
