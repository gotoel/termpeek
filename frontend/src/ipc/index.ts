import type { Backend } from "./backend";
import { createMockBackend } from "./mock";
import { tauriBackend } from "./tauri";
import { DEMO_MODE } from "../demoMode";

export type { Backend, ConnEventHandler, PaneDataHandler } from "./backend";
export * from "./types";

function isTauri(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

/** The backend for this run: real inside Tauri, an in-memory fake in a plain browser. */
export const backend: Backend = isTauri()
  ? tauriBackend
  : createMockBackend({ demo: DEMO_MODE });
