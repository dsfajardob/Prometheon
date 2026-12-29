#!/usr/bin/env node
/**
 * Permanent architectural, type-hygiene, selector, and bundle-budget regression guards.
 *
 *   node scripts/check-hardening-guards.mjs [--bundle] [--json] [<repo root>]
 *
 * Checks:
 *   1. DAG     Package dependency DAG invariant (HC6), no relative cross-package escapes,
 *              no unexported deep subpath imports, no prod @prometheon/domain/testing imports.
 *   2. SCC     Zero circular dependencies (runtime and full-graph incl. type-only) via Tarjan SCC
 *              across all 6 workspace packages.
 *   3. HYGIENE Zero explicit `any`, unsafe `as <Type>` assertions (only `as const` allowed),
 *              `@ts-ignore` / `@ts-expect-error`, `oxlint-disable` / `eslint-disable`, and
 *              whole-store `use*Store()` no-selector hooks in `packages/canvas/src/`.
 *   4. BUNDLE  (--bundle) Production `packages/canvas/dist/` eager JS budget, largest initial
 *              chunk budget, lazy-isolation invariants (`@xyflow/react`, `generatedDefinitions`,
 *              `generatedHarnesses`), and zero disallowed `dist/` artifacts.
 *
 * Plain Node ESM, zero external dependencies.
 */
import { existsSync, readdirSync, readFileSync } from 'node:fs';
import { extname, join, relative, resolve, sep } from 'node:path';
import { performance } from 'node:perf_hooks';

export const WORKSPACE_PACKAGES = ['contracts', 'domain', 'ui', 'nodes', 'inspectors', 'canvas'];

export const ALLOWED_WORKSPACE_DEPS = {
  contracts: new Set(),
  domain: new Set(['contracts']),
  ui: new Set(['contracts']),
  nodes: new Set(['contracts', 'ui']),
  inspectors: new Set(['contracts', 'ui']),
  canvas: new Set(['contracts', 'domain', 'ui', 'nodes', 'inspectors']),
};

export const GENERATED_PROD_FILES = new Set([
  'packages/contracts/src/bindings.ts',
  'packages/contracts/src/themeContract.generated.ts',
  'packages/domain/src/generatedDefinitions.ts',
  'packages/domain/src/generatedHarnesses.ts',
  'packages/domain/src/generatedSecretPatterns.ts',
  'packages/ui/src/theming/builtinRuntime.generated.ts',
]);

export const DEFAULT_BUNDLE_BUDGETS = {
  maxEagerJsBytes: 2_000_000,
  maxInitialChunkBytes: 1_720_000,
};

const LAZY_ONLY_EAGER_SIGNATURES = [
  { label: '@xyflow/react', pattern: /react-flow__renderer/ },
  { label: 'generatedDefinitions', pattern: /flows\/tpl_software_factory\.json|BUNDLED_FLOW_TEMPLATES|BUNDLED_FLOW_DEFINITION_FILES/ },
  { label: 'generatedHarnesses', pattern: /harnesses\/ClaudeCode\.json|BUNDLED_HARNESS_DEFINITION_FILES/ },
];

const DISALLOWED_DIST_FILE_RE =
  /(?:\.(?:map|d\.ts|d\.mts|d\.cts|tsbuildinfo)$|(?:^|\/)(?:__tests__|fixtures)\/|\.(?:test|spec)\.[cm]?[jt]sx?$)/;

const REGEX_PREV_KEYWORDS = new Set([
  'return', 'case', 'throw', 'delete', 'void', 'typeof', 'instanceof', 'in', 'of',
  'new', 'await', 'yield', 'else', 'do', 'export', 'default', 'extends', 'as', 'satisfies',
]);

const EXPR_END_KEYWORDS = new Set(['true', 'false', 'null', 'this', 'super', 'undefined']);
const ANY_TYPE_PREV_PUNCT = new Set([':', '<', '|', '&']);
const ANY_TYPE_PREV_KW = new Set(['as', 'is', 'readonly', 'satisfies', 'extends']);
const AS_DECL_PREV_KW = new Set(['const', 'let', 'var', 'function', 'class', 'interface', 'type', 'enum', 'import', 'export', 'catch']);
const AS_NEXT_NON_TYPE_PUNCT = new Set([':', '?', ',', ')', '}', ';', '=']);

const byText = (a, b) => (a < b ? -1 : a > b ? 1 : 0);
const toPosix = (p) => p.split(sep).join('/');

function isIdentStart(ch) {
  return (ch >= 'a' && ch <= 'z') || (ch >= 'A' && ch <= 'Z') || ch === '_' || ch === '$';
}

function isIdentPart(ch) {
  return isIdentStart(ch) || (ch >= '0' && ch <= '9');
}

function isTestOrFixturePath(relPosix) {
  return (
    /\.(?:test|spec)\.[cm]?[jt]sx?$/.test(relPosix) ||
    /(?:^|\/)(?:__tests__|testing)\//.test(relPosix)
  );
}

function walkProdSourceFiles(rootDir, pkg) {
  const srcRoot = join(rootDir, 'packages', pkg, 'src');
  if (!existsSync(srcRoot)) return [];
  const out = [];
  const walk = (dir) => {
    for (const ent of readdirSync(dir, { withFileTypes: true }).sort((a, b) => byText(a.name, b.name))) {
      if (ent.name === 'node_modules' || ent.name === 'dist') continue;
      const full = join(dir, ent.name);
      const relPosix = toPosix(relative(rootDir, full));
      if (ent.isDirectory()) {
        if (ent.name === '__tests__' || ent.name === 'testing') continue;
        walk(full);
      } else if (ent.isFile() && /\.[cm]?tsx?$/.test(ent.name) && !isTestOrFixturePath(relPosix)) {
        out.push({ pkg, full, rel: relPosix });
      }
    }
  };
  walk(srcRoot);
  return out;
}

/**
 * Single-pass TS/TSX lexer collecting code tokens and comment tokens while properly skipping
 * strings, template literal text, regex literals, and JSX text/attributes so natural prose
 * never produces false positives.
 */
