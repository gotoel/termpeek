import type { LayoutId } from "../../ipc/types";
import { updateSettings } from "../../state/actions";
import { useApp } from "../../state/store";
import { tagVar } from "../../theme/tags";
import { THEMES, themeById, type Theme } from "../../theme/themes";

const LAYOUTS: { id: LayoutId; name: string; desc: string }[] = [
  { id: "classic", name: "Classic", desc: "Menu bar, labelled toolbar, sidebar tabs" },
  { id: "editor", name: "Editor", desc: "Activity bar, side panel, bottom panel" },
  { id: "native", name: "Native", desc: "Tabs in the title bar, cards, connection pane" },
  { id: "rail", name: "Rail", desc: "Icon strip, colorful session list, files below the terminal" },
];

// ---- layout wireframes -------------------------------------------------------
// Small inline SVG screenshots of each layout. Colours come from CSS classes
// bound to the current theme's tokens (see .wf-* in base.css), so they
// re-colour when the theme changes.

/** A text-line stroke. */
const T = ({ x, y, w, c = "wf-text" }: { x: number; y: number; w: number; c?: string }) => <rect className={c} x={x} y={y} width={w} height={1.3} rx={0.65} />;

/** A few terminal lines in ANSI colours. */
function TermLines({ x, y, w, n = 3 }: { x: number; y: number; w: number; n?: number }) {
  const cls = ["wf-ansi2", "wf-fg", "wf-ansi4", "wf-fg", "wf-ansi3"];
  const widths = [0.55, 0.8, 0.4, 0.7, 0.5];
  return (
    <>
      {Array.from({ length: n }, (_, i) => (
        <T key={i} x={x} y={y + i * 3.4} w={Math.max(4, w * widths[i % widths.length]!)} c={cls[i % cls.length]} />
      ))}
    </>
  );
}

function ClassicWire() {
  return (
    <>
      <rect className="wf-app" width="160" height="100" />
      <rect className="wf-raised" width="160" height="6" />
      {[4, 16, 28].map((x) => (
        <T key={x} x={x} y={2.4} w={8} />
      ))}
      <rect className="wf-panel" y="6" width="160" height="13" />
      <line className="wf-border" x1="0" y1="19" x2="160" y2="19" />
      {[0, 1, 2, 3, 4, 5].map((i) => (
        <g key={i}>
          <rect className={i === 0 ? "wf-accent" : "wf-icon"} x={5 + i * 13} y={8.5} width={6} height={5} rx={1} />
          <T x={4 + i * 13} y={15.5} w={8} />
        </g>
      ))}
      <rect className="wf-panel" y="19" width="46" height="75" />
      <rect className="wf-well" y="19" width="6" height="75" />
      {[0, 1, 2].map((i) => (
        <rect key={i} className={i === 0 ? "wf-accent" : "wf-icon"} x={2} y={23 + i * 13} width={2} height={10} rx={1} />
      ))}
      {[0, 1, 2, 3, 4, 5, 6].map((i) => (
        <T key={i} x={i % 3 === 0 ? 10 : 14} y={24 + i * 5.5} w={i % 3 === 0 ? 20 : 26} />
      ))}
      <line className="wf-border" x1="46" y1="19" x2="46" y2="94" />
      <rect className="wf-raised" x="46" y="19" width="114" height="7" />
      <rect className="wf-term" x="48" y="20" width="26" height="6" />
      <rect className="wf-accent" x="48" y="25" width="26" height="1" />
      <T x={51} y={22.4} w={18} />
      <T x={80} y={22.4} w={18} />
      {[
        [47, 27],
        [104, 27],
        [47, 61],
        [104, 61],
      ].map(([x, y], i) => (
        <g key={i}>
          <rect className="wf-term" x={x} y={y} width={56} height={33} />
          {i === 0 && <rect className="wf-focus" x={x! + 0.4} y={y! + 0.4} width={55.2} height={32.2} fill="none" />}
          <TermLines x={x! + 3} y={y! + 4} w={46} n={4} />
        </g>
      ))}
      <rect className="wf-status" y="94" width="160" height="6" />
      <T x={14} y={96.4} w={22} c="wf-status-text" />
    </>
  );
}

