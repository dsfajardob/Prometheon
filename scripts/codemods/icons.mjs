#!/usr/bin/env node
/**
 * The icon codemod of the themes epic (ICONS-01 / SKIN-05, docs/plan/LINE-C-THEMES-BUILD.md):
 * rewrites every `lucide-react` import and JSX usage across the four UI packages to
 * `<Icon name="..." />` from `@prometheon/ui` (or relative `./theming/Icon` inside `packages/ui/src`),
 * using canonical kebab-case names from `definitions/theme-contract.json`.
 *
 *   node scripts/codemods/icons.mjs [--check] [--list] [<repo root>]
 *
 * Plain Node ESM, zero dependencies, deterministic and idempotent.
 */
import { readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join, relative, resolve, sep } from 'node:path';

export const ROOTS = ['packages/ui/src', 'packages/nodes/src', 'packages/inspectors/src', 'packages/canvas/src'];
export const ICON_FILE = 'packages/ui/src/theming/Icon.tsx';

const NOT_ICONS = new Set(['LucideIcon', 'LucideProps', 'IconNode', 'Icon', 'createLucideIcon', 'icons']);
const REGEX_PREV_KW = new Set(['return', 'case', 'throw', 'in', 'of', 'typeof', 'void', 'delete', 'new', 'else', 'do', 'yield', 'await']);
const JSX_PREV_KW = new Set(['return', 'case', 'else', 'yield', 'await', 'throw']);

const isTestFile = (name) => /\.(test|spec)\.tsx?$/.test(name);
const byText = (a, b) => (a < b ? -1 : a > b ? 1 : 0);

/** Converts a `lucide-react` PascalCase identifier to its canonical contract icon name. */
export function toContractIconName(identifier, aliases = {}) {
  const base = identifier.replace(/^Lucide(?=[A-Z])/, '').replace(/(?<=[a-z0-9])Icon$/, '');
  const kebab = base
    .replace(/([A-Z])([A-Z][a-z])/g, '$1-$2')
    .replace(/([a-z0-9])([A-Z])/g, '$1-$2')
    .replace(/([A-Za-z])([0-9])/g, '$1-$2')
    .toLowerCase();
  return aliases[kebab] ?? kebab;
}

/** Loads the contract's canonical icon names and alias map from `definitions/theme-contract.json`. */
export function loadIconContract(root) {
  const raw = JSON.parse(readFileSync(join(root, 'definitions', 'theme-contract.json'), 'utf8'));
  return {
    names: new Set(raw.icons?.names ?? []),
    aliases: raw.aliases?.icons ?? {},
  };
}

/** Non-test source files under ROOTS (excluding Icon.tsx), sorted deterministically. */
export function sourceFiles(root) {
  const out = [];
  const walk = (dir) => {
    for (const entry of readdirSync(dir, { withFileTypes: true }).sort((a, b) => byText(a.name, b.name))) {
      const full = join(dir, entry.name);
      if (entry.isDirectory()) {
        if (entry.name !== 'node_modules') walk(full);
      } else if (/\.tsx?$/.test(entry.name) && !isTestFile(entry.name)) {
        const rel = relative(root, full).split(sep).join('/');
        if (rel !== ICON_FILE) out.push(rel);
      }
    }
  };
  for (const r of ROOTS) {
    try { walk(join(root, r)); } catch (err) { if (err.code !== 'ENOENT') throw err; }
  }
  return out;
}