export function lexTypeScript(src, isTsx) {
  const n = src.length;
  const tokens = [];
  const comments = [];
  const stack = [{ mode: 'code', braceDepth: 0 }];
  let i = 0;
  let line = 1;

  const prevTok = () => (tokens.length > 0 ? tokens[tokens.length - 1] : null);

  const canStartJsx = () => {
    if (!isTsx) return false;
    const p = prevTok();
    if (!p) return true;
    if (p.type === 'punct') {
      return [
        '(', '[', '{', ',', ';', ':', '?', '=', '=>', '&&', '||', '??', '!', '+', '-', '*', '/', '%',
        '==', '===', '!=', '!==', '<', '<=', '>', '>=', '...', '?:',
      ].includes(p.value);
    }
    if (p.type === 'ident') {
      return ['return', 'case', 'default', 'yield', 'await', 'throw', 'else', 'do'].includes(p.value);
    }
    return false;
  };

  const looksLikeJsxOpen = (pos) => {
    if (!canStartJsx()) return false;
    if (src[pos + 1] === '>') return true;
    if (!isIdentStart(src[pos + 1] || '')) return false;
    let j = pos + 1;
    while (j < n && (isIdentPart(src[j]) || src[j] === '.' || src[j] === '-')) j += 1;
    const tag = src.slice(pos + 1, j);
    const ch = src[j] || '';
    if (ch === ',') return false;
    if (ch === '>') {
      let k = j + 1;
      while (k < n && (src[k] === ' ' || src[k] === '\t')) k += 1;
      if (src[k] === '(' && /^[A-Z][A-Za-z0-9_]*$/.test(tag)) {
        let depth = 0;
        let m = k;
        while (m < n && m < k + 400) {
          if (src[m] === '(') depth += 1;
          else if (src[m] === ')') {
            depth -= 1;
            if (depth === 0) {
              let r = m + 1;
              while (r < n && /\s/.test(src[r])) r += 1;
              if (src.slice(r, r + 2) === '=>' || src[r] === ':') return false;
              break;
            }
          }
          m += 1;
        }
      }
      return true;
    }
    if (ch === '/' && src[j + 1] === '>') return true;
    if (ch === ' ' || ch === '\t' || ch === '\n' || ch === '\r') {
      let k = j;
      while (k < n && /\s/.test(src[k])) k += 1;
      if (src.slice(k, k + 7) === 'extends' && !isIdentPart(src[k + 7] || '')) return false;
      const nextCh = src[k] || '';
      return isIdentStart(nextCh) || nextCh === '{' || nextCh === '/' || nextCh === '>';
    }
    return false;
  };

  const canStartRegex = () => {
    const p = prevTok();
    if (!p) return true;
    if (p.type === 'ident') return REGEX_PREV_KEYWORDS.has(p.value);
    if (p.type === 'punct') return ![')', ']', '++', '--', '}'].includes(p.value);
    return false;
  };

  while (i < n) {
    const top = stack[stack.length - 1];

    if (top.mode === 'jsx-children') {
      const ch = src[i];
      if (ch === '{') {
        tokens.push({ type: 'punct', value: '{', line });
        stack.push({ mode: 'jsx-expr', braceDepth: 1 });
        i += 1;
        continue;
      }
      if (ch === '<') {
        if (src[i + 1] === '/') {
          let j = i + 2;
          while (j < n && src[j] !== '>') {
            if (src[j] === '\n') line += 1;
            j += 1;
          }
          if (j < n && src[j] === '>') j += 1;
          tokens.push({ type: 'jsx-close', value: src.slice(i, j), line });
          stack.pop();
          i = j;
          continue;
        }
        if (src[i + 1] === '>') {
          tokens.push({ type: 'jsx-open', value: '<>', line });
          stack.push({ mode: 'jsx-children', tagName: '' });
          i += 2;
          continue;
        }
        if (isIdentStart(src[i + 1] || '')) {
          let j = i + 1;
          while (j < n && (isIdentPart(src[j]) || src[j] === '.' || src[j] === '-')) j += 1;
          const tagName = src.slice(i + 1, j);
          tokens.push({ type: 'jsx-open', value: `<${tagName}`, line });
          stack.push({ mode: 'jsx-tag', tagName });
          i = j;
          continue;
        }
      }
      if (ch === '\n') line += 1;
      i += 1;
      continue;
    }

    if (top.mode === 'jsx-tag') {
      const ch = src[i];
      if (ch === ' ' || ch === '\t' || ch === '\r' || ch === '\n') {
        if (ch === '\n') line += 1;
        i += 1;
        continue;
      }
      if (ch === '/' && src[i + 1] === '/') {
        const start = i;
        while (i < n && src[i] !== '\n') i += 1;
        comments.push({ kind: 'line', value: src.slice(start, i), line });
        continue;
      }
      if (ch === '/' && src[i + 1] === '*') {
        const start = i;
        const startLine = line;
        i += 2;
        while (i < n && !(src[i] === '*' && src[i + 1] === '/')) {
          if (src[i] === '\n') line += 1;
          i += 1;
        }
        if (i < n) i += 2;
        comments.push({ kind: 'block', value: src.slice(start, i), line: startLine });
        continue;
      }
      if (ch === '/' && src[i + 1] === '>') {
        tokens.push({ type: 'jsx-self-close', value: '/>', line });
        stack.pop();
        i += 2;
        continue;
      }
      if (ch === '>') {
        tokens.push({ type: 'jsx-tag-end', value: '>', line });
        top.mode = 'jsx-children';
        i += 1;
        continue;
      }
      if (ch === '{') {
        tokens.push({ type: 'punct', value: '{', line });
        stack.push({ mode: 'jsx-expr', braceDepth: 1 });
        i += 1;
        continue;
      }
      if (ch === '"' || ch === "'") {
        const quote = ch;
        const start = i;
        const startLine = line;
        i += 1;
        while (i < n && src[i] !== quote) {
          if (src[i] === '\n') line += 1;
          i += 1;
        }
        if (i < n) i += 1;
        tokens.push({ type: 'string', value: src.slice(start, i), line: startLine });
        continue;
      }
      if (isIdentStart(ch)) {
        const start = i;
        while (i < n && (isIdentPart(src[i]) || src[i] === '-' || src[i] === ':')) i += 1;
        tokens.push({ type: 'jsx-attr', value: src.slice(start, i), line });
        continue;
      }
      if (ch === '<') {
        let depth = 1;
        i += 1;
        while (i < n && depth > 0) {
          if (src[i] === '\n') line += 1;
          if (src[i] === '<') depth += 1;
          else if (src[i] === '>') depth -= 1;
          i += 1;
        }
        continue;
      }
      i += 1;
      continue;
    }

    const ch = src[i];
    if (ch === ' ' || ch === '\t' || ch === '\r' || ch === '\n') {
      if (ch === '\n') line += 1;
      i += 1;
      continue;
    }
    if (ch === '/' && src[i + 1] === '/') {
      const start = i;
      while (i < n && src[i] !== '\n') i += 1;
      comments.push({ kind: 'line', value: src.slice(start, i), line });
      continue;
    }
    if (ch === '/' && src[i + 1] === '*') {
      const start = i;
      const startLine = line;
      i += 2;
      while (i < n && !(src[i] === '*' && src[i + 1] === '/')) {
        if (src[i] === '\n') line += 1;
        i += 1;
      }
      if (i < n) i += 2;
      comments.push({ kind: 'block', value: src.slice(start, i), line: startLine });
      continue;
    }
    if (ch === '"' || ch === "'") {
      const quote = ch;
      const start = i;
      const startLine = line;
      i += 1;
      while (i < n && src[i] !== quote) {
        if (src[i] === '\\') {
          if (src[i + 1] === '\n') line += 1;
          i += 2;
          continue;
        }
        if (src[i] === '\n') break;
        i += 1;
      }
      if (i < n && src[i] === quote) i += 1;
      tokens.push({ type: 'string', value: src.slice(start, i), line: startLine });
      continue;
    }
    if (ch === '`') {
      const start = i;
      const startLine = line;
      i += 1;
      while (i < n && src[i] !== '`') {
        if (src[i] === '\\') {
          if (src[i + 1] === '\n') line += 1;
          i += 2;
          continue;
        }
        if (src[i] === '$' && src[i + 1] === '{') {
          tokens.push({ type: 'template-head', value: src.slice(start, i), line: startLine });
          i += 2;
          stack.push({ mode: 'template-expr', braceDepth: 1 });
          break;
        }
        if (src[i] === '\n') line += 1;
        i += 1;
      }
      if (stack[stack.length - 1].mode === 'template-expr') continue;
      if (i < n && src[i] === '`') i += 1;
      tokens.push({ type: 'template', value: src.slice(start, i), line: startLine });
      continue;
    }
    if (ch === '}' && top.mode === 'template-expr' && top.braceDepth === 1) {
      stack.pop();
      i += 1;
      const start = i;
      const startLine = line;
      let hitExpr = false;
      while (i < n && src[i] !== '`') {
        if (src[i] === '\\') {
          if (src[i + 1] === '\n') line += 1;
          i += 2;
          continue;
        }
        if (src[i] === '$' && src[i + 1] === '{') {
          tokens.push({ type: 'template-mid', value: src.slice(start, i), line: startLine });
          i += 2;
          stack.push({ mode: 'template-expr', braceDepth: 1 });
          hitExpr = true;
          break;
        }
        if (src[i] === '\n') line += 1;
        i += 1;
      }
      if (hitExpr) continue;
      if (i < n && src[i] === '`') i += 1;
      tokens.push({ type: 'template-tail', value: src.slice(start, i), line: startLine });
      continue;
    }
    if (ch === '/' && canStartRegex()) {
      const start = i;
      const startLine = line;
      let j = i + 1;
      let inClass = false;
      let valid = false;
      while (j < n && src[j] !== '\n') {
        if (src[j] === '\\') {
          j += 2;
          continue;
        }
        if (src[j] === '[') inClass = true;
        else if (src[j] === ']') inClass = false;
        else if (src[j] === '/' && !inClass) {
          j += 1;
          while (j < n && /[a-z]/i.test(src[j])) j += 1;
          valid = true;
          break;
        }
        j += 1;
      }
      if (valid) {
        tokens.push({ type: 'regex', value: src.slice(start, j), line: startLine });
        i = j;
        continue;
      }
    }
    if (ch === '<' && looksLikeJsxOpen(i)) {
      if (src[i + 1] === '>') {
        tokens.push({ type: 'jsx-open', value: '<>', line });
        stack.push({ mode: 'jsx-children', tagName: '' });
        i += 2;
        continue;
      }
      let j = i + 1;
      while (j < n && (isIdentPart(src[j]) || src[j] === '.' || src[j] === '-')) j += 1;
      const tagName = src.slice(i + 1, j);
      tokens.push({ type: 'jsx-open', value: `<${tagName}`, line });
      stack.push({ mode: 'jsx-tag', tagName });
      i = j;
      continue;
    }
    if (ch === '{') {
      top.braceDepth += 1;
      tokens.push({ type: 'punct', value: '{', line });
      i += 1;
      continue;
    }
    if (ch === '}') {
      if (top.mode === 'jsx-expr' && top.braceDepth === 1) {
        stack.pop();
        tokens.push({ type: 'punct', value: '}', line });
        i += 1;
        continue;
      }
      if (top.braceDepth > 0) top.braceDepth -= 1;
      tokens.push({ type: 'punct', value: '}', line });
      i += 1;
      continue;
    }
    if (isIdentStart(ch)) {
      const start = i;
      while (i < n && isIdentPart(src[i])) i += 1;
      tokens.push({ type: 'ident', value: src.slice(start, i), line });
      continue;
    }
    if ((ch >= '0' && ch <= '9') || (ch === '.' && src[i + 1] >= '0' && src[i + 1] <= '9')) {
      const start = i;
      while (i < n && /[0-9a-zA-Z._]/.test(src[i])) i += 1;
      tokens.push({ type: 'number', value: src.slice(start, i), line });
      continue;
    }
    const three = src.slice(i, i + 3);
    if (['===', '!==', '...', '??=', '&&=', '||=', '>>>', '**='].includes(three)) {
      tokens.push({ type: 'punct', value: three, line });
      i += 3;
      continue;
    }
    const two = src.slice(i, i + 2);
    if (['=>', '==', '!=', '<=', '>=', '&&', '||', '??', '?.', '++', '--', '+=', '-=', '*=', '/=', '%=', '**', '<<', '>>'].includes(two)) {
      tokens.push({ type: 'punct', value: two, line });
      i += 2;
      continue;
    }
    tokens.push({ type: 'punct', value: ch, line });
    i += 1;
  }

  return { tokens, comments };
}

