#!/usr/bin/env node
/**
 * Theme contract lint with a falling baseline (PARTS-07, docs/plan/LINE-C-THEMES.md §5.5).
 *
 *   node scripts/theme-lint.mjs [--strict] [--update-baseline] [--json] [<repo root>]
 *
 * Rules:
 *   T1  Color literal, raw palette utility, `dark:`, `transition-all`, or arbitrary themable value.
 *   T2  Raw <button>, <a>, <input>, <select>, <textarea>, or <summary> outside packages/ui/src with no part.
 *   T3  HTML element with a surface fill and a border, shadow or radius, and no part.
 *   T4  Part, facet, slot or icon name not in definitions/theme-contract.json; unused contract part.
 *   T5  Import from `lucide-react` outside packages/ui/src/theming/Icon.tsx.
 *   T6  Contract-listed protected file missing <Protected level="...">, or <Protected> without `as`
 *       wrapping anything other than a literal DOM element (or another <Protected>).
 *   T7  Inline `style` setting a color, font, radius or shadow property to a literal value.
 *
 * Plain Node ESM, zero dependencies.
 */
import { existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { basename, join, relative, resolve, sep } from 'node:path';
import { performance } from 'node:perf_hooks';

export const ROOTS = ['packages/ui/src', 'packages/nodes/src', 'packages/inspectors/src', 'packages/canvas/src'];
export const BASELINE_DIR = 'scripts/theme-lint-baseline';
const ICON_FILE = 'packages/ui/src/theming/Icon.tsx';
const PART_DEF_FILE = 'packages/ui/src/theming/part.ts';
/** Specimen samples demonstrate parts but never satisfy T4 real-component usage (PARTS-07 #129). */
const SPECIMEN_DIR = 'packages/canvas/src/settings/specimen/';
/** Standalone SVG card export carries its own embedded fallback palette (spec §1.3). */
const EXEMPT_COLOR_FILES = new Set(['packages/ui/src/agentCardExport.ts']);
const PRE_GRAPH_07_FILE = 'packages/inspectors/src/XtermLogViewer.tsx';

const RAW_T2_TAGS = new Set(['button', 'a', 'input', 'select', 'textarea', 'summary']);
const TS_PRIMITIVES = new Set(['string', 'number', 'boolean', 'void', 'never', 'unknown', 'any', 'null', 'undefined', 'object', 'symbol', 'bigint']);
const PLAIN_CLASS_WORDS = new Set([
  'absolute', 'block', 'border', 'capitalize', 'contents', 'fixed', 'flex', 'grid', 'grow', 'group', 'hidden',
  'inline', 'invisible', 'isolate', 'italic', 'lowercase', 'nodrag', 'nopan', 'nowheel', 'outline', 'peer',
  'relative', 'ring', 'rounded', 'shadow', 'shrink', 'static', 'sticky', 'table', 'transform', 'transition',
  'truncate', 'underline', 'uppercase', 'visible',
]);
const CANVAS_PAGE_DIRS = new Set([
  'settings', 'home', 'pages', 'builder', 'harness', 'library', 'versions', 'dashboard', 'plans', 'search',
  'help', 'trust', 'platform', 'components',
]);
const REGEX_PREV_KW = new Set(['return', 'case', 'throw', 'in', 'of', 'typeof', 'void', 'delete', 'new', 'else', 'do', 'yield', 'await']);
const JSX_PREV_KW = new Set(['return', 'case', 'else', 'yield', 'await', 'throw']);

// T1 string-chunk patterns
const RE_RAW_PALETTE = /(?<=^|[\s'"`{}:!])(?:bg|text|border|ring|from|to|via|fill|stroke|outline|decoration|accent|caret|divide|placeholder)-(?:zinc|slate|gray|neutral|stone|black|white)(?:-\d+)?(?:\/\d+)?(?=$|[\s'"`}!])/g;
const RE_DARK_VARIANT = /(?<=^|[\s'"`{}:!])dark:[a-zA-Z0-9_![(-][^\s'"`}]*/g;
const RE_TRANSITION_ALL = /(?<=^|[\s'"`{}:!])transition-all(?=$|[\s'"`}!])/g;
const RE_HEX_COLOR = /#[0-9a-fA-F]{3,8}(?![0-9a-fA-F])/g;
const RE_COLOR_FN = /(?<![a-zA-Z0-9_-])(?:oklch|oklab|rgba?|hsla?)\s*\(/g;
const RE_ARB_THEMABLE = /(?<=^|[\s'"`{}:!])(?:text-\[[^\]]+\]|rounded(?:-(?:tl|tr|br|bl|ss|se|es|ee|[trblse]))?-\[[^\]]+\]|(?:drop-)?shadow-\[[^\]]+\]|font-\[[^\]]+\]|tracking-\[[^\]]+\]|duration-\[[^\]]+\]|ease-\[[^\]]+\]|(?:bg|border|ring|outline|fill|stroke|from|to|via|caret|accent|decoration|divide|placeholder)(?:-[trblxy])?-\[(?:color:|#|oklch|oklab|rgba?|hsla?)[^\]]*\])(?=$|[\s'"`}!])/g;
const RE_RELATIVE_EM = /^text-\[\d+(?:\.\d+)?em\]$/;
const RE_BARE_ROUNDED = /(?<=^|[\s'"`{}:!])rounded(?=$|[\s'"`}!])/g;
const RE_CLASS_WORD = /^[\w\-[\]&>*@(),.%#=/:+~^!]+$/;

// T3 base class-token patterns
const RE_SURFACE_FILL = /^!?bg-(?:card|popover|sidebar|sidebar-accent|field|background|canvas|secondary|muted|accent)(?:\/\d+)?$/;
const RE_SURFACE_CHROME = /^!?(?:border(?:-(?:[trblxy]|[1248]|border|border-strong|input|sidebar-border|primary|destructive|status-[a-z-]+))?(?:\/\d+)?|ring-[12]|shadow(?:-(?:2xs|xs|sm|md|lg|xl|2xl|card|raised|pop|primary))?|rounded(?:-(?:tl|tr|br|bl|ss|se|es|ee|[trblse]))?-(?:xs|sm|md|lg|xl|2xl|pill|full))$/;

// T7 inline style properties
const T7_PROPS = new Set([
  'color', 'background', 'backgroundColor', 'borderColor', 'borderTopColor', 'borderRightColor',
  'borderBottomColor', 'borderLeftColor', 'outlineColor', 'fill', 'stroke', 'caretColor', 'accentColor',
  'textDecorationColor', 'font', 'fontFamily', 'fontSize', 'letterSpacing', 'borderRadius',
  'borderTopLeftRadius', 'borderTopRightRadius', 'borderBottomRightRadius', 'borderBottomLeftRadius',
  'boxShadow', 'textShadow',
]);
const T7_KEYWORDS = new Set(['transparent', 'inherit', 'currentColor', 'none', 'initial', 'unset']);
const FACET_PLURALS = { variant: 'variants', size: 'sizes', tone: 'tones', kind: 'kinds', status: 'statuses' };

const byText = (a, b) => (a < b ? -1 : a > b ? 1 : 0);
const isTestFile = (name) => /\.(test|spec)\.tsx?$/.test(name);
const isGeneratedFile = (name) => /\.generated\.tsx?$/.test(name);
const strLitValue = (expr) => {
  const m = /^(?:'([^'\\]*(?:\\.[^'\\]*)*)'|"([^"\\]*(?:\\.[^"\\]*)*)")$/.exec(expr.trim());
  return m === null ? null : (m[1] ?? m[2] ?? '');
};

export function areaForFile(relPath) {
  if (relPath.startsWith('packages/ui/src/')) return 'ui';
  if (relPath.startsWith('packages/nodes/src/')) return 'nodes';
  if (relPath.startsWith('packages/inspectors/src/pluginViews/')) return 'plugin-views';
  if (relPath.startsWith('packages/inspectors/src/')) return 'inspectors';
  if (relPath.startsWith('packages/canvas/src/plugins/knowledge/') || relPath.startsWith('packages/canvas/src/plugins/prompt_lab/')) return 'legacy-plugins';
  if (relPath.startsWith('packages/canvas/src/plugins/')) return 'plugin-views';
  if (relPath.startsWith('packages/canvas/src/session/')) {
    const c = basename(relPath).charAt(0).toLowerCase();
    return c >= 'a' && c <= 'r' ? 'session-a-r' : 'session-s-z';
  }
  if (relPath.startsWith('packages/canvas/src/flows/')) return 'flows';
  if (relPath.startsWith('packages/canvas/src/workspace/')) return 'workspace';
  if (relPath.startsWith('packages/canvas/src/')) {
    const rest = relPath.slice('packages/canvas/src/'.length);
    const slash = rest.indexOf('/');
    return slash > 0 && CANVAS_PAGE_DIRS.has(rest.slice(0, slash)) ? 'canvas-pages' : 'canvas-root';
  }
  return 'other';
}

export function sourceFiles(root) {
  const out = [];
  const walk = (dir) => {
    for (const e of readdirSync(dir, { withFileTypes: true }).sort((a, b) => byText(a.name, b.name))) {
      const full = join(dir, e.name);
      if (e.isDirectory()) { if (e.name !== 'node_modules') walk(full); }
      else if (/\.tsx?$/.test(e.name) && !isTestFile(e.name)) out.push(relative(root, full).split(sep).join('/'));
    }
  };
  for (const r of ROOTS) {
    try { walk(join(root, r)); } catch (err) { if (err.code !== 'ENOENT') throw err; }
  }
  return out;
}

export const loadContract = (root) => JSON.parse(readFileSync(join(root, 'definitions/theme-contract.json'), 'utf8'));

function lineAtOffset(starts, offset) {
  let lo = 0;
  let hi = starts.length - 1;
  while (lo < hi) { const mid = (lo + hi + 1) >> 1; if (starts[mid] <= offset) lo = mid; else hi = mid - 1; }
  return lo + 1;
}

/** Single-pass lexical scan: collects string/template chunks and blanks comments/literals in `code`. */
export function scanLex(src) {
  const n = src.length;
  const lineStarts = [0];
  for (let p = 0; p < n; p += 1) if (src.charCodeAt(p) === 10) lineStarts.push(p + 1);
  const strings = [];
  const code = src.split('');
  const blank = (a, b) => { for (let k = a; k < b; k += 1) if (code[k] !== '\n') code[k] = ' '; };
  const tplDepths = [];
  let i = 0, braceDepth = 0, lastTok = '';

  while (i < n) {
    const ch = src[i], next = src[i + 1];
    if (ch <= ' ') { i += 1; continue; }
    if (ch === '/' && next === '/') { const s = i; for (i += 2; i < n && src[i] !== '\n'; i += 1); blank(s, i); continue; }
    if (ch === '/' && next === '*') { const s = i; for (i += 2; i < n && !(src[i] === '*' && src[i + 1] === '/'); i += 1); blank(s, i = Math.min(n, i + 2)); continue; }
    if (ch === "'" || ch === '"') {
      const s = i;
      for (i += 1; i < n && src[i] !== ch; i += src[i] === '\\' ? 2 : 1);
      strings.push({ value: src.slice(s + 1, Math.min(n, i)), start: s + 1, end: Math.min(n, i) });
      blank(s + 1, Math.min(n, i));
      i = Math.min(n, i + 1); lastTok = 'str'; continue;
    }
    if (ch === '`' || (ch === '}' && tplDepths.at(-1) === braceDepth)) {
      if (ch === '}') { tplDepths.pop(); braceDepth -= 1; }
      const cs = i + 1;
      for (i += 1; i < n;) {
        if (src[i] === '\\') { i += 2; continue; }
        if (src[i] === '`' || (src[i] === '$' && src[i + 1] === '{')) {
          strings.push({ value: src.slice(cs, i), start: cs, end: i }); blank(cs, i);
          if (src[i] === '`') { i += 1; lastTok = 'str'; } else { i += 2; tplDepths.push(++braceDepth); lastTok = '{'; }
          break;
        }
        i += 1;
      }
      continue;
    }
    if (ch === '/' && next !== '/' && next !== '*' && (lastTok === '' || '([{,;:?=!&|+-*%^~<>'.includes(lastTok) || REGEX_PREV_KW.has(lastTok))) {
      const s = i; let inClass = false, closed = false;
      for (i += 1; i < n && src[i] !== '\n';) {
        if (src[i] === '\\') { i += 2; continue; }
        if (src[i] === '[') inClass = true; else if (src[i] === ']') inClass = false;
        else if (src[i] === '/' && !inClass) { closed = true; i += 1; break; }
        i += 1;
      }
      if (closed) { while (i < n && /[a-z]/i.test(src[i])) i += 1; blank(s + 1, i); lastTok = 're'; continue; }
      i = s + 1; lastTok = '/'; continue;
    }
    if (ch === '{') { braceDepth += 1; lastTok = '{'; i += 1; continue; }
    if (ch === '}') { braceDepth = Math.max(0, braceDepth - 1); lastTok = '}'; i += 1; continue; }
    if (/[A-Za-z_$]/.test(ch)) { const s = i; while (i < n && /[A-Za-z0-9_$]/.test(src[i])) i += 1; lastTok = src.slice(s, i); continue; }
    if (/[0-9]/.test(ch)) { while (i < n && /[0-9._xXa-fA-FeE]/.test(src[i])) i += 1; lastTok = 'num'; continue; }
    lastTok = ch; i += 1;
  }
  return { lineStarts, strings, code: code.join('') };
}

/** Brace-aware JSX opening tag scanner on `.tsx` files. */
export function scanJsxTags(src, lex) {
  const { code, lineStarts } = lex;
  const tags = [];
  for (let i = 0; i < code.length; i += 1) {
    if (code[i] !== '<' || !/[A-Za-z]/.test(code[i + 1] ?? '')) continue;
    let p = i - 1;
    while (p >= 0 && /\s/.test(code[p])) p -= 1;
    if (p >= 0 && (code[p] === ')' || code[p] === ']')) continue;
    if (p >= 0 && /[A-Za-z0-9_$]/.test(code[p])) {
      let w = p;
      while (w >= 0 && /[A-Za-z0-9_$]/.test(code[w])) w -= 1;
      if (!JSX_PREV_KW.has(code.slice(w + 1, p + 1))) continue;
    }
    let j = i + 1;
    while (j < code.length && /[A-Za-z0-9._-]/.test(code[j])) j += 1;
    const tagName = src.slice(i + 1, j), after = code[j] ?? '';
    if (TS_PRIMITIVES.has(tagName) || (after !== '>' && after !== '/' && !/\s/.test(after))) continue;
    if (/\s/.test(after)) {
      let k = j;
      while (k < code.length && /\s/.test(code[k])) k += 1;
      if (code.startsWith('extends', k) && /[\s<]/.test(code[k + 7] ?? '')) continue;
    }
    let depth = 0, end = -1, selfClosing = false;
    for (let k = j; k < code.length; k += 1) {
      const c = code[k];
      if (c === '{') depth += 1;
      else if (c === '}') { if (depth === 0) break; depth -= 1; }
      else if (depth === 0) {
        if (c === ';' || c === '<') break;
        if (c === '/' && code[k + 1] === '>') { selfClosing = true; end = k + 2; break; }
        if (c === '>') { end = k + 1; break; }
      }
    }
    if (end > 0) tags.push({ tagName, end, attrsStart: j, attrsEnd: selfClosing ? end - 2 : end - 1, selfClosing, line: lineAtOffset(lineStarts, i) });
  }
  return tags;
}

const isWholeClassString = (val) => {
  const words = val.trim().split(/\s+/).filter(Boolean);
  return words.length > 1 && words.every((w) => RE_CLASS_WORD.test(w) && (/[-:[/]/.test(w) || PLAIN_CLASS_WORDS.has(w.replace(/!/g, ''))));
};

function findClosing(code, openIdx, openCh, closeCh) {
  let depth = 0;
  for (let i = openIdx; i < code.length; i += 1) {
    if (code[i] === openCh) depth += 1;
    else if (code[i] === closeCh && --depth === 0) return i;
  }
  return -1;
}

function walkTopLevel(text, onChar) {
  let depth = 0, q = '';
  for (let i = 0; i < text.length; i += 1) {
    const c = text[i];
    if (q) { if (c === '\\') i += 1; else if (c === q) q = ''; continue; }
    if (c === "'" || c === '"' || c === '`') { q = c; continue; }
    if ('([{'.includes(c)) depth += 1;
    else if (')]}'.includes(c)) depth -= 1;
    else if (depth === 0 && onChar(c, i) === true) return;
  }
}

function splitTopLevel(text) {
  const parts = []; let start = 0;
  walkTopLevel(text, (c, i) => { if (c === ',') { parts.push(text.slice(start, i)); start = i + 1; } });
  parts.push(text.slice(start));
  return parts;
}

function parseObjectEntries(obj) {
  const t = obj.trim();
  if (!t.startsWith('{') || !t.endsWith('}')) return [];
  const entries = [];
  for (const raw of splitTopLevel(t.slice(1, -1))) {
    const e = raw.trim();
    if (!e || e.startsWith('...')) continue;
    const colon = e.indexOf(':');
    entries.push(colon < 0
      ? { key: e.replace(/^['"]|['"]$/g, ''), value: e }
      : { key: e.slice(0, colon).trim().replace(/^['"]|['"]$/g, ''), value: e.slice(colon + 1).trim() });
  }
  return entries;
}

function extractResultLiterals(expr) {
  const t = expr.trim();
  if (!t || t === 'undefined' || t === 'null') return [];
  const lit = strLitValue(t);
  if (lit !== null) return [lit];
  let qPos = -1, cPos = -1, nested = 0;
  walkTopLevel(t, (c, i) => {
    if (c === '?' && t[i + 1] !== '?' && t[i + 1] !== '.') { if (qPos < 0) qPos = i; else nested += 1; }
    else if (c === ':' && qPos >= 0) { if (nested === 0) { cPos = i; return true; } nested -= 1; }
    return false;
  });
  return cPos < 0 ? [] : [...extractResultLiterals(t.slice(qPos + 1, cPos)), ...extractResultLiterals(t.slice(cPos + 1))];
}

function parseTagAttrs(src, code, start, end) {
  const attrs = new Map(), spreads = [];
  for (let i = start; i < end;) {
    while (i < end && /\s/.test(code[i])) i += 1;
    if (i >= end) break;
    if (code[i] === '{') {
      const close = findClosing(code, i, '{', '}');
      if (close < 0 || close >= end) break;
      const inner = src.slice(i + 1, close).trim();
      if (inner.startsWith('...')) spreads.push(inner.slice(3).trim());
      i = close + 1; continue;
    }
    if (!/[A-Za-z_$]/.test(code[i])) { i += 1; continue; }
    const ns = i; while (i < end && /[A-Za-z0-9_$-]/.test(code[i])) i += 1;
    const name = src.slice(ns, i);
    while (i < end && /\s/.test(code[i])) i += 1;
    if (code[i] !== '=') { attrs.set(name, { kind: 'bool' }); continue; }
    for (i += 1; i < end && /\s/.test(code[i]); i += 1);
    if (src[i] === '"' || src[i] === "'") {
      const q = src[i], vs = i + 1;
      for (i += 1; i < end && src[i] !== q; i += src[i] === '\\' ? 2 : 1);
      attrs.set(name, { kind: 'string', value: src.slice(vs, i), valueStart: vs, valueEnd: i });
      i += 1;
    } else if (code[i] === '{') {
      const close = findClosing(code, i, '{', '}');
      if (close < 0 || close >= end) break;
      attrs.set(name, { kind: 'expr', value: src.slice(i + 1, close), valueStart: i + 1, valueEnd: close });
      i = close + 1;
    }
  }
  return { attrs, spreads };
}

function checkPartFacets(partName, facetsExpr, def, file, line, out) {
  for (const { key, value } of parseObjectEntries(facetsExpr)) {
    if (key in FACET_PLURALS) {
      const allowed = new Set(def[FACET_PLURALS[key]] ?? []);
      for (const lit of extractResultLiterals(value)) {
        if (!allowed.has(lit)) out.push({ file, line, rule: 'T4', message: `unknown ${key} "${lit}" for part "${partName}"` });
      }
    } else if (key === 'state') {
      const allowed = new Set(def.states ?? []), v = value.trim();
      const states = v.startsWith('{') && v.endsWith('}') ? parseObjectEntries(v).map((e) => e.key)
        : v.startsWith('[') && v.endsWith(']') ? splitTopLevel(v.slice(1, -1)).flatMap(extractResultLiterals)
          : extractResultLiterals(v);
      for (const st of states) if (!allowed.has(st)) out.push({ file, line, rule: 'T4', message: `unknown state "${st}" for part "${partName}"` });
    }
  }
}

function isT7Literal(rawValue) {
  const t = rawValue.trim();
  if (!t || t === 'undefined' || t === 'null') return false;
  if (/^-?\d+(?:\.\d+)?$/.test(t)) return true;
  const val = strLitValue(t);
  if (val !== null) {
    const v = val.trim();
    if (T7_KEYWORDS.has(v) || /^var\(--[\w-]+(?:\s*,\s*[^)]+)?\)$/.test(v)) return false;
    return !(v.includes('var(--') && !RE_HEX_COLOR.test(v) && !RE_COLOR_FN.test(v));
  }
  if (t.startsWith('`') && t.endsWith('`')) {
    const inner = t.slice(1, -1);
    return !(inner.includes('var(--') && !RE_HEX_COLOR.test(inner) && !RE_COLOR_FN.test(inner));
  }
  const lits = extractResultLiterals(t);
  return lits.length > 0 && lits.some((v) => isT7Literal(`'${v}'`));
}

function findLocalPartHelpers(code) {
  const helpers = new Set();
  for (const m of code.matchAll(/\bconst\s+([A-Za-z_$][A-Za-z0-9_$]*)\s*=\s*\{/g)) {
    const close = findClosing(code, m.index + m[0].length - 1, '{', '}');
    if (close > 0 && /\bpart\s*\(/.test(code.slice(m.index, close + 1))) helpers.add(m[1]);
  }
  for (const m of code.matchAll(/\bfunction\s+([A-Za-z_$][A-Za-z0-9_$]*)\s*\(/g)) {
    const brace = code.indexOf('{', m.index);
    const close = brace >= 0 ? findClosing(code, brace, '{', '}') : -1;
    if (close > 0 && /\breturn\s+part\s*\(/.test(code.slice(brace, close + 1))) helpers.add(m[1]);
  }
  return helpers;
}

export function lintSource(relPath, src, contract) {
  const violations = [], t2Findings = [], t3Findings = [], usedParts = new Set(), protectedLevelsFound = [];
  let importsLucide = false;
  const lex = scanLex(src);
  const { code, lineStarts, strings } = lex;
  const inUi = relPath.startsWith('packages/ui/src/');
  const contractParts = contract.parts ?? {}, contractSlots = contract.slots ?? {};
  const contractIcons = new Set(contract.icons?.names ?? []), iconAliases = contract.aliases?.icons ?? {};

  // T1: paint literals, raw palette, dark:, transition-all, arbitrary themable utilities
  if (!isGeneratedFile(relPath)) {
    const exemptColor = EXEMPT_COLOR_FILES.has(relPath);
    const rules = [
      { re: RE_RAW_PALETTE, reason: 'raw palette utility' },
      { re: RE_DARK_VARIANT, reason: 'dark: variant' },
      { re: RE_TRANSITION_ALL, reason: 'transition-all' },
      ...(exemptColor ? [] : [{ re: RE_HEX_COLOR, reason: 'hex color literal' }, { re: RE_COLOR_FN, reason: 'color function literal' }]),
      { re: RE_ARB_THEMABLE, reason: 'arbitrary themable utility', filter: (tok) => !RE_RELATIVE_EM.test(tok) },
    ];
    for (const s of strings) {
      if (!s.value) continue;
      for (const { re, reason, filter } of rules) {
        re.lastIndex = 0;
        for (const m of s.value.matchAll(re)) if (!filter || filter(m[0])) violations.push({ file: relPath, line: lineAtOffset(lineStarts, s.start + m.index), rule: 'T1', message: `${reason}: ${m[0]}` });
      }
      if (isWholeClassString(s.value)) {
        RE_BARE_ROUNDED.lastIndex = 0;
        for (const m of s.value.matchAll(RE_BARE_ROUNDED)) violations.push({ file: relPath, line: lineAtOffset(lineStarts, s.start + m.index), rule: 'T1', message: `bare rounded utility (use rounded-sm): ${m[0]}` });
      }
    }
  }

  // T5: lucide-react imports outside Icon.tsx
  if (relPath !== ICON_FILE) {
    for (const m of src.matchAll(/\bfrom\s+['"]lucide-react['"]/g)) {
      if (code[m.index] === ' ') continue;
      importsLucide = true;
      violations.push({ file: relPath, line: lineAtOffset(lineStarts, m.index), rule: 'T5', message: 'import from lucide-react outside Icon.tsx (use <Icon name="...">)' });
    }
  }

  // T4: part(...) calls in files importing `part`, plus useThemeSlot('...')
  const importsPart = relPath !== PART_DEF_FILE && /\bimport\s+(?!type\b)[^;]*\bpart\b[^;]*from\s+['"](?:@prometheon\/ui|(?:\.\.?\/)+theming(?:\/part)?|\.\/part)['"]/.test(src);
  if (importsPart) {
    for (const m of code.matchAll(/(?:^|[^A-Za-z0-9_$.]|\.\.\.)part\s*\(/g)) {
      const open = m.index + m[0].length - 1, close = findClosing(code, open, '(', ')');
      if (close < 0) continue;
      const [rawFirst = '', rawSecond = ''] = splitTopLevel(src.slice(open + 1, close));
      const first = rawFirst.trim(), second = rawSecond.trim(), line = lineAtOffset(lineStarts, open);
      const lit = strLitValue(first);
      let names = lit !== null ? [lit] : [];
      const identMatch = lit === null ? /^(?:[A-Za-z_$][A-Za-z0-9_$]*\.)*([A-Za-z_$][A-Za-z0-9_$]*)$/.exec(first) : null;
      if (identMatch !== null) {
        const set = new Set();
        const re = new RegExp(`\\b${identMatch[1]}\\s*:\\s*((?:'[^']+'|"[^"]+")(?:\\s*\\|\\s*(?:'[^']+'|"[^"]+"))*)`, 'g');
        for (const u of src.matchAll(re)) for (const l of u[1].matchAll(/'([^']+)'|"([^"]+)"/g)) set.add(l[1] ?? l[2]);
        names = [...set];
      }
      for (const name of names) {
        if (!(name in contractParts)) violations.push({ file: relPath, line, rule: 'T4', message: `unknown part "${name}"` });
        else { usedParts.add(name); if (second.startsWith('{')) checkPartFacets(name, second, contractParts[name], relPath, line, violations); }
      }
    }
  }
  for (const m of code.matchAll(/(?<![A-Za-z0-9_$.])useThemeSlot\s*\(/g)) {
    const open = m.index + m[0].length - 1, close = findClosing(code, open, '(', ')');
    const slot = close > open ? strLitValue(src.slice(open + 1, close)) : null;
    if (slot !== null && !(slot in contractSlots)) violations.push({ file: relPath, line: lineAtOffset(lineStarts, open), rule: 'T4', message: `unknown slot "${slot}"` });
  }

  // JSX tag checks: T1 single-word bare rounded, T2, T3, T4 Icon/data-part, T6, T7
  if (relPath.endsWith('.tsx')) {
    const localHelpers = importsPart ? findLocalPartHelpers(code) : new Set();
    for (const tag of scanJsxTags(src, lex)) {
      const { attrs, spreads } = parseTagAttrs(src, code, tag.attrsStart, tag.attrsEnd);
      const classAttr = attrs.get('className');
      if (classAttr?.kind === 'string' && classAttr.value.trim() === 'rounded') {
        violations.push({ file: relPath, line: tag.line, rule: 'T1', message: 'bare rounded utility (use rounded-sm): rounded' });
      }
      if (tag.tagName === 'Icon') {
        const na = attrs.get('name');
        const names = na?.kind === 'string' ? [na.value] : na?.kind === 'expr' ? extractResultLiterals(na.value) : [];
        for (const icon of names) {
          if (!contractIcons.has(icon)) {
            const alias = iconAliases[icon];
            violations.push({ file: relPath, line: tag.line, rule: 'T4', message: `unknown icon "${icon}"${alias ? ` (use canonical "${alias}")` : ''}` });
          }
        }
      }
      const dataPart = attrs.get('data-part');
      if (dataPart?.kind === 'string') {
        const pName = dataPart.value;
        if (!(pName in contractParts)) violations.push({ file: relPath, line: tag.line, rule: 'T4', message: `unknown part "${pName}"` });
        else {
          usedParts.add(pName);
          const def = contractParts[pName];
          for (const [k, plural] of Object.entries(FACET_PLURALS)) {
            const a = attrs.get(`data-${k}`);
            if (a?.kind === 'string' && !(def[plural] ?? []).includes(a.value)) violations.push({ file: relPath, line: tag.line, rule: 'T4', message: `unknown ${k} "${a.value}" for part "${pName}"` });
          }
          const stAttr = attrs.get('data-state');
          if (stAttr?.kind === 'string') {
            for (const st of stAttr.value.trim().split(/\s+/).filter(Boolean)) {
              if (!(def.states ?? []).includes(st)) violations.push({ file: relPath, line: tag.line, rule: 'T4', message: `unknown state "${st}" for part "${pName}"` });
            }
          }
        }
      }
      if (tag.tagName === 'Protected') {
        const lvl = attrs.get('level');
        if (lvl?.kind === 'string') protectedLevelsFound.push(lvl.value);
        if (!tag.selfClosing && !attrs.has('as')) {
          const rest = src.slice(tag.end).replace(/^(?:\s|\{\/\*[\s\S]*?\*\/\})*/, '');
          if (!/^<(?:[a-z][a-z0-9-]*|Protected)(?=[\s/>])/.test(rest)) {
            violations.push({ file: relPath, line: tag.line, rule: 'T6', message: '<Protected> without `as` must wrap a literal DOM element (or another <Protected>)' });
          }
        }
      }
      const styleAttr = attrs.get('style');
      if (styleAttr?.kind === 'expr') {
        for (const { key, value } of parseObjectEntries(styleAttr.value)) {
          if (T7_PROPS.has(key) && isT7Literal(value)) violations.push({ file: relPath, line: tag.line, rule: 'T7', message: `inline style sets "${key}" to a literal (${value.slice(0, 48)})` });
        }
      }
      if (!/^[a-z][a-z0-9-]*$/.test(tag.tagName)) continue;
      const hasPart = dataPart !== undefined || spreads.some((sp) => (
        /\bpart\s*\(/.test(sp) || localHelpers.has(sp) || localHelpers.has((/^([A-Za-z_$][A-Za-z0-9_$]*)\s*\(/.exec(sp) ?? [])[1])
      ));
      if (!inUi && !hasPart && RAW_T2_TAGS.has(tag.tagName)) t2Findings.push({ file: relPath, line: tag.line, rule: 'T2', message: `raw <${tag.tagName}> without part()` });
      if (!hasPart && classAttr !== undefined) {
        const tokens = classAttr.kind === 'string'
          ? classAttr.value.split(/\s+/).filter(Boolean)
          : strings.filter((s) => s.start >= classAttr.valueStart && s.end <= classAttr.valueEnd).flatMap((s) => s.value.split(/\s+/).filter(Boolean));
        let hasFill = false, hasChrome = false;
        for (const tok of tokens) {
          if (tok.includes(':')) continue;
          if (RE_SURFACE_FILL.test(tok)) hasFill = true;
          if (RE_SURFACE_CHROME.test(tok)) hasChrome = true;
        }
        if (hasFill && hasChrome) t3Findings.push({ file: relPath, line: tag.line, rule: 'T3', message: `<${tag.tagName}> has surface fill + border/shadow/radius without part()` });
      }
    }
  }
  return { violations, t2Findings, t3Findings, usedParts, protectedLevelsFound, importsLucide };
}

function loadBaselines(root) {
  const dir = join(root, BASELINE_DIR);
  if (!existsSync(dir)) return null;
  const t2t3 = new Map(), errors = [];
  let unusedParts = null, lucideImports = null, preGraph07 = null;
  for (const name of readdirSync(dir).sort(byText)) {
    if (!name.endsWith('.json')) continue;
    const data = JSON.parse(readFileSync(join(dir, name), 'utf8'));
    if (name === 'unused-parts.json') unusedParts = new Set(data.parts ?? []);
    else if (name === 'lucide-imports.json') lucideImports = new Set(data.files ?? []);
    else if (name === 'pre-graph-07.json') preGraph07 = new Map(Object.entries(data.files ?? {}));
    else if (data && typeof data.counts === 'object') {
      for (const [file, c] of Object.entries(data.counts)) {
        if (t2t3.has(file)) errors.push(`duplicate baseline entry for ${file} in ${name}`);
        t2t3.set(file, { T2: c.T2 ?? 0, T3: c.T3 ?? 0 });
      }
    }
  }
  return { t2t3, unusedParts, lucideImports, preGraph07, errors };
}

function writeBaselines(root, scan) {
  const dir = join(root, BASELINE_DIR);
  mkdirSync(dir, { recursive: true });
  for (const name of readdirSync(dir)) if (name.endsWith('.json')) rmSync(join(dir, name));
  const byArea = new Map();
  for (const file of scan.files) {
    const T2 = scan.t2ByFile.get(file)?.length ?? 0, T3 = scan.t3ByFile.get(file)?.length ?? 0;
    if (T2 === 0 && T3 === 0) continue;
    const area = areaForFile(file);
    if (!byArea.has(area)) byArea.set(area, {});
    byArea.get(area)[file] = { ...(T2 > 0 ? { T2 } : {}), ...(T3 > 0 ? { T3 } : {}) };
  }
  for (const [area, counts] of [...byArea.entries()].sort(([a], [b]) => byText(a, b))) {
    const rows = Object.entries(counts).sort(([a], [b]) => byText(a, b)).map(([f, c]) => `    ${JSON.stringify(f)}: ${JSON.stringify(c)}`);
    writeFileSync(join(dir, `${area}.json`), `{\n  "area": ${JSON.stringify(area)},\n  "counts": {\n${rows.join(',\n')}\n  }\n}\n`);
  }
  const writeJson = (name, obj) => writeFileSync(join(dir, name), `${JSON.stringify(obj, null, 2)}\n`);
  if (scan.unusedParts.length > 0) writeJson('unused-parts.json', { note: 'Contract parts not yet emitted by a real core component; shrinks only.', parts: scan.unusedParts });
  if (scan.lucideFiles.length > 0) writeJson('lucide-imports.json', { note: 'Files importing lucide-react before ICONS-01 (wave 8); shrinks only, deleted in ICONS-01.', files: scan.lucideFiles });
  const preGraph07 = {};
  for (const v of scan.rawT1PreGraph07) preGraph07[v.file] = (preGraph07[v.file] ?? 0) + 1;
  if (Object.keys(preGraph07).length > 0) writeJson('pre-graph-07.json', { note: 'XtermLogViewer buildTerminalPalette rgb() literals before GRAPH-07 (wave 12); shrinks only.', files: preGraph07 });
}

export function lintRepo(root, { strict = false, updateBaseline = false } = {}) {
  const t0 = performance.now();
  const contract = loadContract(root), files = sourceFiles(root);
  const usedParts = new Set(), protectedFound = new Map(), t2ByFile = new Map(), t3ByFile = new Map();
  const lucideFiles = [], rawViolations = [];

  for (const relPath of files) {
    const res = lintSource(relPath, readFileSync(join(root, relPath), 'utf8'), contract);
    if (!relPath.startsWith(SPECIMEN_DIR)) {
      for (const p of res.usedParts) usedParts.add(p);
    }
    if (res.protectedLevelsFound.length > 0) protectedFound.set(relPath, res.protectedLevelsFound);
    if (res.importsLucide) lucideFiles.push(relPath);
    if (res.t2Findings.length > 0) t2ByFile.set(relPath, res.t2Findings);
    if (res.t3Findings.length > 0) t3ByFile.set(relPath, res.t3Findings);
    rawViolations.push(...res.violations);
  }

  for (const surface of contract.protected?.surfaces ?? []) {
    for (const file of surface.files ?? []) {
      if (!existsSync(join(root, file))) { rawViolations.push({ file, line: 1, rule: 'T6', message: `protected surface "${surface.surface}" file does not exist` }); continue; }
      const levels = protectedFound.get(file) ?? [];
      if (levels.length === 0) rawViolations.push({ file, line: 1, rule: 'T6', message: `protected surface "${surface.surface}" must render <Protected level="${surface.level}">` });
      else if (levels.some((l) => l !== surface.level)) rawViolations.push({ file, line: 1, rule: 'T6', message: `protected surface "${surface.surface}" rendered level "${levels.join(', ')}" (expected "${surface.level}")` });
    }
  }

  const contractParts = Object.keys(contract.parts ?? {}).sort(byText);
  const unusedParts = contractParts.filter((p) => !usedParts.has(p));
  const isPreGraph07 = (v) => v.rule === 'T1' && v.file === PRE_GRAPH_07_FILE && v.message.startsWith('color function literal:');
  const rawT1PreGraph07 = rawViolations.filter(isPreGraph07);
  if (updateBaseline) writeBaselines(root, { files, t2ByFile, t3ByFile, unusedParts, lucideFiles: lucideFiles.sort(byText), rawT1PreGraph07 });

  const baselines = strict ? null : loadBaselines(root);
  const failures = (baselines?.errors ?? []).map((err) => ({ file: BASELINE_DIR, line: 1, rule: 'T4', message: err }));
  const preSeen = new Map();
  for (const v of rawViolations) {
    if (v.rule === 'T5' && baselines?.lucideImports?.has(v.file)) continue;
    if (isPreGraph07(v) && baselines?.preGraph07) {
      const seen = (preSeen.get(v.file) ?? 0) + 1; preSeen.set(v.file, seen);
      if (seen <= (baselines.preGraph07.get(v.file) ?? 0)) continue;
    }
    failures.push(v);
  }
  for (const p of unusedParts) {
    if (!baselines?.unusedParts?.has(p)) failures.push({ file: 'definitions/theme-contract.json', line: 1, rule: 'T4', message: `contract part "${p}" is not used by any component` });
  }
  if (baselines?.unusedParts) {
    const partSet = new Set(contractParts);
    for (const p of baselines.unusedParts) if (!partSet.has(p)) failures.push({ file: `${BASELINE_DIR}/unused-parts.json`, line: 1, rule: 'T4', message: `unknown contract part "${p}" in baseline` });
  }
  for (const file of files) {
    const base = baselines?.t2t3.get(file) ?? { T2: 0, T3: 0 }, t2 = t2ByFile.get(file) ?? [], t3 = t3ByFile.get(file) ?? [];
    if (t2.length > base.T2) for (const f of t2) failures.push({ ...f, message: `${f.message} (${t2.length} > baseline ${base.T2})` });
    if (t3.length > base.T3) for (const f of t3) failures.push({ ...f, message: `${f.message} (${t3.length} > baseline ${base.T3})` });
  }
  failures.sort((a, b) => byText(a.file, b.file) || a.line - b.line || byText(a.rule, b.rule) || byText(a.message, b.message));
  const sum = (m) => [...m.values()].reduce((acc, list) => acc + list.length, 0);

  return {
    ok: failures.length === 0, strict, durationMs: Math.round((performance.now() - t0) * 10) / 10, filesScanned: files.length,
    counts: { failures: failures.length, T2: sum(t2ByFile), T3: sum(t3ByFile), usedParts: usedParts.size, totalParts: contractParts.length, unusedParts: unusedParts.length, lucideFiles: lucideFiles.length },
    failures,
  };
}

function main(argv) {
  const flags = new Set(argv.filter((a) => a.startsWith('--')));
  const roots = argv.filter((a) => !a.startsWith('--'));
  if ([...flags].some((f) => f !== '--strict' && f !== '--update-baseline' && f !== '--json') || roots.length > 1) {
    console.error('usage: node scripts/theme-lint.mjs [--strict] [--update-baseline] [--json] [<repo root>]');
    return 2;
  }
  const result = lintRepo(resolve(roots[0] ?? join(import.meta.dirname, '..')), { strict: flags.has('--strict'), updateBaseline: flags.has('--update-baseline') });
  if (flags.has('--json')) console.log(JSON.stringify(result, null, 2));
  else {
    for (const f of result.failures) console.log(`${f.file}:${f.line} ${f.rule} ${f.message}`);
    console.log(`theme-lint: ${result.ok ? 'ok' : `FAILED (${result.failures.length} violations)`} [${result.filesScanned} files, T2=${result.counts.T2}, T3=${result.counts.T3}, parts=${result.counts.usedParts}/${result.counts.totalParts}, ${result.durationMs}ms]`);
  }
  return result.ok ? 0 : 1;
}

if (import.meta.url === `file://${process.argv[1]}`) process.exitCode = main(process.argv.slice(2));