/** Blanks comments, string/template literals and regexes so JSX/identifier scans never hit prose. */
function blankNonCode(src) {
  const n = src.length;
  const code = src.split('');
  const blank = (a, b) => { for (let k = a; k < b; k += 1) if (code[k] !== '\n') code[k] = ' '; };
  const tplDepths = [];
  let i = 0;
  let braceDepth = 0;
  let lastTok = '';

  while (i < n) {
    const ch = src[i];
    const next = src[i + 1];
    if (ch <= ' ') { i += 1; continue; }
    if (ch === '/' && next === '/') {
      const s = i;
      for (i += 2; i < n && src[i] !== '\n'; i += 1);
      blank(s, i);
      continue;
    }
    if (ch === '/' && next === '*') {
      const s = i;
      for (i += 2; i < n && !(src[i] === '*' && src[i + 1] === '/'); i += 1);
      i = Math.min(n, i + 2);
      blank(s, i);
      continue;
    }
    if (ch === "'" || ch === '"') {
      const s = i;
      for (i += 1; i < n && src[i] !== ch; i += src[i] === '\\' ? 2 : 1);
      blank(s + 1, Math.min(n, i));
      i = Math.min(n, i + 1);
      lastTok = 'str';
      continue;
    }
    if (ch === '`' || (ch === '}' && tplDepths.at(-1) === braceDepth)) {
      if (ch === '}') { tplDepths.pop(); braceDepth -= 1; }
      const cs = i + 1;
      for (i += 1; i < n;) {
        if (src[i] === '\\') { i += 2; continue; }
        if (src[i] === '`' || (src[i] === '$' && src[i + 1] === '{')) {
          blank(cs, i);
          if (src[i] === '`') { i += 1; lastTok = 'str'; }
          else { i += 2; tplDepths.push(++braceDepth); lastTok = '{'; }
          break;
        }
        i += 1;
      }
      continue;
    }
    if (ch === '/' && next !== '/' && next !== '*' && (lastTok === '' || '([{,;:?=!&|+-*%^~'.includes(lastTok) || REGEX_PREV_KW.has(lastTok))) {
      const s = i;
      let inClass = false;
      let closed = false;
      for (i += 1; i < n && src[i] !== '\n';) {
        if (src[i] === '\\') { i += 2; continue; }
        if (src[i] === '[') inClass = true;
        else if (src[i] === ']') inClass = false;
        else if (src[i] === '/' && !inClass) { closed = true; i += 1; break; }
        i += 1;
      }
      if (closed) {
        while (i < n && /[a-z]/i.test(src[i])) i += 1;
        blank(s + 1, i);
        lastTok = 're';
        continue;
      }
      i = s + 1;
      lastTok = '/';
      continue;
    }
    if (ch === '{') { braceDepth += 1; lastTok = '{'; i += 1; continue; }
    if (ch === '}') { braceDepth = Math.max(0, braceDepth - 1); lastTok = '}'; i += 1; continue; }
    if (/[A-Za-z_$]/.test(ch)) {
      const s = i;
      while (i < n && /[A-Za-z0-9_$]/.test(src[i])) i += 1;
      lastTok = src.slice(s, i);
      continue;
    }
    if (/[0-9]/.test(ch)) {
      while (i < n && /[0-9._xXa-fA-FeE]/.test(src[i])) i += 1;
      lastTok = 'num';
      continue;
    }
    lastTok = ch;
    i += 1;
  }
  return code.join('');
}

function isJsxOpenAt(code, ltIndex) {
  let p = ltIndex - 1;
  while (p >= 0 && /\s/.test(code[p])) p -= 1;
  if (p >= 0 && (code[p] === ')' || code[p] === ']')) return false;
  if (p >= 0 && /[A-Za-z0-9_$]/.test(code[p])) {
    let w = p;
    while (w >= 0 && /[A-Za-z0-9_$]/.test(code[w])) w -= 1;
    if (!JSX_PREV_KW.has(code.slice(w + 1, p + 1))) return false;
  }
  return true;
}

/** Computes the module specifier from which `relPath` should import `Icon`. */
export function iconImportSource(relPath) {
  if (!relPath.startsWith('packages/ui/src/')) return '@prometheon/ui';
  const rel = relative(dirname(relPath), 'packages/ui/src/theming/Icon').split(sep).join('/');
  return rel.startsWith('.') ? rel : `./${rel}`;
}

