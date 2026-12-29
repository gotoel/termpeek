import { useEffect, useState } from "react";
import type { AgentInfo } from "../../ipc/types";
import { copyText, updateSettings } from "../../state/actions";
import { agentInfo, stopAllAgents } from "../../state/agents";
import { useApp } from "../../state/store";
import { Icon } from "../../ui/Icon";

const quote = (p: string) => (/^[\w./@-]+$/.test(p) ? p : `'${p.replaceAll("'", "'\\''")}'`);

/** Settings for AI agents that work in Termpeek. Off by default. */
export function AgentsSection() {
  const { agentControl } = useApp((s) => s.settings);
  const [info, setInfo] = useState<AgentInfo | null>(null);
  const load = () => void agentInfo().then(setInfo, () => setInfo(null));
  useEffect(load, []);

  const toggle = async (enabled: boolean) => {
    if (!enabled) await stopAllAgents();
    await updateSettings({ agentControl: { ...agentControl, enabled } });
    load();
  };
  const command = info ? `claude mcp add termpeek -- ${quote(info.program)} mcp` : "";

  return (
    <section className="settings-group" aria-label="AI agents">
      <label className="check">
        <input type="checkbox" checked={agentControl.enabled} disabled={info?.available === false} onChange={(e) => void toggle(e.target.checked)} />
        Let AI agents on this computer open terminals here
      </label>
      {info?.available === false && <p className="field-note">Not available on this system yet.</p>}
      <p className="field-note">
        An agent works in its own tabs, where you see everything it types and can stop it. It cannot see your other terminals, and never gets your passwords or keys.
      </p>
      {agentControl.enabled && (
        <>
          {info?.problem && (
            <p className="warn-text" role="alert">
              <Icon name="warning" size={13} /> {info.problem}
            </p>
          )}
          <label className="check">
            <input type="checkbox" checked={agentControl.ask} onChange={(e) => void updateSettings({ agentControl: { ...agentControl, ask: e.target.checked } })} />
            Ask me before an agent uses a server for the first time
          </label>
          <p className="field-note">Production servers are always asked about.</p>
          {command && (
            <>
              <p>To connect Claude Code, run this once in a terminal:</p>
              <p className="share-code">
                <code>{command}</code>
                <button type="button" className="btn btn-small" onClick={() => copyText(command, "Command copied")}>
                  Copy
                </button>
              </p>
              <p className="field-note">Other agents that support MCP can start the same program with the argument mcp. Agents that run ssh themselves do not show up here.</p>
            </>
          )}
        </>
      )}
    </section>
  );
}