function unquote(tok) {
  return tok && tok.type === 'string' ? tok.value.slice(1, -1) : null;
}

/** Extracts static imports, re-exports, side-effect imports, and dynamic imports from tokens. */
function extractModuleEdges(tokens) {
  const edges = [];
  const importExportTokenIndices = new Set();
  const n = tokens.length;

  for (let i = 0; i < n; i += 1) {
    const t = tokens[i];
    const prev = i > 0 ? tokens[i - 1] : null;

    // Dynamic import('...')
    if (t.type === 'ident' && t.value === 'import' && prev?.value !== '.' && tokens[i + 1]?.value === '(') {
      const spec = unquote(tokens[i + 2]);
      if (spec !== null) {
        edges.push({ spec, line: t.line, typeOnly: false, kind: 'dynamic' });
      }
      continue;
    }

    // Static import statement
    if (
      t.type === 'ident' &&
      t.value === 'import' &&
      prev?.value !== '.' &&
      tokens[i + 1]?.value !== '(' &&
      tokens[i + 1]?.value !== '.'
    ) {
      const startLine = t.line;
      let j = i + 1;
      if (tokens[j]?.type === 'string') {
        const spec = unquote(tokens[j]);
        if (spec !== null) edges.push({ spec, line: startLine, typeOnly: false, kind: 'side-effect' });
        i = j;
        continue;
      }
      let stmtTypeOnly = false;
      if (
        tokens[j]?.type === 'ident' &&
        tokens[j].value === 'type' &&
        tokens[j + 1]?.value !== 'from' &&
        tokens[j + 1]?.value !== ','
      ) {
        stmtTypeOnly = true;
        j += 1;
      }
      let hasDefault = false;
      let hasNamespace = false;
      let namedCount = 0;
      let allNamedTypeOnly = true;
      while (j < n && !(tokens[j].type === 'ident' && tokens[j].value === 'from')) {
        importExportTokenIndices.add(j);
        if (tokens[j].value === '*') {
          hasNamespace = true;
          allNamedTypeOnly = false;
          j += 1;
          if (tokens[j]?.value === 'as') {
            importExportTokenIndices.add(j);
            j += 2;
          }
        } else if (tokens[j].value === '{') {
          j += 1;
          while (j < n && tokens[j].value !== '}') {
            importExportTokenIndices.add(j);
            if (tokens[j].value === ',') {
              j += 1;
              continue;
            }
            let itemType = false;
            if (
              tokens[j].type === 'ident' &&
              tokens[j].value === 'type' &&
              tokens[j + 1]?.value !== 'as' &&
              tokens[j + 1]?.value !== ',' &&
              tokens[j + 1]?.value !== '}'
            ) {
              itemType = true;
              j += 1;
            }
            if (tokens[j]?.type === 'ident') {
              namedCount += 1;
              if (!itemType) allNamedTypeOnly = false;
              j += 1;
              if (tokens[j]?.value === 'as') {
                importExportTokenIndices.add(j);
                j += 2;
              }
            } else {
              j += 1;
            }
          }
          if (tokens[j]?.value === '}') {
            importExportTokenIndices.add(j);
            j += 1;
          }
        } else if (tokens[j].type === 'ident' && tokens[j].value !== 'as') {
          hasDefault = true;
          allNamedTypeOnly = false;
          j += 1;
        } else {
          j += 1;
        }
      }
      if (tokens[j]?.value === 'from' && tokens[j + 1]?.type === 'string') {
        const spec = unquote(tokens[j + 1]);
        const isTypeOnly =
          stmtTypeOnly || (!hasDefault && !hasNamespace && namedCount > 0 && allNamedTypeOnly);
        if (spec !== null) edges.push({ spec, line: startLine, typeOnly: isTypeOnly, kind: 'static' });
        i = j + 1;
      }
      continue;
    }

    // Export clause / re-export: export [type] { ... } [from '...'] | export [type] * [as ns] from '...'
    if (t.type === 'ident' && t.value === 'export' && prev?.value !== '.') {
      const startLine = t.line;
      let j = i + 1;
      let stmtTypeOnly = false;
      if (
        tokens[j]?.type === 'ident' &&
        tokens[j].value === 'type' &&
        (tokens[j + 1]?.value === '{' || tokens[j + 1]?.value === '*')
      ) {
        stmtTypeOnly = true;
        j += 1;
      }
      if (tokens[j]?.value === '*') {
        importExportTokenIndices.add(j);
        j += 1;
        if (tokens[j]?.value === 'as') {
          importExportTokenIndices.add(j);
          j += 2;
        }
        if (tokens[j]?.value === 'from' && tokens[j + 1]?.type === 'string') {
          const spec = unquote(tokens[j + 1]);
          if (spec !== null) edges.push({ spec, line: startLine, typeOnly: stmtTypeOnly, kind: 'reexport' });
          i = j + 1;
        }
        continue;
      }
      if (tokens[j]?.value === '{') {
        let namedCount = 0;
        let allNamedTypeOnly = true;
        j += 1;
        while (j < n && tokens[j].value !== '}') {
          importExportTokenIndices.add(j);
          if (tokens[j].value === ',') {
            j += 1;
            continue;
          }
          let itemType = false;
          if (
            tokens[j].type === 'ident' &&
            tokens[j].value === 'type' &&
            tokens[j + 1]?.value !== 'as' &&
            tokens[j + 1]?.value !== ',' &&
            tokens[j + 1]?.value !== '}'
          ) {
            itemType = true;
            j += 1;
          }
          if (tokens[j]?.type === 'ident') {
            namedCount += 1;
            if (!itemType) allNamedTypeOnly = false;
            j += 1;
            if (tokens[j]?.value === 'as') {
              importExportTokenIndices.add(j);
              j += 2;
            }
          } else {
            j += 1;
          }
        }
        if (tokens[j]?.value === '}') {
          importExportTokenIndices.add(j);
          j += 1;
        }
        if (tokens[j]?.value === 'from' && tokens[j + 1]?.type === 'string') {
          const spec = unquote(tokens[j + 1]);
          const isTypeOnly = stmtTypeOnly || (namedCount > 0 && allNamedTypeOnly);
          if (spec !== null) edges.push({ spec, line: startLine, typeOnly: isTypeOnly, kind: 'reexport' });
          i = j + 1;
        }
      }
    }
  }

  return { edges, importExportTokenIndices };
}

