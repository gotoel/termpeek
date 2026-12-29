import { useState, type ReactNode } from "react";
import { ConnectionInfo, RouteCrumbs } from "../panels/ConnectionInfo";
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
import { Kbd } from "../ui/Kbd";
import "./editor.css";

// Editor: activity bar, collapsible side sections,
// bottom panel with Tunnels/Transfers/Log, coloured status bar.

type View = "sessions" | "files" | "tunnels" | "transfers" | "connection";
type Bottom = "tunnels" | "transfers" | "log";

const ACTIVITIES: { id: View; label: string; icon: IconName }[] = [
  { id: "sessions", label: "Sessions", icon: "sessions" },
  { id: "files", label: "Files", icon: "files" },
  { id: "transfers", label: "Transfers", icon: "transfer" },
  { id: "connection", label: "Connection", icon: "info" },
  { id: "tunnels", label: "Tunnels", icon: "tunnel" },
];

function Section({ label, children, grow = 1, defaultOpen = true }: { label: string; children: ReactNode; grow?: number; defaultOpen?: boolean }) {
  const [open, setOpen] = useState(defaultOpen);
  return (
    <section className={`e-section${open ? "" : " collapsed"}`} style={{ flexGrow: open ? grow : 0 }}>
      <button type="button" className="e-sec-head" aria-expanded={open} onClick={() => setOpen((o) => !o)}>
        <Icon name="chevDown" size={14} className="chev" />
        <span>{label}</span>
      </button>
      {open && <div className="e-sec-body">{children}</div>}
    </section>
  );
}

function Logo() {
  return (
    <svg className="e-logo" viewBox="0 0 24 24" aria-hidden="true">
      <rect x="2" y="3" width="20" height="18" rx="4" fill="var(--status-bg)" />
      <path d="m7 9 3.5 3L7 15" stroke="var(--status-text)" strokeWidth="2" fill="none" strokeLinecap="round" strokeLinejoin="round" />
      <path d="M13 15h4.5" stroke="var(--ok)" strokeWidth="2" strokeLinecap="round" />
    </svg>
  );
}

