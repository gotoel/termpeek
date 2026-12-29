import { readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative, sep } from "node:path";
import { describe, expect, it } from "vitest";

// Belt and braces next to the ESLint rules: scan the source tree.

const SRC = join(__dirname, "..", "src");
function files(dir: string): string[] {
  return readdirSync(dir).flatMap((f) => {
    const p = join(dir, f);
    return statSync(p).isDirectory() ? files(p) : /\.(ts|tsx)$/.test(f) ? [p] : [];
  });
}
const all = files(SRC).map((p) => ({ rel: relative(SRC, p).split(sep).join("/"), text: readFileSync(p, "utf8") }));

describe("architecture rules", () => {
  it("only src/ipc imports Tauri or calls invoke", () => {
    const offenders = all.filter((f) => !f.rel.startsWith("ipc/") && (/@tauri-apps\//.test(f.text) || /\binvoke\s*[(<]/.test(f.text)));
    expect(offenders.map((f) => f.rel)).toEqual([]);
  });

  it("no raw HTML sinks or eval anywhere", () => {
    const bad = /dangerouslySetInnerHTML|\.innerHTML\s*=|\.outerHTML\s*=|insertAdjacentHTML|\beval\s*\(|new Function\s*\(/;
    expect(all.filter((f) => bad.test(f.text)).map((f) => f.rel)).toEqual([]);
  });

  it("layouts hold no backend calls or store mutations", () => {
    const layouts = all.filter((f) => f.rel.startsWith("layouts/"));
    expect(layouts.length).toBeGreaterThanOrEqual(3);
    for (const f of layouts) {
      expect(f.text, f.rel).not.toMatch(/from "\.\.\/ipc/);
      expect(f.text, f.rel).not.toMatch(/setState\(/);
      expect(f.text, f.rel).not.toMatch(/from "\.\.\/state\/actions"/);
    }
  });

  it("no remote URLs for assets", () => {
    const remote = /(src|href)=["']https?:|@import\s+url\(["']?https?:|fonts\.googleapis/;
    expect(all.filter((f) => remote.test(f.text)).map((f) => f.rel)).toEqual([]);
  });
});
