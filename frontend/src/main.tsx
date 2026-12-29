import "@fontsource/inter/400.css";
import "@fontsource/inter/500.css";
import "@fontsource/inter/600.css";
import "@fontsource/jetbrains-mono/400.css";
import "@fontsource/jetbrains-mono/700.css";
import "@fontsource/cascadia-code/400.css";
import "@fontsource/cascadia-code/700.css";
import "@fontsource/atkinson-hyperlegible-mono/400.css";
import "@fontsource/atkinson-hyperlegible-mono/700.css";
import "@xterm/xterm/css/xterm.css";
import "./theme/tokens.css";
import "./styles/base.css";
import "./styles/panels.css";
import "./styles/settings.css";

import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import { runDemoFromUrl } from "./demo";
import { configure, currentBackend, init, openExternal, requestPaste } from "./state/actions";
import { watchServerStats } from "./state/serverStats";
import { useApp } from "./state/store";
import { subscribeAgents } from "./state/agents";
import { subscribeOpenRequests } from "./state/openRequests";
import { restoreTabs, watchTabs } from "./state/tabRestore";
import { createRegistry, setRegistry } from "./terminal/registry";
import { resolveAppearance, terminalPrefs } from "./theme/apply";
import { applyFonts } from "./theme/fonts";
import { handleKey } from "./keys/dispatch";

async function boot() {
  // Make sure the terminal font is ready before xterm measures cells.
  await Promise.race([
    Promise.all([document.fonts.load('13px "JetBrains Mono"'), document.fonts.load('700 13px "JetBrains Mono"'), document.fonts.load('13px "Inter"')]),
    new Promise((r) => setTimeout(r, 1500)),
  ]).catch(() => undefined);

  const s = useApp.getState();
  const reg = createRegistry(
    { openLink: openExternal, requestPaste, handleKey: (_leafId, ev) => handleKey(ev, "terminal") },
    terminalPrefs(s.settings, resolveAppearance(s.settings, s.prefersDark)),
  );
  applyFonts(document.documentElement, s.settings.fonts, s.settings.layout);
  setRegistry(reg);
  configure({ terminalHost: reg });
  // Exposed for the layout-switch check in the mock (count of terminals ever created).
  // Only outside Tauri (the mock backend). backendKind is still its initial "mock" here, so it cannot decide.
  if (!("__TAURI_INTERNALS__" in window)) {
    (window as unknown as { __termpeekDebug: unknown }).__termpeekDebug = {
      terminalsCreated: () => reg.createdCount(),
      buffer: (leafId: string) => reg.debugBuffer(leafId),
      state: () => useApp.getState(),
      mock: currentBackend(),
    };
  }

  createRoot(document.getElementById("root")!).render(
    <StrictMode>
      <App />
    </StrictMode>,
  );
  await init();
  await restoreTabs();
  watchTabs();
  watchServerStats();
  await subscribeAgents();
  await subscribeOpenRequests();
  await runDemoFromUrl();
}

void boot();
