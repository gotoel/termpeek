import { KeyHint } from "./Kbd";
import { useEffect, useRef, useState, type CSSProperties, type KeyboardEvent, type ReactNode, type Ref } from "react";

export type MenuItem = { label: string; onSelect: () => void; shortcut?: string; disabled?: boolean; danger?: boolean } | "separator";

const ENABLED = "[role=menuitem]:not([disabled])";

/** The open list of a dropdown or context menu: arrows move, Enter selects, Escape and Tab close. */
export function MenuList({
  items,
  onClose,
  className,
  style,
  ref,
}: {
  items: MenuItem[];
  /** Called before an item runs, and on Escape or Tab. */
  onClose: (why: "select" | "escape" | "tab") => void;
  className?: string;
  style?: CSSProperties;
  ref?: Ref<HTMLDivElement>;
}) {
  const onKey = (e: KeyboardEvent<HTMLDivElement>) => {
    const els = Array.from(e.currentTarget.querySelectorAll<HTMLElement>(ENABLED));
    const idx = els.indexOf(document.activeElement as HTMLElement);
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      onClose("escape");
    } else if (e.key === "ArrowDown") {
      e.preventDefault();
      els[(idx + 1) % els.length]?.focus();
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      els[(Math.max(idx, 0) - 1 + els.length) % els.length]?.focus();
    } else if (e.key === "Tab") {
      onClose("tab");
    }
  };
  return (
    <div className={`menu-list ${className ?? ""}`} role="menu" tabIndex={-1} ref={ref} style={style} onKeyDown={onKey}>
      {items.map((it, i) =>
        it === "separator" ? (
          <div key={`sep${i}`} className="menu-sep" role="separator" />
        ) : (
          <button
            key={`${i}:${it.label}`}
            type="button"
            role="menuitem"
            className={it.danger ? "danger" : undefined}
            disabled={it.disabled}
            onClick={() => {
              onClose("select");
              it.onSelect();
            }}
          >
            <span>{it.label}</span>
            {it.shortcut && <KeyHint text={it.shortcut} />}
          </button>
        ),
      )}
    </div>
  );
}

/** A small dropdown menu: button opens a list. */
export function Menu({
  label,
  items,
  className,
  buttonContent,
  ariaLabel,
}: {
  label?: string;
  items: MenuItem[] | (() => MenuItem[]);
  className?: string;
  buttonContent?: ReactNode;
  ariaLabel?: string;
}) {
  const [open, setOpen] = useState(false);
  const root = useRef<HTMLDivElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const btn = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    if (!open) return;
    const onDown = (e: MouseEvent) => {
      if (!root.current?.contains(e.target as Node)) setOpen(false);
    };
    document.addEventListener("mousedown", onDown);
    list.current?.querySelector<HTMLElement>(ENABLED)?.focus();
    return () => document.removeEventListener("mousedown", onDown);
  }, [open]);

  return (
    <div className={`menu ${className ?? ""}`} ref={root}>
      <button
        ref={btn}
        type="button"
        className="menu-btn"
        aria-haspopup="menu"
        aria-expanded={open}
        aria-label={ariaLabel}
        onClick={() => setOpen((o) => !o)}
        onKeyDown={(e) => {
          if (e.key === "ArrowDown") {
            e.preventDefault();
            setOpen(true);
          }
        }}
      >
        {buttonContent ?? label}
      </button>
      {open && (
        <MenuList
          ref={list}
          items={typeof items === "function" ? items() : items}
          onClose={(why) => {
            setOpen(false);
            if (why === "escape") btn.current?.focus();
          }}
        />
      )}
    </div>
  );
}
