import type { CodeLanguage } from '@prometheon/contracts';

export type HighlightTokenKind = 'plain' | 'keyword' | 'string' | 'comment' | 'number' | 'variable';

export interface HighlightToken {
  readonly kind: HighlightTokenKind;
  readonly text: string;
}

/**
 * What the highlighter reads: a code node's languages, plus the languages of the files a diff
 * usually shows. Kept here: `CodeLanguage` is a wire type and stays what a code node can run.
 */
export type HighlightLanguage = CodeLanguage | 'TypeScript' | 'Rust' | 'Go' | 'Css' | 'Html' | 'Json';

const PYTHON_KEYWORDS: ReadonlySet<string> = new Set([
  'False', 'None', 'True', 'and', 'as', 'assert', 'async', 'await', 'break', 'class',
  'continue', 'def', 'del', 'elif', 'else', 'except', 'finally', 'for', 'from', 'global',
  'if', 'import', 'in', 'is', 'lambda', 'nonlocal', 'not', 'or', 'pass', 'raise', 'return',
  'try', 'while', 'with', 'yield', 'print',
]);

const SHELL_KEYWORDS: ReadonlySet<string> = new Set([
  'case', 'do', 'done', 'elif', 'else', 'esac', 'exit', 'export', 'fi', 'for', 'function',
  'if', 'in', 'local', 'readonly', 'return', 'set', 'then', 'until', 'while', 'echo',
  'printf', 'true', 'false',
]);

const TYPESCRIPT_KEYWORDS: ReadonlySet<string> = new Set([
  'abstract', 'any', 'as', 'async', 'await', 'bigint', 'boolean', 'break', 'case', 'catch', 'class',
  'const', 'constructor', 'continue', 'debugger', 'declare', 'default', 'delete', 'do', 'else', 'enum',
  'export', 'extends', 'false', 'finally', 'for', 'from', 'function', 'get', 'if', 'implements', 'import',
  'in', 'infer', 'instanceof', 'interface', 'is', 'keyof', 'let', 'namespace', 'never', 'new', 'null',
  'number', 'object', 'of', 'private', 'protected', 'public', 'readonly', 'return', 'satisfies', 'set',
  'static', 'string', 'super', 'switch', 'symbol', 'this', 'throw', 'true', 'try', 'type', 'typeof',
  'undefined', 'unknown', 'var', 'void', 'while', 'with', 'yield',
]);

const RUST_KEYWORDS: ReadonlySet<string> = new Set([
  'as', 'async', 'await', 'break', 'const', 'continue', 'crate', 'dyn', 'else', 'enum', 'extern',
  'false', 'fn', 'for', 'if', 'impl', 'in', 'let', 'loop', 'match', 'mod', 'move', 'mut', 'pub', 'ref',
  'return', 'self', 'Self', 'static', 'struct', 'super', 'trait', 'true', 'type', 'unsafe', 'use',
  'where', 'while', 'yield',
]);

const GO_KEYWORDS: ReadonlySet<string> = new Set([
  'break', 'case', 'chan', 'const', 'continue', 'default', 'defer', 'else', 'fallthrough', 'false',
  'for', 'func', 'go', 'goto', 'if', 'import', 'interface', 'iota', 'map', 'nil', 'package', 'range',
  'return', 'select', 'struct', 'switch', 'true', 'type', 'var',
]);

const JSON_KEYWORDS: ReadonlySet<string> = new Set(['true', 'false', 'null']);

const EXTENSION_LANGUAGES: ReadonlyMap<string, HighlightLanguage> = new Map<string, HighlightLanguage>([
  ['py', 'Python'], ['sh', 'Shell'], ['bash', 'Shell'], ['zsh', 'Shell'],
  ['ts', 'TypeScript'], ['tsx', 'TypeScript'], ['mts', 'TypeScript'], ['cts', 'TypeScript'],
  ['js', 'TypeScript'], ['jsx', 'TypeScript'], ['mjs', 'TypeScript'], ['cjs', 'TypeScript'],
  ['rs', 'Rust'], ['go', 'Go'],
  ['css', 'Css'], ['scss', 'Css'], ['less', 'Css'],
  ['html', 'Html'], ['htm', 'Html'], ['xml', 'Html'], ['svg', 'Html'],
  ['json', 'Json'], ['jsonc', 'Json'], ['json5', 'Json'],
]);

/** A line longer than this (a minified file) is shown plain: nobody reads it token by token. */
const MAX_HIGHLIGHTED_CHARS = 10_000;

