import { errorMessage, type AgentEvent, type AgentInfo } from "../ipc/types";
import { closePane, confirm, connectSession, currentBackend, log, markAgentPane, terminalReady, toast, visibleText } from "./actions";
import { useApp } from "./store";

// AI agents that work in Termpeek (src-tauri/src/agent.rs): opens the terminals
// they ask for as ordinary tabs, marks them, and lets the user stop them.

/** `agent|session` pairs allowed since Termpeek started. Never saved. */
const allowed = new Set<string>();
/** Requests an agent still waits for. */
const waiting = new Map<string, AbortController>();

export async function subscribeAgents(): Promise<void> {
  allowed.clear();
  await currentBackend()
    .agentSubscribe((e) => void onEvent(e))
    .catch(() => undefined);
}

async function onEvent(e: AgentEvent): Promise<void> {
  const s = useApp.getState();
  if (e.kind === "open") {
    const gaveUp = new AbortController();
    waiting.set(e.requestId, gaveUp);
    const answer = await openFor(e.agent, e.sessionId, gaveUp.signal).catch((x: unknown) => ({ error: errorMessage(x) }));
    waiting.delete(e.requestId);
    if (gaveUp.signal.aborted) return;
    try {
      await currentBackend().agentReply(e.requestId, "paneId" in answer ? answer.paneId : null, "error" in answer ? answer.error : null);
    } catch {
      // The agent gave up just now: the terminal is an ordinary one.
      const leafId = "paneId" in answer ? useApp.getState().paneToLeaf[answer.paneId] : undefined;
      if (leafId) markAgentPane(leafId, null);
      allowed.delete(`${e.agent}|${e.sessionId}`);
    }
    return;
  }
  if (e.kind === "cancel") {
    waiting.get(e.requestId)?.abort();
    return;
  }
  const leafId = s.paneToLeaf[e.paneId];
  const leaf = leafId ? s.leaves[leafId] : undefined;
  if (!leaf) return;
  if (e.kind === "typed") log(`${e.agent} in ${tabTitle(leaf.tabId)}: ${visibleText(e.text)}`);
  else closePane(leaf.id);
}

const tabTitle = (tabId: string) => useApp.getState().tabs.find((t) => t.id === tabId)?.title ?? "a terminal";

async function openFor(agent: string, sessionId: string, gaveUp: AbortSignal): Promise<{ paneId: string } | { error: string }> {
  const session = useApp.getState().sessions.find((x) => x.id === sessionId);
  if (!session) return { error: "This server is no longer saved." };
  const name = visibleText(session.name);
  const production = session.env === "production";
  // Production is asked about even if the user switched asking off.
  if ((useApp.getState().settings.agentControl.ask || production) && !allowed.has(`${agent}|${sessionId}`)) {
    const ok = await confirm(
      `Let ${agent} use ${name}?`,
      `It can run any command on ${visibleText(session.host)} as ${visibleText(session.user)}, in a tab you can watch and stop. This holds until you close Termpeek.`,
      "Allow",
      production,
      gaveUp,
    );
    if (gaveUp.aborted) {
      log(`${agent} no longer waits for ${name}`);
      return { error: "" };
    }
    if (!ok) {
      log(`${agent} was not allowed to use ${name}`);
      return { error: "The user said no. Do not try this server again unless they ask you to." };
    }
    allowed.add(`${agent}|${sessionId}`);
  }
  let tabId: string | null = null;
  if (!(await connectSession(sessionId, { background: true, onTab: (id) => (tabId = id) })) || !tabId) {
    return { error: useApp.getState().connections[`conn:${sessionId}`]?.reason ?? "The connection did not work." };
  }
  const leafId = useApp.getState().tabs.find((t) => t.id === tabId)?.focusedLeaf;
  const paneId = leafId ? await terminalReady(leafId) : null;
  if (!leafId || !paneId) return { error: "The terminal did not open." };
  if (gaveUp.aborted) {
    allowed.delete(`${agent}|${sessionId}`);
    return { error: "" };
  }
  markAgentPane(leafId, agent);
  log(`${agent} opened a terminal on ${name}`);
  toast(`${agent} is working on ${name}.`);
  return { paneId };
}

/** Takes a terminal back from the agent; what it was running is interrupted. */
export async function stopAgent(leafId: string): Promise<void> {
  const l = useApp.getState().leaves[leafId];
  if (!l?.agent || !l.paneId) return;
  try {
    await currentBackend().agentRevoke(l.paneId);
    markAgentPane(leafId, null);
    allowed.delete(`${l.agent}|${useApp.getState().connections[l.connKey ?? ""]?.sessionId}`);
    log(`Stopped ${l.agent} in ${tabTitle(l.tabId)}`);
  } catch (e) {
    toast(errorMessage(e), "error");
  }
}

export async function stopAllAgents(): Promise<void> {
  await Promise.all(
    Object.values(useApp.getState().leaves)
      .filter((l) => l.agent)
      .map((l) => stopAgent(l.id)),
  );
}

export const agentInfo = (): Promise<AgentInfo> => currentBackend().agentInfo();
