import { describe, expect, it } from "vitest";
import { fuzzyFilter, fuzzyMatch } from "../src/state/fuzzy";

describe("fuzzy matcher", () => {
  it("matches subsequences case-insensitively and returns indices", () => {
    const r = fuzzyMatch("apd", "app-prod-01");
    expect(r).not.toBeNull();
    expect(r!.indices.map((i) => "app-prod-01"[i]).join("")).toBe("apd");
  });

  it("rejects when characters are missing or out of order", () => {
    expect(fuzzyMatch("xyz", "app-prod-01")).toBeNull();
    expect(fuzzyMatch("dorp", "prod")).toBeNull();
  });

  it("empty query matches everything with score 0", () => {
    expect(fuzzyMatch("", "anything")).toEqual({ score: 0, indices: [] });
  });

  it("ranks substring and word-start matches above scattered ones", () => {
    const items = ["Connect: db-prod-01", "Connect: app-prod-01", "Split pane down", "Theme: Classic Dark"];
    const ranked = fuzzyFilter("prod", items, (s) => s).map((r) => r.item);
    expect(ranked.slice(0, 2).sort()).toEqual(["Connect: app-prod-01", "Connect: db-prod-01"]);
    expect(ranked).not.toContain("Theme: Classic Dark");
    const split = fuzzyFilter("spd", items, (s) => s).map((r) => r.item);
    expect(split[0]).toBe("Split pane down");
  });

  it("prefers word boundaries: 'cd' finds Classic Dark", () => {
    const r = fuzzyMatch("cd", "Theme: Classic Dark")!;
    expect(r.indices).toEqual([7, 15]);
  });
});
