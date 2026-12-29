import { beforeEach, describe, expect, it } from "vitest";
import { createMockBackend } from "../src/ipc/mock";
import * as A from "../src/state/actions";
import * as E from "../src/state/remoteEdit";
import { selectFocusedLeaf, useApp } from "../src/state/store";

// Remote edit and OS drag-and-drop through the store with the mock backend.

const flush = async (n = 20) => {
  for (let i = 0; i < n; i++) await new Promise((r) => setTimeout(r, 0));
};

let mock: ReturnType<typeof createMockBackend>;

async function connected(): Promise<string> {
  await A.connectSession("s-app-staging-01");
  await flush();
  return selectFocusedLeaf(useApp.getState())!.connKey!;
}

const transfers = () => Object.values(useApp.getState().transfers);

describe("remote edit (mock backend)", () => {
  beforeEach(async () => {
    A.resetForTests();
    E.resetRemoteEditsForTests();
    mock = createMockBackend({ timeScale: 0 });
    A.configure({ backend: mock });
    await A.init();
  });

  it("opens a file, asks on save, uploads on confirm and closes", async () => {
    const key = await connected();
    const edit = await E.editRemoteFile(key, "/srv/app/releases/current", "REVISION");
    expect(edit).not.toBeNull();
    expect(edit!.remotePath).toMatch(/^\/srv\/app\/releases\/.+\/REVISION$/);
    expect(JSON.stringify(edit)).not.toContain("/tmp");
    expect(Object.keys(E.useRemoteEdits.getState().edits)).toEqual([edit!.editId]);
    // Opening it again reuses the edit.
    const again = await E.editRemoteFile(key, "/srv/app/releases/current", "REVISION");
    expect(again!.editId).toBe(edit!.editId);
    expect(Object.keys(E.useRemoteEdits.getState().edits)).toHaveLength(1);

    mock._debug.saveEdit(edit!.editId);
    mock._debug.saveEdit(edit!.editId); // a second save while asking: one question
    await flush();
    const c = useApp.getState().confirm!;
    expect(c.title).toBe("Upload changes?");
    expect(c.message).toBe(`Upload changes to ${edit!.remotePath} on ${edit!.host}?`);
    expect(c.confirmLabel).toBe("Upload");
    c.resolve(true);
    await flush();
    expect(useApp.getState().confirm).toBeNull();
    const up = transfers().find((t) => t.direction === "upload" && t.name === "REVISION");
    expect(up?.state).toBe("done");
    expect(E.useRemoteEdits.getState().edits[edit!.editId]!.uploads).toBe(1);

    // Ignore: nothing uploaded.
    mock._debug.saveEdit(edit!.editId);
    await flush();
    useApp.getState().confirm!.resolve(false);
    await flush();
    expect(transfers().filter((t) => t.direction === "upload")).toHaveLength(1);

    await E.closeEdit(edit!.editId);
    expect(E.useRemoteEdits.getState().edits).toEqual({});
    expect(mock._debug.edits.size).toBe(0);
  });

  it("asks again before replacing a file that changed on the server", async () => {
    const key = await connected();
    const edit = (await E.editRemoteFile(key, "/srv/app/releases/current", "REVISION"))!;
    const save = async () => {
      mock._debug.changeOnServer(edit.editId);
      mock._debug.saveEdit(edit.editId);
      await flush();
      useApp.getState().confirm!.resolve(true); // "Upload changes?"
      await flush();
      return useApp.getState().confirm!;
    };
    const first = await save();
    expect(first.title).toBe("Overwrite the newer file?");
    expect(first.message).toContain("changed on the server");
    first.resolve(false);
    await flush();
    expect(transfers().filter((t) => t.direction === "upload")).toHaveLength(0);

    (await save()).resolve(true);
    await flush();
    expect(transfers().filter((t) => t.direction === "upload" && t.state === "done")).toHaveLength(1);
    expect(useApp.getState().confirm).toBeNull();
  });

  it("waits for another open confirm before asking", async () => {
    const key = await connected();
    const edit = (await E.editRemoteFile(key, "/srv/app/releases/current", "REVISION"))!;
    const other = A.confirm("Something else", "?");
    mock._debug.saveEdit(edit.editId);
    await flush();
    expect(useApp.getState().confirm!.title).toBe("Something else");
    useApp.getState().confirm!.resolve(false);
    expect(await other).toBe(false);
    await flush();
    expect(useApp.getState().confirm!.title).toBe("Upload changes?");
  });

  it("refuses executable types and folders, and ends edits when the connection closes", async () => {
    const key = await connected();
    expect(await E.editRemoteFile(key, "/srv/app/releases", "current")).toBeNull();
    expect(useApp.getState().toast?.level).toBe("error");
    const edit = (await E.editRemoteFile(key, "/srv/app/releases/current", "REVISION"))!;
    await A.disconnect(key);
    await flush();
    expect(E.useRemoteEdits.getState().edits).toEqual({});
    expect(useApp.getState().log.some((l) => l.text.includes("connection closed"))).toBe(true);
    // A late save event for an ended edit asks nothing.
    mock._debug.saveEdit(edit.editId);
    await flush();
    expect(useApp.getState().confirm).toBeNull();
  });

  it("refuses names the system would run", async () => {
    const key = await connected();
    const id = useApp.getState().connections[key]!.connectionId!;
    mock._debug.conns.get(id)!.fs.writeFile("/home/deploy/deploy.sh", 10);
    await expect(mock.remoteEditOpen(id, "/home/deploy/deploy.sh", () => undefined)).rejects.toMatchObject({ code: "unsupported" });
    expect(await E.editRemoteFile(key, "/home/deploy", "deploy.sh")).toBeNull();
    expect(useApp.getState().toast?.text).toMatch(/would run them/);
  });
});

