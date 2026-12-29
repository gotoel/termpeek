import { useEffect, useState } from "react";
import { DEMO_MODE, statusNow } from "../demoMode";
import { certStatus } from "../state/certStatus";
import { openDialog, toggleBroadcast } from "../state/actions";
import { selectActiveTab, selectFocusedConn, selectFocusedLeaf, useApp } from "../state/store";
import type { HostStats } from "../ipc/types";
import { Icon } from "../ui/Icon";
import { formatBytes } from "./common";
import { useActiveTunnelCount } from "./Tunnels";
import { useRunningTransferCount } from "./Transfers";

/** Status bar items. The layout decides the bar; this renders a flat list of items. */
export function StatusItems() {
  const conn = useApp(selectFocusedConn);
  const leaf = useApp(selectFocusedLeaf);
  const tab = useApp(selectActiveTab);
  const connectedCount = useApp((s) => Object.values(s.connections).filter((c) => c.state === "connected").length);
  const tunnels = useActiveTunnelCount();
  const transfers = useRunningTransferCount();
  const mock = useApp((s) => s.backendKind === "mock");
  const logging = useApp((s) => s.settings.sessionLogs.enabled);
  const info = conn?.state === "connected" ? conn.connInfo : undefined;
  const now = useNow(!!info?.certValidUntil);
  const cert = info?.certValidUntil ? certStatus(info.certValidUntil, now, DEMO_MODE) : null;

  return (
    <>
      <span className={`status-item primary ${conn?.state === "connected" ? "ok" : conn ? "off" : ""}`}>
        <Icon name={conn ? "server" : "terminal"} size={13} />
        {conn ? (conn.state === "connected" ? `Connected: ${conn.label}` : `${conn.label}: ${conn.state}`) : leaf ? `Local: ${leaf.title}` : `${connectedCount} connected`}
      </span>
      {conn && conn.route.length > 1 && (
        <span className="status-item hide-narrow">
          <Icon name="hop" size={13} />
          via {conn.route.slice(0, -1).join(", ")}
        </span>
      )}
      {conn && (
        <span className="status-item hide-narrow">
          <Icon name="key" size={13} />
          {conn.authLabel}
        </span>
      )}
      {conn?.state === "connected" && (
        <span className="status-item">
          <Icon name="shield" size={13} />
          Host key verified
        </span>
      )}
      {cert && (
        <span className={`status-item ${cert.level}`} title={cert.title}>
          <Icon name="key" size={13} />
          {cert.text}
        </span>
      )}
      {conn?.state === "connected" && conn.x11 === "active" && (
        <span className="status-item warn" title="X11 forwarding is on: a compromised server can read the keystrokes and screen of your X11 apps.">
          <Icon name="warning" size={13} />
          X11 forwarding on
        </span>
      )}
      {info && info.kex && !info.postQuantum && (
        <span className="status-item warn hide-narrow" title="This connection uses a classic key exchange. It is not protected against future quantum decryption of recorded traffic. Use a server that offers a post-quantum key exchange (for example mlkem768x25519-sha256).">
          <Icon name="shieldAlert" size={13} />
          Classic key exchange
        </span>
      )}
      {tab?.broadcast && (
        <button type="button" className="status-item broadcast-pill" onClick={() => toggleBroadcast(tab.id)} aria-label="Type in all panes is on; click to turn off">
          <Icon name="broadcast" size={13} />
          All panes
        </button>
      )}
      <span className="status-spacer" />
      {conn?.state === "connected" && conn.hostInfo && <Stats s={conn.hostInfo} />}
      {logging && leaf?.kind === "ssh" && (
        <button type="button" className="status-item" title="What this terminal shows is saved to a log, without anything that looks like a secret. Click for the setting." onClick={() => openDialog({ kind: "settings", section: "terminal" })}>
          <Icon name="file" size={13} />
          Logging
        </button>
      )}
      {mock && !DEMO_MODE && <span className="status-item muted-item">Mock backend</span>}
      {tunnels > 0 && (
        <span className="status-item">
          <Icon name="tunnel" size={13} />
          {tunnels} {tunnels === 1 ? "tunnel" : "tunnels"}
        </span>
      )}
      {transfers > 0 && (
        <span className="status-item">
          <Icon name="transfer" size={13} />
          {transfers} transferring
        </span>
      )}
      <span className="status-item hide-narrow">UTF-8</span>
      {leaf && (
        <span className="status-item">
          {leaf.cols} × {leaf.rows}
        </span>
      )}
    </>
  );
}

const share = (used?: number, total?: number) => (used !== undefined && total ? Math.round((used / total) * 100) : undefined);
/** Percent from which a value is shown as a warning. */
const HIGH = 90;

function Stats({ s }: { s: HostStats }) {
  const items: [string, number | undefined, string][] = [
    ["CPU", s.cpu, s.load === undefined ? "CPU use" : `CPU use. Load ${s.load.toFixed(2)}${s.cores ? ` on ${s.cores} cores` : ""}`],
    ["Mem", share(s.memUsed, s.memTotal), `Memory: ${formatBytes(s.memUsed)} of ${formatBytes(s.memTotal)}`],
    ["Disk", share(s.diskUsed, s.diskTotal), `Disk on /: ${formatBytes(s.diskUsed)} of ${formatBytes(s.diskTotal)}`],
  ];
  return items.map(([label, value, title]) =>
    value === undefined ? null : (
      <span key={label} className={`status-item stat${value >= HIGH ? " warn" : ""}`} title={title}>
        {label} {value}%
      </span>
    ),
  );
}

/** Re-reads the clock every 30 s while a countdown is shown (hook runs unconditionally; `on` only gates the timer). */
function useNow(on: boolean): number {
  const [now, setNow] = useState(statusNow);
  useEffect(() => {
    if (!on || DEMO_MODE) return;
    const t = setInterval(() => setNow(statusNow()), 30_000);
    return () => clearInterval(t);
  }, [on]);
  return now;
}
