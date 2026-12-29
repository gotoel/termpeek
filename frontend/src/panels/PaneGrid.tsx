import { useRef, type KeyboardEvent as ReactKeyboardEvent, type PointerEvent as ReactPointerEvent } from "react";
import { closePane, focusLeaf, resizeSplit, splitPane, toggleBroadcast } from "../state/actions";
import { layout, leafIds, type Rect } from "../state/paneTree";
import { selectActiveTab, useApp } from "../state/store";
import { registry } from "../terminal/registry";
import { Icon, IconButton } from "../ui/Icon";
import { openContextMenu } from "../ui/ContextMenu";
import { paneMenu } from "../ui/contextMenus";
import { useShortcutTitle } from "../ui/Kbd";
import { NewTabPage } from "./NewTabPage";
import { TerminalPane } from "./TerminalPane";

const pct = (n: number) => `${n * 100}%`;

/**
 * The active tab's panes. Leaves are rendered flat and absolutely positioned
 * from the split tree, keyed by leaf id, so splitting or closing a pane never
 * remounts its neighbours.
 */
export function PaneGrid() {
  const tab = useApp(selectActiveTab);
  const gridRef = useRef<HTMLDivElement>(null);

  if (!tab) return <EmptyState />;
  if (tab.kind === "new") return <NewTabPage key={tab.id} takeFocus />;

  const { leaves, splits } = layout(tab.tree);
  const count = leafIds(tab.tree).length;

  const startDrag = (splitId: string, rect: Rect, dir: "row" | "col") => (e: ReactPointerEvent<HTMLDivElement>) => {
    const grid = gridRef.current;
    if (!grid) return;
    e.preventDefault();
    const target = e.currentTarget;
    target.setPointerCapture(e.pointerId);
    const box = grid.getBoundingClientRect();
    const move = (ev: PointerEvent) => {
      const ratio =
        dir === "row"
          ? ((ev.clientX - box.left) / box.width - rect.x) / rect.w
          : ((ev.clientY - box.top) / box.height - rect.y) / rect.h;
      resizeSplit(tab.id, splitId, ratio);
    };
    const up = () => {
      target.removeEventListener("pointermove", move);
      target.removeEventListener("pointerup", up);
      target.removeEventListener("pointercancel", up);
    };
    target.addEventListener("pointermove", move);
    target.addEventListener("pointerup", up);
    target.addEventListener("pointercancel", up);
  };

  const keyResize = (splitId: string, ratio: number) => (e: ReactKeyboardEvent) => {
    const step = e.shiftKey ? 0.1 : 0.02;
    if (e.key === "ArrowLeft" || e.key === "ArrowUp") resizeSplit(tab.id, splitId, ratio - step);
    else if (e.key === "ArrowRight" || e.key === "ArrowDown") resizeSplit(tab.id, splitId, ratio + step);
    else return;
    e.preventDefault();
  };

  return (
    <div className={`pane-grid-wrap${tab.broadcast ? " broadcasting" : ""}`}>
      {tab.broadcast && (
        <div className="broadcast-banner" role="alert">
          <Icon name="broadcast" size={16} />
          <strong>Typing in all {count} panes</strong>
          <span className="broadcast-hint">Every key goes to each pane in this tab.</span>
          <button type="button" className="btn btn-small btn-on-broadcast" onClick={() => toggleBroadcast(tab.id)}>
            Turn off
          </button>
        </div>
      )}
      <div className="pane-grid" ref={gridRef}>
        {[...leaves].map(([id, r]) => (
          <PaneFrame key={id} leafId={id} rect={r} focused={id === tab.focusedLeaf} single={count === 1} broadcast={tab.broadcast} />
        ))}
        {[...splits.values()].map(({ rect, split }) => {
          const style =
            split.dir === "row"
              ? { left: pct(rect.x + rect.w * split.ratio), top: pct(rect.y), height: pct(rect.h) }
              : { top: pct(rect.y + rect.h * split.ratio), left: pct(rect.x), width: pct(rect.w) };
          return (
            <div
              key={split.id}
              className={`pane-divider ${split.dir}`}
              style={style}
              role="separator"
              aria-orientation={split.dir === "row" ? "vertical" : "horizontal"}
              aria-label="Resize panes"
              aria-valuenow={Math.round(split.ratio * 100)}
              aria-valuemin={10}
              aria-valuemax={90}
              tabIndex={0}
              onPointerDown={startDrag(split.id, rect, split.dir)}
              onKeyDown={keyResize(split.id, split.ratio)}
            />
          );
        })}
      </div>
    </div>
  );
}

