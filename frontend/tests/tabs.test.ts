import { afterEach, beforeEach, describe, expect, it } from "vitest";
import type { Backend } from "../src/ipc";
import { createMockBackend } from "../src/ipc/mock";
import * as A from "../src/state/actions";
import { leafIds } from "../src/state/paneTree";
import { selectActiveTab, useApp } from "../src/state/store";
import { restoreTabs, watchTabs } from "../src/state/tabRestore";
import { parseSnapshots } from "../src/state/tabSnapshots";

const flush = async (n = 30) => {
  for (let i = 0; i < n; i++) await new Promise((r) => setTimeout(r, 0));
};
const S = () => useApp.getState();
const titles = () => S().tabs.map((t) => t.title);
const add = (n: string) => A.openTab("local", null, n);

let backend: Backend;
let stop: (() => void) | null = null;
let connects: string[];

async function start(): Promise<void> {
  A.resetForTests();
  const mock = createMockBackend({ timeScale: 0 });
  connects = [];
  const prev = backend as Backend | undefined;
  backend = {
    ...mock,
    connect: (id, ev) => {
      connects.push(id);
      return mock.connect(id, ev);
    },
    ...(prev ? { tabsLoad: prev.tabsLoad, tabsSave: prev.tabsSave } : {}),
  };
  A.configure({ backend });
  await A.init();
}

describe("tabs", () => {
  beforeEach(async () => {
    backend = undefined as unknown as Backend;
    await start();
  });
  afterEach(() => {
    stop?.();
    stop = null;
  });

  it("move, and stay in range", () => {
    const [a, , c] = ["a", "b", "c"].map(add);
    A.moveTab(c!, 0);
    expect(titles()).toEqual(["c", "a", "b"]);
    A.moveTab(c!, 99);
    expect(titles()).toEqual(["a", "b", "c"]);
    A.activateTab(a!);
    A.moveActiveTab(-1);
    expect(titles()).toEqual(["a", "b", "c"]);
    A.moveActiveTab(1);
    expect(titles()).toEqual(["b", "a", "c"]);
    expect(S().activeTabId).toBe(a);
  });

  it("rename, and go back to the session's name when emptied", async () => {
    await A.connectSession("s-app-staging-01");
    const id = S().activeTabId!;
    A.renameTab(id, "  web\u0007 ");
    expect(titles()).toEqual(["web"]);
    A.renameTab(id, " ");
    expect(titles()).toEqual(["app-staging-01"]);
  });

  it("reopen after closing, with their panes and name", async () => {
    await A.connectSession("s-app-staging-01");
    A.splitFocused("row");
    A.renameTab(S().activeTabId!, "web");
    A.closeActiveTab();
    expect(S().tabs).toHaveLength(0);
    expect(S().closedTabs).toHaveLength(1);
    A.reopenClosedTab();
    await flush();
    expect(titles()).toEqual(["web"]);
    const t = selectActiveTab(S())!;
    expect(leafIds(t.tree)).toHaveLength(2);
    expect(leafIds(t.tree).map((i) => S().leaves[i]!.status)).toEqual(["live", "live"]);
    expect(S().closedTabs).toHaveLength(0);
  });

  it("come back after a restart, and connect only when shown", async () => {
    stop = watchTabs();
    await A.connectSession("s-app-staging-01");
    await A.connectSession("s-ci-03");
    A.splitFocused("col");
    await new Promise((r) => setTimeout(r, 400));
    stop();

    await start();
    await restoreTabs();
    expect(titles()).toEqual(["app-staging-01", "ci-runner-03"]);
    expect(connects).toEqual([]);
    stop = watchTabs();
    await flush();
    expect(connects).toEqual(["s-ci-03"]);
    expect(leafIds(selectActiveTab(S())!.tree).map((i) => S().leaves[i]!.status)).toEqual(["live", "live"]);
    A.activateTab(S().tabs[0]!.id);
    await flush();
    expect(connects).toEqual(["s-ci-03", "s-app-staging-01"]);
    // Going back does not open its shells a second time.
    A.activateTab(S().tabs[1]!.id);
    await flush();
    expect(connects).toHaveLength(2);
  });

  it("are forgotten when that is switched off", async () => {
    stop = watchTabs();
    await A.connectSession("s-app-staging-01");
    await A.updateSettings({ restoreTabs: false });
    await new Promise((r) => setTimeout(r, 400));
    expect(await backend.tabsLoad()).not.toContain("s-app");
  });

  it("ignore a damaged file", () => {
    expect(parseSnapshots("x")).toEqual([]);
    expect(parseSnapshots([null, { kind: "ssh" }, { kind: "rm", title: "x" }])).toEqual([]);
  });
});

describe("open a whole folder", () => {
  beforeEach(async () => {
    backend = undefined as unknown as Backend;
    await start();
  });

  it("connects each session once, then offers to retry the ones that failed", async () => {
    let fail = true;
    let running = 0;
    let most = 0;
    A.configure({
      backend: {
        ...backend,
        connect: async (id) => {
          connects.push(id);
          most = Math.max(most, ++running);
          await new Promise((r) => setTimeout(r, 5));
          running--;
          if (fail && id === "s-queue-staging-01") throw { code: "network", message: "refused" };
          return { connectionId: `c-${id}` };
        },
        shellOpen: async () => ({ paneId: `p-${Math.random()}` }),
        forwardsStatus: async () => [],
        shellIntegrationEnable: async () => undefined,
      },
    });
    const done = A.openFolder("Staging");
    await new Promise((r) => setTimeout(r, 40));
    expect(connects.sort()).toEqual(["s-app-staging-01", "s-db-staging-02", "s-queue-staging-01"]);
    expect(most).toBeLessThanOrEqual(4);
    expect(S().tabs).toHaveLength(2);
    expect(S().confirm?.title).toBe("1 did not connect");
    fail = false;
    S().confirm!.resolve(true);
    await done;
    expect(connects).toHaveLength(4);
    expect(S().tabs).toHaveLength(3);
    // Everything is open: nothing more happens.
    await A.openFolder("Staging");
    expect(connects).toHaveLength(4);
  });
});
