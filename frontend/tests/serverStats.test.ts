// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { createMockBackend } from "../src/ipc/mock";
import * as A from "../src/state/actions";
import { STATS_EVERY_MS, watchServerStats } from "../src/state/serverStats";
import { selectFocusedConn, useApp } from "../src/state/store";

let calls: string[];
let answer: () => Promise<{ cpu?: number }>;
let stop: () => void;

beforeEach(async () => {
  A.resetForTests();
  calls = [];
  answer = async () => ({ cpu: 5 });
  A.configure({ backend: { ...createMockBackend({ timeScale: 0 }), connStats: (id) => (calls.push(id), answer()) } });
  await A.init();
  await A.connectSession("s-ci-03");
  vi.useFakeTimers();
  stop = watchServerStats();
});
afterEach(() => {
  stop();
  vi.useRealTimers();
});
const pass = (ms: number) => vi.advanceTimersByTimeAsync(ms);

it("asks the server in focus every 15 seconds, and stops when switched off", async () => {
  await pass(10);
  expect(calls).toHaveLength(1);
  expect(selectFocusedConn(useApp.getState())?.hostInfo).toEqual({ cpu: 5 });
  await pass(STATS_EVERY_MS);
  expect(calls).toHaveLength(2);
  await A.updateSettings({ serverStats: false });
  await pass(STATS_EVERY_MS * 3);
  expect(calls).toHaveLength(2);
  await A.updateSettings({ serverStats: true });
  await pass(10);
  expect(calls).toHaveLength(3);
});

it("does not ask again where it failed, and never twice at once", async () => {
  let fail: (e: unknown) => void = () => undefined;
  answer = () => new Promise((_, r) => (fail = r));
  await pass(STATS_EVERY_MS * 3);
  expect(calls).toHaveLength(1);
  fail({ code: "unsupported", message: "no" });
  await pass(STATS_EVERY_MS * 3);
  expect(calls).toHaveLength(1);
});
