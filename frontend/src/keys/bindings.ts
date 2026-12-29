import { normalizeChord, resolveMod, type Platform } from "./chord";

// Pure keymap logic: defaults + user overrides (settings.keybindings) ->
// effective chords per command. No React, no store.

export type Overrides = Record<string, string | null>;

/** The part of a command the keymap needs. */
export type BindingDef = {
  id: string;
  /** Default chords; "Mod" = Cmd on macOS, Ctrl elsewhere. The first one is shown in hints. */
  defaults?: string[];
  /** Replaces `defaults` on macOS when the platform convention differs. */
  macDefaults?: string[];
};

export function defaultChords(def: BindingDef, platform: Platform): string[] {
  const src = platform === "mac" && def.macDefaults ? def.macDefaults : (def.defaults ?? []);
  return src.map((c) => normalizeChord(resolveMod(c, platform))).filter((c): c is string => !!c);
}

/** Effective chords: an override replaces all defaults; null means unbound. */
export function effectiveChords(def: BindingDef, overrides: Overrides, platform: Platform): string[] {
  if (Object.prototype.hasOwnProperty.call(overrides, def.id)) {
    const o = overrides[def.id];
    if (o === null || o === undefined) return [];
    const n = normalizeChord(o);
    return n ? [n] : defaultChords(def, platform);
  }
  return defaultChords(def, platform);
}

export function isOverridden(def: BindingDef, overrides: Overrides): boolean {
  return Object.prototype.hasOwnProperty.call(overrides, def.id);
}

/** chord -> command id. On a clash the first command in `defs` order wins. */
export function buildKeymap(defs: BindingDef[], overrides: Overrides, platform: Platform): Map<string, string> {
  const map = new Map<string, string>();
  for (const d of defs) for (const c of effectiveChords(d, overrides, platform)) if (!map.has(c)) map.set(c, d.id);
  return map;
}

/** The id of another command already using `chord`, if any. */
export function findConflict(defs: BindingDef[], overrides: Overrides, platform: Platform, chord: string, exceptId: string): string | undefined {
  const n = normalizeChord(chord);
  if (!n) return undefined;
  return defs.find((d) => d.id !== exceptId && effectiveChords(d, overrides, platform).includes(n))?.id;
}

/**
 * Returns new overrides with `id` bound to `chord` (null = unbound). Only
 * differences from the defaults are kept, as docs/ipc.md requires.
 */
export function withBinding(defs: BindingDef[], overrides: Overrides, platform: Platform, id: string, chord: string | null): Overrides {
  const def = defs.find((d) => d.id === id);
  if (!def) return overrides;
  const n = chord === null ? null : normalizeChord(chord);
  if (chord !== null && !n) return overrides;
  const dflt = defaultChords(def, platform);
  const next = { ...overrides };
  const same = n === null ? dflt.length === 0 : dflt.length === 1 && dflt[0] === n;
  if (same) delete next[id];
  else next[id] = n;
  return next;
}

/** Binds `chord` to `id` and removes it from whichever command had it. */
export function withBindingReplacing(defs: BindingDef[], overrides: Overrides, platform: Platform, id: string, chord: string): Overrides {
  const n = normalizeChord(chord);
  if (!n) return overrides;
  let next = overrides;
  for (const d of defs) {
    if (d.id === id) continue;
    const chords = effectiveChords(d, next, platform);
    if (!chords.includes(n)) continue;
    const rest = chords.filter((c) => c !== n);
    next = withBinding(defs, next, platform, d.id, rest[0] ?? null);
  }
  return withBinding(defs, next, platform, id, n);
}

export function withReset(overrides: Overrides, id: string): Overrides {
  const next = { ...overrides };
  delete next[id];
  return next;
}