function EditorWire() {
  return (
    <>
      <rect className="wf-app" width="160" height="100" />
      <rect className="wf-raised" width="160" height="8" />
      <rect className="wf-well" x="55" y="2" width="50" height="4" rx="1" />
      <T x={4} y={3.4} w={6} c="wf-accent" />
      <T x={14} y={3.4} w={8} />
      <T x={25} y={3.4} w={8} />
      <rect className="wf-raised" y="8" width="11" height="86" />
      {[0, 1, 2, 3].map((i) => (
        <rect key={i} className={i === 0 ? "wf-text-strong" : "wf-icon"} x={3} y={12 + i * 10} width={5} height={5} rx={1} />
      ))}
      <rect className="wf-accent" x="0" y="11" width="1.2" height="7" />
      <rect className="wf-panel" x="11" y="8" width="38" height="86" />
      <T x={14} y={11.5} w={16} c="wf-text-strong" />
      {[0, 1, 2, 3, 4, 5, 6, 7].map((i) => (
        <T key={i} x={i % 4 === 0 ? 14 : 18} y={17 + i * 5.5} w={i % 4 === 0 ? 18 : 24} />
      ))}
      <line className="wf-border" x1="49" y1="8" x2="49" y2="94" />
      <rect className="wf-panel" x="49" y="8" width="111" height="7" />
      <rect className="wf-term" x="49" y="8" width="28" height="7" />
      <rect className="wf-accent" x="49" y="8" width="28" height="1" />
      <T x={52} y={11.2} w={18} />
      <T x={81} y={11.2} w={18} />
      <rect className="wf-term" x="49" y="15" width="111" height="52" />
      <TermLines x={53} y={19} w={90} n={5} />
      <TermLines x={53} y={37} w={70} n={3} />
      <rect className="wf-panel" x="49" y="67" width="111" height="27" />
      <line className="wf-border" x1="49" y1="67" x2="160" y2="67" />
      <T x={53} y={70} w={12} c="wf-text-strong" />
      <rect className="wf-accent" x="53" y="72.5" width="12" height="0.8" />
      <T x={69} y={70} w={12} />
      <T x={85} y={70} w={12} />
      {[0, 1, 2].map((i) => (
        <T key={i} x={53} y={77 + i * 5} w={60 - i * 12} />
      ))}
      <rect className="wf-status" y="94" width="160" height="6" />
      <T x={4} y={96.4} w={20} c="wf-status-text" />
      <T x={120} y={96.4} w={30} c="wf-status-text" />
    </>
  );
}

