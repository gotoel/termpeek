import { useShallow } from "zustand/react/shallow";
import { useRef, useState, type KeyboardEvent, type PointerEvent as ReactPointerEvent } from "react";
import { activateTab, closeTab, moveTab, openNewTab, renameTab, setRenamingTab } from "../state/actions";
import { openContextMenu } from "../ui/ContextMenu";
import { newTabMenu, tabMenu } from "../ui/contextMenus";
import { useApp, type ConnRecord, type Tab } from "../state/store";
import { Icon, IconButton } from "../ui/Icon";
import { EnvTag } from "./common";

function stateClass(c: ConnRecord | undefined, tab: Tab): string {
  if (tab.kind === "local") return "local";
  if (!c) return "off";
  if (c.state === "connected") return "ok";
  if (c.state === "connecting" || c.state === "authenticating") return "busy";
  return "off";
}

/** Name field in place of the tab's label. Enter or leaving it saves, Escape keeps the old name. */
function TabName({ id, title }: { id: string; title: string }) {
  const [value, setValue] = useState(title);
  const done = useRef(false);
  const finish = (save: boolean) => {
    if (done.current) return;
    done.current = true;
    if (save) renameTab(id, value);
    else setRenamingTab(null);
  };
  return (
    <input
      autoFocus
      className="tab-rename"
      aria-label={`Rename tab ${title}`}
      value={value}
      maxLength={80}
      onFocus={(e) => e.target.select()}
      onChange={(e) => setValue(e.target.value)}
      onBlur={() => finish(true)}
      onKeyDown={(e) => {
        if (e.key === "Enter") finish(true);
        if (e.key === "Escape") finish(false);
      }}
    />
  );
}

/** Open tabs. Shape (flat, chrome-style, title-bar) comes from the layout's CSS. */
export function TabStrip({ showNewMenu = true }: { showNewMenu?: boolean }) {
  const tabs = useApp((s) => s.tabs);
  const active = useApp((s) => s.activeTabId);
  const connections = useApp((s) => s.connections);
  const agentTabs = useApp(useShallow((s) => Object.values(s.leaves).flatMap((l) => (l.agent ? [l.tabId] : []))));
  const renaming = useApp((s) => s.renamingTab);
  const list = useRef<HTMLDivElement>(null);
  const [dragging, setDragging] = useState<string | null>(null);

  /** Drag to reorder. Pointer events, because the desktop window keeps native drag and drop for files. */
  const startDrag = (id: string) => (e: ReactPointerEvent) => {
    if (e.button !== 0 || (e.target as Element).closest(".tab-x, input")) return;
    const x0 = e.clientX;
    let moving = false;
    const move = (ev: PointerEvent) => {
      if (!moving && Math.abs(ev.clientX - x0) < 6) return;
      if (!moving) {
        moving = true;
        setDragging(id);
      }
      const boxes = Array.from(list.current?.children ?? []).map((el) => el.getBoundingClientRect());
      const from = useApp.getState().tabs.findIndex((t) => t.id === id);
      // Past the middle of a neighbour: take its place.
      let to = from;
      while (to > 0 && ev.clientX < boxes[to - 1]!.left + boxes[to - 1]!.width / 2) to--;
      while (to < boxes.length - 1 && ev.clientX > boxes[to + 1]!.left + boxes[to + 1]!.width / 2) to++;
      if (to !== from) moveTab(id, to);
    };
    const up = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", up);
      setDragging(null);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", up);
  };

  const onKey = (e: KeyboardEvent, idx: number) => {
    let next = -1;
    if (e.key === "ArrowRight") next = (idx + 1) % tabs.length;
    else if (e.key === "ArrowLeft") next = (idx - 1 + tabs.length) % tabs.length;
    else if (e.key === "Delete") {
      closeTab(tabs[idx]!.id);
      return;
    } else if (e.key === "F2" && tabs[idx]!.kind !== "new") {
      e.preventDefault();
      setRenamingTab(tabs[idx]!.id);
      return;
    }
    if (next >= 0) {
      e.preventDefault();
      activateTab(tabs[next]!.id);
      (e.currentTarget.parentElement?.children[next]?.querySelector("[role=tab]") as HTMLElement | null)?.focus();
    }
  };

  return (
    <div className="tabstrip">
      <div className="tablist" role="tablist" aria-label="Open terminals" ref={list}>
        {tabs.map((t, i) => {
          const c = t.connKey ? connections[t.connKey] : undefined;
          const on = t.id === active;
          return (
            <div key={t.id} className={`tab${on ? " on" : ""}${t.broadcast ? " bc" : ""}${dragging === t.id ? " dragging" : ""}`} onPointerDown={startDrag(t.id)} onAuxClick={(e) => e.button === 1 && closeTab(t.id)} onContextMenu={(e) => openContextMenu(e, tabMenu(t))}>
              {renaming === t.id && t.kind !== "new" ? (
                <TabName id={t.id} title={t.title} />
              ) : (
              <button
                type="button"
                role="tab"
                aria-selected={on}
                tabIndex={on ? 0 : -1}
                className="tab-main"
                onClick={() => activateTab(t.id)}
                onDoubleClick={() => t.kind !== "new" && setRenamingTab(t.id)}
                onKeyDown={(e) => onKey(e, i)}
                title={c ? `${c.user ? c.user + "@" : ""}${c.host}` : t.title}
              >
                {t.kind === "new" ? null : t.kind === "local" ? <Icon name="terminal" size={14} /> : <span className={`dot ${stateClass(c, t)}`} aria-hidden="true" />}
                <span className="tab-label">{t.title}</span>
                {c?.env && <EnvTag env={c.env} short />}
                {agentTabs.includes(t.id) && <Icon name="agent" size={13} className="tab-agent" />}
                {t.broadcast && <Icon name="broadcast" size={13} className="tab-bc" />}
              </button>
              )}
              <IconButton icon="x" label={`Close ${t.title}`} size={12} className="tab-x" onClick={() => closeTab(t.id)} />
            </div>
          );
        })}
      </div>
      {showNewMenu && (
        <div className="tab-new menu" onContextMenu={(e) => openContextMenu(e, newTabMenu())}>
          <button type="button" className="menu-btn" aria-label="New tab" title="New tab (right-click to choose what to open)" onClick={openNewTab}>
            <Icon name="plus" size={16} />
          </button>
        </div>
      )}
    </div>
  );
}
