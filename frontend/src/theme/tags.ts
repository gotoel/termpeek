import type { IconName } from "../ui/Icon";

// Colours and icons for folders and sessions. Stored by name, so a theme change
// re-colours them. Each colour has a value for dark and for light themes; both
// must stay visible on every surface (tests/tags.test.ts).

export const TAG_COLORS = {
  red: { label: "Red", dark: "#ef7a6d", light: "#c0392b" },
  orange: { label: "Orange", dark: "#f0964a", light: "#994a05" },
  yellow: { label: "Yellow", dark: "#e0bd4f", light: "#745900" },
  green: { label: "Green", dark: "#7cc36a", light: "#296c21" },
  teal: { label: "Teal", dark: "#4fc0a8", light: "#0b6858" },
  cyan: { label: "Cyan", dark: "#58bfe0", light: "#08647f" },
  blue: { label: "Blue", dark: "#6ea8ef", light: "#2263b8" },
  purple: { label: "Purple", dark: "#b594ee", light: "#6f45b5" },
  pink: { label: "Pink", dark: "#ea8bb6", light: "#b23571" },
  grey: { label: "Grey", dark: "#a7a7ad", light: "#66666c" },
} as const;

export type TagColor = keyof typeof TAG_COLORS;
export const TAG_COLOR_NAMES = Object.keys(TAG_COLORS) as TagColor[];

export const TAG_ICONS = {
  folder: "Folder",
  terminal: "Terminal",
  server: "Server",
  monitor: "Monitor",
  star: "Star",
  cube: "Virtual machines",
  containers: "Containers",
  drive: "Storage",
  database: "Database",
  cloud: "Cloud",
  globe: "Website",
  hop: "Jump host",
  router: "Network",
  shield: "Security",
  gamepad: "Games",
  leaf: "Leaf",
  bird: "Bird",
  car: "Car",
  home: "Home",
  flask: "Lab",
  camera: "Camera",
  cpu: "Board",
} as const satisfies Partial<Record<IconName, string>>;

export type TagIcon = keyof typeof TAG_ICONS;
export const TAG_ICON_NAMES = Object.keys(TAG_ICONS) as TagIcon[];

/** Names come from files that another version may have written: unknown ones count as not set. */
export const tagIcon = (n: string | undefined): TagIcon | undefined => (n && Object.hasOwn(TAG_ICONS, n) ? (n as TagIcon) : undefined);
export const tagColor = (n: string | undefined): TagColor | undefined => (n && Object.hasOwn(TAG_COLORS, n) ? (n as TagColor) : undefined);
export const tagVar = (c: TagColor | undefined): string | undefined => (c ? `var(--tag-${c})` : undefined);

type Styles = Record<string, { icon?: string; color?: string }>;

/** A folder's colour, or the nearest coloured folder above it. */
export function inheritedColor(folder: string, styles: Styles): TagColor | undefined {
  for (let p = folder; p; p = p.slice(0, Math.max(0, p.lastIndexOf("/")))) {
    const c = tagColor(styles[p]?.color);
    if (c) return c;
  }
  return undefined;
}

/** Styles after folder `from` became `to`, subfolders included. */
export function moveStyles(styles: Styles, from: string, to: string): Styles {
  return Object.fromEntries(Object.entries(styles).map(([p, v]) => [p === from ? to : p.startsWith(`${from}/`) ? to + p.slice(from.length) : p, v]));
}
