import type { OpenRequest } from "../ipc/types";
import { confirm, connectSession, currentBackend, quickConnect, toast, visibleText } from "./actions";
import { useApp } from "./store";

// `termpeek user@host` and ssh:// links (src-tauri/src/openreq.rs). Any web page
// can contain such a link, so it always ends in a question.

export async function subscribeOpenRequests(): Promise<void> {
  await currentBackend()
    .openRequestsSubscribe((r) => void onRequest(r))
    .catch(() => undefined);
}

async function onRequest(r: OpenRequest): Promise<void> {
  if (r.kind === "refused") {
    toast(r.reason, "error");
    return;
  }
  const saved = useApp.getState().sessions.find((s) => r.sessionIds.includes(s.id));
  const name = saved ? visibleText(saved.name) : r.target;
  // The saved session decides the user, which the link may not name.
  const what = saved ? `This is your saved session for ${visibleText(`${saved.user}@${saved.host}:${saved.port}`)}.` : "You have no saved session for this address.";
  if (!(await confirm(`Connect to ${name}?`, `A link or command asked for this. ${what}`, "Connect"))) return;
  if (saved) await connectSession(saved.id);
  else await quickConnect(r.target);
}
