import { beforeEach, describe, expect, it } from "vitest";
import { createMockBackend } from "../src/ipc/mock";
import * as A from "../src/state/actions";
import { selectFilesFollow, selectFilesPath, selectFocusedLeaf, useApp } from "../src/state/store";

// End-to-end through the store with the mock backend: typing `cd` in the
// focused pane emits a cwd event, and the remote file browser path follows.

const flush = async (n = 20) => {
  for (let i = 0; i < n; i++) await new Promise((r) => setTimeout(r, 0));
};

const written: Record<string, string> = {};
const dec = new TextDecoder();
const fakeHost: A.TerminalHost = {
  create: () => ({ cols: 100, rows: 30 }),
  write: (id, b) => (written[id] = (written[id] ?? "") + dec.decode(b)),
  writeText: (id, t) => (written[id] = (written[id] ?? "") + t),
  paste: () => undefined,
  dispose: () => undefined,
  focus: () => undefined,
};

describe("follow terminal folder (mock backend)", () => {
  beforeEach(async () => {
    A.resetForTests();
    A.configure({ backend: createMockBackend({ timeScale: 0 }), terminalHost: fakeHost });
    await A.init();
  });

  it("cd in the focused pane moves the file browser, and the listing matches", async () => {
    await A.connectSession("s-app-staging-01");
    await flush();
    const leaf = selectFocusedLeaf(useApp.getState())!;
    expect(leaf.status).toBe("live");
    expect(leaf.cwd).toBe("/home/deploy");
    expect(selectFilesPath(useApp.getState())).toBe("/home/deploy");

    A.paneInput(leaf.id, "cd /srv/app/releases/current\r");
    await flush();
    expect(selectFocusedLeaf(useApp.getState())!.cwd).toBe("/srv/app/releases/current");
    expect(selectFilesPath(useApp.getState())).toBe("/srv/app/releases/current");

    const listing = await A.listFiles(leaf.connKey!, selectFilesPath(useApp.getState())!);
    expect(listing.path).toBe("/srv/app/releases/2026-12-18-0912");
    expect(listing.entries.map((e) => e.name)).toContain("REVISION");
    expect(written[leaf.id]).toContain("Mock shell #");
  });

  it("only the focused pane drives the browser, and manual navigation pauses following", async () => {
    await A.connectSession("s-app-staging-01");
    await flush();
    const first = selectFocusedLeaf(useApp.getState())!;
    A.splitPane(first.id, "row");
    await flush();
    const second = selectFocusedLeaf(useApp.getState())!;
    expect(second.id).not.toBe(first.id);

    A.paneInput(first.id, "cd /var/log\r");
    await flush();
    // focus is on the second pane, still in home
    expect(selectFilesPath(useApp.getState())).toBe("/home/deploy");
    A.focusLeaf(first.id);
    expect(selectFilesPath(useApp.getState())).toBe("/var/log");

    A.navigateFiles("/etc");
    expect(selectFilesFollow(useApp.getState())).toBe(false);
    // Only that pane stops following.
    A.focusLeaf(second.id);
    expect(selectFilesFollow(useApp.getState())).toBe(true);
    expect(selectFilesPath(useApp.getState())).toBe("/home/deploy");
    A.focusLeaf(first.id);
    A.paneInput(first.id, "cd /tmp\r");
    await flush();
    expect(selectFilesPath(useApp.getState())).toBe("/etc");
    A.setFollow(true);
    expect(selectFilesPath(useApp.getState())).toBe("/tmp");
  });

  it("broadcast sends input to every pane in the tab", async () => {
    await A.connectSession("s-app-staging-01");
    await flush();
    const a = selectFocusedLeaf(useApp.getState())!;
    A.splitPane(a.id, "col");
    await flush();
    const b = selectFocusedLeaf(useApp.getState())!;
    A.toggleBroadcast();
    A.paneInput(b.id, "cd /etc\r");
    await flush();
    const s = useApp.getState();
    expect(s.leaves[a.id]!.cwd).toBe("/etc");
    expect(s.leaves[b.id]!.cwd).toBe("/etc");
  });

  it("prompts flow through the store and secrets are never stored", async () => {
    const p = A.connectSession("s-db-prod-01");
    await flush();
    const prompt = useApp.getState().prompts[0]!;
    expect(prompt.prompt.kind).toBe("password");
    await A.answerPrompt(prompt.promptId, { kind: "secret", value: "hunter2", save: false });
    await p;
    await flush();
    expect(JSON.stringify(useApp.getState())).not.toContain("hunter2");
    expect(selectFocusedLeaf(useApp.getState())?.status).toBe("live");
  });

  it("a changed host key blocks the connection", async () => {
    const p = A.connectSession("s-old-nas");
    await flush();
    const prompt = useApp.getState().prompts[0]!;
    expect(prompt.prompt.kind).toBe("hostKeyChanged");
    await A.answerPrompt(prompt.promptId, { kind: "reject" });
    await p;
    expect(useApp.getState().connections["conn:s-old-nas"]!.state).toBe("failed");
    expect(useApp.getState().tabs).toHaveLength(0);
  });
});
