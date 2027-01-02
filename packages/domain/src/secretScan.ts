import {
  BUNDLED_SECRET_PATTERNS,
  type SecretKeyShapePattern,
  type SecretLineMarkerPattern,
  type SecretPatternCharset,
} from './generatedSecretPatterns';

const MIN_VARIABLE_VALUE_LEN = 16;

function isKeyCode(c: number): boolean {
  return (c >= 65 && c <= 90) || (c >= 97 && c <= 122) || (c >= 48 && c <= 57) || c === 95 || c === 45;
}

function isValueCode(c: number): boolean {
  return isKeyCode(c) || c === 47 || c === 43 || c === 61;
}

function matchesSecretCharset(c: number, charset: SecretPatternCharset): boolean {
  switch (charset) {
    case 'key':
      return isKeyCode(c);
    case 'upper_alnum':
      return (c >= 65 && c <= 90) || (c >= 48 && c <= 57);
    default: {
      const unreachable: never = charset;
      return unreachable;
    }
  }
}

function hasOddBackslashesBefore(text: string, idx: number): boolean {
  let cursor = idx;
  while (cursor > 0 && text.charCodeAt(cursor - 1) === 92) cursor -= 1;
  return (idx - cursor) % 2 === 1;
}

function isWordStart(text: string, idx: number): boolean {
  if (idx === 0) return true;
  const prev = text.charCodeAt(idx - 1);
  return !isKeyCode(prev) || ((prev === 110 || prev === 114 || prev === 116) && hasOddBackslashesBefore(text, idx - 1));
}

function skipHSpace(text: string, pos: number): number {
  let i = pos;
  while (i < text.length && (text.charCodeAt(i) === 32 || text.charCodeAt(i) === 9)) i += 1;
  return i;
}

function consumeOptionalQuote(text: string, pos: number): number {
  if (text.startsWith('\\"', pos)) return pos + 2;
  const c = pos < text.length ? text.charCodeAt(pos) : -1;
  return c === 34 || c === 39 ? pos + 1 : pos;
}

function consumeLineBreak(text: string, pos: number): number | null {
  if (text.startsWith('\r\n', pos)) return pos + 2;
  const c = pos < text.length ? text.charCodeAt(pos) : -1;
  if (c === 10 || c === 13) return pos + 1;
  if (text.startsWith('\\r\\n', pos)) return pos + 4;
  if (text.startsWith('\\n', pos) || text.startsWith('\\r', pos)) return pos + 2;
  return null;
}

function isSecretValueRun(text: string, start: number): boolean {
  let len = 0;
  let hasDigit = false;
  while (start + len < text.length) {
    const c = text.charCodeAt(start + len);
    if (!isValueCode(c)) break;
    len += 1;
    if (c >= 48 && c <= 57) hasDigit = true;
  }
  return len >= MIN_VARIABLE_VALUE_LEN && hasDigit;
}

function hasSecretValueAt(text: string, start: number): boolean {
  const pos = skipHSpace(text, consumeOptionalQuote(text, skipHSpace(text, start)));
  if (isSecretValueRun(text, pos)) return true;
  const nextLine = consumeLineBreak(text, pos);
  if (nextLine === null) return false;
  const next = skipHSpace(text, consumeOptionalQuote(text, skipHSpace(text, nextLine)));
  return isSecretValueRun(text, next);
}

function consumeMatchingKeyCloseQuote(text: string, start: number, end: number): number {
  if (start >= 2 && text.charCodeAt(start - 1) === 34 && hasOddBackslashesBefore(text, start - 1) && text.startsWith('\\"', end)) {
    return end + 2;
  }
  if (start >= 1 && end < text.length) {
    const prev = text.charCodeAt(start - 1);
    if ((prev === 34 || prev === 39) && text.charCodeAt(end) === prev) return end + 1;
  }
  return end;
}

function matchesKeyShape(text: string, shape: SecretKeyShapePattern): boolean {
  let offset = 0;
  while (offset < text.length) {
    const start = text.indexOf(shape.prefix, offset);
    if (start === -1) return false;
    offset = start + 1;
    if (!isWordStart(text, start)) continue;
    let len = 0;
    let hasDigit = false;
    for (let i = start + shape.prefix.length; i < text.length; i += 1) {
      const c = text.charCodeAt(i);
      if (!matchesSecretCharset(c, shape.charset)) break;
      len += 1;
      if (c >= 48 && c <= 57) hasDigit = true;
    }
    if (len >= shape.min_length && (shape.requires_digit !== true || hasDigit)) return true;
  }
  return false;
}

