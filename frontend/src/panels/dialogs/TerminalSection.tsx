import { useState } from "react";
import { openLogsFolder, updateSettings } from "../../state/actions";
import { DEFAULT_HIGHLIGHTS } from "../../state/settings";
import { useApp } from "../../state/store";
import { HIGHLIGHT_ANSI } from "../../theme/apply";
import { TAG_COLORS } from "../../theme/tags";
import { IconButton } from "../../ui/Icon";

const COLORS = Object.keys(HIGHLIGHT_ANSI) as (keyof typeof HIGHLIGHT_ANSI)[];

/** Settings for tabs, server stats and highlighting. */
export function TerminalSection() {
  const settings = useApp((s) => s.settings);
  const { highlights, sessionLogs } = settings;
  const setRule = (i: number, p: Partial<(typeof highlights.rules)[number]>) =>
    void updateSettings({ highlights: { ...highlights, rules: highlights.rules.map((r, j) => (j === i ? { ...r, ...p } : r)) } });

  return (
    <>
      <section className="settings-group" aria-labelledby="set-start">
        <h4 id="set-start">Tabs</h4>
        <label className="check">
          <input type="checkbox" checked={settings.restoreTabs} onChange={(e) => void updateSettings({ restoreTabs: e.target.checked })} />
          Reopen the tabs of last time when Termpeek starts
        </label>
        <p className="field-note">Each tab connects when you first look at it.</p>
      </section>

      <section className="settings-group" aria-labelledby="set-stats">
        <h4 id="set-stats">Server stats</h4>
        <label className="check">
          <input type="checkbox" checked={settings.serverStats} onChange={(e) => void updateSettings({ serverStats: e.target.checked })} />
          Show load, memory and disk of the current server
        </label>
        <p className="field-note">Reads them every 15 seconds with one read-only command. Linux servers only.</p>
      </section>

      <section className="settings-group" aria-labelledby="set-logs">
        <h4 id="set-logs">Session logs</h4>
        <label className="check">
          <input type="checkbox" checked={sessionLogs.enabled} onChange={(e) => void updateSettings({ sessionLogs: { ...sessionLogs, enabled: e.target.checked } })} />
          Save what SSH terminals show to text files
        </label>
        <p className="field-note">
          Only output is saved, never what you type into a hidden password prompt. Lines that look like passwords, tokens or keys are left out. No filter catches everything: a password that looks like a normal word can slip through if a server prints it.
        </p>
        <div className="row-gap">
          <label className="inline-field">
            Delete after
            <input
              type="number"
              min={1}
              max={365}
              value={sessionLogs.keepDays}
              onChange={(e) => {
                const n = Math.round(Number(e.target.value));
                if (n >= 1 && n <= 365) void updateSettings({ sessionLogs: { ...sessionLogs, keepDays: n } });
              }}
            />
            days
          </label>
          <button type="button" className="btn btn-small" onClick={() => void openLogsFolder()}>
            Open log folder
          </button>
        </div>
      </section>

      <section className="settings-group" aria-labelledby="set-highlight">
        <h4 id="set-highlight">Highlighted words</h4>
        <label className="check">
          <input type="checkbox" checked={highlights.enabled} onChange={(e) => void updateSettings({ highlights: { ...highlights, enabled: e.target.checked } })} />
          Color these words in terminals
        </label>
        {highlights.enabled && (
          <>
            <div className="hl-rules">
              {highlights.rules.map((r, i) => (
                <div key={i} className="hl-rule">
                  <select aria-label={`Color of word list ${i + 1}`} value={r.color} style={{ color: `var(--ansi-${HIGHLIGHT_ANSI[r.color as keyof typeof HIGHLIGHT_ANSI] ?? 11})` }} onChange={(e) => setRule(i, { color: e.target.value })}>
                    {COLORS.map((c) => (
                      <option key={c} value={c}>
                        {TAG_COLORS[c].label}
                      </option>
                    ))}
                  </select>
                  <WordsInput label={`Words in list ${i + 1}`} words={r.words} onChange={(words) => setRule(i, { words })} />
                  <IconButton icon="trash" label={`Remove word list ${i + 1}`} size={14} onClick={() => void updateSettings({ highlights: { ...highlights, rules: highlights.rules.filter((_, j) => j !== i) } })} />
                </div>
              ))}
            </div>
            <div className="row-gap">
              <button type="button" className="btn btn-small" disabled={highlights.rules.length >= 16} onClick={() => void updateSettings({ highlights: { ...highlights, rules: [...highlights.rules, { color: "cyan", words: [] }] } })}>
                Add a list
              </button>
              <button type="button" className="btn btn-small" onClick={() => void updateSettings({ highlights: DEFAULT_HIGHLIGHTS })}>
                Reset
              </button>
            </div>
          </>
        )}
      </section>
    </>
  );
}

/** Comma-separated words, saved when the field is left (half-typed words are not highlighted). */
function WordsInput({ label, words, onChange }: { label: string; words: string[]; onChange: (w: string[]) => void }) {
  const [text, setText] = useState<string | null>(null);
  const commit = () => {
    if (text === null) return;
    const next = [...new Set(text.split(",").map((w) => w.trim().slice(0, 64)).filter(Boolean))].slice(0, 64);
    setText(null);
    onChange(next);
  };
  return (
    <input
      aria-label={label}
      spellCheck={false}
      placeholder="Words, separated by commas"
      value={text ?? words.join(", ")}
      onChange={(e) => setText(e.target.value)}
      onBlur={commit}
      onKeyDown={(e) => e.key === "Enter" && commit()}
    />
  );
}
