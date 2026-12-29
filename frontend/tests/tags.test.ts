import { describe, expect, it } from "vitest";
import { contrast } from "../src/theme/contrast";
import { autoStyles } from "../src/theme/autoStyle";
import { fit, iconLabel, isIconImage } from "../src/theme/customIcons";
import { normalizeSettings } from "../src/state/settings";
import { inheritedColor, moveStyles, TAG_COLOR_NAMES } from "../src/theme/tags";
import { tagHex, THEMES } from "../src/theme/themes";

describe("folder and session colours", () => {
  it("stay visible (3:1) on every surface of every theme", () => {
    const low: string[] = [];
    for (const t of THEMES)
      for (const name of TAG_COLOR_NAMES)
        for (const s of ["bgApp", "bgPanel", "bgRaised", "bgHover", "bgSelected"] as const) {
          const r = contrast(tagHex(t, name), t.ui[s]);
          if (r < 3) low.push(`${t.id} ${name} on ${s}: ${r.toFixed(2)}`);
        }
    expect(low).toEqual([]);
  });

  it("sessions take the nearest folder's colour; unknown names are ignored", () => {
    const styles = { Home: { color: "teal" }, "Home/Lab": { icon: "cube" }, "Home/Lab/Old": { color: "nope" } };
    expect(inheritedColor("Home/Lab/Old", styles)).toBe("teal");
    expect(inheritedColor("Homes", styles)).toBeUndefined();
    expect(inheritedColor("", styles)).toBeUndefined();
  });

  it("follow a renamed folder and its subfolders", () => {
    expect(moveStyles({ A: { color: "red" }, "A/B": { icon: "star" }, AB: { color: "blue" } }, "A", "X/Y")).toEqual({
      "X/Y": { color: "red" },
      "X/Y/B": { icon: "star" },
      AB: { color: "blue" },
    });
  });
});

describe("automatic folder looks", () => {
  const folders = ["Production", "Hypervisors/Games", "Hypervisors/Runners", "Hypervisors/Docker", "Databases", "Cloud", "Laptops", "zzz"];

  it("give every folder a colour that differs from its neighbours and parent", () => {
    const a = autoStyles(folders, {});
    const colors = (paths: string[]) => paths.map((p) => a.get(p)!.color);
    const top = colors(["Production", "Hypervisors", "Databases", "Cloud", "Laptops", "zzz"]);
    const inner = colors(["Hypervisors", "Hypervisors/Games", "Hypervisors/Runners", "Hypervisors/Docker"]);
    expect(top.every(Boolean)).toBe(true);
    expect(new Set(top).size).toBe(top.length);
    expect(new Set(inner).size).toBe(inner.length);
    expect(a.get("Hypervisors/Docker")).toEqual({ icon: "containers", color: "blue" });
    expect(a.get("zzz")!.icon).toBeUndefined();
  });

  it("never override what was picked, for the folder or for those below it", () => {
    const a = autoStyles(folders, { Hypervisors: { color: "pink", icon: "home" }, "Hypervisors/Docker": { color: "red" } });
    expect(a.get("Hypervisors")).toEqual({ color: "pink", icon: "home" });
    expect(a.get("Hypervisors/Runners")!.color).toBe("pink");
    expect(a.get("Hypervisors/Docker")!.color).toBe("red");
    expect(autoStyles(folders, {})).toEqual(autoStyles([...folders].reverse(), {}));
  });
});

describe("pictures as icons", () => {
  const png = "data:image/png;base64,iVBORw0KGgoAAAA=";

  it("only small PNG data is kept", () => {
    expect(isIconImage({ name: "a", data: png })).toBe(true);
    for (const data of ["https://example.com/a.png", "data:image/svg+xml;base64,PHN2Zz4=", `${png}") url(x`, png + "A".repeat(40000)]) expect(isIconImage({ name: "a", data })).toBe(false);
    const s = normalizeSettings({ layout: "rail", customIcons: { a: { name: "a", data: png }, b: { name: "b", data: "javascript:x" } } });
    expect(s.layout).toBe("rail");
    expect(Object.keys(s.customIcons)).toEqual(["a"]);
  });

  it("keep their proportions and get a short label", () => {
    expect(fit(200, 100, 64)).toEqual({ x: 0, y: 16, w: 64, h: 32 });
    expect(iconLabel("proxmox-logo.svg")).toBe("proxmox-logo");
    expect(iconLabel(".png")).toBe("Image");
  });
});
