import { useEffect } from "react";
import { ClassicLayout } from "./layouts/classic";
import { EditorLayout } from "./layouts/editor";
import { NativeLayout } from "./layouts/native";
import { RailLayout } from "./layouts/rail";
import { CommandPalette } from "./panels/CommandPalette";
import { DialogHost } from "./panels/dialogs/DialogHost";
import { handleKey, inTerminal } from "./keys/dispatch";
import { useApp } from "./state/store";
import { registry } from "./terminal/registry";
import { applyAppearance, resolveAppearance, terminalPrefs } from "./theme/apply";
import { applyFonts } from "./theme/fonts";
import { runCommand } from "./state/commands";
import { useShortcutTitle } from "./ui/Kbd";
import { ContextMenuHost } from "./ui/ContextMenu";
import { Icon } from "./ui/Icon";

const LAYOUTS = { classic: ClassicLayout, editor: EditorLayout, native: NativeLayout, rail: RailLayout } as const;

function useAppearance() {
  const settings = useApp((s) => s.settings);
  const prefersDark = useApp((s) => s.prefersDark);

  useEffect(() => {
    const mq = window.matchMedia("(prefers-color-scheme: dark)");
    const on = () => useApp.setState({ prefersDark: mq.matches });
    mq.addEventListener("change", on);
    return () => mq.removeEventListener("change", on);
  }, []);

  useEffect(() => {
    const a = resolveAppearance(settings, prefersDark);
    applyAppearance(document.documentElement, a);
    document.documentElement.dataset.layout = settings.layout;
    applyFonts(document.documentElement, settings.fonts, settings.layout);
    registry().setPrefs(terminalPrefs(settings, a));
  }, [settings, prefersDark]);
}

/**
 * App-wide shortcuts from the keybinding registry. Keys typed into a terminal
 * are not handled here: xterm's custom key handler (src/terminal/registry.ts)
 * decides those, so the shell keeps every chord the app does not claim.
 */
function useShortcuts() {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (inTerminal(e.target)) return;
      handleKey(e, "app");
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, []);
}

function Toast() {
  const t = useApp((s) => s.toast);
  if (!t) return null;
  return (
    <div className={`toast ${t.level}`} role={t.level === "error" ? "alert" : "status"}>
      {t.text}
    </div>
  );
}

export function App() {
  useAppearance();
  useShortcuts();
  const layout = useApp((s) => s.settings.layout);
  const Layout = LAYOUTS[layout] ?? ClassicLayout;
  const withShortcut = useShortcutTitle();
  return (
    <div className="app-root" data-layout={layout}>
      <Layout />
      {/* Same spot in every layout and theme (bottom-right corner), so it is never lost after a switch. */}
      <button type="button" className="app-settings" aria-label="Settings" title={withShortcut("Settings", "view.settings")} onClick={() => runCommand("view.settings")}>
        <Icon name="gear" size={15} />
      </button>
      <DialogHost />
      <CommandPalette />
      <ContextMenuHost />
      <Toast />
    </div>
  );
}
