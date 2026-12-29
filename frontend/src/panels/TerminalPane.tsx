import { useLayoutEffect, useRef, useState } from "react";
import { reconnect, setFindOpen } from "../state/actions";
import { stopAgent } from "../state/agents";
import { useApp } from "../state/store";
import { registry } from "../terminal/registry";
import { Icon, IconButton } from "../ui/Icon";

/**
 * Mount point for one pane's terminal. The xterm instance itself lives in the
 * registry; this component only borrows its host element, so unmounting it
 * (layout switch, split change) never destroys the terminal.
 */
export function TerminalPane({ leafId }: { leafId: string }) {
  const slot = useRef<HTMLDivElement>(null);
  const status = useApp((s) => s.leaves[leafId]?.status);
  const agent = useApp((s) => s.leaves[leafId]?.agent);
  const error = useApp((s) => s.leaves[leafId]?.error);
  const connKey = useApp((s) => s.leaves[leafId]?.connKey ?? null);
  const connState = useApp((s) => (connKey ? s.connections[connKey]?.state : undefined));
  const findOpen = useApp((s) => s.findOpenFor === leafId);

  useLayoutEffect(() => {
    const el = slot.current;
    if (!el) return;
    const r = registry();
    r.attach(leafId, el);
    return () => r.detach(leafId, el);
  }, [leafId]);

  const dropped = status === "exited" || status === "error" || connState === "disconnected" || connState === "failed";

  return (
    <div className="terminal-pane">
      {agent && !dropped && (
        <div className="agent-bar" role="status">
          <Icon name="agent" size={14} />
          <span>{agent} is working in this terminal</span>
          <button type="button" className="btn btn-small" onClick={() => void stopAgent(leafId)}>
            Stop
          </button>
        </div>
      )}
      <div className="terminal-slot" ref={slot} />
      {findOpen && <FindBar leafId={leafId} />}
      {dropped && connKey && (
        <div className="pane-banner" role="status">
          <Icon name="warning" size={14} />
          <span>{error ?? (connState === "failed" || connState === "disconnected" ? "Disconnected" : "Session ended")}</span>
          <button type="button" className="btn btn-small" onClick={() => void reconnect(connKey)} disabled={connState === "connecting" || connState === "authenticating"}>
            Reconnect
          </button>
        </div>
      )}
    </div>
  );
}

function FindBar({ leafId }: { leafId: string }) {
  const [q, setQ] = useState("");
  const [miss, setMiss] = useState(false);
  const close = () => {
    registry().clearSearch(leafId);
    setFindOpen(null);
    registry().focus(leafId);
  };
  const run = (dir: "next" | "prev") => setMiss(!registry().search(leafId, q, dir));
  return (
    <div className="find-bar" role="search">
      <input
        autoFocus
        aria-label="Find in terminal"
        placeholder="Find"
        value={q}
        className={miss && q ? "miss" : undefined}
        onChange={(e) => {
          setQ(e.target.value);
          setMiss(!registry().search(leafId, e.target.value, "next"));
        }}
        onKeyDown={(e) => {
          if (e.key === "Enter") run(e.shiftKey ? "prev" : "next");
          if (e.key === "Escape") {
            e.preventDefault();
            close();
          }
        }}
      />
      <IconButton icon="chevUp" label="Previous match" onClick={() => run("prev")} />
      <IconButton icon="chevDown" label="Next match" onClick={() => run("next")} />
      <IconButton icon="x" label="Close find" onClick={close} />
    </div>
  );
}