function readPackageExports(rootDir) {
  const byPkg = new Map();
  for (const pkg of WORKSPACE_PACKAGES) {
    const pkgJsonPath = join(rootDir, 'packages', pkg, 'package.json');
    if (!existsSync(pkgJsonPath)) {
      byPkg.set(pkg, new Set(['.']));
      continue;
    }
    const raw = JSON.parse(readFileSync(pkgJsonPath, 'utf8'));
    const exportsField = raw.exports;
    const allowed = new Set(['.']);
    if (exportsField && typeof exportsField === 'object' && !Array.isArray(exportsField)) {
      for (const key of Object.keys(exportsField)) {
        if (key === '.' || key.startsWith('./')) allowed.add(key);
      }
    }
    byPkg.set(pkg, allowed);
  }
  return byPkg;
}

function resolveLocalModule(fromFull, spec, fileSet) {
  if (!spec.startsWith('./') && !spec.startsWith('../')) return null;
  const base = resolve(fromFull, '..', spec);
  const candidates = [
    base,
    `${base}.ts`,
    `${base}.tsx`,
    `${base}.mts`,
    join(base, 'index.ts'),
    join(base, 'index.tsx'),
  ];
  for (const cand of candidates) {
    if (fileSet.has(cand)) return cand;
  }
  return null;
}

