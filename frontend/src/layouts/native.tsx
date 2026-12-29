import { useState } from "react";
import { ConnectionInfo } from "../panels/ConnectionInfo";
import { PaneGrid } from "../panels/PaneGrid";
import { RemoteFiles } from "../panels/RemoteFiles";
import { SessionTree } from "../panels/SessionTree";
import { StatusItems } from "../panels/StatusItems";
import { TabStrip } from "../panels/TabStrip";
import { Transfers, useRunningTransferCount } from "../panels/Transfers";
import { runCommand } from "../state/commands";
import { selectFocusedConn, useApp } from "../state/store";
import { Icon, IconButton } from "../ui/Icon";
import { Menu } from "../ui/Menu";
import { LOCAL_SHELLS_ITEM, menuFrom } from "../ui/commandMenu";
import { Kbd } from "../ui/Kbd";
import "./native.css";

// Native: tabs in a title-bar strip, command bar,
// navigation pane with cards, right-hand Connection pane.

type RightView = "connection" | "transfers";

export function NativeLayout() {
  const [right, setRight] = useState<RightView | null>("connection");
  const conn = useApp(selectFocusedConn);
  const transfers = useRunningTransferCount();

  const toggleRight = (v: RightView) => setRight((cur) => (cur === v ? null : v));

  return (
    <div className={`native${right ? "" : " right-closed"}`}>
      <header className="n-titlebar">
        <span className="n-mark" aria-hidden="true">
          <Icon name="terminal" size={12} />
        </span>
        <TabStrip />
        <span className="n-drag" />
      </header>

      <div className="n-cmdbar" role="toolbar" aria-label="Commands">
        <Menu
          className="n-cmd accent"
          buttonContent={
            <>
              <Icon name="plus" size={16} className="lead" />
              <span className="lbl">New session</span>
              <Icon name="chevDown" size={12} className="chev" />
            </>
          }
          items={() => menuFrom(["session.new", "session.quick", "terminal.local", LOCAL_SHELLS_ITEM, "separator", "session.import", "session.openShared", "view.settings"])}
        />
        <span className="n-vsep" />
        <Menu
          className="n-cmd"
          buttonContent={
            <>
              <Icon name="splitDown" size={16} />
              <span className="lbl">Split</span>
              <Icon name="chevDown" size={12} className="chev" />
            </>
          }
          items={() => menuFrom(["pane.splitRight", "pane.splitDown", "pane.close", "separator", "pane.broadcast"])}
        />
        <button type="button" className={`n-cmd${right === "transfers" ? " pressed" : ""}`} aria-pressed={right === "transfers"} onClick={() => toggleRight("transfers")}>
          <Icon name="transfer" size={16} />
          <span className="lbl">Transfers{transfers > 0 ? ` (${transfers})` : ""}</span>
        </button>
        <span className="n-spacer" />
        <button type="button" className="n-search" onClick={() => runCommand("view.palette")}>
          <Icon name="search" size={16} />
          <span>Search sessions and hosts</span>
          <Kbd command="view.palette" />
        </button>
        <IconButton icon="panelRight" label="Toggle connection pane" pressed={right === "connection"} onClick={() => toggleRight("connection")} />
      </div>

      <main className="n-main">
        <aside className="n-left" aria-label="Navigation">
          <section className="n-card n-sessions" aria-label="Sessions">
            <div className="n-sec-head">
              <h2>Sessions</h2>
            </div>
            <SessionTree />
          </section>
          <section className="n-card n-files" aria-label="Remote files">
            <div className="n-sec-head">
              <h2>Remote files</h2>
            </div>
            <RemoteFiles compactColumns />
          </section>
        </aside>

        <section className="n-term-card" aria-label="Terminal">
          <PaneGrid />
        </section>

        {right && (
          <aside className="n-card n-info" aria-label={right === "connection" ? "Connection" : "Transfers"}>
            <div className="n-info-head">
              <div>
                <h2>{right === "connection" ? "Connection" : "Transfers"}</h2>
                {right === "connection" && conn && <p>{conn.label}</p>}
              </div>
              <IconButton icon="x" label="Close pane" onClick={() => setRight(null)} />
            </div>
            <div className="n-info-body">{right === "connection" ? <ConnectionInfo /> : <Transfers />}</div>
          </aside>
        )}
      </main>

      <footer className="n-status">
        <StatusItems />
      </footer>
    </div>
  );
}
