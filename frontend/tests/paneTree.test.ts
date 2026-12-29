import { describe, expect, it } from "vitest";
import { clampRatio, layout, leaf, leafIds, neighbor, removeLeaf, setRatio, splitLeaf, type PaneNode } from "../src/state/paneTree";

let n = 0;
const sid = () => `s${++n}`;

describe("pane tree", () => {
  it("splits right and down, keeping order", () => {
    let t: PaneNode = leaf("a");
    t = splitLeaf(t, "a", "row", "b", sid());
    t = splitLeaf(t, "b", "col", "c", sid());
    expect(leafIds(t)).toEqual(["a", "b", "c"]);
    const { leaves } = layout(t);
    expect(leaves.get("a")).toEqual({ x: 0, y: 0, w: 0.5, h: 1 });
    expect(leaves.get("b")).toEqual({ x: 0.5, y: 0, w: 0.5, h: 0.5 });
    expect(leaves.get("c")).toEqual({ x: 0.5, y: 0.5, w: 0.5, h: 0.5 });
  });

  it("splitting an unknown leaf returns the same tree object", () => {
    const t = splitLeaf(leaf("a"), "a", "row", "b", "x");
    expect(splitLeaf(t, "zzz", "row", "q", "y")).toBe(t);
  });

  it("removing a leaf promotes its sibling and the last removal yields null", () => {
    let t: PaneNode = splitLeaf(leaf("a"), "a", "row", "b", sid());
    t = splitLeaf(t, "b", "col", "c", sid());
    const r1 = removeLeaf(t, "b")!;
    expect(leafIds(r1)).toEqual(["a", "c"]);
    expect(layout(r1).leaves.get("c")).toEqual({ x: 0.5, y: 0, w: 0.5, h: 1 });
    const r2 = removeLeaf(r1, "a")!;
    expect(r2).toEqual(leaf("c"));
    expect(removeLeaf(r2, "c")).toBeNull();
  });

  it("clamps ratios when dragging dividers", () => {
    const t = splitLeaf(leaf("a"), "a", "row", "b", "root");
    expect((setRatio(t, "root", 0.02) as { ratio: number }).ratio).toBe(0.1);
    expect((setRatio(t, "root", 5) as { ratio: number }).ratio).toBe(0.9);
    expect((setRatio(t, "root", 0.3) as { ratio: number }).ratio).toBe(0.3);
    expect(clampRatio(Number.NaN)).toBe(0.5);
    expect(layout(setRatio(t, "root", 0.3)).leaves.get("b")!.w).toBeCloseTo(0.7);
  });

  it("finds neighbours for Alt+arrow focus movement", () => {
    // a | (b / c)
    let t: PaneNode = splitLeaf(leaf("a"), "a", "row", "b", sid());
    t = splitLeaf(t, "b", "col", "c", sid());
    expect(neighbor(t, "a", "right")).toBe("b");
    expect(neighbor(t, "b", "down")).toBe("c");
    expect(neighbor(t, "c", "up")).toBe("b");
    expect(neighbor(t, "c", "left")).toBe("a");
    expect(neighbor(t, "a", "left")).toBeNull();
    expect(neighbor(t, "b", "up")).toBeNull();
  });

  it("2x2 grid moves in every direction", () => {
    // (a | b) / (c | d)
    let t: PaneNode = splitLeaf(leaf("a"), "a", "col", "c", sid());
    t = splitLeaf(t, "a", "row", "b", sid());
    t = splitLeaf(t, "c", "row", "d", sid());
    expect(leafIds(t)).toEqual(["a", "b", "c", "d"]);
    expect(neighbor(t, "a", "right")).toBe("b");
    expect(neighbor(t, "a", "down")).toBe("c");
    expect(neighbor(t, "d", "up")).toBe("b");
    expect(neighbor(t, "d", "left")).toBe("c");
  });
});