/** Inserts `Icon` into an existing named import from `moduleSpec`, or adds a new import line. */
function ensureIconImport(src, moduleSpec, fallbackLinePos) {
  const escaped = moduleSpec.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  // 1. Existing value named import from moduleSpec
  const valueImportRe = new RegExp(`import\\s*\\{([^}]*)\\}\\s*from\\s*(['"])${escaped}\\2\\s*;?`);
  const valMatch = valueImportRe.exec(src);
  if (valMatch !== null) {
    const inner = valMatch[1];
    const existingSpecs = inner.split(',').map((s) => s.trim()).filter(Boolean);
    if (existingSpecs.some((s) => s === 'Icon' || /\bas\s+Icon$/.test(s))) {
      return src;
    }
    const isMultiline = inner.includes('\n');
    let nextImport;
    if (isMultiline) {
      const indentMatch = /\n([ \t]+)\S/.exec(inner);
      const indent = indentMatch ? indentMatch[1] : '  ';
      const sorted = [...existingSpecs, 'Icon'].sort(byText);
      const hasTrailingComma = /,\s*$/.test(inner.trimEnd());
      const body = sorted.map((s, idx) => `${indent}${s}${idx < sorted.length - 1 || hasTrailingComma ? ',' : ''}`).join('\n');
      nextImport = valMatch[0].replace(`{${inner}}`, `{\n${body}\n}`);
    } else {
      const sorted = [...existingSpecs, 'Icon'].sort(byText);
      nextImport = valMatch[0].replace(`{${inner}}`, `{ ${sorted.join(', ')} }`);
    }
    return src.slice(0, valMatch.index) + nextImport + src.slice(valMatch.index + valMatch[0].length);
  }

  // 2. Existing type-only import from moduleSpec: put value import right before it
  const typeImportRe = new RegExp(`^import\\s+type\\s+\\{[^}]*\\}\\s*from\\s*(['"])${escaped}\\1\\s*;?`, 'm');
  const typeMatch = typeImportRe.exec(src);
  const newLine = `import { Icon } from '${moduleSpec}';\n`;
  if (typeMatch !== null) {
    return src.slice(0, typeMatch.index) + newLine + src.slice(typeMatch.index);
  }

  // 3. Fallback: insert where the removed lucide-react import sat
  const pos = Math.max(0, Math.min(fallbackLinePos, src.length));
  return src.slice(0, pos) + newLine + src.slice(pos);
}

/**
 * Transforms one source file. Returns `{ out, replaced, unmapped, nonJsx }`.
 * Leaves the file untouched if it has no `lucide-react` value imports or hits unmapped/non-JSX uses.
 */
export function transform(src, relPath, contract) {
  const code = blankNonCode(src);
  const importRe = /^[ \t]*import\s+(type\s+)?\{([^}]*)\}\s*from\s*['"]lucide-react['"]\s*;?[ \t]*\r?\n?/gm;
  const lucideImports = [];
  for (const m of src.matchAll(importRe)) {
    // Ignore matches inside comments or strings (blanked out in `code`)
    if (code[m.index + m[0].search(/\S/)] === ' ') continue;
    lucideImports.push(m);
  }
  if (lucideImports.length === 0) {
    return { out: src, replaced: [], unmapped: [], nonJsx: [] };
  }

  const localToCanonical = new Map();
  const unmapped = [];
  const removableRanges = [];
  let firstRemovedAt = -1;

  for (const m of lucideImports) {
    if (m[1] !== undefined) continue; // `import type { ... }` left alone (flagged separately if any)
    if (firstRemovedAt < 0) firstRemovedAt = m.index;
    removableRanges.push([m.index, m.index + m[0].length]);
    for (const raw of (m[2] ?? '').split(',')) {
      const s = raw.trim();
      if (!s || s.startsWith('type ')) continue;
      const asMatch = /^(\w+)\s+as\s+(\w+)$/.exec(s);
      const orig = asMatch ? asMatch[1] : s;
      const local = asMatch ? asMatch[2] : s;
      if (NOT_ICONS.has(orig)) continue;
      const canonical = toContractIconName(orig, contract.aliases);
      if (!contract.names.has(canonical)) {
        unmapped.push({ orig, local, canonical });
      } else {
        localToCanonical.set(local, canonical);
      }
    }
  }

  if (localToCanonical.size === 0 || unmapped.length > 0) {
    return { out: src, replaced: [], unmapped, nonJsx: [] };
  }

  // Collect edits: remove lucide-react import ranges + rewrite every JSX usage of each local name
  const edits = [];
  const replaced = [];
  const nonJsx = [];
  const inRemovedRange = (idx) => removableRanges.some(([a, b]) => idx >= a && idx < b);

  for (const [a, b] of removableRanges) {
    edits.push({ start: a, end: b, text: '' });
  }

  const namesPattern = [...localToCanonical.keys()].sort((a, b) => b.length - a.length).join('|');
  const identRe = new RegExp(`(?<![A-Za-z0-9_$.])(${namesPattern})(?![A-Za-z0-9_$])`, 'g');

  for (const m of code.matchAll(identRe)) {
    const local = m[1];
    const start = m.index;
    const end = start + local.length;
    if (inRemovedRange(start)) continue;

    const canonical = localToCanonical.get(local);
    // Check opening JSX tag `<Local` followed by whitespace, `/`, or `>`
    if (start > 0 && code[start - 1] === '<' && isJsxOpenAt(code, start - 1) && /[\s/>]/.test(code[end] ?? '')) {
      const needsSpaceBeforeClose = code[end] === '/' || code[end] === '>';
      edits.push({
        start: start - 1,
        end,
        text: `<Icon name="${canonical}"${needsSpaceBeforeClose ? ' ' : ''}`,
      });
      replaced.push({ local, canonical });
      continue;
    }
    // Check closing JSX tag `</Local>`
    if (start >= 2 && code[start - 2] === '<' && code[start - 1] === '/' && /[\s>]/.test(code[end] ?? '')) {
      edits.push({ start, end, text: 'Icon' });
      continue;
    }
    nonJsx.push({ local, canonical, index: start });
  }

  if (nonJsx.length > 0) {
    return { out: src, replaced: [], unmapped, nonJsx };
  }

  // Apply edits from back to front so offsets remain valid
  edits.sort((a, b) => b.start - a.start);
  let out = src;
  let adjustedInsertAt = firstRemovedAt;
  for (const edit of edits) {
    out = out.slice(0, edit.start) + edit.text + out.slice(edit.end);
    if (edit.end <= adjustedInsertAt) {
      adjustedInsertAt += edit.text.length - (edit.end - edit.start);
    }
  }

  if (replaced.length > 0) {
    out = ensureIconImport(out, iconImportSource(relPath), adjustedInsertAt);
  }

  return { out, replaced, unmapped, nonJsx };
}

