import { Terminal } from "@xterm/xterm";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { createMockBackend } from "../src/ipc/mock";
import * as A from "../src/state/actions";
import { DEFAULT_HIGHLIGHTS, normalizeSettings } from "../src/state/settings";
import { fillSnippet, insertSnippet, looksSecret, saveSnippet, sendSnippet, snippetVariables } from "../src/state/snippets";
import { useApp } from "../src/state/store";
import { buildMatcher, createHighlighter } from "../src/terminal/highlight";

const S = () => useApp.getState();

describe("highlight matching", () => {
  const m = buildMatcher(DEFAULT_HIGHLIGHTS.rules)!;
  const found = (s: string) => m(s).map((x) => `${s.slice(x.start, x.start + x.length)}:${x.color}`);

  it("finds whole words in any case", () => {
    expect(found("ERROR: login failed, 2 Warnings")).toEqual(["ERROR:red", "failed:red", "Warnings:yellow"]);
    expect(found("terror error_count errored préerror")).toEqual([]);
  });

  it("treats words as text, not patterns", () => {
    const x = buildMatcher([{ words: ["a.b", "(x+)+$"], color: "red" }])!;
    expect(x("aXb a.b")).toHaveLength(1);
    expect(x("(x+)+$ xxxx")).toHaveLength(1);
    expect(buildMatcher([{ words: [" "], color: "red" }])).toBeNull();
  });

  it("marks what is on screen and follows a rule change", async () => {
    vi.useFakeTimers();
    const term = new Terminal({ cols: 40, rows: 5, allowProposedApi: true });
    const made = vi.spyOn(term, "registerDecoration");
    const h = createHighlighter(term, [{ words: ["error"], color: "#ff0000" }]);
    term.write("日本 error\r\nfine\r\n");
    await vi.advanceTimersByTimeAsync(300);
    expect(made).toHaveBeenCalledTimes(1);
    // Two wide characters and a space come first: five cells.
    expect(made.mock.calls[0]![0]).toMatchObject({ x: 5, width: 5, foregroundColor: "#ff0000" });
    expect(made.mock.calls[0]![0].marker.line).toBe(0);
    // Unchanged text is not marked again.
    term.write("more\r\n");
    await vi.advanceTimersByTimeAsync(300);
    expect(made).toHaveBeenCalledTimes(1);
    h.setRules([]);
    await vi.advanceTimersByTimeAsync(300);
    expect(term.markers).toHaveLength(0);
    h.dispose();
    term.dispose();
    vi.useRealTimers();
  });
});

describe("snippets", () => {
  let typed: string;
  let pasted: string[];

  beforeEach(async () => {
    A.resetForTests();
    typed = "";
    pasted = [];
    const mock = createMockBackend({ timeScale: 0 });
    A.configure({
      backend: { ...mock, paneWrite: async (_p, d) => void (typed += new TextDecoder().decode(d)) },
      terminalHost: { create: () => ({ cols: 80, rows: 24 }), write: () => undefined, writeText: () => undefined, paste: (_l, t) => void pasted.push(t), dispose: () => undefined, focus: () => undefined },
    });
    await A.init();
    await A.connectSession("s-ci-03");
    await new Promise((r) => setTimeout(r, 20));
  });

  it("wait at the prompt unless set to run", () => {
    insertSnippet({ id: "a", title: "Disk", command: "df -h", run: false });
    expect([typed, pasted]).toEqual(["", ["df -h"]]);
    insertSnippet({ id: "a", title: "Disk", command: "df -h", run: true });
    expect(typed).toBe("df -h\r");
  });

  it("ask before several lines, even when set to run", () => {
    sendSnippet({ id: "a", title: "x", command: "", run: true }, "one\ntwo");
    expect(typed).toBe("");
    expect(S().pasteConfirm?.text).toBe("one\ntwo");
  });

  it("ask for {{values}}", async () => {
    const command = "tail -n {{ lines }} /var/log/{{file}} # {{file}}";
    expect(snippetVariables(command)).toEqual(["lines", "file"]);
    expect(fillSnippet(command, { lines: "5", file: "a.log" })).toBe("tail -n 5 /var/log/a.log # a.log");
    await saveSnippet({ id: "", title: " Tail ", command, run: false });
    const s = S().settings.snippets[0]!;
    expect(s.title).toBe("Tail");
    expect(s.id).toMatch(/^[a-z0-9]+$/);
    insertSnippet(s);
    expect(S().dialog).toEqual({ kind: "snippetValues", snippetId: s.id });
    expect(pasted).toEqual([]);
  });

  it("warn about a saved password", () => {
    for (const bad of ["mysql --password=hunter2", "export TOKEN=abc", "sshpass -p x ssh a"]) expect(looksSecret(bad), bad).toBe(true);
    for (const ok of ["mysql --password={{password}}", "echo $TOKEN", "TOKEN=$X run", "passwd root"]) expect(looksSecret(ok), ok).toBe(false);
  });
});

describe("settings from an older version", () => {
  it("get the new defaults, with logs and agent control off", () => {
    const s = normalizeSettings({ layout: "classic" });
    expect(s.sessionLogs.enabled).toBe(false);
    expect(s.agentControl.enabled).toBe(false);
    expect(s.highlights).toEqual(DEFAULT_HIGHLIGHTS);
    expect(s.snippets).toEqual([]);
  });
});
