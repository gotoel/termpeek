import type { FileEntry } from "../types";

// An in-memory remote file system for the mock backend. Paths are POSIX.

type FileNode = { type: "file"; size: number; modified: number; mode: number; content?: string };
type LinkNode = { type: "link"; target: string; modified: number };
type DirNode = { type: "dir"; children: Map<string, Node>; modified: number; mode: number };
type Node = FileNode | LinkNode | DirNode;

export type FsSpec = { [name: string]: FsSpec | number | string | { link: string } };

const NOW = Math.floor(new Date("2026-12-18T09:12:00Z").getTime() / 1000);

function build(spec: FsSpec, depth = 0): DirNode {
  const dir: DirNode = { type: "dir", children: new Map(), modified: NOW - depth * 3600, mode: 0o755 };
  for (const [name, v] of Object.entries(spec)) {
    if (typeof v === "number") dir.children.set(name, { type: "file", size: v, modified: NOW - 600, mode: 0o644 });
    else if (typeof v === "string")
      dir.children.set(name, { type: "file", size: v.length, modified: NOW - 900, mode: 0o644, content: v });
    else if ("link" in v && typeof v.link === "string") dir.children.set(name, { type: "link", target: v.link, modified: NOW });
    else dir.children.set(name, build(v as FsSpec, depth + 1));
  }
  return dir;
}

export class FsError extends Error {
  constructor(
    public code: "notFound" | "invalidInput" | "alreadyExists" | "permissionDenied",
    message: string,
  ) {
    super(message);
  }
}

export class FakeFs {
  private root: DirNode;
  constructor(
    spec: FsSpec,
    public home: string,
    /** Unix seconds for new entries; the mock passes a frozen clock in demo mode. */
    private now: () => number = () => Math.floor(Date.now() / 1000),
  ) {
    this.root = build(spec);
  }

  /** Normalises `p` relative to `cwd`; `~` expands to home. Does not touch the tree. */
  resolve(cwd: string, p: string): string {
    let path = p.trim();
    if (path === "" || path === "~") path = this.home;
    else if (path.startsWith("~/")) path = this.home + path.slice(1);
    const abs = path.startsWith("/") ? path : `${cwd.replace(/\/$/, "")}/${path}`;
    const out: string[] = [];
    for (const part of abs.split("/")) {
      if (part === "" || part === ".") continue;
      if (part === "..") out.pop();
      else out.push(part);
    }
    return "/" + out.join("/");
  }

  private node(path: string, followLinks = true, hops = 0): Node | undefined {
    if (hops > 8) return undefined;
    let cur: Node = this.root;
    const parts = path.split("/").filter(Boolean);
    for (let i = 0; i < parts.length; i++) {
      if (cur.type === "link") {
        const n = this.node(cur.target, true, hops + 1);
        if (!n) return undefined;
        cur = n;
      }
      if (cur.type !== "dir") return undefined;
      const next = cur.children.get(parts[i]!);
      if (!next) return undefined;
      cur = next;
    }
    if (followLinks && cur.type === "link") return this.node(cur.target, true, hops + 1);
    return cur;
  }

  isDir(path: string): boolean {
    return this.node(path)?.type === "dir";
  }

  exists(path: string): boolean {
    return this.node(path, false) !== undefined;
  }

  /** Canonical path: resolves symlinks along the way (like realpath). */
  canonical(path: string): string {
    const parts = path.split("/").filter(Boolean);
    let acc = "/";
    for (const part of parts) {
      const next = this.resolve(acc, part);
      const n = this.node(next, false);
      if (n?.type === "link") acc = this.canonical(this.resolve(acc, n.target));
      else acc = next;
    }
    return acc;
  }

  list(path: string): FileEntry[] {
    const n = this.node(path);
    if (!n) throw new FsError("notFound", `No such folder: ${path}`);
    if (n.type !== "dir") throw new FsError("invalidInput", `Not a folder: ${path}`);
    const entries: FileEntry[] = [];
    for (const [name, c] of n.children) {
      if (c.type === "dir") entries.push({ name, kind: "dir", size: 4096, modified: c.modified, mode: 0o040000 | c.mode });
      else if (c.type === "file") entries.push({ name, kind: "file", size: c.size, modified: c.modified, mode: 0o100000 | c.mode });
      else entries.push({ name, kind: "symlink", size: c.target.length, modified: c.modified, mode: 0o120777, linkTarget: c.target });
    }
    return entries;
  }

  read(path: string): string | undefined {
    const n = this.node(path);
    if (n?.type !== "file") return undefined;
    return n.content ?? `(${n.size} bytes of binary data)\n`;
  }

  private parentOf(path: string): { dir: DirNode; name: string } {
    const idx = path.lastIndexOf("/");
    const parentPath = idx <= 0 ? "/" : path.slice(0, idx);
    const name = path.slice(idx + 1);
    if (!name || name === "." || name === ".." || name.includes("\0")) throw new FsError("invalidInput", "Invalid name");
    const dir = this.node(parentPath);
    if (dir?.type !== "dir") throw new FsError("notFound", `No such folder: ${parentPath}`);
    return { dir, name };
  }

  mkdir(path: string): void {
    const { dir, name } = this.parentOf(path);
    if (dir.children.has(name)) throw new FsError("alreadyExists", `${name} already exists`);
    dir.children.set(name, { type: "dir", children: new Map(), modified: this.now(), mode: 0o755 });
  }

  writeFile(path: string, size: number): void {
    const { dir, name } = this.parentOf(path);
    dir.children.set(name, { type: "file", size, modified: this.now(), mode: 0o644 });
  }

  size(path: string): number {
    const n = this.node(path);
    return n?.type === "file" ? n.size : 0;
  }

  rename(from: string, to: string): void {
    const a = this.parentOf(from);
    const node = a.dir.children.get(a.name);
    if (!node) throw new FsError("notFound", `No such file: ${from}`);
    const b = this.parentOf(to);
    if (b.dir.children.has(b.name)) throw new FsError("alreadyExists", `${b.name} already exists`);
    a.dir.children.delete(a.name);
    b.dir.children.set(b.name, node);
  }

  remove(path: string, recursive: boolean): void {
    const { dir, name } = this.parentOf(path);
    const node = dir.children.get(name);
    if (!node) throw new FsError("notFound", `No such file: ${path}`);
    if (node.type === "dir" && node.children.size > 0 && !recursive)
      throw new FsError("invalidInput", `${name} is not empty`);
    dir.children.delete(name);
  }
}