/** Runs the codemod over `root`. Writes files only when `write` is true. */
export function run(root, { write }) {
  const contract = loadIconContract(root);
  const report = { changed: [], replaced: 0, icons: new Map(), unmapped: [], nonJsx: [] };
  for (const relPath of sourceFiles(root)) {
    const full = join(root, relPath);
    const src = readFileSync(full, 'utf8');
    const r = transform(src, relPath, contract);
    for (const u of r.unmapped) report.unmapped.push({ file: relPath, ...u });
    for (const n of r.nonJsx) report.nonJsx.push({ file: relPath, ...n });
    for (const rep of r.replaced) {
      report.replaced += 1;
      report.icons.set(rep.canonical, (report.icons.get(rep.canonical) ?? 0) + 1);
    }
    if (r.out !== src) {
      report.changed.push(relPath);
      if (write) writeFileSync(full, r.out);
    }
  }
  return report;
}

function main(argv) {
  const flags = new Set(argv.filter((a) => a.startsWith('--')));
  const unknown = [...flags].filter((f) => f !== '--check' && f !== '--list');
  const roots = argv.filter((a) => !a.startsWith('--'));
  if (unknown.length > 0 || roots.length > 1) {
    console.error('usage: node scripts/codemods/icons.mjs [--check] [--list] [<repo root>]');
    return 2;
  }
  const root = resolve(roots[0] ?? join(import.meta.dirname, '..', '..'));
  const check = flags.has('--check');
  const report = run(root, { write: !check });
  console.log(`${check ? 'would rewrite' : 'rewrote'} ${report.replaced} icon tags across ${report.changed.length} files (${report.icons.size} distinct icons)`);
  if (flags.has('--list')) {
    for (const f of report.changed) console.log(`  ${String(f)}`);
  }
  for (const u of report.unmapped) console.error(`UNMAPPED ${String(u.file)}: ${String(u.orig)} -> ${String(u.canonical)}`);
  for (const n of report.nonJsx) console.error(`NON-JSX ${String(n.file)}: ${String(n.local)} (${String(n.canonical)})`);
  if (report.unmapped.length > 0 || report.nonJsx.length > 0) return 1;
  return check && report.changed.length > 0 ? 1 : 0;
}

if (import.meta.url === `file://${process.argv[1]}`) process.exitCode = main(process.argv.slice(2));
