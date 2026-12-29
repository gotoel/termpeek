// Colour themes are data. Token names are declared in tokens.css; a theme only
// assigns values. Shape (radii, density, tab form) belongs to the layout.
// Every theme must pass tests/theme-contrast.test.ts.

import { TAG_COLORS, type TagColor } from "./tags";

export type UiTokens = {
  bgApp: string; // deepest surface (behind everything, terminal area chrome)
  bgPanel: string; // side panels, cards
  bgRaised: string; // toolbars, menus, dialogs, title bars
  bgWell: string; // inputs, path fields, recessed areas
  bgHover: string;
  bgSelected: string;
  border: string;
  borderStrong: string;
  text: string;
  textMuted: string;
  textDim: string;
  accent: string; // filled accent (buttons, active markers)
  accentText: string; // text on accent
  accentFg: string; // accent used as text/icon on panels
  ok: string;
  warn: string;
  err: string;
  envProd: string;
  envStaging: string;
  envDev: string;
  statusBg: string;
  statusText: string;
  paneHead: string;
  paneHeadText: string;
  paneHeadDim: string;
  focus: string;
  broadcast: string; // fill for the "type in all panes" banner
  broadcastText: string;
  shadow: string; // rgba() allowed
};

export type TerminalColors = {
  background: string;
  foreground: string;
  cursor: string;
  cursorAccent: string;
  selection: string;
  /** black, red, green, yellow, blue, magenta, cyan, white, then the bright eight. */
  ansi: string[];
};

export type Theme = { id: string; name: string; mode: "dark" | "light"; ui: UiTokens; terminal: TerminalColors; /** Stronger folder and session colours than the shared ones. */ tags?: Partial<Record<TagColor, string>> };

const classicDarkTerm: TerminalColors = {
  background: "#151413",
  foreground: "#d9d3c9",
  cursor: "#e8a33d",
  cursorAccent: "#151413",
  selection: "#4a443c",
  ansi: [
    "#8a8378", "#f08a7e", "#9ccc7a", "#e6c46a", "#82b4e8", "#d8a0c0", "#76c9c1", "#d9d3c9",
    "#a39b8f", "#ffa59a", "#b5e08f", "#f2d488", "#a1c8f2", "#e7b9d4", "#97ddd6", "#f4efe7",
  ],
};

const warmLightTerm: TerminalColors = {
  background: "#f4efe7",
  foreground: "#2b2621",
  cursor: "#8a5208",
  cursorAccent: "#f4efe7",
  selection: "#dcd2c2",
  ansi: [
    "#2b2621", "#a8281f", "#3b6a1d", "#765400", "#1d5aa0", "#8e2f74", "#0d6862", "#5a534a",
    "#5f574d", "#b8331f", "#2f5c12", "#6a4b00", "#174d8c", "#7d2664", "#0a5a55", "#433d35",
  ],
};

const editorDarkTerm: TerminalColors = {
  background: "#121419",
  foreground: "#cfd3da",
  cursor: "#d6d9e0",
  cursorAccent: "#121419",
  selection: "#2d3a4f",
  ansi: [
    "#7d8592", "#ff8a80", "#5fd19a", "#e8c46a", "#6cb2ff", "#d49cf5", "#6fd6e6", "#cfd3da",
    "#959dab", "#ffa8a0", "#86e0b4", "#f1d68f", "#93c6ff", "#e0b8f8", "#98e3ee", "#f1f3f6",
  ],
};

const coolLightTerm: TerminalColors = {
  background: "#eceff4",
  foreground: "#1d2129",
  cursor: "#1f5fbf",
  cursorAccent: "#eceff4",
  selection: "#cddcf2",
  ansi: [
    "#1d2129", "#b42318", "#1d6b3a", "#7a5200", "#1a56b0", "#8b2fa8", "#0b6a77", "#4f5765",
    "#5b6472", "#c0281b", "#155c30", "#6b4800", "#154a99", "#7a2696", "#085c67", "#3a414d",
  ],
};