function findSccs(adj) {
  let index = 0;
  const indices = new Map();
  const lowlink = new Map();
  const stack = [];
  const onStack = new Set();
  const sccs = [];

  const strongConnect = (v) => {
    indices.set(v, index);
    lowlink.set(v, index);
    index += 1;
    stack.push(v);
    onStack.add(v);

    for (const w of adj.get(v) ?? []) {
      if (!indices.has(w)) {
        strongConnect(w);
        lowlink.set(v, Math.min(lowlink.get(v), lowlink.get(w)));
      } else if (onStack.has(w)) {
        lowlink.set(v, Math.min(lowlink.get(v), indices.get(w)));
      }
    }

    if (lowlink.get(v) === indices.get(v)) {
      const comp = [];
      let w;
      do {
        w = stack.pop();
        onStack.delete(w);
        comp.push(w);
      } while (w !== v);
      if (comp.length > 1 || adj.get(v)?.has(v)) {
        sccs.push(comp.sort(byText));
      }
    }
  };

  for (const v of [...adj.keys()].sort(byText)) {
    if (!indices.has(v)) strongConnect(v);
  }
  return sccs;
}

function isInsideMappedTypeKeyRemap(tokens, idx) {
  // Detects `[K in ... as ...]` where an unmatched `[` precedes `as` and `in` appeared after `[`.
  let bracketDepth = 0;
  let sawIn = false;
  for (let k = idx - 1; k >= 0 && k >= idx - 24; k -= 1) {
    const val = tokens[k].value;
    if (val === ']') bracketDepth += 1;
    else if (val === '[') {
      if (bracketDepth === 0) return sawIn;
      bracketDepth -= 1;
    } else if (bracketDepth === 0 && tokens[k].type === 'ident' && val === 'in') {
      sawIn = true;
    } else if (bracketDepth === 0 && (val === ';' || val === '{' || val === '}')) {
      return false;
    }
  }
  return false;
}

function isLikelyTypeArgComma(tokens, idx) {
  // True when `any` follows `,` inside `<...>` generic type arguments.
  let angleDepth = 0;
  for (let k = idx - 1; k >= 0 && k >= idx - 32; k -= 1) {
    const val = tokens[k].value;
    if (val === '>') angleDepth += 1;
    else if (val === '<') {
      if (angleDepth === 0) return true;
      angleDepth -= 1;
    } else if (angleDepth === 0 && (val === ';' || val === '{' || val === '}' || val === '(')) {
      return false;
    }
  }
  return false;
}

function isTypeAliasEquals(tokens, idx) {
  // Detects `type Foo = any` or `type Foo<T> = any`
  for (let k = idx - 2; k >= 0 && k >= idx - 20; k -= 1) {
    const t = tokens[k];
    if (t.type === 'ident' && t.value === 'type') return true;
    if (t.value === ';' || t.value === '{' || t.value === '}' || t.value === 'const' || t.value === 'let') {
      return false;
    }
  }
  return false;
}

function isTokenExprEnd(tok) {
  if (!tok) return false;
  if (tok.type === 'number' || tok.type === 'string' || tok.type === 'template' || tok.type === 'template-tail' || tok.type === 'regex' || tok.type === 'jsx-close' || tok.type === 'jsx-self-close') {
    return true;
  }
  if (tok.type === 'punct') return [')', ']', '}', '++', '--'].includes(tok.value);
  if (tok.type === 'ident') return !AS_DECL_PREV_KW.has(tok.value) || EXPR_END_KEYWORDS.has(tok.value);
  return false;
}

