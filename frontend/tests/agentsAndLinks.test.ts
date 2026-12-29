import { beforeEach, describe, expect, it } from "vitest";
import { createMockBackend } from "../src/ipc/mock";
import * as A from "../src/state/actions";
import { stopAgent, subscribeAgents } from "../src/state/agents";
import { subscribeOpenRequests } from "../src/state/openRequests";
import { useApp } from "../src/state/store";
import { snapshotTab } from "../src/state/tabSnapshots";

const S = () => useApp.getState();
const flush = async (n = 40) => {
  for (let i = 0; i < n; i++) await new Promise((r) => setTimeout(r, 0));
};
let mock: ReturnType<typeof createMockBackend>;

beforeEach(async () => {
  A.resetForTests();
  mock = createMockBackend({ timeScale: 0 });
  A.configure({ backend: mock });
  await A.init();
  await subscribeAgents();
  await subscribeOpenRequests();
});

describe("AI agents", () => {
  const ask = async (sessionId = "s-ci-03", requestId = "r1") => {
    mock._debug.agent({ kind: "open", requestId, agent: "Claude Code", sessionId });
    await flush();
  };

  it("open a marked tab after the user allowed it, and are asked about once", async () => {
    A.openTab("local", null, "mine");
    const mine = S().activeTabId;
    await ask();
    expect(S().confirm?.title).toBe("Let Claude Code use ci-runner-03?");
    expect(S().tabs).toHaveLength(1);
    S().confirm!.resolve(true);
    await flush();
    const leaf = Object.values(S().leaves).find((l) => l.agent)!;
    expect(leaf.agent).toBe("Claude Code");
    expect(mock._debug.agentReplies).toEqual([{ requestId: "r1", paneId: leaf.paneId, error: null }]);
    expect(S().activeTabId).toBe(mine); // does not take the keyboard away
    expect(snapshotTab(S(), S().tabs[1]!)).toBeNull();

    await ask("s-ci-03", "r2");
    expect(S().confirm).toBeNull();
    expect(mock._debug.agentReplies[1]!.paneId).toBeTruthy();

    mock._debug.agent({ kind: "typed", paneId: leaf.paneId!, agent: "Claude Code", text: "uptime" });
    expect(S().log.at(-1)!.text).toBe("Claude Code in ci-runner-03: uptime");

    await stopAgent(leaf.id);
    expect(mock._debug.agentRevoked).toEqual([leaf.paneId]);
    expect(S().leaves[leaf.id]!.agent).toBeUndefined();
    await ask("s-ci-03", "r3");
    expect(S().confirm).not.toBeNull(); // stopped: asked again
  });

  it("hear no when the user says no", async () => {
    await ask();
    S().confirm!.resolve(false);
    await flush();
    expect(mock._debug.agentReplies[0]).toMatchObject({ paneId: null, error: expect.stringContaining("said no") as string });
    expect(S().tabs).toHaveLength(0);
  });

  it("that stop waiting take their question with them", async () => {
    A.confirm("First?", "");
    await ask();
    await ask("s-app-prod-01", "r2");
    mock._debug.agent({ kind: "cancel", requestId: "r1" });
    await flush();
    expect(S().confirm?.title).toBe("First?");
    S().confirm!.resolve(false);
    expect(S().confirm?.title).toContain("app-prod-01");
    mock._debug.agent({ kind: "cancel", requestId: "r2" });
    await flush();
    expect(S().confirm).toBeNull();
    expect(mock._debug.agentReplies).toEqual([]);
    expect(S().tabs).toHaveLength(0);
  });

  it("are asked about for production even when asking is off", async () => {
    await A.updateSettings({ agentControl: { enabled: true, ask: false } });
    await ask("s-app-prod-01");
    expect(S().confirm?.danger).toBe(true);
    S().confirm!.resolve(false);
    await ask("s-ci-03", "r2");
    expect(S().confirm).toBeNull();
    expect(mock._debug.agentReplies[1]!.paneId).toBeTruthy();
  });
});

describe("links and commands", () => {
  it("never connect without a yes", async () => {
    mock._debug.openRequest({ kind: "connect", target: "me@new.example:22", sessionIds: [] });
    mock._debug.openRequest({ kind: "connect", target: "x@y:22", sessionIds: ["s-ci-03"] });
    await flush();
    expect(S().confirm?.title).toBe("Connect to me@new.example:22?");
    expect(Object.keys(S().connections)).toEqual([]);
    S().confirm!.resolve(false);
    // The second question waited for the first.
    expect(S().confirm?.title).toBe("Connect to ci-runner-03?");
    S().confirm!.resolve(true);
    await flush();
    expect(Object.keys(S().connections)).toEqual(["conn:s-ci-03"]);
  });

  it("answer one question at a time", async () => {
    const got: string[] = [];
    for (const q of ["a", "b", "c"]) void A.confirm(q, "").then((ok) => got.push(q + String(ok)));
    const first = S().confirm!;
    first.resolve(true);
    first.resolve(true); // a double click
    await flush();
    expect(got).toEqual(["atrue"]);
    expect(S().confirm).toMatchObject({ title: "b", queued: true });
    expect(first.queued).toBe(false);
    S().confirm!.resolve(false);
    S().confirm!.resolve(false);
    await flush();
    expect(got).toEqual(["atrue", "bfalse", "cfalse"]);
  });

  it("name the user of the saved session", async () => {
    const s = S().sessions.find((x) => x.id === "s-ci-03")!;
    mock._debug.openRequest({ kind: "connect", target: `me@${s.host}:22`, sessionIds: [s.id] });
    await flush();
    expect(S().confirm?.message).toContain(`${s.user}@${s.host}:${s.port}`);
    S().confirm!.resolve(false);
  });

  it("accept IPv6 addresses", async () => {
    await A.quickConnect("me@[::1]:2222");
    expect(Object.values(S().connections)[0]).toMatchObject({ host: "[::1]", port: 2222, user: "me" });
  });

  it("explain a refusal", () => {
    mock._debug.openRequest({ kind: "refused", reason: "no" });
    expect(S().toast).toEqual({ text: "no", level: "error" });
  });
});
