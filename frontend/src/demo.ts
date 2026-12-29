import { parseDialogFlag } from "./demoMode";
import type { LayoutId } from "./ipc/types";
import * as A from "./state/actions";
import { LAYOUT_IDS } from "./state/settings";
import { selectFocusedLeaf, useApp } from "./state/store";

// Mock-only conveniences driven by the URL, for screenshots and manual checks:
//   ?layout=editor&theme=editor-light   set appearance
//   ?demo=1                             open a few sessions, split panes, start a tunnel and a transfer
//   ?prompt=hostkey|password|interactive|changed   connect to a session that shows that prompt
//   ?dialog=settings|appearance|fonts|keys|import|editor|palette|quick, ?broadcast=1
//   ?ui=11..18                          interface font size (layout overflow checks)
//   ?record=<command id>                open Settings > Keyboard shortcuts with that row recording
//   ?platform=mac                       show chords the macOS way (src/keys/platform.ts)

const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));

async function until(pred: () => boolean, ms = 5000) {
  const t0 = Date.now();
  while (!pred() && Date.now() - t0 < ms) await wait(50);
}

export async function runDemoFromUrl(): Promise<void> {
  if (useApp.getState().backendKind !== "mock") return;
  const q = new URLSearchParams(window.location.search);
  const layout = q.get("layout");
  const theme = q.get("theme");
  if (LAYOUT_IDS.includes(layout as LayoutId)) await A.updateSettings({ layout: layout as LayoutId });
  if (theme) await A.updateSettings({ theme });
  const ui = Number(q.get("ui"));
  if (ui >= 11 && ui <= 18) await A.updateSettings({ fonts: { ...useApp.getState().settings.fonts, uiSize: ui } });

  if (q.get("demo")) {
    // Auto-accept the bastion host key so the jump-host session opens unattended.
    const unsub = useApp.subscribe((s) => {
      const p = s.prompts[0];
      if (p && p.prompt.kind === "hostKeyUnknown") void A.answerPrompt(p.promptId, { kind: "accept", remember: true });
    });
    await A.connectSession("s-app-prod-01");
    unsub();
    await until(() => selectFocusedLeaf(useApp.getState())?.status === "live");
    await wait(150);
    const first = selectFocusedLeaf(useApp.getState())!;
    A.paneInput(first.id, "cd /srv/app/releases/current\r");
    await wait(120);
    A.paneInput(first.id, "ls -l\r");
    await wait(120);
    A.paneInput(first.id, "cat REVISION\r");
    A.splitPane(first.id, "row");
    await until(() => selectFocusedLeaf(useApp.getState())?.status === "live");
    await wait(150);
    const second = selectFocusedLeaf(useApp.getState())!;
    A.paneInput(second.id, "cd /var/log/app\r");
    await wait(100);
    A.paneInput(second.id, "ls -l\r");
    A.splitPane(second.id, "col");
    await until(() => selectFocusedLeaf(useApp.getState())?.status === "live");
    await wait(150);
    const third = selectFocusedLeaf(useApp.getState())!;
    A.paneInput(third.id, "cat ~/notes.md\r");
    await wait(100);
    A.paneInput(third.id, "uptime\r");
    A.focusLeaf(first.id);
    const key = first.connKey!;
    void A.startForward(key, "f-graf");
    void A.downloadFiles(key, "/srv/app/releases/current", ["app.jar"]);
    await A.connectSession("s-app-staging-01");
    A.activateTab(useApp.getState().tabs[0]!.id);
    A.focusLeaf(first.id);
  }

  const dialog = q.get("dialog");
  const d = parseDialogFlag(dialog);
  if (d?.kind === "settings") A.openDialog({ kind: "settings", section: d.section });
  else if (d?.kind === "import" || d?.kind === "quickConnect") A.openDialog({ kind: d.kind });
  else if (d?.kind === "editor") A.openDialog({ kind: "sessionEditor", sessionId: "s-app-prod-01" });
  else if (d?.kind === "palette") A.setPalette(true);
  if (q.get("broadcast")) A.toggleBroadcast();

  const prompt = q.get("prompt");
  const target = { hostkey: "s-bastion-eu", password: "s-dev-box", interactive: "s-db-staging-02", changed: "s-old-nas" }[prompt ?? ""];
  if (target) void A.connectSession(target);
}