function scanHygieneViolations(file, tokens, comments, importExportTokenIndices) {
  const violations = [];

  for (const c of comments) {
    if (/@ts-(?:ignore|expect-error)\b/.test(c.value)) {
      const m = /@ts-(?:ignore|expect-error)\b/.exec(c.value);
      violations.push({
        file: file.rel,
        line: c.line,
        rule: 'TS-DIRECTIVE',
        message: `forbidden TypeScript suppression directive "${m[0]}"`,
      });
    }
    if (/\b(?:oxlint|eslint)-disable(?:-next-line|-line)?\b/.test(c.value)) {
      const m = /\b(?:oxlint|eslint)-disable(?:-next-line|-line)?\b/.exec(c.value);
      violations.push({
        file: file.rel,
        line: c.line,
        rule: 'LINT-DISABLE',
        message: `forbidden lint suppression directive "${m[0]}"`,
      });
    }
  }

  for (let i = 0; i < tokens.length; i += 1) {
    const tok = tokens[i];
    const prev = i > 0 ? tokens[i - 1] : null;
    const next = i + 1 < tokens.length ? tokens[i + 1] : null;

    // 1. Explicit `any`
    if (tok.type === 'ident' && tok.value === 'any') {
      const notMemberOrKey = prev?.value !== '.' && prev?.value !== '?.' && next?.value !== ':';
      const inTypePosition =
        (prev?.type === 'punct' && ANY_TYPE_PREV_PUNCT.has(prev.value)) ||
        (prev?.type === 'ident' && ANY_TYPE_PREV_KW.has(prev.value)) ||
        (prev?.value === ',' && isLikelyTypeArgComma(tokens, i)) ||
        (prev?.value === '=' && isTypeAliasEquals(tokens, i)) ||
        (prev?.value === '=>' &&
          (next === null ||
            next.line > tok.line ||
            [';', ',', ')', '>', '|', '&', '['].includes(next.value)));
      if (notMemberOrKey && inTypePosition) {
        violations.push({
          file: file.rel,
          line: tok.line,
          rule: 'NO-ANY',
          message: 'forbidden explicit `any` type annotation or cast',
        });
      }
      continue;
    }

    // 2. Unsafe `as <Type>` assertion (only `as const` is allowed)
    if (
      tok.type === 'ident' &&
      tok.value === 'as' &&
      !importExportTokenIndices.has(i) &&
      prev?.value !== '.' &&
      prev?.value !== '?.' &&
      !(next?.type === 'punct' && AS_NEXT_NON_TYPE_PUNCT.has(next.value)) &&
      !(next?.type === 'ident' && next.value === 'const') &&
      isTokenExprEnd(prev) &&
      !isInsideMappedTypeKeyRemap(tokens, i)
    ) {
      violations.push({
        file: file.rel,
        line: tok.line,
        rule: 'NO-AS-CAST',
        message: `forbidden type assertion \`as ${next?.value ?? '<type>'}\` (only \`as const\` is allowed)`,
      });
      continue;
    }

    // 3. Whole-store `use*Store()` no-selector hook in packages/canvas/src/
    if (
      file.pkg === 'canvas' &&
      tok.type === 'ident' &&
      /^use[A-Z][A-Za-z0-9]*Store$/.test(tok.value) &&
      prev?.value !== '.' &&
      prev?.value !== '?.' &&
      prev?.value !== 'function' &&
      !importExportTokenIndices.has(i)
    ) {
      let j = i + 1;
      if (tokens[j]?.value === '<') {
        let depth = 1;
        j += 1;
        while (j < tokens.length && depth > 0) {
          if (tokens[j].value === '<') depth += 1;
          else if (tokens[j].value === '>') depth -= 1;
          j += 1;
        }
      }
      if (tokens[j]?.value === '(' && tokens[j + 1]?.value === ')') {
        violations.push({
          file: file.rel,
          line: tok.line,
          rule: 'NO-WHOLE-STORE',
          message: `whole-store subscription \`${tok.value}()\` without a selector causes render cascades`,
        });
      }
    }
  }

  return violations;
}

function parseFilesOnce(rootDir) {
  const pkgExports = readPackageExports(rootDir);
  const byPkg = new Map();
  const parsed = [];
  for (const pkg of WORKSPACE_PACKAGES) {
    const files = walkProdSourceFiles(rootDir, pkg);
    byPkg.set(pkg, files);
    for (const file of files) {
      const src = readFileSync(file.full, 'utf8');
      const isTsx = extname(file.full) === '.tsx';
      const { tokens, comments } = lexTypeScript(src, isTsx);
      const { edges, importExportTokenIndices } = extractModuleEdges(tokens);
      parsed.push({ file, tokens, comments, edges, importExportTokenIndices });
    }
  }
  return { pkgExports, byPkg, parsed };
}

export function checkPackageDag(rootDir, precomputed = null) {
  const { pkgExports, parsed } = precomputed ?? parseFilesOnce(rootDir);
  const violations = [];

  for (const { file, edges } of parsed) {
    const pkgSrcRoot = resolve(rootDir, 'packages', file.pkg, 'src');
    const allowedDeps = ALLOWED_WORKSPACE_DEPS[file.pkg];

    for (const edge of edges) {
      const spec = edge.spec;

      if (spec === '@prometheon/domain/testing' || spec.startsWith('@prometheon/domain/testing/')) {
        violations.push({
          file: file.rel,
          line: edge.line,
          rule: 'DAG-TESTING-IMPORT',
          message: `production module must not import test-only entrypoint "${spec}"`,
        });
        continue;
      }

      if (spec.startsWith('@prometheon/')) {
        const rest = spec.slice('@prometheon/'.length);
        const slashIdx = rest.indexOf('/');
        const targetPkg = slashIdx === -1 ? rest : rest.slice(0, slashIdx);
        const subpath = slashIdx === -1 ? '.' : `./${rest.slice(slashIdx + 1)}`;

        if (targetPkg === file.pkg) {
          violations.push({
            file: file.rel,
            line: edge.line,
            rule: 'DAG-SELF-IMPORT',
            message: `package "${file.pkg}" should use relative imports instead of "${spec}"`,
          });
          continue;
        }
        if (!allowedDeps.has(targetPkg)) {
          violations.push({
            file: file.rel,
            line: edge.line,
            rule: 'DAG-VIOLATION',
            message: `package "${file.pkg}" must not import "@prometheon/${targetPkg}" (allowed: ${[...allowedDeps].join(', ') || 'none'})`,
          });
          continue;
        }
        const exportedSubpaths = pkgExports.get(targetPkg) ?? new Set(['.']);
        if (!exportedSubpaths.has(subpath)) {
          violations.push({
            file: file.rel,
            line: edge.line,
            rule: 'DAG-DEEP-IMPORT',
            message: `deep subpath import "${spec}" bypasses packages/${targetPkg}/package.json exports`,
          });
        }
        continue;
      }

      if (spec.startsWith('./') || spec.startsWith('../')) {
        const resolvedTarget = resolve(file.full, '..', spec);
        const relToPkgSrc = relative(pkgSrcRoot, resolvedTarget);
        if (relToPkgSrc.startsWith('..') || relToPkgSrc === '..') {
          violations.push({
            file: file.rel,
            line: edge.line,
            rule: 'DAG-RELATIVE-ESCAPE',
            message: `relative import "${spec}" escapes packages/${file.pkg}/src/`,
          });
        }
      }
    }
  }

  return { ok: violations.length === 0, violations };
}