/** The language of a file by its extension; `null` when the highlighter does not know it. */
export function highlightLanguageOfPath(path: string): HighlightLanguage | null {
  const name = path.slice(path.lastIndexOf('/') + 1);
  const dot = name.lastIndexOf('.');
  return dot < 0 ? null : EXTENSION_LANGUAGES.get(name.slice(dot + 1).toLowerCase()) ?? null;
}

export function getHighlightTokenClassName(kind: HighlightTokenKind): string {
  switch (kind) {
    case 'comment': return 'italic text-muted-foreground';
    case 'string': return 'text-status-success';
    case 'keyword': return 'font-medium text-status-accent';
    case 'number': return 'text-status-warning';
    case 'variable': return 'text-status-running';
    case 'plain': return 'text-foreground';
    default: return kind satisfies never;
  }
}

function pushToken(tokens: HighlightToken[], kind: HighlightTokenKind, text: string): void {
  if (text.length === 0) return;
  const last = tokens[tokens.length - 1];
  if (last !== undefined && last.kind === 'plain' && kind === 'plain') {
    tokens[tokens.length - 1] = { kind: 'plain', text: last.text + text };
    return;
  }
  tokens.push({ kind, text });
}

function scanQuoted(line: string, start: number, quote: string): number {
  let idx = start + 1;
  while (idx < line.length) {
    if (line[idx] === '\\') { idx += 2; continue; }
    if (line[idx] === quote) return idx + 1;
    idx += 1;
  }
  return line.length;
}

