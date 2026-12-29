// @vitest-environment jsdom
import { createElement, type ReactNode } from "react";
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it } from "vitest";
import { createMockBackend } from "../src/ipc/mock";
import type { ConnEvent } from "../src/ipc/types";
import { ConnectionInfo } from "../src/panels/ConnectionInfo";
import { StatusItems } from "../src/panels/StatusItems";
import * as A from "../src/state/actions";
import { useApp } from "../src/state/store";

const fakeHost: A.TerminalHost = {
  create: () => ({ cols: 100, rows: 30 }),
  write: () => undefined,
  writeText: () => undefined,
  paste: () => undefined,
  dispose: () => undefined,
  focus: () => undefined,
};
const SESSION = "s-app-staging-01";
const KEY = `conn:${SESSION}`;
const st = () => useApp.getState();
const flush = async () => {
  for (let i = 0; i < 20; i++) await new Promise((r) => setTimeout(r, 0));
};
const render = (c: () => ReactNode) => {
  const el = document.createElement("div");
  const root = createRoot(el);
  flushSync(() => root.render(createElement(c)));
  const text = el.textContent ?? "";
  flushSync(() => root.unmount());
  return text;
};
const panel = () => {
  const text = render(ConnectionInfo);
  expect(text).toContain("Route"); // the panel really shows this connection
  return text;
};

let send: (e: ConnEvent) => void;
async function connect(x11: boolean) {
  A.resetForTests();
  const backend = createMockBackend({ timeScale: 0 });
  const real = backend.connect.bind(backend);
  backend.connect = (id, onEvent) => {
    send = onEvent;
    return real(id, onEvent);
  };
  A.configure({ backend, terminalHost: fakeHost });
  await A.init();
  const s = st().sessions.find((x) => x.id === SESSION)!;
  await backend.sessionSave({ ...s, x11 });
  await A.init();
  await A.connectSession(SESSION);
  await flush();
}

describe("X11 forwarding indicator", () => {
  beforeEach(() => connect(true));

  it("shows only while forwarding is really active", () => {
    expect(st().connections[KEY]?.x11).toBe("active");
    expect(panel()).toContain("X11 forwarding on");
    // The classic layout has no connection panel, only the status bar.
    expect(render(StatusItems)).toContain("X11 forwarding on");
    send({ kind: "x11", state: "off" });
    expect(panel()).not.toContain("X11");
    expect(render(StatusItems)).not.toContain("X11");
  });

  it("is absent for a session with X11 off", async () => {
    await connect(false);
    expect(st().connections[KEY]?.state).toBe("connected");
    expect(panel()).not.toContain("X11");
  });

  it("explains a missing X server instead, and the terminal stays open", () => {
    send({ kind: "x11", state: "noServer" });
    expect(st().toast?.text).toContain("no X server is running");
    expect(panel()).not.toContain("X11 forwarding on");
    expect(panel()).toContain("no X server is running");
    expect(st().tabs.some((t) => t.kind === "ssh")).toBe(true);
  });

  it("disappears when the connection drops", () => {
    send({ kind: "state", state: "disconnected" });
    expect(st().connections[KEY]?.x11).toBeUndefined();
    expect(panel()).not.toContain("X11");
  });
});