export function checkCircularDependencies(rootDir, precomputed = null) {
  const { byPkg, parsed } = precomputed ?? parseFilesOnce(rootDir);
  const violations = [];
  const summaryByPackage = {};

  for (const pkg of WORKSPACE_PACKAGES) {
    const pkgFiles = byPkg.get(pkg) ?? [];
    const fileSet = new Set(pkgFiles.map((f) => f.full));
    const runtimeEdges = new Map(pkgFiles.map((f) => [f.full, new Set()]));
    const fullEdges = new Map(pkgFiles.map((f) => [f.full, new Set()]));
    const relByFull = new Map(pkgFiles.map((f) => [f.full, f.rel]));

    for (const item of parsed) {
      if (item.file.pkg !== pkg) continue;
      for (const edge of item.edges) {
        const target = resolveLocalModule(item.file.full, edge.spec, fileSet);
        if (!target) continue;
        fullEdges.get(item.file.full).add(target);
        if (!edge.typeOnly) {
          runtimeEdges.get(item.file.full).add(target);
        }
      }
    }

    const runtimeSccs = findSccs(runtimeEdges).map((comp) => comp.map((f) => relByFull.get(f)));
    const fullSccs = findSccs(fullEdges).map((comp) => comp.map((f) => relByFull.get(f)));
    summaryByPackage[pkg] = {
      files: pkgFiles.length,
      runtimeSccs: runtimeSccs.length,
      fullSccs: fullSccs.length,
    };

    for (const comp of runtimeSccs) {
      violations.push({
        file: comp[0],
        line: 1,
        rule: 'SCC-RUNTIME',
        message: `runtime circular dependency in @prometheon/${pkg}: ${comp.join(' <-> ')}`,
      });
    }
    const runtimeKeys = new Set(runtimeSccs.map((c) => c.join('|')));
    for (const comp of fullSccs) {
      if (runtimeKeys.has(comp.join('|'))) continue;
      violations.push({
        file: comp[0],
        line: 1,
        rule: 'SCC-TYPE-ONLY',
        message: `type-only circular dependency in @prometheon/${pkg}: ${comp.join(' <-> ')}`,
      });
    }
  }

  return { ok: violations.length === 0, summaryByPackage, violations };
}

export function checkTypeLintAndStoreTraps(rootDir, precomputed = null) {
  const { parsed } = precomputed ?? parseFilesOnce(rootDir);
  const violations = [];

  for (const { file, tokens, comments, importExportTokenIndices } of parsed) {
    if (GENERATED_PROD_FILES.has(file.rel)) continue;
    violations.push(...scanHygieneViolations(file, tokens, comments, importExportTokenIndices));
  }

  return { ok: violations.length === 0, violations };
}

function walkAllFiles(dir, out = []) {
  for (const ent of readdirSync(dir, { withFileTypes: true }).sort((a, b) => byText(a.name, b.name))) {
    const full = join(dir, ent.name);
    if (ent.isDirectory()) walkAllFiles(full, out);
    else if (ent.isFile()) out.push(full);
  }
  return out;
}

