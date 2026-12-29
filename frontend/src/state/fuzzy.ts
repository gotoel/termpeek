// Small fuzzy matcher for the command palette: query characters must appear
// in order; contiguous runs, word starts and an early first match score
// higher. Case-insensitive. Returns matched indices for highlighting.

export type FuzzyResult = { score: number; indices: number[] };

const isBoundary = (text: string, i: number) => {
  if (i === 0) return true;
  const prev = text[i - 1]!;
  const cur = text[i]!;
  return /[\s\-_./:@]/.test(prev) || (prev === prev.toLowerCase() && cur !== cur.toLowerCase());
};

export function fuzzyMatch(query: string, text: string): FuzzyResult | null {
  const q = query.trim().toLowerCase();
  if (!q) return { score: 0, indices: [] };
  const t = text.toLowerCase();

  // Exact substring gets a strong bonus and contiguous indices.
  const sub = t.indexOf(q);
  if (sub >= 0) {
    const indices = Array.from({ length: q.length }, (_, k) => sub + k);
    const score = 100 + q.length * 10 - sub + (isBoundary(text, sub) ? 30 : 0) - (t.length - q.length) * 0.1;
    return { score, indices };
  }

  const indices: number[] = [];
  let score = 0;
  let ti = 0;
  let prev = -2;
  for (const ch of q) {
    if (ch === " ") continue;
    let found = -1;
    // Prefer a word-boundary occurrence ahead, else the next occurrence.
    for (let j = ti; j < t.length; j++) {
      if (t[j] === ch && isBoundary(text, j)) {
        found = j;
        break;
      }
    }
    const next = t.indexOf(ch, ti);
    if (next < 0) return null;
    if (found < 0 || (next === prev + 1 && found !== next)) found = next;
    score += 1;
    if (found === prev + 1) score += 5;
    if (isBoundary(text, found)) score += 8;
    score -= Math.min(found - ti, 10) * 0.5;
    indices.push(found);
    prev = found;
    ti = found + 1;
  }
  score -= indices[0]! * 0.2;
  score -= (t.length - indices.length) * 0.05;
  return { score, indices };
}

export function fuzzyFilter<T>(query: string, items: T[], text: (item: T) => string): { item: T; result: FuzzyResult }[] {
  const out: { item: T; result: FuzzyResult }[] = [];
  for (const item of items) {
    const result = fuzzyMatch(query, text(item));
    if (result) out.push({ item, result });
  }
  if (query.trim()) out.sort((a, b) => b.result.score - a.result.score);
  return out;
}
