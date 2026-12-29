import type { Platform } from "./chord";

// The platform decides how "Mod" resolves and how chords are displayed.
// In the browser mock, ?platform=mac previews the macOS spelling.

function detect(): Platform {
  if (typeof navigator === "undefined") return "other";
  if (typeof window !== "undefined" && !("__TAURI_INTERNALS__" in window)) {
    const q = new URLSearchParams(window.location.search).get("platform");
    if (q === "mac" || q === "other") return q;
  }
  const nav = navigator as Navigator & { userAgentData?: { platform?: string } };
  const p = nav.userAgentData?.platform ?? navigator.platform ?? navigator.userAgent;
  return /mac|iphone|ipad/i.test(p) ? "mac" : "other";
}

export const PLATFORM: Platform = detect();
