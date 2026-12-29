import { useEffect, useLayoutEffect, useRef, type MouseEvent as ReactMouseEvent } from "react";
import { createPortal } from "react-dom";
import { setContextMenu } from "../state/actions";
import { useApp } from "../state/store";
import { inputMenuItems } from "./inputMenu";
import { MenuList, type MenuItem } from "./Menu";

/** Opens the app's context menu at the pointer (or under the element for the keyboard menu key). */
export function openContextMenu(e: ReactMouseEvent | MouseEvent, items: MenuItem[]): void {
  e.preventDefault();
  e.stopPropagation();
  let { clientX: x, clientY: y } = e;
  if (x === 0 && y === 0 && e.target instanceof Element) {
    const r = e.target.getBoundingClientRect();
    x = r.left + 8;
    y = r.bottom;
  }
  setContextMenu({ x, y, items });
}

/**
 * The one context menu of the app. It also keeps the web view's own menu (Reload,
 * Inspect Element) from ever showing: places without a menu show nothing, text
 * fields get cut, copy and paste.
 */
export function ContextMenuHost() {
  const menu = useApp((s) => s.contextMenu);

  useEffect(() => {
    const onContext = (e: MouseEvent) => {
      if (e.defaultPrevented) return;
      const items = inputMenuItems(e.target);
      if (items) openContextMenu(e, items);
      else e.preventDefault();
    };
    window.addEventListener("contextmenu", onContext);
    return () => window.removeEventListener("contextmenu", onContext);
  }, []);

  if (!menu) return null;
  // A modal dialog covers and disables everything outside it, so the menu goes inside the open one.
  const modal = [...document.querySelectorAll("dialog[open]")].at(-1);
  return createPortal(<OpenMenu key={`${menu.x},${menu.y}`} {...menu} />, modal ?? document.body);
}

function OpenMenu({ x, y, items }: { x: number; y: number; items: MenuItem[] }) {
  const list = useRef<HTMLDivElement>(null);
  const before = useRef<HTMLElement | null>(null);

  useLayoutEffect(() => {
    const el = list.current;
    if (!el) return;
    // Keep the whole menu inside the window.
    const r = el.getBoundingClientRect();
    el.style.left = `${Math.max(4, Math.min(x, window.innerWidth - r.width - 4))}px`;
    el.style.top = `${Math.max(4, Math.min(y, window.innerHeight - r.height - 4))}px`;
    before.current = document.activeElement as HTMLElement | null;
    el.focus();
  }, [x, y]);

  useEffect(() => {
    const close = () => setContextMenu(null);
    const outside = (e: Event) => {
      if (!list.current?.contains(e.target as Node)) close();
    };
    // Capture: xterm stops some mouse events from bubbling.
    window.addEventListener("mousedown", outside, true);
    window.addEventListener("wheel", outside, true);
    window.addEventListener("resize", close);
    window.addEventListener("blur", close);
    return () => {
      window.removeEventListener("mousedown", outside, true);
      window.removeEventListener("wheel", outside, true);
      window.removeEventListener("resize", close);
      window.removeEventListener("blur", close);
    };
  }, []);

  return (
    <MenuList
      ref={list}
      className="context-menu"
      style={{ left: x, top: y }}
      items={items}
      onClose={() => {
        setContextMenu(null);
        // Back to where the keyboard was, before the item runs (it may move focus itself).
        before.current?.focus();
      }}
    />
  );
}
