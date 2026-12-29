// Pane layout per tab: a binary tree (docs/design.md, "Split panes"). Pure functions only.
// `dir: "row"` places a and b side by side (split right), `"col"` stacks
// them (split down). `ratio` is the share of `a`, clamped to [0.1, 0.9].

export type Leaf = { kind: "leaf"; id: string };
export type Split = { kind: "split"; id: string; dir: "row" | "col"; ratio: number; a: PaneNode; b: PaneNode };
export type PaneNode = Leaf | Split;
export type Rect = { x: number; y: number; w: number; h: number };
export type Direction = "left" | "right" | "up" | "down";

const MIN_RATIO = 0.1;
const MAX_RATIO = 0.9;

export const clampRatio = (r: number) => Math.min(MAX_RATIO, Math.max(MIN_RATIO, Number.isFinite(r) ? r : 0.5));

export function leaf(id: string): Leaf {
  return { kind: "leaf", id };
}

export function leafIds(node: PaneNode): string[] {
  return node.kind === "leaf" ? [node.id] : [...leafIds(node.a), ...leafIds(node.b)];
}

export function contains(node: PaneNode, leafId: string): boolean {
  return leafIds(node).includes(leafId);
}

/** Replaces leaf `target` with a split holding it and a new leaf. The new leaf goes right of / below the target. */
export function splitLeaf(node: PaneNode, target: string, dir: "row" | "col", newLeafId: string, splitId: string): PaneNode {
  if (node.kind === "leaf") {
    if (node.id !== target) return node;
    return { kind: "split", id: splitId, dir, ratio: 0.5, a: node, b: leaf(newLeafId) };
  }
  const a = splitLeaf(node.a, target, dir, newLeafId, splitId);
  const b = a === node.a ? splitLeaf(node.b, target, dir, newLeafId, splitId) : node.b;
  return a === node.a && b === node.b ? node : { ...node, a, b };
}

/** Removes a leaf; its sibling takes the parent's place. Returns null when the last leaf goes. */
export function removeLeaf(node: PaneNode, target: string): PaneNode | null {
  if (node.kind === "leaf") return node.id === target ? null : node;
  const a = removeLeaf(node.a, target);
  const b = removeLeaf(node.b, target);
  if (a === null) return b;
  if (b === null) return a;
  return a === node.a && b === node.b ? node : { ...node, a, b };
}

export function setRatio(node: PaneNode, splitId: string, ratio: number): PaneNode {
  if (node.kind === "leaf") return node;
  if (node.id === splitId) return { ...node, ratio: clampRatio(ratio) };
  const a = setRatio(node.a, splitId, ratio);
  const b = setRatio(node.b, splitId, ratio);
  return a === node.a && b === node.b ? node : { ...node, a, b };
}

/** Unit-square rectangles for every leaf and split. */
export function layout(node: PaneNode, rect: Rect = { x: 0, y: 0, w: 1, h: 1 }): { leaves: Map<string, Rect>; splits: Map<string, { rect: Rect; split: Split }> } {
  const leaves = new Map<string, Rect>();
  const splits = new Map<string, { rect: Rect; split: Split }>();
  const walk = (n: PaneNode, r: Rect) => {
    if (n.kind === "leaf") {
      leaves.set(n.id, r);
      return;
    }
    splits.set(n.id, { rect: r, split: n });
    if (n.dir === "row") {
      const wa = r.w * n.ratio;
      walk(n.a, { x: r.x, y: r.y, w: wa, h: r.h });
      walk(n.b, { x: r.x + wa, y: r.y, w: r.w - wa, h: r.h });
    } else {
      const ha = r.h * n.ratio;
      walk(n.a, { x: r.x, y: r.y, w: r.w, h: ha });
      walk(n.b, { x: r.x, y: r.y + ha, w: r.w, h: r.h - ha });
    }
  };
  walk(node, rect);
  return { leaves, splits };
}

const EPS = 1e-9;

/** The leaf next to `from` in a direction (pane focus commands), or null at the edge. */
export function neighbor(node: PaneNode, from: string, dir: Direction): string | null {
  const { leaves } = layout(node);
  const src = leaves.get(from);
  if (!src) return null;
  let best: { id: string; dist: number; overlap: number } | null = null;
  for (const [id, r] of leaves) {
    if (id === from) continue;
    let dist: number;
    let overlap: number;
    if (dir === "left" || dir === "right") {
      dist = dir === "right" ? r.x - (src.x + src.w) : src.x - (r.x + r.w);
      overlap = Math.min(src.y + src.h, r.y + r.h) - Math.max(src.y, r.y);
    } else {
      dist = dir === "down" ? r.y - (src.y + src.h) : src.y - (r.y + r.h);
      overlap = Math.min(src.x + src.w, r.x + r.w) - Math.max(src.x, r.x);
    }
    if (dist < -EPS || overlap <= EPS) continue;
    if (!best || dist < best.dist - EPS || (Math.abs(dist - best.dist) <= EPS && overlap > best.overlap)) best = { id, dist, overlap };
  }
  return best?.id ?? null;
}

/** Equal-split preset helpers used by the layout buttons. */
export function evenRow(ids: string[], nextSplitId: () => string): PaneNode {
  if (ids.length === 1) return leaf(ids[0]!);
  const [first, ...rest] = ids;
  return { kind: "split", id: nextSplitId(), dir: "row", ratio: 1 / ids.length, a: leaf(first!), b: evenRow(rest, nextSplitId) };
}

export function grid2x2(ids: [string, string, string, string], nextSplitId: () => string): PaneNode {
  return {
    kind: "split",
    id: nextSplitId(),
    dir: "col",
    ratio: 0.5,
    a: { kind: "split", id: nextSplitId(), dir: "row", ratio: 0.5, a: leaf(ids[0]), b: leaf(ids[1]) },
    b: { kind: "split", id: nextSplitId(), dir: "row", ratio: 0.5, a: leaf(ids[2]), b: leaf(ids[3]) },
  };
}
