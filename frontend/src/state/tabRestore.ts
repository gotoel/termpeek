import { errorMessage } from "../ipc/types";
import { currentBackend, log, openSnapshot, wakeTab } from "./actions";
import { useApp, type AppState } from "./store";
import { MAX_SNAPSHOTS, parseSnapshots, snapshotTab } from "./tabSnapshots";

// Brings back the tabs of the last run. They return asleep: a tab connects when
// it is first looked at, so starting Termpeek does not log in everywhere at once.

type Stored = { active: number; tabs: unknown };

/** What to write; empty when tabs are not to be remembered. */
export function serializeTabs(s: AppState): string {
  let stored: Stored = { active: -1, tabs: [] };
  if (s.settings.restoreTabs) {
    const kept = s.tabs.flatMap((t) => {
      const snap = snapshotTab(s, t);
      return snap ? [{ id: t.id, snap }] : [];
    });
    stored = { active: kept.findIndex((k) => k.id === s.activeTabId), tabs: kept.slice(0, MAX_SNAPSHOTS).map((k) => k.snap) };
  }
  return JSON.stringify(stored);
}

export async function restoreTabs(): Promise<void> {
  if (!useApp.getState().settings.restoreTabs) return;
  let stored: Stored | null = null;
  try {
    stored = JSON.parse((await currentBackend().tabsLoad()) ?? "null") as Stored | null;
  } catch (e) {
    log(`The open tabs of last time could not be read: ${errorMessage(e)}`, "warn");
  }
  if (!stored || useApp.getState().tabs.length > 0) return;
  const ids = parseSnapshots(stored.tabs).map(openSnapshot);
  const open = ids.filter((x): x is string => !!x);
  if (open.length) useApp.setState({ activeTabId: ids[stored.active] ?? open[0]! });
}

/** Wakes a sleeping tab when it becomes the active one, and remembers the open tabs. Call once, after init. */
export function watchTabs(): () => void {
  let saved = "";
  let timer: ReturnType<typeof setTimeout> | null = null;
  const wakeActive = (s: AppState) => {
    const t = s.tabs.find((x) => x.id === s.activeTabId);
    if (t?.asleep) void wakeTab(t.id);
  };
  wakeActive(useApp.getState());
  const unsub = useApp.subscribe((s, prev) => {
    if (s.activeTabId !== prev.activeTabId || s.tabs !== prev.tabs) wakeActive(s);
    if (s.tabs === prev.tabs && s.activeTabId === prev.activeTabId && s.settings.restoreTabs === prev.settings.restoreTabs) return;
    timer ??= setTimeout(() => {
      timer = null;
      const data = serializeTabs(useApp.getState());
      if (data === saved) return;
      saved = data;
      // Failing to remember tabs is not worth interrupting anyone for.
      void currentBackend().tabsSave(data).catch(() => undefined);
    }, 300);
  });
  return () => {
    if (timer) clearTimeout(timer);
    unsub();
  };
}
