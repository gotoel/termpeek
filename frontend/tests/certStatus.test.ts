import { describe, expect, it } from "vitest";
import { certStatus } from "../src/state/certStatus";

const T0 = Date.UTC(2026, 11, 18, 9, 12, 0); // ms
const at = (deltaSec: number) => T0 / 1000 + deltaSec;

describe("certificate status", () => {
  it("shows the time of day when within 24 h, ok when over an hour away", () => {
    const s = certStatus(at(5 * 3600), T0, true);
    expect(s).toMatchObject({ text: "Cert valid until 14:12", level: "ok" });
  });
  it("warns under one hour", () => {
    expect(certStatus(at(40 * 60), T0, true)).toMatchObject({ text: "Cert valid until 09:52", level: "warn" });
    expect(certStatus(at(3599), T0, true).level).toBe("warn");
    expect(certStatus(at(3600), T0, true).level).toBe("ok");
  });
  it("shows the date when more than 24 h away", () => {
    const s = certStatus(at(3 * 86400), T0, true);
    expect(s.text).toBe("Cert valid until Dec 21, 2026");
    expect(s.level).toBe("ok");
  });
  it("is an error once expired, with the time or the date", () => {
    expect(certStatus(at(-60), T0, true)).toMatchObject({ text: "Cert expired 09:11", level: "error" });
    expect(certStatus(at(0), T0, true).level).toBe("error");
    expect(certStatus(at(-3 * 86400), T0, true)).toMatchObject({ text: "Cert expired Dec 15, 2026", level: "error" });
  });
});
