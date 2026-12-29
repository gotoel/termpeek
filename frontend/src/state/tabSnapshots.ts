import { clampRatio, type PaneNode } from "./paneTree";
import type { AppState, Tab } from "./store";

// What is remembered of a tab, to bring it back after a restart or after it was
// closed: names, the saved session's id (or user@host:port) and the pane layout.
// No terminal output, folder, prompt or secret.

export type TabSnapshot = {
  title: string;
  renamed: boolean;
  kind: "ssh" | "local";
  /** ssh only: a saved session, or the address typed into quick connect. */
  sessionId?: string;
  target?: string;
  tree: PaneNode;
  focused: string;
  /** Local shell name per pane id (shell ids change with every run). */
  shells: Record<string, string>;
};

export const MAX_SNAPSHOTS = 40;
const MAX_PANES = 16;

const leavesOf = (n: PaneNode): string[] => (n.kind === "leaf" ? [n.id] : [...leavesOf(n.a), ...leavesOf(n.b)]);

export function snapshotTab(s: AppState, t: Tab): TabSnapshot | null {
  // An agent's tab belongs to what it is doing now.
  if (t.kind === "new" || leavesOf(t.tree).some((id) => s.leaves[id]?.agent)) return null;
  const base = { title: t.title, renamed: !!t.renamed, tree: t.tree, focused: t.focusedLeaf };
  if (t.kind === "local") {
    const shells: Record<string, string> = {};
    for (const id of leavesOf(t.tree)) {
      const name = s.localShells.find((x) => x.id === s.leaves[id]?.shellId)?.name;
      if (name) shells[id] = name;
    }
    return { ...base, kind: "local", shells };
  }
  const c = t.connKey ? s.connections[t.connKey] : undefined;
  if (!c) return null;
  if (c.sessionId) return { ...base, kind: "ssh", sessionId: c.sessionId, shells: {} };
  return { ...base, kind: "ssh", target: `${c.user ? `${c.user}@` : ""}${c.host}:${c.port}`, shells: {} };
}

/** Rebuilds the pane tree with fresh ids; null if the stored one makes no sense. */
export function cloneTree(n: unknown, uid: (p: string) => string, ids: Map<string, string>, depth = 0): PaneNode | null {
  const x = n as Partial<{ kind: string; id: string; dir: string; ratio: number; a: unknown; b: unknown }> | null;
  if (!x || typeof x.id !== "string" || depth > 8) return null;
  if (x.kind === "leaf") {
    if (ids.size >= MAX_PANES || ids.has(x.id)) return null;
    const id = uid("leaf");
    ids.set(x.id, id);
    return { kind: "leaf", id };
  }
  if (x.kind !== "split" || (x.dir !== "row" && x.dir !== "col")) return null;
  const a = cloneTree(x.a, uid, ids, depth + 1);
  const b = cloneTree(x.b, uid, ids, depth + 1);
  return a && b ? { kind: "split", id: uid("split"), dir: x.dir, ratio: clampRatio(Number(x.ratio)), a, b } : null;
}

/** Reads a stored list, dropping anything that is not a snapshot. */
export function parseSnapshots(raw: unknown): TabSnapshot[] {
  if (!Array.isArray(raw)) return [];
  return raw.slice(0, MAX_SNAPSHOTS).flatMap((r): TabSnapshot[] => {
    const x = r as Partial<TabSnapshot> | null;
    if (!x || (x.kind !== "ssh" && x.kind !== "local") || typeof x.title !== "string" || typeof x.focused !== "string" || !x.tree) return [];
    const str = (v: unknown) => (typeof v === "string" ? v : undefined);
    const shells = Object.fromEntries(Object.entries(x.shells && typeof x.shells === "object" ? x.shells : {}).filter(([, v]) => typeof v === "string"));
    return [{ title: x.title.slice(0, 200), renamed: x.renamed === true, kind: x.kind, sessionId: str(x.sessionId), target: str(x.target), tree: x.tree, focused: x.focused, shells }];
  });
}
