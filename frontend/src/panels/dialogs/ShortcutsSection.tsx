import { useEffect, useMemo, useState } from "react";
import { effectiveChords, findConflict, isOverridden, withBinding, withBindingReplacing, withReset, type Overrides } from "../../keys/bindings";
import { chordFromEvent, displayChord, formatChord, isTerminalSafe, SHELL_KEY_EXAMPLES, terminalShadow } from "../../keys/chord";
import { suspendShortcuts } from "../../keys/dispatch";
import { PLATFORM } from "../../keys/platform";
import { activePreset, PRESETS, presetPatch, type PresetId } from "../../keys/presets";
import { confirm, updateSettings } from "../../state/actions";
import { allCommands, CATEGORIES, commandDef } from "../../state/commands";
import { useApp } from "../../state/store";
import { Icon } from "../../ui/Icon";
import { KbdList } from "../../ui/Kbd";

type Pending = { id: string; chord: string; conflict?: string; shadow?: string | null };

const save = (keybindings: Overrides) => void updateSettings({ keybindings });

/** Searchable list of every command and its chord; click a chord to record a new one. */
export function ShortcutsSection() {
  const overrides = useApp((s) => s.settings.keybindings);
  const [q, setQ] = useState("");
  const [recording, setRecording] = useState<string | null>(null);
  const [pending, setPending] = useState<Pending | null>(null);
  const [hint, setHint] = useState<{ id: string; text: string } | null>(null);
  const defs = allCommands();

  // Recording: capture the next chord before anything else sees it.
  useEffect(() => {
    if (!recording) return;
    const resume = suspendShortcuts();
    const id = recording;
    const onKey = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopPropagation();
      const plain = !e.ctrlKey && !e.altKey && !e.metaKey && !e.shiftKey;
      if (plain && e.key === "Escape") {
        setRecording(null);
        return;
      }
      if (plain && (e.key === "Backspace" || e.key === "Delete")) {
        save(withBinding(defs, overrides, PLATFORM, id, null));
        setRecording(null);
        return;
      }
      const c = chordFromEvent(e);
      if (!c) return; // a modifier on its own: keep waiting
      if (!c.ctrl && !c.alt && !c.meta && !/^F\d+$/.test(c.key)) {
        setHint({ id, text: "Use at least one of Ctrl, Alt or Cmd, or an F-key." });
        return;
      }
      const chord = formatChord(c);
      setRecording(null);
      setHint(null);
      const conflict = findConflict(defs, overrides, PLATFORM, chord, id);
      const shadow = terminalShadow(c);
      if (!conflict && !shadow) save(withBinding(defs, overrides, PLATFORM, id, chord));
      else setPending({ id, chord, conflict, shadow });
    };
    window.addEventListener("keydown", onKey, true);
    return () => {
      window.removeEventListener("keydown", onKey, true);
      resume();
    };
  }, [recording, overrides, defs]);

  const groups = useMemo(() => {
    const needle = q.trim().toLowerCase();
    return CATEGORIES.map((cat) => ({
      cat,
      items: defs.filter((d) => {
        if (d.category !== cat) return false;
        if (!needle) return true;
        const chords = effectiveChords(d, overrides, PLATFORM).map((c) => displayChord(c, PLATFORM).toLowerCase());
        return d.label.toLowerCase().includes(needle) || d.id.toLowerCase().includes(needle) || chords.some((c) => c.includes(needle));
      }),
    })).filter((g) => g.items.length > 0);
  }, [q, defs, overrides]);

  const anyOverride = Object.keys(overrides).length > 0;
  const preset = activePreset(overrides);

  const choosePreset = async (id: PresetId) => {
    if (id === preset) return;
    const p = PRESETS.find((x) => x.id === id)!;
    if (preset === null && !(await confirm(`Use the ${p.name} shortcuts`, "This replaces your own shortcut changes.", `Use ${p.name}`))) return;
    void updateSettings(presetPatch(id));
  };

  const accept = () => {
    if (!pending) return;
    save(pending.conflict ? withBindingReplacing(defs, overrides, PLATFORM, pending.id, pending.chord) : withBinding(defs, overrides, PLATFORM, pending.id, pending.chord));
    setPending(null);
  };

  return (
    <div className="kb-section">
      <section className="settings-group kb-presets" aria-label="Shortcut preset">
        <h4>Preset</h4>
        <div className="kb-preset-list" role="radiogroup" aria-label="Shortcut preset">
          {PRESETS.map((p) => (
            <label key={p.id} className={`kb-preset${preset === p.id ? " selected" : ""}`}>
              <input type="radio" name="kb-preset" checked={preset === p.id} onChange={() => void choosePreset(p.id)} />
              <span>
                <b>{p.name}</b>
                <small>{p.description}</small>
              </span>
            </label>
          ))}
        </div>
        {preset === null && <p className="muted kb-intro">Custom: your changes on top of a preset.</p>}
      </section>
      <div className="kb-toolbar">
        <label className="kb-search">
          <Icon name="search" size={14} />
          <input type="search" value={q} placeholder="Search commands or keys" aria-label="Search shortcuts" onChange={(e) => setQ(e.target.value)} data-autofocus />
        </label>
        <button
          type="button"
          className="btn"
          disabled={!anyOverride}
          onClick={async () => {
            if (await confirm("Reset all shortcuts", "Restore every keyboard shortcut to its default?", "Reset all")) save({});
          }}
        >
          Reset all to defaults
        </button>
      </div>
      <p className="muted kb-intro">
        Click a shortcut to change it. Press the new keys, Esc to cancel, Backspace to remove. In a focused terminal, keys the shell uses (such as{" "}
        {SHELL_KEY_EXAMPLES.map((c) => displayChord(c, PLATFORM)).join(" or ")}) always go to the shell.
      </p>

      {groups.map((g) => (
        <section key={g.cat} className="settings-group kb-group" aria-label={g.cat}>
          <h4>{g.cat}</h4>
          <ul className="kb-list">
            {g.items.map((d) => {
              const chords = effectiveChords(d, overrides, PLATFORM);
              const rec = recording === d.id;
              const outsideOnly = chords.filter((c) => !isTerminalSafe(c));
              return (
                <li key={d.id} className={`kb-row${rec ? " recording" : ""}`}>
                  <span className="kb-label" title={d.id}>
                    {d.label}
                  </span>
                  <button
                    type="button"
                    className="kb-chord"
                    aria-label={rec ? `Recording shortcut for ${d.label}` : `Change shortcut for ${d.label}`}
                    aria-pressed={rec}
                    onClick={() => {
                      setPending(null);
                      setHint(null);
                      setRecording(rec ? null : d.id);
                    }}
                  >
                    {rec ? <span className="kb-rec">Press keys…</span> : chords.length > 0 ? <KbdList chords={chords} /> : <span className="kb-unbound">Unbound</span>}
                  </button>
                  <span className="kb-meta">
                    {outsideOnly.length > 0 && !rec && (
                      <span className="kb-note" title={`${outsideOnly.map((c) => displayChord(c, PLATFORM)).join(", ")} works only when a terminal or text field does not have focus.`}>
                        outside terminals
                      </span>
                    )}
                    {isOverridden(d, overrides) && !rec && (
                      <button type="button" className="btn-link" onClick={() => save(withReset(overrides, d.id))} aria-label={`Reset ${d.label} to default`}>
                        Reset
                      </button>
                    )}
                  </span>
                  {hint?.id === d.id && rec && <p className="kb-pending kb-hint">{hint.text}</p>}
                  {pending?.id === d.id && (
                    <div className="kb-pending" role="alert">
                      {pending.conflict && (
                        <p>
                          <Icon name="warning" size={13} /> {displayChord(pending.chord, PLATFORM)} is already used by <b>{commandDef(pending.conflict)?.label ?? pending.conflict}</b>.
                        </p>
                      )}
                      {pending.shadow && (
                        <p>
                          <Icon name="warning" size={13} /> In a terminal {displayChord(pending.chord, PLATFORM)} means {pending.shadow}. It will go to the shell there, so this
                          shortcut works only outside terminals.
                        </p>
                      )}
                      <div className="row-gap">
                        <button type="button" className="btn btn-primary" onClick={accept}>
                          {pending.conflict ? "Replace" : "Use anyway"}
                        </button>
                        <button type="button" className="btn" onClick={() => setPending(null)}>
                          Cancel
                        </button>
                      </div>
                    </div>
                  )}
                </li>
              );
            })}
          </ul>
        </section>
      ))}
      {groups.length === 0 && <p className="empty-note">No commands match.</p>}
    </div>
  );
}
