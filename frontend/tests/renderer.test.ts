import { describe, expect, it } from "vitest";
import { parseDialogFlag } from "../src/demoMode";
import { isWebKitGtk, shouldUseWebgl } from "../src/terminal/renderer";

const GTK = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.0 Safari/605.1.15";
const CHROME_LINUX = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0.0.0 Safari/537.36";
const MAC_SAFARI = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.0 Safari/605.1.15";
const WIN_EDGE = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0 Safari/537.36 Edg/130.0";

describe("renderer choice", () => {
  it("skips WebGL on WebKitGTK only", () => {
    expect(isWebKitGtk(GTK)).toBe(true);
    expect(shouldUseWebgl(GTK)).toBe(false);
    for (const ua of [CHROME_LINUX, MAC_SAFARI, WIN_EDGE, ""]) expect(shouldUseWebgl(ua)).toBe(true);
  });
});

describe("?dialog= flag", () => {
  it("opens settings for ?dialog=settings", () => {
    expect(parseDialogFlag("settings")).toEqual({ kind: "settings", section: "appearance" });
    expect(parseDialogFlag("keys")).toEqual({ kind: "settings", section: "keys" });
    expect(parseDialogFlag("quick")).toEqual({ kind: "quickConnect" });
    expect(parseDialogFlag("nope")).toBeNull();
    expect(parseDialogFlag(null)).toBeNull();
  });
});