const nativeTerm: TerminalColors = {
  background: "#1b1d21",
  foreground: "#d6d8dc",
  cursor: "#d6d8dc",
  cursorAccent: "#1b1d21",
  selection: "#3a4252",
  ansi: [
    "#868c95", "#ff8f86", "#7fd18b", "#e8c36a", "#7ab8ff", "#d7a4f0", "#6fd3d8", "#d6d8dc",
    "#a1a6ae", "#ffaaa3", "#9fe0a8", "#f0d58e", "#9dcbff", "#e4c0f6", "#97e2e6", "#f4f5f7",
  ],
};

const slateTerm: TerminalColors = {
  background: "#161d26",
  foreground: "#d3dce7",
  cursor: "#7cc4c0",
  cursorAccent: "#161d26",
  selection: "#2e3d50",
  ansi: [
    "#7f8ea1", "#f2897f", "#8fd19e", "#e2c27a", "#7fb6f0", "#c9a2e6", "#7cc4c0", "#d3dce7",
    "#9aa8b9", "#f8a69e", "#ade0b8", "#ecd49c", "#a1caf5", "#dabdf0", "#9fd8d4", "#eef3f8",
  ],
};

const hcTerm: TerminalColors = {
  background: "#000000",
  foreground: "#ffffff",
  cursor: "#ffd400",
  cursorAccent: "#000000",
  selection: "#3a3a00",
  ansi: [
    "#9a9a9a", "#ff6b6b", "#5cff7a", "#ffe14d", "#6bb8ff", "#ff8cff", "#4dffff", "#ffffff",
    "#c0c0c0", "#ff9a9a", "#9dffae", "#fff08a", "#a3d3ff", "#ffb3ff", "#9affff", "#ffffff",
  ],
};

const sageLightTerm: TerminalColors = {
  background: "#eef0ea",
  foreground: "#22281f",
  cursor: "#2f6b4f",
  cursorAccent: "#eef0ea",
  selection: "#d2dacb",
  ansi: [
    "#22281f", "#a3281f", "#2e6a2a", "#6f5200", "#225a96", "#86306e", "#0f6560", "#525a4e",
    "#59614f", "#b3301f", "#25591f", "#614700", "#1b4d84", "#76285f", "#0b5752", "#3c4339",
  ],
};

const graphiteTerm: TerminalColors = {
  background: "#181818",
  foreground: "#dedede",
  cursor: "#5ab0ff",
  cursorAccent: "#181818",
  selection: "#264a6b",
  ansi: [
    "#8a8a8a", "#ff7b72", "#6fd34a", "#f2c14e", "#5ab0ff", "#d08cff", "#35d0c5", "#dedede",
    "#a3a3a3", "#ff9d94", "#95e673", "#ffd87a", "#8cc4ff", "#e0b0ff", "#74e4db", "#ffffff",
  ],
};