function NativeWire() {
  return (
    <>
      <rect className="wf-app" width="160" height="100" />
      <rect className="wf-raised" x="10" y="2.5" width="34" height="7.5" rx="1.5" />
      <circle className="wf-ok" cx="15" cy="6.2" r="1.2" />
      <T x={18} y={5.6} w={20} c="wf-text-strong" />
      <T x={50} y={5.6} w={20} />
      <rect className="wf-icon" x="3" y="3.5" width="4" height="4" rx="1" />
      {[142, 148, 154].map((x) => (
        <circle key={x} className="wf-icon" cx={x} cy={5.5} r={1.4} />
      ))}
      <rect className="wf-raised" y="10" width="160" height="10" />
      <rect className="wf-accent" x="4" y="12" width="24" height="6" rx="1.2" />
      {[34, 50, 66].map((x) => (
        <g key={x}>
          <rect className="wf-icon" x={x} y={13.3} width={3.4} height={3.4} rx={0.6} />
          <T x={x + 5} y={14.4} w={8} />
        </g>
      ))}
      <rect className="wf-well" x="112" y="12" width="40" height="6" rx="1.5" />
      <T x={118} y={14.4} w={22} />
      <rect className="wf-panel wf-card" x="3" y="23" width="40" height="69" rx="2" />
      <T x={7} y={27} w={16} c="wf-text-strong" />
      {[0, 1, 2, 3, 4].map((i) => (
        <g key={i}>
          {i === 1 && <rect className="wf-selected" x={5} y={31.5 + i * 5.5} width={36} height={4.4} rx={1} />}
          <T x={9} y={33 + i * 5.5} w={24 - (i % 2) * 6} />
        </g>
      ))}
      <T x={7} y={63} w={18} c="wf-text-strong" />
      {[0, 1, 2, 3].map((i) => (
        <T key={i} x={9} y={69 + i * 5} w={26 - i * 3} />
      ))}
      <rect className="wf-term" x="46" y="23" width="74" height="69" rx="2" />
      <TermLines x={50} y={28} w={62} n={5} />
      <TermLines x={50} y={47} w={50} n={3} />
      <rect className="wf-panel wf-card" x="123" y="23" width="34" height="69" rx="2" />
      <T x={127} y={27} w={18} c="wf-text-strong" />
      {[0, 1, 2, 3, 4, 5].map((i) => (
        <g key={i}>
          <T x={127} y={34 + i * 6} w={8} />
          <T x={138} y={34 + i * 6} w={14} c="wf-text-strong" />
        </g>
      ))}
      <rect className="wf-status" y="94" width="160" height="6" />
      <T x={14} y={96.4} w={24} c="wf-status-text" />
    </>
  );
}

const RAIL_ROWS: ["blue" | "orange" | "green" | "purple" | "teal", boolean][] = [
  ["blue", true], ["blue", false], ["orange", true], ["orange", false], ["orange", false], ["purple", true],
  ["purple", false], ["green", true], ["green", false], ["green", false], ["teal", true], ["teal", false],
];

function RailWire() {
  return (
    <>
      <rect className="wf-app" width="160" height="100" />
      <rect className="wf-raised" width="11" height="94" />
      {[0, 1, 2, 3, 4].map((i) => (
        <rect key={i} className={i === 0 ? "wf-accent" : "wf-icon"} x={3} y={5 + i * 10} width={5} height={5} rx={1} />
      ))}
      <rect className="wf-panel" x="11" width="46" height="94" />
      <rect className="wf-well" x="14" y="4" width="40" height="5.5" rx="1" />
      {RAIL_ROWS.map(([c, folder], i) => (
        <g key={i} style={{ color: tagVar(c) }}>
          {folder ? <rect fill="currentColor" x={14} y={13 + i * 6.2} width={4.4} height={4.4} rx={1} /> : <circle fill="currentColor" cx={20.5} cy={15.2 + i * 6.2} r={1.1} />}
          <T x={folder ? 21 : 24} y={14.6 + i * 6.2} w={folder ? 16 : 26} c={folder ? "wf-text-strong" : "wf-text"} />
        </g>
      ))}
      <rect className="wf-panel" x="57" width="103" height="7" />
      <rect className="wf-term" x="57" width="28" height="7" />
      <rect className="wf-accent" x="57" width="28" height="1" />
      <T x={60} y={3.2} w={18} />
      <T x={89} y={3.2} w={18} />
      <rect className="wf-term" x="57" y="7" width="103" height="55" />
      <TermLines x={61} y={11} w={84} n={5} />
      <TermLines x={61} y={29} w={66} n={3} />
      <rect className="wf-panel" x="57" y="62" width="103" height="32" />
      <line className="wf-border" x1="57" y1="62" x2="160" y2="62" />
      <T x={61} y={65} w={12} c="wf-accent" />
      <T x={78} y={65} w={14} />
      {[0, 1, 2, 3].map((i) => (
        <g key={i}>
          <T x={61} y={72 + i * 5.2} w={34 - i * 4} />
          <T x={130} y={72 + i * 5.2} w={14} />
        </g>
      ))}
      <rect className="wf-status" y="94" width="160" height="6" />
      <T x={14} y={96.4} w={24} c="wf-status-text" />
    </>
  );
}