export function checkProductionBundle(rootDir, options = {}) {
  const budgets = { ...DEFAULT_BUNDLE_BUDGETS, ...options };
  const distDir = join(rootDir, 'packages', 'canvas', 'dist');
  const indexHtmlPath = join(distDir, 'index.html');
  const violations = [];

  if (!existsSync(indexHtmlPath)) {
    violations.push({
      file: 'packages/canvas/dist/index.html',
      line: 1,
      rule: 'BUNDLE-MISSING',
      message: 'missing production build output; run `(cd packages/canvas && ../../node_modules/.bin/vite build)` first',
    });
    return {
      ok: false,
      totalEagerJsBytes: 0,
      largestChunkBytes: 0,
      eagerChunks: [],
      distFileCount: 0,
      violations,
    };
  }

  const html = readFileSync(indexHtmlPath, 'utf8');
  const eagerSet = new Set();
  for (const match of html.matchAll(/(?:src|href)=["']([^"']+\.js)["']/g)) {
    const rel = match[1].replace(/^\.\//, '').replace(/^\//, '');
    eagerSet.add(rel);
  }

  let totalEagerJsBytes = 0;
  let largestChunkBytes = 0;
  let largestChunkRel = '';
  const eagerChunks = [];

  for (const rel of [...eagerSet].sort(byText)) {
    const full = join(distDir, rel);
    if (!existsSync(full)) {
      violations.push({
        file: `packages/canvas/dist/${rel}`,
        line: 1,
        rule: 'BUNDLE-MISSING-CHUNK',
        message: `dist/index.html references missing eager JS chunk "${rel}"`,
      });
      continue;
    }
    const content = readFileSync(full, 'utf8');
    const bytes = Buffer.byteLength(content, 'utf8');
    totalEagerJsBytes += bytes;
    if (bytes > largestChunkBytes) {
      largestChunkBytes = bytes;
      largestChunkRel = rel;
    }
    eagerChunks.push({ file: rel, bytes });

    if (/(?:^|\/)xyflow-/i.test(rel)) {
      violations.push({
        file: `packages/canvas/dist/${rel}`,
        line: 1,
        rule: 'BUNDLE-LAZY-LEAK',
        message: `eager dist/index.html must not preload lazy @xyflow chunk "${rel}"`,
      });
    }
    for (const sig of LAZY_ONLY_EAGER_SIGNATURES) {
      if (sig.pattern.test(content)) {
        violations.push({
          file: `packages/canvas/dist/${rel}`,
          line: 1,
          rule: 'BUNDLE-LAZY-LEAK',
          message: `eager chunk "${rel}" pulled lazy-only payload "${sig.label}"`,
        });
      }
    }
  }

  if (eagerChunks.length === 0) {
    violations.push({
      file: 'packages/canvas/dist/index.html',
      line: 1,
      rule: 'BUNDLE-EMPTY',
      message: 'dist/index.html references 0 eager JS chunks',
    });
  }
  if (totalEagerJsBytes > budgets.maxEagerJsBytes) {
    violations.push({
      file: 'packages/canvas/dist/index.html',
      line: 1,
      rule: 'BUNDLE-EAGER-BUDGET',
      message: `total eager JS ${totalEagerJsBytes} B (${(totalEagerJsBytes / 1000).toFixed(2)} kB) exceeds budget ${budgets.maxEagerJsBytes} B (${(budgets.maxEagerJsBytes / 1000).toFixed(2)} kB)`,
    });
  }
  if (largestChunkBytes > budgets.maxInitialChunkBytes) {
    violations.push({
      file: `packages/canvas/dist/${largestChunkRel}`,
      line: 1,
      rule: 'BUNDLE-CHUNK-BUDGET',
      message: `largest initial chunk "${largestChunkRel}" is ${largestChunkBytes} B (${(largestChunkBytes / 1000).toFixed(2)} kB), exceeding budget ${budgets.maxInitialChunkBytes} B (${(budgets.maxInitialChunkBytes / 1000).toFixed(2)} kB)`,
    });
  }

  const allDistFiles = walkAllFiles(distDir);
  for (const full of allDistFiles) {
    const rel = toPosix(relative(distDir, full));
    if (DISALLOWED_DIST_FILE_RE.test(rel)) {
      violations.push({
        file: `packages/canvas/dist/${rel}`,
        line: 1,
        rule: 'DIST-HYGIENE',
        message: `disallowed artifact "${rel}" found in production dist/`,
      });
    }
  }

  return {
    ok: violations.length === 0,
    totalEagerJsBytes,
    largestChunkBytes,
    eagerChunks,
    distFileCount: allDistFiles.length,
    violations,
  };
}

export function runHardeningGuards(rootDir, options = {}) {
  const t0 = performance.now();
  const checkBundle = options.bundle === true;
  const precomputed = parseFilesOnce(rootDir);

  const dag = checkPackageDag(rootDir, precomputed);
  const scc = checkCircularDependencies(rootDir, precomputed);
  const hygiene = checkTypeLintAndStoreTraps(rootDir, precomputed);
  const bundle = checkBundle ? checkProductionBundle(rootDir, options.bundleBudgets) : null;

  const violations = [
    ...dag.violations,
    ...scc.violations,
    ...hygiene.violations,
    ...(bundle ? bundle.violations : []),
  ].sort((a, b) => byText(a.file, b.file) || a.line - b.line || byText(a.rule, b.rule) || byText(a.message, b.message));

  return {
    ok: violations.length === 0,
    durationMs: Math.round((performance.now() - t0) * 10) / 10,
    filesScanned: precomputed.parsed.length,
    counts: {
      violations: violations.length,
      dag: dag.violations.length,
      scc: scc.violations.length,
      hygiene: hygiene.violations.length,
      bundle: bundle ? bundle.violations.length : 0,
    },
    sccByPackage: scc.summaryByPackage,
    bundle: bundle
      ? {
          totalEagerJsBytes: bundle.totalEagerJsBytes,
          largestChunkBytes: bundle.largestChunkBytes,
          distFileCount: bundle.distFileCount,
          eagerChunks: bundle.eagerChunks,
        }
      : null,
    violations,
  };
}

function main(argv) {
  const flags = new Set(argv.filter((a) => a.startsWith('--')));
  const roots = argv.filter((a) => !a.startsWith('--'));
  for (const flag of flags) {
    if (flag !== '--bundle' && flag !== '--json') {
      console.error('usage: node scripts/check-hardening-guards.mjs [--bundle] [--json] [<repo root>]');
      return 2;
    }
  }
  if (roots.length > 1) {
    console.error('usage: node scripts/check-hardening-guards.mjs [--bundle] [--json] [<repo root>]');
    return 2;
  }
  const rootDir = resolve(roots[0] ?? join(import.meta.dirname, '..'));
  const result = runHardeningGuards(rootDir, { bundle: flags.has('--bundle') });

  if (flags.has('--json')) {
    console.log(JSON.stringify(result, null, 2));
  } else {
    for (const v of result.violations) {
      console.log(`${v.file}:${v.line} [${v.rule}] ${v.message}`);
    }
    const bundlePart = result.bundle
      ? `, eager=${(result.bundle.totalEagerJsBytes / 1000).toFixed(2)}/${(DEFAULT_BUNDLE_BUDGETS.maxEagerJsBytes / 1000).toFixed(0)}kB, maxChunk=${(result.bundle.largestChunkBytes / 1000).toFixed(2)}/${(DEFAULT_BUNDLE_BUDGETS.maxInitialChunkBytes / 1000).toFixed(0)}kB`
      : '';
    console.log(
      `hardening-guards: ${result.ok ? 'ok' : `FAILED (${result.counts.violations} violations)`} [${result.filesScanned} files, dag=${result.counts.dag}, scc=${result.counts.scc}, hygiene=${result.counts.hygiene}${bundlePart}, ${result.durationMs}ms]`,
    );
  }
  return result.ok ? 0 : 1;
}

if (import.meta.url === `file://${process.argv[1]}`) {
  process.exitCode = main(process.argv.slice(2));
}
