import { beforeEach, describe, expect, it } from "vitest";
import { createMockBackend } from "../src/ipc/mock";
import * as A from "../src/state/actions";
import { useApp } from "../src/state/store";

const ID = "s-app-staging-01";
const flush = async (n = 20) => {
  for (let i = 0; i < n; i++) await new Promise((r) => setTimeout(r, 0));
};

describe("startup command", () => {
  let writes: { pane: string; text: string }[];
  let order: string[];

  beforeEach(async () => {
    A.resetForTests();
    const mock = createMockBackend({ timeScale: 0 });
    writes = [];
    order = [];
    A.configure({
      backend: {
        ...mock,
        shellIntegrationEnable: async (p, s) => {
          await mock.shellIntegrationEnable(p, s);
          order.push("tracking");
        },
        paneWrite: async (pane, data) => {
          order.push("write");
          writes.push({ pane, text: new TextDecoder().decode(data) });
        },
      },
    });
    await A.init();
  });

  const setCommand = async (startupCommand: string | undefined, followCwd = true) => {
    const s = useApp.getState().sessions.find((x) => x.id === ID)!;
    await A.saveSession({ ...s, startupCommand, followCwd });
  };

  it("runs once per new terminal, after folder tracking", async () => {
    await setCommand("tmux attach");
    await A.connectSession(ID);
    await flush();
    expect(order).toEqual(["tracking", "write"]);
    expect(writes.map((w) => w.text)).toEqual(["tmux attach\r"]);

    // A split opens another shell; only that one gets the command, even while typing in all panes.
    A.toggleBroadcast();
    A.splitFocused("row");
    await flush();
    expect(writes).toHaveLength(2);
    expect(writes[1]!.pane).not.toBe(writes[0]!.pane);
  });

  it("still runs with folder tracking switched off", async () => {
    await setCommand("htop", false);
    await A.connectSession(ID);
    await flush();
    expect(order).toEqual(["write"]);
  });

  it("sends nothing when there is no command", async () => {
    await setCommand("   ");
    await A.connectSession(ID);
    await flush();
    expect(writes).toEqual([]);
  });
});
