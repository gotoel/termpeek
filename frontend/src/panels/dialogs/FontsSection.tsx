import { useEffect, useState, type CSSProperties } from "react";
import type { CursorSettings, FontInfo, FontSettings } from "../../ipc/types";
import { listFonts, updateSettings } from "../../state/actions";
import { DEFAULT_CURSOR, DEFAULT_FONTS, FONT_LIMITS } from "../../state/settings";
import { useApp } from "../../state/store";
import { DEFAULT_TERMINAL_FONT, fontChoices, previewVars } from "../../theme/fonts";

const LOOKALIKES = "0O 1lI | rn m {} [] ()";

function FontSelect({ id, label, value, choices, defaultLabel, onChange }: { id: string; label: string; value: string | null; choices: FontInfo[]; defaultLabel: string; onChange: (v: string | null) => void }) {
  const bundled = choices.filter((c) => c.bundled);
  const installed = choices.filter((c) => !c.bundled);
  // A saved family that is not installed here still shows, so the select never lies.
  const missing = value && !choices.some((c) => c.family === value);
  return (
    <>
      <label htmlFor={id}>{label}</label>
      <select id={id} value={value ?? ""} onChange={(e) => onChange(e.target.value || null)}>
        <option value="">{defaultLabel}</option>
        {missing && <option value={value}>{value} (not found)</option>}
        <optgroup label="Bundled">
          {bundled.map((f) => (
            <option key={f.family} value={f.family}>
              {f.family}
            </option>
          ))}
        </optgroup>
        {installed.length > 0 && (
          <optgroup label="Installed">
            {installed.map((f) => (
              <option key={f.family} value={f.family}>
                {f.family}
              </option>
            ))}
          </optgroup>
        )}
      </select>
    </>
  );
}

function NumberField({ id, label, value, min, max, step, unit, onChange }: { id: string; label: string; value: number; min: number; max: number; step: number; unit?: string; onChange: (v: number) => void }) {
  return (
    <>
      <label htmlFor={id}>{label}</label>
      <span className="num-field">
        <input
          id={id}
          type="number"
          min={min}
          max={max}
          step={step}
          value={value}
          onChange={(e) => {
            const v = Number(e.target.value);
            if (Number.isFinite(v)) onChange(Math.min(max, Math.max(min, v)));
          }}
        />
        {unit && <span className="muted">{unit}</span>}
      </span>
    </>
  );
}