export function EditorLayout() {
  const hasTunnels = useApp(selectHasTunnels);
  const [pickedView, setView] = useState<View>("sessions");
  const view = pickedView === "tunnels" && !hasTunnels ? "sessions" : pickedView;
  const [sideOpen, setSideOpen] = useState(true);
  const [pickedBottom, setBottom] = useState<Bottom>("transfers");
  const bottom = pickedBottom === "tunnels" && !hasTunnels ? "transfers" : pickedBottom;
  const [bottomOpen, setBottomOpen] = useState(true);
  const tunnels = useActiveTunnelCount();
  const transfers = useRunningTransferCount();

  const activate = (v: View) => {
    if (v === view && sideOpen) setSideOpen(false);
    else {
      setView(v);
      setSideOpen(true);
    }
  };

  return (
    <div className={`editor${sideOpen ? "" : " side-closed"}${bottomOpen ? "" : " bottom-closed"}`}>
      <header className="e-title">
        <div className="e-title-left">
          <Logo />
          <nav className="e-menus" aria-label="Menu">
            <Menu label="File" items={() => menuFrom(["session.new", "session.quick", "session.import", "session.openShared"])} />
            <Menu label="View" items={() => menuFrom(["view.settings", "view.keybindings", "view.palette", "separator", "layout.next", "layout.classic", "layout.editor", "layout.native", "layout.rail"])} />
            <Menu label="Terminal" items={() => menuFrom(["terminal.local", LOCAL_SHELLS_ITEM, "separator", "pane.splitRight", "pane.splitDown", "pane.close", "separator", "pane.find", "pane.broadcast"])} />
          </nav>
        </div>
        <button type="button" className="e-search" onClick={() => runCommand("view.palette")}>
          <Icon name="search" size={14} />
          <span>Search sessions and commands</span>
          <Kbd command="view.palette" />
        </button>
        <div className="e-title-right">
          <IconButton icon="sidebar" label="Toggle side panel" pressed={sideOpen} onClick={() => setSideOpen((o) => !o)} />
          <IconButton icon="panelBottom" label="Toggle bottom panel" pressed={bottomOpen} onClick={() => setBottomOpen((o) => !o)} />
        </div>
      </header>

      <nav className="e-activity" aria-label="Views">
        {ACTIVITIES.filter((a) => a.id !== "tunnels" || hasTunnels).map((a) => (
          <button
            key={a.id}
            type="button"
            className={`e-act${view === a.id && sideOpen ? " on" : ""}`}
            aria-label={a.label}
            aria-pressed={view === a.id && sideOpen}
            title={a.label}
            onClick={() => activate(a.id)}
          >
            <Icon name={a.icon} size={22} />
            {a.id === "tunnels" && tunnels > 0 && <span className="e-badge">{tunnels}</span>}
            {a.id === "transfers" && transfers > 0 && <span className="e-badge">{transfers}</span>}
          </button>
        ))}
        <span className="e-act-spacer" />
      </nav>

      {sideOpen && (
        <aside className="e-side" aria-label={ACTIVITIES.find((a) => a.id === view)?.label}>
          <div className="e-side-head">
            <span>{ACTIVITIES.find((a) => a.id === view)?.label}</span>
          </div>
          {view === "sessions" && (
            <>
              <Section label="Sessions" grow={1.05}>
                <SessionTree />
              </Section>
              <Section label="Remote files" grow={1.35}>
                <RemoteFiles compactColumns />
              </Section>
            </>
          )}
          {view === "files" && (
            <Section label="Remote files">
              <RemoteFiles />
            </Section>
          )}
          {view === "tunnels" && (
            <Section label="Saved forwards">
              <Tunnels variant="list" />
            </Section>
          )}
          {view === "transfers" && (
            <Section label="Queue">
              <Transfers />
            </Section>
          )}
          {view === "connection" && (
            <Section label="Connection">
              <ConnectionInfo />
            </Section>
          )}
        </aside>
      )}

      <main className="e-main">
        <div className="e-tabs">
          <TabStrip />
          <span className="e-tab-tools">
            <IconButton icon="splitRight" label="Split right" onClick={() => runCommand("pane.splitRight")} />
            <IconButton icon="splitDown" label="Split down" onClick={() => runCommand("pane.splitDown")} />
            <IconButton icon="broadcast" label="Type in all panes" onClick={() => runCommand("pane.broadcast")} />
          </span>
        </div>
        <RouteCrumbs />
        <div className="e-panes">
          <PaneGrid />
        </div>
        {bottomOpen && (
          <section className="e-bottom" aria-label="Panel">
            <div className="e-ptabs" role="tablist">
              {(["transfers", "log", ...(hasTunnels ? ["tunnels"] : [])] as Bottom[]).map((b) => (
                <button key={b} type="button" role="tab" aria-selected={bottom === b} className={`e-ptab${bottom === b ? " on" : ""}`} onClick={() => setBottom(b)}>
                  {{ tunnels: "Tunnels", transfers: "Transfers", log: "Log" }[b]}
                  {b === "tunnels" && tunnels > 0 && <span className="e-count">{tunnels}</span>}
                  {b === "transfers" && transfers > 0 && <span className="e-count">{transfers}</span>}
                </button>
              ))}
              <span className="e-ptab-acts">
                <IconButton icon="x" label="Close panel" size={14} onClick={() => setBottomOpen(false)} />
              </span>
            </div>
            <div className="e-pbody" role="tabpanel">
              {bottom === "tunnels" && <Tunnels />}
              {bottom === "transfers" && <Transfers />}
              {bottom === "log" && <LogView />}
            </div>
          </section>
        )}
      </main>

      <footer className="e-status">
        <StatusItems />
      </footer>
    </div>
  );
}