function LayoutWireframe({ id }: { id: LayoutId }) {
  return (
    <svg className="wireframe" viewBox="0 0 160 100" preserveAspectRatio="xMidYMid meet" aria-hidden="true">
      {id === "classic" ? <ClassicWire /> : id === "editor" ? <EditorWire /> : id === "rail" ? <RailWire /> : <NativeWire />}
    </svg>
  );
}

// ---- theme previews ----------------------------------------------------------
// Each swatch is drawn in that theme's own colours (data from themes.ts).

function ThemeMini({ t, x = 0, w = 64 }: { t: Theme; x?: number; w?: number }) {
  const side = Math.round(w * 0.28);
  const a = t.terminal.ansi;
  return (
    <g>
      <rect x={x} width={w} height="40" fill={t.terminal.background} />
      <rect x={x} width={w} height="8" fill={t.ui.bgRaised} />
      <rect x={x + 3} y="2.5" width="12" height="3" rx="1" fill={t.ui.accent} />
      <rect x={x} y="8" width={side} height="32" fill={t.ui.bgPanel} />
      <rect x={x + 3} y="13" width={side - 7} height="1.6" rx="0.8" fill={t.ui.textMuted} />
      <rect x={x + 3} y="18" width={side - 9} height="1.6" rx="0.8" fill={t.ui.textMuted} />
      <rect x={x + 3} y="23" width={side - 6} height="1.6" rx="0.8" fill={t.ui.textMuted} />
      <rect x={x + side + 4} y="13" width={w * 0.3} height="1.8" rx="0.9" fill={a[2]} />
      <rect x={x + side + 4} y="19" width={w * 0.5} height="1.8" rx="0.9" fill={t.terminal.foreground} />
      <rect x={x + side + 4} y="25" width={w * 0.22} height="1.8" rx="0.9" fill={a[4]} />
      <rect x={x + side + 4 + w * 0.25} y="25" width={w * 0.16} height="1.8" rx="0.9" fill={a[3]} />
      <rect x={x + side + 4} y="31" width="2" height="3.6" fill={t.terminal.cursor} />
    </g>
  );
}

function ThemeSwatch({ t }: { t: Theme }) {
  return (
    <svg className="theme-swatch" viewBox="0 0 64 40" aria-hidden="true">
      <ThemeMini t={t} />
      <rect x="0.5" y="0.5" width="63" height="39" rx="2" fill="none" stroke={t.ui.borderStrong} />
    </svg>
  );
}

function AutoSwatch({ dark, light }: { dark: Theme; light: Theme }) {
  return (
    <svg className="theme-swatch" viewBox="0 0 64 40" aria-hidden="true">
      <defs>
        <clipPath id="auto-left">
          <polygon points="0,0 40,0 24,40 0,40" />
        </clipPath>
        <clipPath id="auto-right">
          <polygon points="40,0 64,0 64,40 24,40" />
        </clipPath>
      </defs>
      <g clipPath="url(#auto-left)">
        <ThemeMini t={dark} />
      </g>
      <g clipPath="url(#auto-right)">
        <ThemeMini t={light} />
      </g>
      <rect x="0.5" y="0.5" width="63" height="39" rx="2" fill="none" className="wf-swatch-border" />
    </svg>
  );
}

function ThemeOption({ t, on, onPick }: { t: Theme; on: boolean; onPick: () => void }) {
  return (
    <button type="button" role="radio" aria-checked={on} className={`theme-opt${on ? " on" : ""}`} onClick={onPick}>
      <ThemeSwatch t={t} />
      <span className="theme-name">
        <span className="tn-text">{t.name}</span>
      </span>
    </button>
  );
}

