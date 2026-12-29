import type { Terminal } from "@xterm/xterm";
import { WebglAddon } from "@xterm/addon-webgl";

/**
 * WebKitGTK (the Linux Tauri webview) makes @xterm/addon-webgl throw
 * "Attempted to assign to readonly property", so it keeps xterm's DOM renderer.
 * Chrome/Chromium/Edge UAs also contain "AppleWebKit", hence the exclusions.
 */
export function isWebKitGtk(ua: string): boolean {
  return /AppleWebKit/i.test(ua) && /Linux|X11/i.test(ua) && !/Chrome|Chromium|CriOS|Edg\//i.test(ua) && !/Android/i.test(ua);
}

export function shouldUseWebgl(ua: string): boolean {
  return !isWebKitGtk(ua);
}

/** Loads the WebGL renderer when safe; any failure leaves the DOM renderer. Returns whether WebGL is active. */
export function enableWebgl(term: Terminal, ua: string = typeof navigator === "undefined" ? "" : navigator.userAgent): boolean {
  if (!shouldUseWebgl(ua)) return false;
  let webgl: WebglAddon | null = null;
  try {
    webgl = new WebglAddon();
    const w = webgl;
    w.onContextLoss(() => {
      try {
        w.dispose();
      } catch {
        // already gone; the DOM renderer takes over
      }
    });
    term.loadAddon(w);
    return true;
  } catch {
    try {
      webgl?.dispose();
    } catch {
      // ignore
    }
    return false;
  }
}
