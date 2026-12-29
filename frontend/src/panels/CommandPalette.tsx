import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { connectSession, setPalette } from "../state/actions";
import { getCommands } from "../state/commands";
import { fuzzyFilter } from "../state/fuzzy";
import { useApp } from "../state/store";
import { Icon } from "../ui/Icon";
import { Kbd } from "../ui/Kbd";

type Item = { id: string; label: string; detail?: string; group: string; shortcut?: string; run: () => void };

function Highlight({ text, indices }: { text: string; indices: number[] }) {
  if (indices.length === 0) return <>{text}</>;
  const set = new Set(indices);
  const out: ReactNode[] = [];
  let buf = "";
  let inMatch = false;
  for (let i = 0; i <= text.length; i++) {
    const m = set.has(i);
    if (i === text.length || m !== inMatch) {
      if (buf) out.push(inMatch ? <mark key={i}>{buf}</mark> : <span key={i}>{buf}</span>);
      buf = "";
      inMatch = m;
    }
    if (i < text.length) buf += text[i];
  }
  return <>{out}</>;
}

/** Fuzzy search over saved sessions and app actions. */
export function CommandPalette() {
  const open = useApp((s) => s.paletteOpen);
  if (!open) return null;
  return <PaletteInner />;
}

function PaletteInner() {
  const sessions = useApp((s) => s.sessions);
  const [q, setQ] = useState("");
  const [idx, setIdx] = useState(0);
  const ref = useRef<HTMLDialogElement>(null);
  const listRef = useRef<HTMLUListElement>(null);

  const items: Item[] = useMemo(() => {
    const sessionItems: Item[] = sessions.map((s) => ({
      id: `connect:${s.id}`,
      label: `Connect: ${s.name}`,
      detail: `${s.user}@${s.host}${s.folder ? ` · ${s.folder}` : ""}`,
      group: "Sessions",
      run: () => void connectSession(s.id),
    }));
    return [...sessionItems, ...getCommands().map((c) => ({ ...c }))];
  }, [sessions]);

  const results = useMemo(() => fuzzyFilter(q, items, (i) => i.label).slice(0, 60), [q, items]);

  useEffect(() => {
    const d = ref.current;
    if (d && !d.open) {
      if (typeof d.showModal === "function") d.showModal();
      else d.setAttribute("open", "");
    }
    const onCancel = (e: Event) => {
      e.preventDefault();
      setPalette(false);
    };
    d?.addEventListener("cancel", onCancel);
    return () => d?.removeEventListener("cancel", onCancel);
  }, []);

  useEffect(() => {
    listRef.current?.querySelector<HTMLElement>(`[data-idx="${idx}"]`)?.scrollIntoView({ block: "nearest" });
  }, [idx]);

  const run = (i: number) => {
    const r = results[i];
    if (!r) return;
    setPalette(false);
    r.item.run();
  };

  return (
    <dialog ref={ref} className="palette" aria-label="Command palette" onClick={(e) => e.target === ref.current && setPalette(false)}>
      <div className="palette-input">
        <Icon name="search" size={16} />
        <input
          autoFocus
          value={q}
          placeholder="Search sessions and commands"
          aria-label="Search sessions and commands"
          role="combobox"
          aria-expanded="true"
          aria-controls="palette-list"
          aria-activedescendant={results[idx] ? `pal-${idx}` : undefined}
          onChange={(e) => {
            setQ(e.target.value);
            setIdx(0);
          }}
          onKeyDown={(e) => {
            if (e.key === "ArrowDown") {
              e.preventDefault();
              setIdx((i) => Math.min(results.length - 1, i + 1));
            } else if (e.key === "ArrowUp") {
              e.preventDefault();
              setIdx((i) => Math.max(0, i - 1));
            } else if (e.key === "Enter") {
              e.preventDefault();
              run(idx);
            }
          }}
        />
        <Kbd chord="Escape" />
      </div>
      <ul className="palette-list" id="palette-list" role="listbox" ref={listRef}>
        {results.map((r, i) => (
          <li
            key={r.item.id}
            id={`pal-${i}`}
            data-idx={i}
            role="option"
            aria-selected={i === idx}
            className={i === idx ? "on" : undefined}
            onMouseMove={() => setIdx(i)}
            onClick={() => run(i)}
          >
            <span className="pal-label">
              <Highlight text={r.item.label} indices={r.result.indices} />
            </span>
            {r.item.detail && <span className="pal-detail">{r.item.detail}</span>}
            <span className="pal-group">{r.item.shortcut ?? r.item.group}</span>
          </li>
        ))}
        {results.length === 0 && <li className="pal-empty">No matches</li>}
      </ul>
    </dialog>
  );
}
