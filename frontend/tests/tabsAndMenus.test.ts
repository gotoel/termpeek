import { beforeEach, describe, expect, it, vi } from "vitest";
import { createMockBackend } from "../src/ipc/mock";
import * as A from "../src/state/actions";
import { selectActiveTab, selectFilesPath, selectFocusedLeaf, useApp } from "../src/state/store";
import { sessionMenu, tabMenu } from "../src/ui/contextMenus";
import type { MenuItem } from "../src/ui/Menu";

const flush = async (n = 20) => {
  for (let i = 0; i < n; i++) await new Promise((r) => setTimeout(r, 0));
};
const fakeHost: A.TerminalHost = {
  create: () => ({ cols: 100, rows: 30 }),
  write: () => undefined,
  writeText: () => undefined,
  paste: () => undefined,
  dispose: () => undefined,
  focus: () => undefined,
};
const st = () => useApp.getState();
const labels = (m: MenuItem[]) => m.flatMap((i) => (i === "separator" ? [] : [i.label]));

let backend: ReturnType<typeof createMockBackend>;
beforeEach(async () => {
  A.resetForTests();
  backend = createMockBackend({ timeScale: 0 });
  A.configure({ backend, terminalHost: fakeHost });
  await A.init();
});

describe("blank new tab", () => {
  it("is replaced in place by whatever is opened from it", async () => {
    await A.openLocalShell();
    A.openNewTab();
    const blank = st().activeTabId!;
    await A.openLocalShell();
    A.activateTab(st().tabs[0]!.id);
    await A.connectSession("s-app-staging-01");
    expect(st().tabs.map((t) => t.kind)).toEqual(["local", "local", "ssh"]);
    expect(st().tabs.some((t) => t.id === blank)).toBe(false);
  });

  it("stays when something else is opened from another tab", async () => {
    await A.openLocalShell();
    A.openNewTab();
    A.activateTab(st().tabs[0]!.id);
    await A.openLocalShell();
    expect(st().tabs.map((t) => t.kind)).toEqual(["local", "new", "local"]);
  });

  it("closes like any tab, also with the close-pane command", async () => {
    await A.openLocalShell();
    A.openNewTab();
    A.closeFocusedPane();
    expect(st().tabs.map((t) => t.kind)).toEqual(["local"]);
    expect(selectActiveTab(st())?.kind).toBe("local");
    A.openNewTab();
    A.closeOtherTabs(st().activeTabId!);
    expect(st().tabs.map((t) => t.kind)).toEqual(["new"]);
  });
});

describe("folder tracking is on by default", () => {
  it("starts for saved sessions and quick connects, not for a session that has it off", async () => {
    const enable = vi.spyOn(backend, "shellIntegrationEnable");
    await A.connectSession("s-app-staging-01");
    await flush();
    expect(enable).toHaveBeenCalledTimes(1);
    const q = A.quickConnect("me@example.test");
    await flush();
    await A.answerPrompt(st().prompts[0]!.promptId, { kind: "accept", remember: false });
    await q;
    await flush();
    expect(enable).toHaveBeenCalledTimes(2);
    await A.connectSession("s-ci-03"); // followCwd: false
    await A.openLocalShell();
    await flush();
    expect(enable).toHaveBeenCalledTimes(2);
  });

  it("a shell that cannot track is logged, not shown as an error", async () => {
    vi.spyOn(backend, "shellIntegrationEnable").mockRejectedValue({ code: "unsupported", message: "The remote login shell is not bash, zsh or fish." });
    await A.connectSession("s-app-staging-01");
    await flush();
    expect(st().toast).toBeNull();
    expect(st().log.some((l) => l.level === "warn" && l.text.includes("Folder tracking is off"))).toBe(true);
  });

  it("each tab keeps its own place in the file browser", async () => {
    await A.connectSession("s-app-staging-01");
    await flush();
    const a = st().activeTabId!;
    A.navigateFiles("/etc");
    await A.connectSession("s-app-staging-01"); // second tab on the same connection
    await flush();
    expect(selectFilesPath(st())).toBe("/home/deploy");
    A.activateTab(a);
    expect(selectFilesPath(st())).toBe("/etc");
    A.closeTab(a);
    expect(Object.keys(st().filesManual)).toEqual([]);
  });
});

describe("right-click menus", () => {
  it("a session offers Connect, then Disconnect once it is connected", async () => {
    const s = st().sessions.find((x) => x.id === "s-app-staging-01")!;
    expect(labels(sessionMenu(s))).toEqual(["Connect", "Edit…", "Duplicate", "Share…", "Copy address", "Delete…"]);
    await A.connectSession(s.id);
    await flush();
    expect(labels(sessionMenu(s)).slice(0, 2)).toEqual(["Open another terminal", "Disconnect"]);
    expect(labels(tabMenu(selectActiveTab(st())!))).toEqual(["Duplicate tab", "Disconnect", "Rename tab…", "Reopen closed tab", "Close tab", "Close other tabs"]);
    expect(selectFocusedLeaf(st())?.status).toBe("live");
  });

  it("duplicating a session never copies its saved secret", async () => {
    const s = st().sessions.find((x) => x.id === "s-app-staging-01")!;
    await A.saveSession({ ...s, auth: { kind: "password", credentialId: "cred-1" } });
    await A.duplicateSession(s.id);
    const copy = st().sessions.find((x) => x.name === `${s.name} (copy)`)!;
    expect(copy.id).not.toBe(s.id);
    expect(copy.host).toBe(s.host);
    expect(copy.auth).toEqual({ kind: "password" });
  });
});
