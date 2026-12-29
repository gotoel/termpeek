import { useEffect, useRef, type KeyboardEvent } from "react";
import { openLocalShell } from "../state/actions";
import { useApp } from "../state/store";
import { Icon, type IconName } from "../ui/Icon";
import { KeyHint } from "../ui/Kbd";
import { menuFrom } from "../ui/commandMenu";

type Row = { icon: IconName; label: string; shortcut?: string; onSelect: () => void };

function rowsOf(ids: [string, IconName][]): Row[] {
  return ids.flatMap(([id, icon]) => menuFrom([id]).flatMap((it) => (it === "separator" ? [] : [{ ...it, icon }])));
}

/**
 * What to open next. Shown in a blank tab, and when no tab is open at all.
 * Whatever is picked takes the blank tab's place.
 */
export function NewTabPage({ takeFocus = false }: { takeFocus?: boolean }) {
  const shells = useApp((s) => s.localShells);
  const noSessions = useApp((s) => s.sessions.length === 0);
  useApp((s) => s.settings.keybindings); // shortcuts shown below follow rebinding
  const list = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (takeFocus) list.current?.querySelector("button")?.focus();
  }, [takeFocus]);

  const rows: Row[] = [
    ...rowsOf([["terminal.local", "terminal"]]),
    ...shells.slice(1).map((sh): Row => ({ icon: "terminal", label: `Local terminal: ${sh.name}`, onSelect: () => void openLocalShell(sh.id) })),
    ...rowsOf([
      ["session.quick", "bolt"],
      ["session.new", "server"],
      ...(noSessions ? ([["session.import", "import"]] as [string, IconName][]) : []),
      ["view.palette", "search"],
    ]),
  ];

  const onKey = (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
    e.preventDefault();
    const els = Array.from(e.currentTarget.querySelectorAll("button"));
    const i = els.indexOf(document.activeElement as HTMLButtonElement);
    els[(i + (e.key === "ArrowDown" ? 1 : -1) + els.length) % els.length]?.focus();
  };

  return (
    <div className="pane-empty">
      <div className="new-tab" ref={list} onKeyDown={onKey} role="group" aria-label="Open in this tab">
        {rows.map((r) => (
          <button key={r.label} type="button" onClick={r.onSelect}>
            <Icon name={r.icon} size={16} />
            <span>{r.label}</span>
            {r.shortcut && <KeyHint text={r.shortcut} />}
          </button>
        ))}
      </div>
    </div>
  );
}