function matchesLineMarker(text: string, marker: SecretLineMarkerPattern): boolean {
  let lineStart = 0;
  while (lineStart <= text.length) {
    let lineEnd = lineStart;
    let step = 1;
    while (lineEnd < text.length) {
      const c = text.charCodeAt(lineEnd);
      if (c === 10 || c === 13) break;
      if (c === 92 && lineEnd + 1 < text.length) {
        const next = text.charCodeAt(lineEnd + 1);
        if (next === 110 || next === 114) {
          step = 2;
          break;
        }
      }
      lineEnd += 1;
    }
    const line = text.slice(lineStart, lineEnd);
    const idx = line.indexOf(marker.starts);
    if (idx !== -1 && line.indexOf(marker.ends, idx + marker.starts.length) !== -1) return true;
    lineStart = lineEnd + step;
  }
  return false;
}

function hasAssignedVariable(text: string, name: string): boolean {
  let offset = 0;
  while (offset < text.length) {
    const start = text.indexOf(name, offset);
    if (start === -1) return false;
    const end = start + name.length;
    offset = end;
    if (!isWordStart(text, start)) continue;
    const sepPos = skipHSpace(text, consumeMatchingKeyCloseQuote(text, start, end));
    const sep = sepPos < text.length ? text.charCodeAt(sepPos) : -1;
    if ((sep === 61 || sep === 58) && hasSecretValueAt(text, sepPos + 1)) return true;
  }
  return false;
}

const MIN_BEARER_TOKEN_LEN = 12;

function isAlnumCode(c: number): boolean {
  return (c >= 65 && c <= 90) || (c >= 97 && c <= 122) || (c >= 48 && c <= 57);
}

function isBearerCode(c: number): boolean {
  // Letters, digits and `. _ ~ + - /`.
  return isAlnumCode(c) || c === 46 || c === 95 || c === 126 || c === 43 || c === 45 || c === 47;
}

/**
 * Whether `text` holds a token after `Bearer`, as the daemon's scan and mask read it
 * (`crates/flow-engine/src/flow_portability.rs` `has_bearer_token`): at least 12 token
 * characters that look like a token, not English: a digit, one of `-._~+/` with a letter or
 * digit after it, or an `=` right after the word. "Add Bearer authentication" is no token.
 */
export function hasBearerToken(text: string): boolean {
  let offset = 0;
  for (;;) {
    const start = text.indexOf('Bearer', offset);
    if (start === -1) return false;
    const after = start + 'Bearer'.length;
    offset = after;
    if (!isWordStart(text, start)) continue;
    const tokenStart = skipHSpace(text, after);
    if (tokenStart === after) continue;
    let end = tokenStart;
    let sign = false;
    while (end < text.length && isBearerCode(text.charCodeAt(end))) {
      const c = text.charCodeAt(end);
      if (c >= 48 && c <= 57) sign = true;
      if (end > tokenStart && !isAlnumCode(text.charCodeAt(end - 1)) && isAlnumCode(c)) sign = true;
      end += 1;
    }
    if (end - tokenStart >= MIN_BEARER_TOKEN_LEN && (sign || text.charCodeAt(end) === 61)) return true;
  }
}

export function findSecretPatternMatches(rawText: string): readonly string[] {
  const hits: string[] = [];
  for (const shape of BUNDLED_SECRET_PATTERNS.key_shapes) {
    if (matchesKeyShape(rawText, shape) && !hits.includes(shape.id)) hits.push(shape.id);
  }
  for (const marker of BUNDLED_SECRET_PATTERNS.line_markers) {
    if (matchesLineMarker(rawText, marker) && !hits.includes(marker.id)) hits.push(marker.id);
  }
  for (const name of BUNDLED_SECRET_PATTERNS.key_variables) {
    if (hasAssignedVariable(rawText, name) && !hits.includes(name)) hits.push(name);
  }
  return hits;
}