function PaneFrame({ leafId, rect, focused, single, broadcast }: { leafId: string; rect: Rect; focused: boolean; single: boolean; broadcast: boolean }) {
  const leaf = useApp((s) => s.leaves[leafId]);
  const conn = useApp((s) => (leaf?.connKey ? s.connections[leaf.connKey] : undefined));
  if (!leaf) return null;
  const host = conn ? `${conn.user ? conn.user + "@" : ""}${conn.label}` : leaf.title;
  const edgeR = rect.x + rect.w < 0.9999;
  const edgeB = rect.y + rect.h < 0.9999;
  return (
    <section
      className={`pane${focused ? " focused" : ""}${single ? " single" : ""}${broadcast ? " bc" : ""}`}
      style={{
        left: pct(rect.x),
        top: pct(rect.y),
        width: edgeR ? `calc(${pct(rect.w)} - 1px)` : pct(rect.w),
        height: edgeB ? `calc(${pct(rect.h)} - 1px)` : pct(rect.h),
      }}
      aria-label={`Terminal ${host}`}
      onFocusCapture={() => focusLeaf(leafId)}
      onMouseDown={() => focusLeaf(leafId)}
      onContextMenu={(e) => {
        // Already handled: right-click paste is on, or this is a text field such as the find bar.
        if (e.defaultPrevented || (e.target as Element).closest(".find-bar")) return;
        openContextMenu(e, paneMenu(leafId));
      }}
    >
      <header className="pane-head">
        {broadcast && <Icon name="broadcast" size={13} className="pane-bc-icon" />}
        <span className="pane-host">{host}</span>
        {/* The shell's own title often repeats user@host (bash: "user@host: path"); show it only when it adds something. */}
        {leaf.title && !leaf.title.startsWith(host) && leaf.title !== conn?.label && <span className="pane-title">{leaf.title}</span>}
        <span className="pane-cwd" title={leaf.cwd ?? undefined}>
          {leaf.cwd ?? ""}
        </span>
        <span className="pane-acts">
          <IconButton icon="splitRight" label="Split right" size={14} onClick={() => splitPane(leafId, "row")} />
          <IconButton icon="splitDown" label="Split down" size={14} onClick={() => splitPane(leafId, "col")} />
          <IconButton icon="x" label="Close pane" size={14} onClick={() => closePane(leafId)} />
        </span>
      </header>
      <TerminalPane leafId={leafId} />
    </section>
  );
}

function EmptyState() {
  const ready = useApp((s) => s.ready);
  return ready ? <NewTabPage /> : <div className="pane-empty" />;
}

export function focusActivePane(): void {
  const s = useApp.getState();
  const t = selectActiveTab(s);
  if (t) registry().focus(t.focusedLeaf);
}

/** "Type in all panes" switch for the active tab (MobaXterm MultiExec). */
export function BroadcastToggle() {
  const tab = useApp(selectActiveTab);
  const on = !!tab?.broadcast;
  const withShortcut = useShortcutTitle();
  return (
    <button
      type="button"
      role="switch"
      aria-checked={on}
      className={`broadcast-toggle${on ? " on" : ""}`}
      disabled={!tab || tab.kind === "new"}
      onClick={() => toggleBroadcast()}
      title={withShortcut("Type in all panes", "pane.broadcast")}
    >
      <span className="sw" aria-hidden="true" />
      Type in all panes
      <span className="st">{on ? "On" : "Off"}</span>
    </button>
  );
}
