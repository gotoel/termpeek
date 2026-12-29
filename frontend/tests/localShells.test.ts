import { describe, expect, it } from "vitest";
import { shellCommandId, shellCommands, shellMenuItems } from "../src/state/localShells";

const shells = [
  { id: "ls-bash", name: "bash", path: "/bin/bash" },
  { id: "ls-zsh", name: "zsh", path: "/usr/bin/zsh" },
  { id: "wsl-ubuntu", name: "WSL: Ubuntu", path: "wsl.exe" },
];

describe("local shell picker", () => {
  it("makes one unbound palette command per shell, named by the shell", () => {
    const opened: string[] = [];
    const cmds = shellCommands(shells, (id) => opened.push(id));
    expect(cmds.map((c) => c.label)).toEqual(["Local terminal: bash", "Local terminal: zsh", "Local terminal: WSL: Ubuntu"]);
    expect(cmds.map((c) => c.id)).toEqual(shells.map((s) => shellCommandId(s.id)));
    expect(new Set(cmds.map((c) => c.id)).size).toBe(shells.length);
    cmds[2]!.run();
    expect(opened).toEqual(["wsl-ubuntu"]);
    expect(cmds.every((c) => !("shortcut" in c))).toBe(true);
  });

  it("menu lists shells by name and marks the first as the default", () => {
    const opened: string[] = [];
    const items = shellMenuItems(shells, (id) => opened.push(id));
    expect(items.map((i) => (i === "separator" ? "-" : i.label))).toEqual(["bash (default)", "zsh", "WSL: Ubuntu"]);
    const second = items[1];
    if (second && second !== "separator") second.onSelect();
    expect(opened).toEqual(["ls-zsh"]);
  });

  it("shows a disabled hint when no shell was found", () => {
    const items = shellMenuItems([], () => undefined);
    expect(items).toHaveLength(1);
    expect(items[0]).toMatchObject({ disabled: true });
    expect(shellCommands([], () => undefined)).toEqual([]);
  });
});
