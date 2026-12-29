import { useState, type KeyboardEvent } from "react";
import { closeDialog } from "../../state/actions";
import type { SettingsSection } from "../../state/store";
import { Dialog } from "../../ui/Dialog";
import { Icon, type IconName } from "../../ui/Icon";
import { AppearanceSection } from "./Appearance";
import { FontsSection } from "./FontsSection";
import { AgentsSection } from "./AgentsSection";
import { TerminalSection } from "./TerminalSection";
import { ShortcutsSection } from "./ShortcutsSection";

const SECTIONS: { id: SettingsSection; label: string; icon: IconName }[] = [
  { id: "appearance", label: "Appearance", icon: "brush" },
  { id: "fonts", label: "Fonts", icon: "type" },
  { id: "terminal", label: "Terminal", icon: "terminal" },
  { id: "agents", label: "AI agents", icon: "agent" },
  { id: "keys", label: "Keyboard shortcuts", icon: "keyboard" },
];

/** The settings dialog opened by the gear: every change applies instantly and is saved through settings_set. */
export function Settings({ initial = "appearance" }: { initial?: SettingsSection }) {
  const [section, setSection] = useState<SettingsSection>(initial);
  const current = SECTIONS.find((s) => s.id === section)!;
  const onNavKey = (e: KeyboardEvent<HTMLElement>) => {
    const i = SECTIONS.findIndex((s) => s.id === section);
    const next = e.key === "ArrowDown" ? i + 1 : e.key === "ArrowUp" ? i - 1 : e.key === "Home" ? 0 : e.key === "End" ? SECTIONS.length - 1 : null;
    if (next === null) return;
    e.preventDefault();
    const s = SECTIONS[(next + SECTIONS.length) % SECTIONS.length]!;
    setSection(s.id);
    document.getElementById(`settings-tab-${s.id}`)?.focus();
  };
  return (
    <Dialog title="Settings" onClose={closeDialog} width={860} className="settings-dialog">
      <div className="settings-layout">
        <nav className="settings-nav" role="tablist" aria-label="Settings sections" aria-orientation="vertical" onKeyDown={onNavKey}>
          {SECTIONS.map((s) => (
            <button
              key={s.id}
              type="button"
              role="tab"
              id={`settings-tab-${s.id}`}
              aria-selected={section === s.id}
              tabIndex={section === s.id ? 0 : -1}
              data-autofocus={section === s.id && s.id !== "keys" ? "" : undefined}
              aria-controls="settings-panel"
              className={section === s.id ? "on" : undefined}
              onClick={() => setSection(s.id)}
            >
              <Icon name={s.icon} size={15} />
              <span>{s.label}</span>
            </button>
          ))}
          <p className="settings-version">Termpeek {__APP_VERSION__}</p>
        </nav>
        <section className="settings-panel" id="settings-panel" role="tabpanel" aria-labelledby={`settings-tab-${section}`}>
          <h3 className="settings-title">{current.label}</h3>
          {section === "appearance" && <AppearanceSection />}
          {section === "fonts" && <FontsSection />}
          {section === "terminal" && <TerminalSection />}
          {section === "agents" && <AgentsSection />}
          {section === "keys" && <ShortcutsSection />}
        </section>
      </div>
    </Dialog>
  );
}