export const THEMES: Theme[] = [
  {
    id: "classic-dark",
    name: "Classic Dark",
    mode: "dark",
    ui: {
      bgApp: "#1c1a18",
      bgPanel: "#262321",
      bgRaised: "#33302c",
      bgWell: "#1e1c1a",
      bgHover: "#3d3934",
      bgSelected: "#433d36",
      border: "#3a3632",
      borderStrong: "#55504a",
      text: "#ebe5dc",
      textMuted: "#c2baae",
      textDim: "#b5ad9f",
      accent: "#e8a33d",
      accentText: "#1f1608",
      accentFg: "#eeb055",
      ok: "#8cc56f",
      warn: "#e6c46a",
      err: "#f49a8f",
      envProd: "#f49a8f",
      envStaging: "#e6c46a",
      envDev: "#8fbfe8",
      statusBg: "#33302c",
      statusText: "#ebe5dc",
      paneHead: "#201e1c",
      paneHeadText: "#ebe5dc",
      paneHeadDim: "#b5ad9f",
      focus: "#e8a33d",
      broadcast: "#c0392b",
      broadcastText: "#ffffff",
      shadow: "rgba(0,0,0,0.45)",
    },
    terminal: classicDarkTerm,
  },
  {
    id: "classic-light",
    name: "Classic Light",
    mode: "light",
    ui: {
      bgApp: "#d6cfc4",
      bgPanel: "#e6e0d7",
      bgRaised: "#ddd6cb",
      bgWell: "#f2ede5",
      bgHover: "#d3cbbf",
      bgSelected: "#cbbfae",
      border: "#c6bdb0",
      borderStrong: "#a89e90",
      text: "#25201b",
      textMuted: "#4d463e",
      textDim: "#4f473e",
      accent: "#c57a12",
      accentText: "#1f1608",
      accentFg: "#7f4c05",
      ok: "#285c14",
      warn: "#6e4e00",
      err: "#a32a1e",
      envProd: "#a32a1e",
      envStaging: "#6e4e00",
      envDev: "#194f8e",
      statusBg: "#d0c8bb",
      statusText: "#25201b",
      paneHead: "#e0d9ce",
      paneHeadText: "#25201b",
      paneHeadDim: "#5a5248",
      focus: "#a8650a",
      broadcast: "#b3261e",
      broadcastText: "#ffffff",
      shadow: "rgba(60,45,25,0.18)",
    },
    terminal: warmLightTerm,
  },
  {
    id: "editor-dark",
    name: "Editor Dark",
    mode: "dark",
    ui: {
      bgApp: "#121419",
      bgPanel: "#1c1f26",
      bgRaised: "#15171c",
      bgWell: "#15171d",
      bgHover: "#272b35",
      bgSelected: "#243552",
      border: "#2a2e38",
      borderStrong: "#3a4050",
      text: "#d6d9e0",
      textMuted: "#aab1bd",
      textDim: "#9aa2ae",
      accent: "#4c9dff",
      accentText: "#0b1220",
      accentFg: "#6cb2ff",
      ok: "#5fd19a",
      warn: "#e8c46a",
      err: "#ff8a80",
      envProd: "#ffb3ad",
      envStaging: "#f0d38a",
      envDev: "#a9cdf5",
      statusBg: "#1f5a9e",
      statusText: "#ffffff",
      paneHead: "#16181e",
      paneHeadText: "#d6d9e0",
      paneHeadDim: "#9aa2ae",
      focus: "#4c9dff",
      broadcast: "#c2410c",
      broadcastText: "#ffffff",
      shadow: "rgba(0,0,0,0.5)",
    },
    terminal: editorDarkTerm,
  },
  {
    id: "editor-light",
    name: "Editor Light",
    mode: "light",
    ui: {
      bgApp: "#e8ebf0",
      bgPanel: "#edf0f4",
      bgRaised: "#dde1e8",
      bgWell: "#f6f7f9",
      bgHover: "#d9dee6",
      bgSelected: "#c9daf2",
      border: "#c9ced8",
      borderStrong: "#a9b0bd",
      text: "#1b1f27",
      textMuted: "#434b58",
      textDim: "#525a68",
      accent: "#1f5fbf",
      accentText: "#ffffff",
      accentFg: "#1a52a6",
      ok: "#1d6b3a",
      warn: "#6f4b00",
      err: "#ad2116",
      envProd: "#ad2116",
      envStaging: "#6f4b00",
      envDev: "#1a52a6",
      statusBg: "#1f5a9e",
      statusText: "#ffffff",
      paneHead: "#e3e7ed",
      paneHeadText: "#1b1f27",
      paneHeadDim: "#525a68",
      focus: "#1f5fbf",
      broadcast: "#b42318",
      broadcastText: "#ffffff",
      shadow: "rgba(20,30,50,0.16)",
    },
    terminal: coolLightTerm,
  },
  {
    id: "native-light",
    name: "Native Light",
    mode: "light",
    ui: {
      bgApp: "#e9e9e9",
      bgPanel: "#f7f7f7",
      bgRaised: "#f1f1f1",
      bgWell: "#fbfbfb",
      bgHover: "#e6e6e6",
      bgSelected: "#dde8f7",
      border: "#dcdcdc",
      borderStrong: "#b9b9b9",
      text: "#1b1b1b",
      textMuted: "#4f4f4f",
      textDim: "#5c5c5c",
      accent: "#0a5cc7",
      accentText: "#ffffff",
      accentFg: "#0a56ba",
      ok: "#0c6c37",
      warn: "#7a5000",
      err: "#b3261e",
      envProd: "#b3261e",
      envStaging: "#7a5000",
      envDev: "#0a56ba",
      statusBg: "#e9e9e9",
      statusText: "#1b1b1b",
      paneHead: "#24272c",
      paneHeadText: "#d6d8dc",
      paneHeadDim: "#a1a6ae",
      focus: "#0a5cc7",
      broadcast: "#b3261e",
      broadcastText: "#ffffff",
      shadow: "rgba(0,0,0,0.10)",
    },
    terminal: nativeTerm,
  },
  {
    id: "native-dark",
    name: "Native Dark",
    mode: "dark",
    ui: {
      bgApp: "#1f1f1f",
      bgPanel: "#2b2b2b",
      bgRaised: "#272727",
      bgWell: "#1c1c1c",
      bgHover: "#363636",
      bgSelected: "#3a3f48",
      border: "#3a3a3a",
      borderStrong: "#555555",
      text: "#f3f3f3",
      textMuted: "#c8c8c8",
      textDim: "#ababab",
      accent: "#4cc2ff",
      accentText: "#002a40",
      accentFg: "#6ccfff",
      ok: "#6ccb5f",
      warn: "#f2c661",
      err: "#ff99a4",
      envProd: "#ff99a4",
      envStaging: "#f2c661",
      envDev: "#8fd0ff",
      statusBg: "#1f1f1f",
      statusText: "#f3f3f3",
      paneHead: "#24272c",
      paneHeadText: "#d6d8dc",
      paneHeadDim: "#a1a6ae",
      focus: "#4cc2ff",
      broadcast: "#c42b1c",
      broadcastText: "#ffffff",
      shadow: "rgba(0,0,0,0.4)",
    },
    terminal: nativeTerm,
  },
  {
    id: "slate",
    name: "Slate",
    mode: "dark",
    ui: {
      bgApp: "#141a22",
      bgPanel: "#1b2430",
      bgRaised: "#222d3b",
      bgWell: "#121820",
      bgHover: "#2a3646",
      bgSelected: "#2e4057",
      border: "#2c3848",
      borderStrong: "#41516a",
      text: "#dde5ee",
      textMuted: "#b2bfcd",
      textDim: "#9fadbd",
      accent: "#5fb3ad",
      accentText: "#0b1a19",
      accentFg: "#7cc4c0",
      ok: "#8fd19e",
      warn: "#e2c27a",
      err: "#f6978d",
      envProd: "#f6978d",
      envStaging: "#e2c27a",
      envDev: "#8fc2f3",
      statusBg: "#222d3b",
      statusText: "#dde5ee",
      paneHead: "#19212b",
      paneHeadText: "#dde5ee",
      paneHeadDim: "#9fadbd",
      focus: "#7cc4c0",
      broadcast: "#c0392b",
      broadcastText: "#ffffff",
      shadow: "rgba(0,0,0,0.45)",
    },
    terminal: slateTerm,
  },
  {
    id: "high-contrast",
    name: "High Contrast Dark",
    mode: "dark",
    ui: {
      bgApp: "#000000",
      bgPanel: "#0a0a0a",
      bgRaised: "#141414",
      bgWell: "#000000",
      bgHover: "#262626",
      bgSelected: "#2e2e00",
      border: "#6e6e6e",
      borderStrong: "#a0a0a0",
      text: "#ffffff",
      textMuted: "#e6e6e6",
      textDim: "#cccccc",
      accent: "#ffd400",
      accentText: "#000000",
      accentFg: "#ffd400",
      ok: "#5cff7a",
      warn: "#ffe14d",
      err: "#ff8080",
      envProd: "#ff8080",
      envStaging: "#ffe14d",
      envDev: "#80c8ff",
      statusBg: "#141414",
      statusText: "#ffffff",
      paneHead: "#0f0f0f",
      paneHeadText: "#ffffff",
      paneHeadDim: "#cccccc",
      focus: "#ffd400",
      broadcast: "#d40000",
      broadcastText: "#ffffff",
      shadow: "rgba(0,0,0,0.6)",
    },
    terminal: hcTerm,
  },
  {
    id: "sage-light",
    name: "Sage Light",
    mode: "light",
    ui: {
      bgApp: "#d5dacf",
      bgPanel: "#e3e7de",
      bgRaised: "#dbe0d5",
      bgWell: "#eef1ea",
      bgHover: "#d0d6c8",
      bgSelected: "#c3cfba",
      border: "#c2c9b8",
      borderStrong: "#9aa38f",
      text: "#1f251c",
      textMuted: "#434b3e",
      textDim: "#4f5749",
      accent: "#2f6b4f",
      accentText: "#ffffff",
      accentFg: "#275c43",
      ok: "#2a6324",
      warn: "#664b00",
      err: "#a12a1f",
      envProd: "#a12a1f",
      envStaging: "#664b00",
      envDev: "#1f5390",
      statusBg: "#cbd2c3",
      statusText: "#1f251c",
      paneHead: "#dde2d6",
      paneHeadText: "#1f251c",
      paneHeadDim: "#4f5749",
      focus: "#2f6b4f",
      broadcast: "#a12a1f",
      broadcastText: "#ffffff",
      shadow: "rgba(30,40,25,0.16)",
    },
    terminal: sageLightTerm,
  },
  {
    id: "graphite-dark",
    name: "Graphite Dark",
    mode: "dark",
    ui: {
      bgApp: "#1c1c1c",
      bgPanel: "#252525",
      bgRaised: "#1f1f1f",
      bgWell: "#1a1a1a",
      bgHover: "#323232",
      bgSelected: "#1f3a52",
      border: "#363636",
      borderStrong: "#505050",
      text: "#ececec",
      textMuted: "#bdbdbd",
      textDim: "#a8a8a8",
      accent: "#2f9bff",
      accentText: "#04121f",
      accentFg: "#5ab0ff",
      ok: "#6fd34a",
      warn: "#f2c14e",
      err: "#ff8a80",
      envProd: "#ff9d94",
      envStaging: "#f2c14e",
      envDev: "#8cc4ff",
      statusBg: "#1f1f1f",
      statusText: "#dcdcdc",
      paneHead: "#212121",
      paneHeadText: "#ececec",
      paneHeadDim: "#a8a8a8",
      focus: "#2f9bff",
      broadcast: "#c0392b",
      broadcastText: "#ffffff",
      shadow: "rgba(0,0,0,0.5)",
    },
    tags: {
      red: "#ff5f57",
      orange: "#ff9f1c",
      yellow: "#ffd23f",
      green: "#7ed62f",
      teal: "#1fd1a5",
      cyan: "#2cc5f0",
      blue: "#4a9dff",
      purple: "#a585ff",
      pink: "#ff74b1",
    },
    terminal: graphiteTerm,
  },
  {
    id: "graphite-light",
    name: "Graphite Light",
    mode: "light",
    ui: {
      bgApp: "#d9dbde",
      bgPanel: "#f0f1f3",
      bgRaised: "#e4e6e9",
      bgWell: "#fbfbfc",
      bgHover: "#dcdfe3",
      bgSelected: "#cbe0f7",
      border: "#cdd0d5",
      borderStrong: "#a9adb4",
      text: "#1c1e21",
      textMuted: "#43474d",
      textDim: "#4c5157",
      accent: "#0b62c4",
      accentText: "#ffffff",
      accentFg: "#0a56ad",
      ok: "#1f641b",
      warn: "#694f00",
      err: "#a82a20",
      envProd: "#a82a20",
      envStaging: "#694f00",
      envDev: "#0a56ad",
      statusBg: "#e4e6e9",
      statusText: "#1c1e21",
      paneHead: "#e4e6e9",
      paneHeadText: "#1c1e21",
      paneHeadDim: "#4c5157",
      focus: "#0b62c4",
      broadcast: "#b3261e",
      broadcastText: "#ffffff",
      shadow: "rgba(20,24,30,0.18)",
    },
    terminal: coolLightTerm,
  },
];

export const tagHex = (t: Theme, c: TagColor): string => t.tags?.[c] ?? TAG_COLORS[c][t.mode];

export function themeById(id: string | null | undefined): Theme | undefined {
  return THEMES.find((t) => t.id === id);
}

/** Resolves "auto" and unknown ids to a concrete theme. */
export function resolveTheme(themeId: string, autoDark: string, autoLight: string, prefersDark: boolean): Theme {
  const id = themeId === "auto" ? (prefersDark ? autoDark : autoLight) : themeId;
  return themeById(id) ?? themeById(prefersDark ? "classic-dark" : "classic-light")!;
}
