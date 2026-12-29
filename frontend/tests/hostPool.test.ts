// @vitest-environment jsdom
import { describe, expect, it } from "vitest";
import { HostPool } from "../src/terminal/hostPool";

// The mechanism that keeps terminals alive across layout switches: one host
// element per pane, moved between slots and a parking area, never recreated.

describe("terminal host pool", () => {
  it("re-parents the same element between slots without recreating it", () => {
    const pool = new HostPool(() => document.createElement("div"));
    const el = pool.acquire("leaf1");
    const classicSlot = document.createElement("div");
    const editorSlot = document.createElement("div");
    document.body.append(classicSlot, editorSlot);

    pool.attach("leaf1", classicSlot);
    expect(el.parentElement).toBe(classicSlot);

    // Layout switch: the new layout attaches before the old one detaches.
    pool.attach("leaf1", editorSlot);
    pool.detach("leaf1", classicSlot); // stale detach must not steal it back
    expect(el.parentElement).toBe(editorSlot);

    pool.detach("leaf1", editorSlot);
    expect(el.parentElement?.className).toBe("term-parking");
    pool.attach("leaf1", classicSlot);
    expect(pool.acquire("leaf1")).toBe(el);
    expect(pool.createdCount).toBe(1);
  });

  it("release removes the element", () => {
    const pool = new HostPool(() => document.createElement("div"));
    const el = pool.acquire("x");
    pool.release("x");
    expect(el.isConnected).toBe(false);
    expect(pool.element("x")).toBeUndefined();
  });
});