/** Layout, theme and terminal behaviour, applied instantly and saved through settings_set. */
export function AppearanceSection() {
  const settings = useApp((s) => s.settings);
  const set = (p: Partial<typeof settings>) => void updateSettings(p);
  const dark = THEMES.filter((t) => t.mode === "dark");
  const light = THEMES.filter((t) => t.mode === "light");
  const autoDark = themeById(settings.autoDark) ?? dark[0]!;
  const autoLight = themeById(settings.autoLight) ?? light[0]!;
  const isAuto = settings.theme === "auto";

  return (
    <>
      <section className="settings-group" aria-labelledby="set-layout">
        <h4 id="set-layout">Layout</h4>
        <div className="layout-cards" role="radiogroup" aria-labelledby="set-layout">
          {LAYOUTS.map((l) => (
            <button
              key={l.id}
              type="button"
              role="radio"
              aria-checked={settings.layout === l.id}
              className={`layout-card${settings.layout === l.id ? " on" : ""}`}
              onClick={() => set({ layout: l.id })}
            >
              <LayoutWireframe id={l.id} />
              <span className="lc-name">{l.name}</span>
              <span className="lc-desc">{l.desc}</span>
            </button>
          ))}
        </div>
      </section>

      <section className="settings-group" aria-labelledby="set-theme">
        <h4 id="set-theme">Theme</h4>
        <div className="theme-auto" role="radiogroup" aria-labelledby="set-theme">
          <button type="button" role="radio" aria-checked={isAuto} className={`theme-opt auto${isAuto ? " on" : ""}`} onClick={() => set({ theme: "auto" })}>
            <AutoSwatch dark={autoDark} light={autoLight} />
            <span className="theme-name">
              <span className="tn-text">Auto (follow system)</span>
              <small>Switches between a dark and a light theme with the system setting</small>
            </span>
          </button>
          {isAuto && (
            <div className="settings-grid">
              <label htmlFor="auto-dark">When the system is dark</label>
              <select id="auto-dark" value={settings.autoDark} onChange={(e) => set({ autoDark: e.target.value })}>
                {dark.map((t) => (
                  <option key={t.id} value={t.id}>
                    {t.name}
                  </option>
                ))}
              </select>
              <label htmlFor="auto-light">When the system is light</label>
              <select id="auto-light" value={settings.autoLight} onChange={(e) => set({ autoLight: e.target.value })}>
                {light.map((t) => (
                  <option key={t.id} value={t.id}>
                    {t.name}
                  </option>
                ))}
              </select>
            </div>
          )}
        </div>
        <h5 className="sub-label">Dark</h5>
        <div className="theme-grid" role="radiogroup" aria-label="Dark themes">
          {dark.map((t) => (
            <ThemeOption key={t.id} t={t} on={settings.theme === t.id} onPick={() => set({ theme: t.id })} />
          ))}
        </div>
        <h5 className="sub-label">Light</h5>
        <div className="theme-grid" role="radiogroup" aria-label="Light themes">
          {light.map((t) => (
            <ThemeOption key={t.id} t={t} on={settings.theme === t.id} onPick={() => set({ theme: t.id })} />
          ))}
        </div>
      </section>

      <section className="settings-group" aria-labelledby="set-terminal">
        <h4 id="set-terminal">Terminal</h4>
        <div className="settings-grid">
          <label htmlFor="term-colours">Terminal colours</label>
          <select id="term-colours" value={settings.terminalTheme ?? ""} onChange={(e) => set({ terminalTheme: e.target.value || null })}>
            <option value="">Follow theme</option>
            {THEMES.map((t) => (
              <option key={t.id} value={t.id}>
                {t.name}
              </option>
            ))}
          </select>
          <label htmlFor="scrollback">Scrollback lines</label>
          <input
            id="scrollback"
            type="number"
            min={1000}
            max={200000}
            step={1000}
            value={settings.scrollback}
            onChange={(e) => set({ scrollback: Math.min(200000, Math.max(1000, Number(e.target.value) || 10000)) })}
          />
          <span />
          <label className="check">
            <input type="checkbox" checked={settings.copyOnSelect} onChange={(e) => set({ copyOnSelect: e.target.checked })} />
            Copy on select
          </label>
          <span />
          <label className="check">
            <input type="checkbox" checked={settings.rightClickPaste} onChange={(e) => set({ rightClickPaste: e.target.checked })} />
            Right-click pastes
          </label>
        </div>
      </section>
    </>
  );
}
