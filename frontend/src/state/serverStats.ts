import { currentBackend, setHostStats } from "./actions";
import { selectFocusedConn, useApp } from "./store";

// Asks the server in focus for its load, memory and disk. Only that one, only
// while the window is visible, and never again for a server that cannot answer.

export const STATS_EVERY_MS = 15_000;
/** CPU use needs two readings; the second comes sooner than the rest. */
const SECOND_READING_MS = 2_000;

/** Starts polling; call once, after init. Returns a stop function. */
export function watchServerStats(): () => void {
  const failed = new Set<string>();
  let timer: ReturnType<typeof setTimeout> | null = null;
  let current: string | null = null;
  let busy = false;

  const target = () => {
    const s = useApp.getState();
    const c = selectFocusedConn(s);
    return s.settings.serverStats && c?.state === "connected" && c.connectionId && !failed.has(c.connectionId) ? { key: c.key, id: c.connectionId } : null;
  };
  const plan = (ms: number) => {
    if (timer) clearTimeout(timer);
    timer = setTimeout(() => void tick(), ms);
  };
  const tick = async () => {
    timer = null;
    const t = target();
    if (!t || busy || document.visibilityState === "hidden") return;
    busy = true;
    let next = STATS_EVERY_MS;
    try {
      const stats = await currentBackend().connStats(t.id);
      setHostStats(t.key, t.id, stats);
      if (stats.cpu === undefined) next = SECOND_READING_MS;
    } catch {
      failed.add(t.id); // no Linux, no shell access, or gone
    }
    busy = false;
    if (target()) plan(target()!.id === t.id ? next : 0);
  };
  const check = () => {
    const id = target()?.id ?? null;
    if (id === current) return;
    current = id;
    if (id) plan(0);
  };
  const visible = () => {
    if (document.visibilityState !== "hidden" && target() && !timer) plan(0);
  };
  const unsub = useApp.subscribe(check);
  document.addEventListener("visibilitychange", visible);
  check();
  return () => {
    if (timer) clearTimeout(timer);
    unsub();
    document.removeEventListener("visibilitychange", visible);
  };
}
