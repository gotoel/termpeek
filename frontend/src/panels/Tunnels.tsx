import type { Forward, ForwardStatus } from "../ipc/types";
import { openDialog, startForward, stopForward } from "../state/actions";
import { useApp, type ConnRecord } from "../state/store";
import { Icon, IconButton } from "../ui/Icon";
import { formatBytes } from "./common";

type Row = { conn: ConnRecord; f: Forward; st: ForwardStatus | undefined };

const isLoopback = (h: string) => h === "127.0.0.1" || h === "localhost" || h === "::1";

function useRows(): Row[] {
  const sessions = useApp((s) => s.sessions);
  const connections = useApp((s) => s.connections);
  const rows: Row[] = [];
  for (const c of Object.values(connections)) {
    if (c.state !== "connected" || !c.sessionId) continue;
    const s = sessions.find((x) => x.id === c.sessionId);
    for (const f of s?.forwards ?? []) rows.push({ conn: c, f, st: c.forwards[f.id] });
  }
  return rows;
}

export function useActiveTunnelCount(): number {
  return useApp((s) => Object.values(s.connections).reduce((n, c) => n + Object.values(c.forwards).filter((f) => f.state === "active").length, 0));
}

function StateCell({ st }: { st: ForwardStatus | undefined }) {
  const state = st?.state ?? "stopped";
  const label = { stopped: "Stopped", starting: "Starting", active: "Active", error: "Error" }[state];
  return (
    <span className={`fwd-state ${state}`}>
      <span className="dot" aria-hidden="true" />
      {label}
      {st?.error && <span className="fwd-error">{st.error}</span>}
    </span>
  );
}

/** Port forwards of all connected sessions: type, listen, destination, state, traffic, start/stop. */
export function Tunnels({ variant = "table" }: { variant?: "table" | "list" }) {
  const rows = useRows();

  if (rows.length === 0) {
    return <p className="empty-note">No tunnels. Forwards configured on a session appear here once it is connected.</p>;
  }

  const toggle = (r: Row) => {
    const on = r.st?.state === "active" || r.st?.state === "starting";
    void (on ? stopForward(r.conn.key, r.f.id) : startForward(r.conn.key, r.f.id));
  };

  if (variant === "list") {
    return (
      <ul className="tunnel-list">
        {rows.map((r) => {
          const on = r.st?.state === "active" || r.st?.state === "starting";
          return (
            <li key={`${r.conn.key}/${r.f.id}`} className="tunnel-item">
              <div className="tx">
                <b>
                  <span className="kind-badge">{r.f.kind === "local" ? "L" : r.f.kind === "remote" ? "R" : "D"}</span>
                  {r.f.bindHost}:{r.f.bindPort}
                </b>
                <span className="mono">{r.f.kind === "dynamic" ? "SOCKS5 proxy" : `${r.f.targetHost}:${r.f.targetPort}`}</span>
                {r.st?.state === "error" && <span className="fwd-error">{r.st.error}</span>}
              </div>
              <button
                type="button"
                role="switch"
                aria-checked={on}
                aria-label={`${on ? "Stop" : "Start"} tunnel ${r.f.bindHost}:${r.f.bindPort}`}
                className={`switch${on ? " on" : ""}`}
                onClick={() => toggle(r)}
              />
            </li>
          );
        })}
      </ul>
    );
  }

  return (
    <table className="tunnels-table">
      <thead>
        <tr>
          <th>Type</th>
          <th>Listen</th>
          <th>Destination</th>
          <th>Via</th>
          <th>State</th>
          <th>Traffic</th>
          <th>
            <span className="sr-only">Actions</span>
          </th>
        </tr>
      </thead>
      <tbody>
        {rows.map((r) => {
          const on = r.st?.state === "active" || r.st?.state === "starting";
          return (
            <tr key={`${r.conn.key}/${r.f.id}`}>
              <td>
                <span className="fwd-kind">
                  <Icon name="tunnel" size={14} />
                  {r.f.kind === "local" ? "Local" : r.f.kind === "remote" ? "Remote" : "Dynamic"}
                </span>
              </td>
              <td className="mono">
                {r.f.bindHost}:{r.f.bindPort}
                {!isLoopback(r.f.bindHost) && (
                  <span className="warn-text" title="Listening on a non-loopback interface: other machines can connect.">
                    {" "}
                    <Icon name="warning" size={13} /> exposed
                  </span>
                )}
              </td>
              <td className="mono">{r.f.kind === "dynamic" ? "SOCKS5 proxy" : `${r.f.targetHost}:${r.f.targetPort}`}</td>
              <td>{r.conn.label}</td>
              <td>
                <StateCell st={r.st} />
              </td>
              <td className="mono muted">{r.st && (r.st.bytesIn || r.st.bytesOut) ? `in ${formatBytes(r.st.bytesIn)} / out ${formatBytes(r.st.bytesOut)}` : "-"}</td>
              <td className="row-actions">
                <IconButton icon={on ? "stop" : "play"} label={on ? "Stop tunnel" : "Start tunnel"} size={14} onClick={() => toggle(r)} />
                {r.conn.sessionId && (
                  <IconButton icon="edit" label="Edit forwards" size={14} onClick={() => openDialog({ kind: "sessionEditor", sessionId: r.conn.sessionId })} />
                )}
              </td>
            </tr>
          );
        })}
      </tbody>
    </table>
  );
}
