/**
 * A light look at a loop's stop condition as the person types it: whether it cannot be read
 * (an open quote or bracket, a single `=`, a sign without a value on one side, a stray character).
 * The daemon's parser stays the judge (`invalid_expression` on save); this only answers sooner.
 */
type Piece = 'value' | 'word' | 'binary' | 'not' | 'open' | 'close' | 'dot' | 'comma';

const BINARY_WORDS: ReadonlySet<string> = new Set(['and', 'or', 'in', 'contains']);
const VALUE_WORDS: ReadonlySet<string> = new Set(['true', 'false', 'null']);

function pieces(raw: string): Piece[] | null {
  const chars = Array.from(raw);
  const out: Piece[] = [];
  const stack: string[] = [];
  let i = 0;
  while (i < chars.length) {
    const c = chars[i] ?? '';
    const next = chars[i + 1];
    if (/\s/.test(c)) { i += 1; continue; }
    if (c === '(' || c === '[') { stack.push(c === '(' ? ')' : ']'); out.push('open'); i += 1; continue; }
    if (c === ')' || c === ']') { if (stack.pop() !== c) return null; out.push('close'); i += 1; continue; }
    if (c === '.') { out.push('dot'); i += 1; continue; }
    if (c === ',') { out.push('comma'); i += 1; continue; }
    if (c === '=' || c === '&' || c === '|') {
      if (next !== c) return null;
      out.push('binary'); i += 2; continue;
    }
    if (c === '!' || c === '<' || c === '>') {
      if (next === '=') { out.push('binary'); i += 2; continue; }
      out.push(c === '!' ? 'not' : 'binary'); i += 1; continue;
    }
    if (c === '"' || c === '\'') {
      i += 1;
      while (i < chars.length && chars[i] !== c) i += chars[i] === '\\' ? 2 : 1;
      if (i >= chars.length) return null;
      out.push('value'); i += 1; continue;
    }
    if (/[0-9]/.test(c) || (c === '-' && next !== undefined && /[0-9]/.test(next))) {
      i += 1;
      while (i < chars.length && /[0-9.eE]/.test(chars[i] ?? '')) i += 1;
      out.push('value'); continue;
    }
    if (/[A-Za-z_]/.test(c)) {
      const start = i;
      while (i < chars.length && /[A-Za-z0-9_-]/.test(chars[i] ?? '')) i += 1;
      const word = chars.slice(start, i).join('');
      out.push(BINARY_WORDS.has(word) ? 'binary' : word === 'not' ? 'not' : VALUE_WORDS.has(word) ? 'value' : 'word');
      continue;
    }
    return null;
  }
  return stack.length === 0 ? out : null;
}

/** True when `raw` (not empty) cannot be read as a condition; an empty text is no condition. */
export function loopConditionLooksBroken(raw: string): boolean {
  if (raw.trim().length === 0) return false;
  const list = pieces(raw);
  if (list === null) return true;
  // What may follow each piece: a value needs a sign before the next value.
  const startsValue = (p: Piece | undefined): boolean => p === 'value' || p === 'word' || p === 'not' || p === 'open';
  let before: Piece | undefined;
  for (const p of list) {
    const ok = before === undefined || before === 'binary' || before === 'not' || before === 'comma'
      ? startsValue(p)
      : before === 'open'
        ? startsValue(p) || p === 'close'
        : before === 'dot'
          ? p === 'word'
          : p === 'binary' || p === 'close' || p === 'comma' || p === 'dot' || p === 'open';
    if (!ok) return true;
    before = p;
  }
  return before !== 'value' && before !== 'word' && before !== 'close';
}