export function tokenizeCodeLine(line: string, language: CodeLanguage): readonly HighlightToken[] {
  const tokens: HighlightToken[] = [];
  const keywords = language === 'Python' ? PYTHON_KEYWORDS : SHELL_KEYWORDS;
  let i = 0;
  while (i < line.length) {
    const ch = line[i] ?? '';
    if (ch === '#') { pushToken(tokens, 'comment', line.slice(i)); break; }
    if (ch === '"' || ch === "'") {
      const end = scanQuoted(line, i, ch);
      pushToken(tokens, 'string', line.slice(i, end));
      i = end; continue;
    }
    if (language === 'Shell' && ch === '$') {
      const m = /^\$(?:\{[A-Za-z_][A-Za-z0-9_]*\}|[A-Za-z_][A-Za-z0-9_]*|[0-9@#?*!$])/.exec(line.slice(i));
      if (m !== null) { pushToken(tokens, 'variable', m[0]); i += m[0].length; continue; }
    }
    if (/[0-9]/.test(ch) && (i === 0 || !/[A-Za-z0-9_]/.test(line[i - 1] ?? ''))) {
      const m = /^\d+(?:\.\d+)?/.exec(line.slice(i));
      if (m !== null) { pushToken(tokens, 'number', m[0]); i += m[0].length; continue; }
    }
    if (/[A-Za-z_]/.test(ch)) {
      const m = /^[A-Za-z_][A-Za-z0-9_]*/.exec(line.slice(i));
      if (m !== null) { pushToken(tokens, keywords.has(m[0]) ? 'keyword' : 'plain', m[0]); i += m[0].length; continue; }
    }
    pushToken(tokens, 'plain', ch);
    i += 1;
  }
  return tokens;
}

export function tokenizeCode(script: string, language: CodeLanguage): readonly (readonly HighlightToken[])[] {
  return script.split(/\r?\n/).map((line) => tokenizeCodeLine(line, language));
}

// ─── The languages of a diff: one line at a time, best effort across lines ──────────────────

/** The text `re` (sticky) matches at `at`, or `null`. */
function matchAt(re: RegExp, line: string, at: number): string | null {
  re.lastIndex = at;
  const m = re.exec(line);
  return m === null ? null : m[0];
}

const WORD_CHAR = /[\w$]/;
const C_IDENT = /[A-Za-z_$][\w$]*/y;
const C_NUMBER = /(?:0[xX][\da-fA-F_]+|0[bB][01_]+|0[oO][0-7_]+|\d[\d_]*(?:\.\d[\d_]*)?(?:[eE][+-]?\d+)?)(?:[A-Za-z_]\w*)?/y;
/** A line inside a block comment: a star after the indent, then a space, a slash or nothing. */
const COMMENT_CONTINUATION = /^\s*\*(?:\s|\/|$)/;
const RUST_CHAR = /'(?:\\(?:x[\da-fA-F]{2}|u\{[\da-fA-F]{1,6}\}|.)|[^\\'])'/y;
const RUST_LIFETIME = /'[A-Za-z_]\w*/y;
const RUST_RAW_STRING_START = /b?r(#*)"/y;
const SPACES_THEN_COLON = /\s*:/y;

/** Where a block comment searched from `start` ends: after its closing star and slash, else at the end of the line. */
function blockCommentEnd(line: string, start: number): number {
  const close = line.indexOf('*/', start);
  return close < 0 ? line.length : close + 2;
}

/** A line that starts inside a block comment is a comment up to the comment's end. */
function leadingCommentEnd(line: string): number {
  return COMMENT_CONTINUATION.test(line) ? blockCommentEnd(line, line.indexOf('*')) : 0;
}

interface CFamily {
  readonly keywords: ReadonlySet<string>;
  /** `'` opens a character or a lifetime, `name!` is a macro, `r"…"` a raw string (Rust). */
  readonly rust: boolean;
}

const TYPESCRIPT: CFamily = { keywords: TYPESCRIPT_KEYWORDS, rust: false };
const RUST: CFamily = { keywords: RUST_KEYWORDS, rust: true };
const GO: CFamily = { keywords: GO_KEYWORDS, rust: false };

function tokenizeCFamily(line: string, family: CFamily): readonly HighlightToken[] {
  const tokens: HighlightToken[] = [];
  let i = leadingCommentEnd(line);
  pushToken(tokens, 'comment', line.slice(0, i));
  while (i < line.length) {
    const ch = line[i] ?? '';
    const next = line[i + 1] ?? '';
    if (ch === '/' && next === '/') { pushToken(tokens, 'comment', line.slice(i)); break; }
    if (ch === '/' && next === '*') {
      const end = blockCommentEnd(line, i + 2);
      pushToken(tokens, 'comment', line.slice(i, end));
      i = end; continue;
    }
    if (ch === "'" && family.rust) {
      const char = matchAt(RUST_CHAR, line, i);
      if (char !== null) { pushToken(tokens, 'string', char); i += char.length; continue; }
      const lifetime = matchAt(RUST_LIFETIME, line, i);
      if (lifetime !== null) { pushToken(tokens, 'variable', lifetime); i += lifetime.length; continue; }
      pushToken(tokens, 'plain', ch);
      i += 1; continue;
    }
    if (ch === '"' || ch === "'" || ch === '`') {
      const end = scanQuoted(line, i, ch);
      pushToken(tokens, 'string', line.slice(i, end));
      i = end; continue;
    }
    const before = line[i - 1] ?? '';
    if (/\d/.test(ch) && !WORD_CHAR.test(before)) {
      const num = matchAt(C_NUMBER, line, i);
      if (num !== null) { pushToken(tokens, 'number', num); i += num.length; continue; }
    }
    if (family.rust && (ch === 'r' || ch === 'b') && !WORD_CHAR.test(before)) {
      RUST_RAW_STRING_START.lastIndex = i;
      const raw = RUST_RAW_STRING_START.exec(line);
      if (raw !== null) {
        const close = line.indexOf(`"${raw[1] ?? ''}`, i + raw[0].length);
        const end = close < 0 ? line.length : close + 1 + (raw[1] ?? '').length;
        pushToken(tokens, 'string', line.slice(i, end));
        i = end; continue;
      }
      if (ch === 'b' && next === '"') {
        const end = scanQuoted(line, i + 1, '"');
        pushToken(tokens, 'string', line.slice(i, end));
        i = end; continue;
      }
    }
    const word = /[A-Za-z_$]/.test(ch) ? matchAt(C_IDENT, line, i) : null;
    if (word !== null) {
      const end = i + word.length;
      if (family.rust && line[end] === '!' && line[end + 1] !== '=') {
        pushToken(tokens, 'variable', `${word}!`);
        i = end + 1; continue;
      }
      // After a dot a word is a property, whatever its spelling (`node.type`).
      pushToken(tokens, before !== '.' && family.keywords.has(word) ? 'keyword' : 'plain', word);
      i = end; continue;
    }
    pushToken(tokens, 'plain', ch);
    i += 1;
  }
  return tokens;
}

const JSON_NUMBER = /-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?/y;
const JSON_WORD = /[A-Za-z_]\w*/y;

function tokenizeJson(line: string): readonly HighlightToken[] {
  const tokens: HighlightToken[] = [];
  let i = leadingCommentEnd(line);
  pushToken(tokens, 'comment', line.slice(0, i));
  while (i < line.length) {
    const ch = line[i] ?? '';
    const next = line[i + 1] ?? '';
    if (ch === '/' && next === '/') { pushToken(tokens, 'comment', line.slice(i)); break; }
    if (ch === '/' && next === '*') {
      const end = blockCommentEnd(line, i + 2);
      pushToken(tokens, 'comment', line.slice(i, end));
      i = end; continue;
    }
    if (ch === '"' || ch === "'") {
      const end = scanQuoted(line, i, ch);
      // A string followed by a colon is a key.
      pushToken(tokens, matchAt(SPACES_THEN_COLON, line, end) !== null ? 'variable' : 'string', line.slice(i, end));
      i = end; continue;
    }
    const before = line[i - 1] ?? '';
    if (/[-\d]/.test(ch) && !WORD_CHAR.test(before)) {
      const num = matchAt(JSON_NUMBER, line, i);
      if (num !== null) { pushToken(tokens, 'number', num); i += num.length; continue; }
    }
    const word = /[A-Za-z_]/.test(ch) ? matchAt(JSON_WORD, line, i) : null;
    if (word !== null) {
      pushToken(tokens, JSON_KEYWORDS.has(word) ? 'keyword' : 'plain', word);
      i += word.length; continue;
    }
    pushToken(tokens, 'plain', ch);
    i += 1;
  }
  return tokens;
}

const CSS_AT_RULE = /@[\w-]+/y;
const CSS_IMPORTANT = /!\s*important\b/y;
const CSS_HEX_COLOR = /#[\da-fA-F]{3,8}(?![\w-])/y;
const CSS_NUMBER = /-?(?:\d+\.?\d*|\.\d+)(?:%|[a-zA-Z]+)?/y;
const CSS_CUSTOM_PROPERTY = /--[\w-]+/y;
const CSS_IDENT = /[A-Za-z_-][\w-]*/y;
const CSS_PROPERTY_AFTER = /\s*:(?!:)/y;
/** A selector line (`a:hover {`, `li:focus,`) has no property in it. */
const CSS_SELECTOR_LINE = /[{,]\s*$/;

function tokenizeCss(line: string): readonly HighlightToken[] {
  const tokens: HighlightToken[] = [];
  const selectorLine = CSS_SELECTOR_LINE.test(line);
  let i = leadingCommentEnd(line);
  pushToken(tokens, 'comment', line.slice(0, i));
  /** Where a declaration may start: the line's start, after `{` or after `;`. */
  let statementStart = true;
  while (i < line.length) {
    const ch = line[i] ?? '';
    const next = line[i + 1] ?? '';
    const before = line[i - 1] ?? '';
    if (ch === '/' && next === '*') {
      const end = blockCommentEnd(line, i + 2);
      pushToken(tokens, 'comment', line.slice(i, end));
      i = end; continue;
    }
    // `//` comments (SCSS, Less) but never the `//` of `url(https://…)`.
    if (ch === '/' && next === '/' && (i === 0 || /\s/.test(before))) { pushToken(tokens, 'comment', line.slice(i)); break; }
    if (ch === '"' || ch === "'") {
      const end = scanQuoted(line, i, ch);
      pushToken(tokens, 'string', line.slice(i, end));
      i = end; statementStart = false; continue;
    }
    if (/\s/.test(ch)) { pushToken(tokens, 'plain', ch); i += 1; continue; }
    const at = ch === '@' ? matchAt(CSS_AT_RULE, line, i) : null;
    const important = ch === '!' ? matchAt(CSS_IMPORTANT, line, i) : null;
    const keyword = at ?? important;
    if (keyword !== null) { pushToken(tokens, 'keyword', keyword); i += keyword.length; statementStart = false; continue; }
    const hex = ch === '#' ? matchAt(CSS_HEX_COLOR, line, i) : null;
    if (hex !== null) { pushToken(tokens, 'number', hex); i += hex.length; statementStart = false; continue; }
    if (/[-.\d]/.test(ch) && !/[\w-]/.test(before)) {
      const num = matchAt(CSS_NUMBER, line, i);
      if (num !== null && /\d/.test(num)) { pushToken(tokens, 'number', num); i += num.length; statementStart = false; continue; }
    }
    const custom = ch === '-' && next === '-' ? matchAt(CSS_CUSTOM_PROPERTY, line, i) : null;
    if (custom !== null) { pushToken(tokens, 'variable', custom); i += custom.length; statementStart = false; continue; }
    const word = /[A-Za-z_-]/.test(ch) ? matchAt(CSS_IDENT, line, i) : null;
    if (word !== null) {
      const property = statementStart && !selectorLine && matchAt(CSS_PROPERTY_AFTER, line, i + word.length) !== null;
      pushToken(tokens, property ? 'variable' : 'plain', word);
      i += word.length; statementStart = false; continue;
    }
    pushToken(tokens, 'plain', ch);
    statementStart = ch === '{' || ch === ';';
    i += 1;
  }
  return tokens;
}

const HTML_TAG_NAME = /[A-Za-z][\w:.-]*/y;
const HTML_ATTRIBUTE = /[^\s"'<>/=]+/y;
const HTML_UNQUOTED_VALUE = /[^\s>]+/y;
/** A line that goes on with a tag's attributes (`  class="wide"`) starts inside the tag. */
const HTML_ATTRIBUTE_LINE = /^\s*[A-Za-z_:@][\w:.@-]*\s*=\s*["']/;

function tokenizeHtml(line: string): readonly HighlightToken[] {
  const tokens: HighlightToken[] = [];
  let inTag = HTML_ATTRIBUTE_LINE.test(line);
  let afterEquals = false;
  let i = 0;
  while (i < line.length) {
    const ch = line[i] ?? '';
    if (!inTag) {
      if (line.startsWith('<!--', i)) {
        const close = line.indexOf('-->', i + 4);
        const end = close < 0 ? line.length : close + 3;
        pushToken(tokens, 'comment', line.slice(i, end));
        i = end; continue;
      }
      if (ch === '<') {
        const mark = /[/!?]/.test(line[i + 1] ?? '') ? 2 : 1;
        const name = matchAt(HTML_TAG_NAME, line, i + mark);
        if (name !== null) {
          pushToken(tokens, 'plain', line.slice(i, i + mark));
          pushToken(tokens, 'keyword', name);
          i += mark + name.length; inTag = true; afterEquals = false; continue;
        }
      }
      const nextTag = line.indexOf('<', i + 1);
      const end = nextTag < 0 ? line.length : nextTag;
      pushToken(tokens, 'plain', line.slice(i, end));
      i = end; continue;
    }
    if (ch === '>' || (ch === '/' && line[i + 1] === '>') || (ch === '?' && line[i + 1] === '>')) {
      const end = ch === '>' ? i + 1 : i + 2;
      pushToken(tokens, 'plain', line.slice(i, end));
      i = end; inTag = false; continue;
    }
    if (/\s/.test(ch)) { pushToken(tokens, 'plain', ch); i += 1; continue; }
    if (ch === '=') { pushToken(tokens, 'plain', ch); i += 1; afterEquals = true; continue; }
    if (ch === '"' || ch === "'") {
      const close = line.indexOf(ch, i + 1);
      const end = close < 0 ? line.length : close + 1;
      pushToken(tokens, 'string', line.slice(i, end));
      i = end; afterEquals = false; continue;
    }
    const value = afterEquals ? matchAt(HTML_UNQUOTED_VALUE, line, i) : null;
    if (value !== null) { pushToken(tokens, 'string', value); i += value.length; afterEquals = false; continue; }
    const attribute = matchAt(HTML_ATTRIBUTE, line, i);
    if (attribute !== null) { pushToken(tokens, 'variable', attribute); i += attribute.length; continue; }
    pushToken(tokens, 'plain', ch);
    i += 1;
  }
  return tokens;
}

/** One line in `language`; Python and Shell exactly as a code node shows them. */
export function tokenizeHighlightLine(line: string, language: HighlightLanguage): readonly HighlightToken[] {
  if (language === 'Python' || language === 'Shell') return tokenizeCodeLine(line, language);
  if (line.length > MAX_HIGHLIGHTED_CHARS) return [{ kind: 'plain', text: line }];
  switch (language) {
    case 'TypeScript': return tokenizeCFamily(line, TYPESCRIPT);
    case 'Rust': return tokenizeCFamily(line, RUST);
    case 'Go': return tokenizeCFamily(line, GO);
    case 'Css': return tokenizeCss(line);
    case 'Html': return tokenizeHtml(line);
    case 'Json': return tokenizeJson(line);
    default: return language satisfies never;
  }
}
