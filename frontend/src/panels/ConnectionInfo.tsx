import { useEffect, useState } from "react";
import { displayNow } from "../demoMode";
import { disconnect, enableShellIntegration, reconnect, splitFocused, X11_PROBLEMS } from "../state/actions";
import { selectFocusedConn, selectFocusedLeaf, useApp } from "../state/store";
import { Icon } from "../ui/Icon";
import { Menu } from "../ui/Menu";
import { EnvTag, formatBytes, formatDuration } from "./common";
import { Tunnels } from "./Tunnels";

function useNow(ms = 30000): number {
  const [now, setNow] = useState(() => displayNow());
  useEffect(() => {
    const t = setInterval(() => setNow(displayNow()), ms);
    return () => clearInterval(t);
  }, [ms]);
  return now;
}

/** Details of the focused pane's connection: host, route with host-key state, auth, tunnels, actions. */
export function ConnectionInfo() {
  const conn = useApp(selectFocusedConn);
  const leaf = useApp(selectFocusedLeaf);
  const now = useNow();

  if (!conn) {
    return (
      <div className="conn-info">
        <p className="empty-note">{leaf?.kind === "local" ? "Local terminal: no remote connection." : "No connection in focus."}</p>
      </div>
    );
  }
  const connected = conn.state === "connected";
  const hops = ["This computer", ...conn.route];
  const info = conn.connInfo;
  const x11 = connected ? conn.x11 : undefined;
  const x11Problem = x11 && X11_PROBLEMS[x11];
  return (
    <div className="conn-info">
      <div className="conn-summary">
        <div>
          <div className="conn-title">
            {conn.label} <EnvTag env={conn.env} />
          </div>
          <div className="muted">
            {connected && conn.connectedAt ? `connected ${formatDuration(now - conn.connectedAt)}` : conn.state === "failed" ? "connection failed" : conn.state}
          </div>
        </div>
      </div>

      <div className="card-group">
        <div className="kv">
          <Icon name="globe" size={15} />
          <span className="k">Host</span>
          <span className="v mono">
            {conn.host}
            <small>port {conn.port}</small>
          </span>
        </div>
        <div className="kv">
          <Icon name="user" size={15} />
          <span className="k">User</span>
          <span className="v">{conn.user || "default"}</span>
        </div>
        <div className="kv">
          <Icon name="key" size={15} />
          <span className="k">Auth</span>
          <span className="v">{conn.connInfo?.authMethod ?? conn.authLabel}</span>
        </div>
        {info?.kex && (
          <div className="kv" title={`Key exchange ${info.kex}, cipher ${info.cipher}`}>
            <Icon name={info.postQuantum ? "shield" : "shieldAlert"} size={15} />
            <span className="k">Encryption</span>
            <span className="v">
              {info.postQuantum ? "Post-quantum" : "Classic (not post-quantum)"}
              <small className="mono">{info.kex}</small>
            </span>
          </div>
        )}
      </div>

      <h3 className="group-label">Route</h3>
      <ol className="route">
        {hops.map((h, i) => (
          <li key={`${h}-${i}`} className={`hop${i === hops.length - 1 ? " end" : ""}`}>
            <span className="node">
              <Icon name={i === 0 ? "home" : i === hops.length - 1 ? "server" : "hop"} size={14} />
            </span>
            <span className="t">
              {h}
              {i > 0 && connected && (
                <span className="verified">
                  <Icon name="shield" size={13} /> Host key verified{info?.hops[i - 1] ? ` · ${info.hops[i - 1]!.keyType}` : ""}
                </span>
              )}
              {i > 0 && connected && info?.hops[i - 1] && (
                <span className="fp mono" title={info.hops[i - 1]!.fingerprint}>
                  {info.hops[i - 1]!.host}:{info.hops[i - 1]!.port} {info.hops[i - 1]!.fingerprint}
                </span>
              )}
            </span>
          </li>
        ))}
      </ol>

      {(x11 === "active" || x11Problem || info?.legacyAlgos || info?.certValidUntil) && (
        <div className="security-flags" role="note">
          {info?.legacyAlgos && (
            <span className="flag warn">
              <Icon name="warning" size={13} /> Legacy algorithms allowed
            </span>
          )}
          {info?.certValidUntil && (
            <span className="flag">
              <Icon name="key" size={13} /> Certificate valid until {new Date(info.certValidUntil * 1000).toISOString().slice(0, 16).replace("T", " ")} UTC
            </span>
          )}
          {x11 === "active" && (
            <span className="flag warn" title="A compromised server can read the keystrokes and screen of your X11 apps.">
              <Icon name="warning" size={13} /> X11 forwarding on
            </span>
          )}
          {x11Problem && (
            <span className="flag">
              <Icon name="info" size={13} /> {x11Problem}
            </span>
          )}
        </div>
      )}

      {conn.hostInfo && connected && (
        <>
          <h3 className="group-label">Host</h3>
          <div className="card-group">
            <div className="kv">
              <Icon name="cpu" size={15} />
              <span className="k">CPU</span>
              <span className="v">
                {conn.hostInfo.cpu === undefined ? "Reading…" : `${conn.hostInfo.cpu}%`}
                {conn.hostInfo.load !== undefined && (
                  <small>
                    load {conn.hostInfo.load.toFixed(2)}
                    {conn.hostInfo.cores ? ` on ${conn.hostInfo.cores} ${conn.hostInfo.cores === 1 ? "core" : "cores"}` : ""}
                  </small>
                )}
              </span>
            </div>
            {conn.hostInfo.memTotal !== undefined && (
              <div className="kv">
                <Icon name="server" size={15} />
                <span className="k">Memory</span>
                <span className="v">
                  {formatBytes(conn.hostInfo.memUsed)} of {formatBytes(conn.hostInfo.memTotal)}
                </span>
              </div>
            )}
            {conn.hostInfo.diskTotal !== undefined && (
              <div className="kv">
                <Icon name="disk" size={15} />
                <span className="k">Disk</span>
                <span className="v">
                  {formatBytes(conn.hostInfo.diskUsed)} of {formatBytes(conn.hostInfo.diskTotal)}
                  <small>on /</small>
                </span>
              </div>
            )}
            {conn.hostInfo.uptime !== undefined && (
              <div className="kv">
                <Icon name="clock" size={15} />
                <span className="k">Up</span>
                <span className="v">{formatDuration(conn.hostInfo.uptime * 1000)}</span>
              </div>
            )}
          </div>
        </>
      )}

      <h3 className="group-label">Tunnels</h3>
      <div className="card-group">
        <Tunnels variant="list" />
      </div>

      <div className="conn-actions">
        {connected ? (
          <>
            <button type="button" className="btn" onClick={() => splitFocused("row")}>
              New pane on this host
            </button>
            {leaf && (
              <Menu
                className="btn"
                buttonContent={
                  <>
                    Enable folder tracking <Icon name="chevDown" size={12} />
                  </>
                }
                items={[
                  { label: "Detect the shell", onSelect: () => void enableShellIntegration(leaf.id) },
                  "separator",
                  { label: "bash", onSelect: () => void enableShellIntegration(leaf.id, "bash") },
                  { label: "zsh", onSelect: () => void enableShellIntegration(leaf.id, "zsh") },
                  { label: "fish", onSelect: () => void enableShellIntegration(leaf.id, "fish") },
                ]}
              />
            )}
            <button type="button" className="btn btn-danger-ghost" onClick={() => void disconnect(conn.key)}>
              Disconnect
            </button>
          </>
        ) : (
          <button type="button" className="btn btn-primary" onClick={() => void reconnect(conn.key)}>
            Reconnect
          </button>
        )}
      </div>
    </div>
  );
}

/** Breadcrumb line: route, user@host and current folder of the focused pane. */
export function RouteCrumbs() {
  const conn = useApp(selectFocusedConn);
  const leaf = useApp(selectFocusedLeaf);
  if (!leaf) return <div className="crumbs" />;
  if (!conn) {
    return (
      <div className="crumbs">
        <Icon name="terminal" size={14} />
        <span className="cur">{leaf.title}</span>
        <span className="sep">/</span>
        <span>local</span>
      </div>
    );
  }
  return (
    <div className="crumbs">
      <Icon name={conn.route.length > 1 ? "hop" : "server"} size={14} />
      {conn.route.slice(0, -1).map((h) => (
        <span key={h} className="crumb">
          {h}
          <span className="sep" aria-hidden="true">
            {" "}
            ›{" "}
          </span>
        </span>
      ))}
      <span className="cur">
        {conn.user ? `${conn.user}@` : ""}
        {conn.label}
      </span>
      {leaf.cwd && (
        <>
          <span className="sep" aria-hidden="true">
            ›
          </span>
          <span className="mono">{leaf.cwd}</span>
        </>
      )}
    </div>
  );
}