describe("drag and drop from the OS (mock backend)", () => {
  beforeEach(async () => {
    A.resetForTests();
    E.resetRemoteEditsForTests();
    mock = createMockBackend({ timeScale: 0 });
    A.configure({ backend: mock });
    await A.init();
  });

  const box = { left: 100, top: 100, right: 300, bottom: 400 };
  const inside = (x: number, y: number) => x >= box.left && x <= box.right && y >= box.top && y <= box.bottom;

  it("highlights while over the list and uploads a drop there with the token", async () => {
    const key = await connected();
    await E.subscribeDrops();
    E.setDropTarget({ connKey: key, dir: "/home/deploy", contains: inside });

    mock._debug.dragOver({ x: 10, y: 10 });
    expect(E.useRemoteEdits.getState().dropHover).toBe(false);
    mock._debug.dragOver({ x: 150, y: 200 });
    expect(E.useRemoteEdits.getState().dropHover).toBe(true);
    mock._debug.dragOver(null);
    expect(E.useRemoteEdits.getState().dropHover).toBe(false);

    mock._debug.drop(["photo.png", "notes.md"], 150, 200);
    await flush();
    expect(E.useRemoteEdits.getState().dropHover).toBe(false);
    const ups = transfers().filter((t) => t.direction === "upload");
    expect(ups.map((t) => t.name).sort()).toEqual(["notes.md", "photo.png"]);
    expect(useApp.getState().log.some((l) => l.text === "Uploading 2 items to /home/deploy")).toBe(true);
  });

  it("ignores drops outside the list or with no list shown", async () => {
    const key = await connected();
    await E.subscribeDrops();
    E.setDropTarget({ connKey: key, dir: "/home/deploy", contains: inside });
    const token = mock._debug.drop(["a.txt"], 5, 5);
    await flush();
    expect(token).not.toBeNull();
    expect(transfers()).toHaveLength(0);

    E.setDropTarget(null);
    mock._debug.drop(["a.txt"], 150, 200);
    await flush();
    expect(transfers()).toHaveLength(0);
    // The ignored token is still unused (it expires in Rust), and stays single use.
    await mock.sftpUpload(useApp.getState().connections[key]!.connectionId!, token!, "/tmp");
    await expect(mock.sftpUpload(useApp.getState().connections[key]!.connectionId!, token!, "/tmp")).rejects.toMatchObject({ code: "notFound" });
  });
});
