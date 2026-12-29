// ?demo=1 in the browser mock: scripted demo recordings need identical frames
// run to run, so visible clocks are frozen (docs/development.md, "Demo recordings").

export const DEMO_MODE = typeof window !== "undefined" && !("__TAURI_INTERNALS__" in window) && new URLSearchParams(window.location.search).has("demo");

/** 2026-12-18 09:12:00 UTC, the same instant the mock's file tree uses. */
const DEMO_START_MS = Date.UTC(2026, 11, 18, 9, 12, 0);
let tick = 0;

/** Milliseconds for timestamps shown in the UI: the wall clock, or a fixed clock advancing 1 s per reading in demo mode. */
export function displayNow(): number {
  return DEMO_MODE ? DEMO_START_MS + tick++ * 1000 : Date.now();
}

/** The clock for countdown-style status text: fixed in demo mode (so frames are identical), the wall clock otherwise. */
export function statusNow(): number {
  return DEMO_MODE ? DEMO_START_MS : Date.now();
}

/** "HH:MM:SS" of `ms`; UTC in demo mode so recordings do not depend on the machine's time zone. */
export function clockHms(ms: number): string {
  const d = new Date(ms);
  return DEMO_MODE ? d.toISOString().slice(11, 19) : d.toTimeString().slice(0, 8);
}

export type DialogFlag =
  | { kind: "settings"; section: "appearance" | "fonts" | "keys" }
  | { kind: "import" | "quickConnect" | "editor" | "palette" };

/** Maps the `?dialog=` value to the dialog it opens; `settings` opens Appearance. Unknown values give null. */
export function parseDialogFlag(v: string | null): DialogFlag | null {
  switch (v) {
    case "settings":
    case "appearance":
      return { kind: "settings", section: "appearance" };
    case "fonts":
    case "keys":
      return { kind: "settings", section: v };
    case "import":
      return { kind: "import" };
    case "quick":
    case "quickConnect":
      return { kind: "quickConnect" };
    case "editor":
      return { kind: "editor" };
    case "palette":
      return { kind: "palette" };
    default:
      return null;
  }
}