/** Interface and terminal fonts plus the terminal cursor, with live previews. */
export function FontsSection() {
  const fonts = useApp((s) => s.settings.fonts);
  const cursor = useApp((s) => s.settings.cursor);
  const layout = useApp((s) => s.settings.layout);
  const [installed, setInstalled] = useState<FontInfo[]>([]);

  useEffect(() => {
    let live = true;
    listFonts()
      .then((f) => live && setInstalled(f))
      .catch(() => undefined);
    return () => {
      live = false;
    };
  }, []);

  const setF = (p: Partial<FontSettings>) => void updateSettings({ fonts: { ...fonts, ...p } });
  const setC = (p: Partial<CursorSettings>) => void updateSettings({ cursor: { ...cursor, ...p } });
  const uiDefault = layout === "native" ? "Default (system font)" : "Default (Inter)";

  const uiStyle = previewVars("ui", fonts.ui, layout, fonts.uiSize) as CSSProperties;
  const termStyle = previewVars("mono", fonts.terminal, layout, fonts.terminalSize, {
    "--preview-line": String(fonts.terminalLineHeight),
    "--preview-spacing": `${fonts.terminalLetterSpacing}px`,
  }) as CSSProperties;

  return (
    <>
      <section className="settings-group" aria-labelledby="set-ui-font">
        <h4 id="set-ui-font">Interface</h4>
        <div className="settings-grid">
          <FontSelect id="ui-font" label="Font" value={fonts.ui} choices={fontChoices(installed, false)} defaultLabel={uiDefault} onChange={(ui) => setF({ ui })} />
          <NumberField id="ui-size" label="Size" value={fonts.uiSize} min={FONT_LIMITS.uiSize[0]} max={FONT_LIMITS.uiSize[1]} step={1} unit="px" onChange={(uiSize) => setF({ uiSize })} />
        </div>
        <div className="font-preview ui-preview" style={uiStyle} aria-label="Interface font preview">
          <p className="pv-title">Sessions · Remote files · Transfers</p>
          <p className="tnum">
            report.pdf <span className="muted">482 KB · Dec 18 09:12 · 3 tunnels</span>
          </p>
          <p className="pv-mono">deploy@10.20.1.11:22 /srv/app/releases</p>
          <p>{LOOKALIKES}</p>
        </div>
      </section>

      <section className="settings-group" aria-labelledby="set-term-font">
        <h4 id="set-term-font">Terminal</h4>
        <div className="settings-grid">
          <FontSelect id="term-font" label="Font" value={fonts.terminal} choices={fontChoices(installed, true)} defaultLabel={`Default (${DEFAULT_TERMINAL_FONT})`} onChange={(terminal) => setF({ terminal })} />
          <NumberField id="term-size" label="Size" value={fonts.terminalSize} min={FONT_LIMITS.terminalSize[0]} max={FONT_LIMITS.terminalSize[1]} step={1} unit="px" onChange={(terminalSize) => setF({ terminalSize })} />
          <NumberField
            id="term-line"
            label="Line height"
            value={fonts.terminalLineHeight}
            min={FONT_LIMITS.terminalLineHeight[0]}
            max={FONT_LIMITS.terminalLineHeight[1]}
            step={0.05}
            onChange={(terminalLineHeight) => setF({ terminalLineHeight: Math.round(terminalLineHeight * 100) / 100 })}
          />
          <NumberField
            id="term-spacing"
            label="Letter spacing"
            value={fonts.terminalLetterSpacing}
            min={FONT_LIMITS.terminalLetterSpacing[0]}
            max={FONT_LIMITS.terminalLetterSpacing[1]}
            step={0.5}
            unit="px"
            onChange={(terminalLetterSpacing) => setF({ terminalLetterSpacing })}
          />
          <span />
          <label className="check">
            <input type="checkbox" checked={fonts.boldIsBright} onChange={(e) => setF({ boldIsBright: e.target.checked })} />
            Show bold text in bright colours
          </label>
          <span />
          <div>
            <label className="check disabled">
              <input type="checkbox" checked={false} disabled aria-describedby="lig-note" />
              Ligatures
            </label>
            <p id="lig-note" className="field-note">
              Not available: the xterm ligatures add-on reads font files from disk, which the app does not allow. A terminal should also show exactly the characters it received.
            </p>
          </div>
        </div>
      </section>

      <section className="settings-group" aria-labelledby="set-cursor">
        <h4 id="set-cursor">Cursor</h4>
        <div className="settings-grid">
          <span id="cursor-style-label">Style</span>
          <div className="segmented" role="radiogroup" aria-labelledby="cursor-style-label">
            {(["bar", "block", "underline"] as const).map((st) => (
              <button key={st} type="button" role="radio" aria-checked={cursor.style === st} className={cursor.style === st ? "on" : undefined} onClick={() => setC({ style: st })}>
                <span className={`seg-cursor ${st}`} aria-hidden="true" />
                {st === "bar" ? "Bar" : st === "block" ? "Block" : "Underline"}
              </button>
            ))}
          </div>
          <span />
          <label className="check">
            <input type="checkbox" checked={cursor.blink} onChange={(e) => setC({ blink: e.target.checked })} />
            Blink
          </label>
        </div>
      </section>

      <section className="settings-group" aria-labelledby="set-preview">
        <h4 id="set-preview">Terminal preview</h4>
        <div className={`font-preview term-preview${fonts.boldIsBright ? " bold-bright" : ""}`} style={termStyle} aria-labelledby="set-preview">
          <div>
            <span className="t-green">deploy@app-prod-01</span>:<span className="t-blue">/srv/app/releases/current</span>$ ls -l
          </div>
          <div>-rw-r--r-- 1 deploy deploy 88710023 Dec 18 09:12 app.jar</div>
          <div>
            <b>bold</b> <b className="t-red">error</b> <span className="t-yellow">warn</span> {LOOKALIKES}
          </div>
          <div>
            <span className="t-green">deploy@app-prod-01</span>:<span className="t-blue">~</span>$ echo ok
            <span className={`t-cursor ${cursor.style}${cursor.blink ? " blink" : ""}`} aria-hidden="true">
              {cursor.style === "block" ? "\u00a0" : ""}
            </span>
          </div>
        </div>
        <p className="field-note">An unfocused pane shows the cursor as a hollow outline that does not blink.</p>
      </section>

      <div className="settings-actions">
        <button type="button" className="btn" onClick={() => void updateSettings({ fonts: DEFAULT_FONTS, cursor: DEFAULT_CURSOR })}>
          Reset fonts and cursor to defaults
        </button>
      </div>
    </>
  );
}
