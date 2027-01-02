import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { afterEach, describe, it } from 'node:test';
import { fileURLToPath } from 'node:url';
import {
  checkCircularDependencies,
  checkPackageDag,
  checkProductionBundle,
  checkTypeLintAndStoreTraps,
  runHardeningGuards,
} from './check-hardening-guards.mjs';

const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const SCRIPT_PATH = join(REPO_ROOT, 'scripts', 'check-hardening-guards.mjs');

const tempDirs = [];

function makeTempWorkspace(files) {
  const root = mkdtempSync(join(tmpdir(), 'prometheon-guards-'));
  tempDirs.push(root);
  const defaultPkgJson = (name, exportsField = { '.': './src/index.ts' }) =>
    JSON.stringify({ name: `@prometheon/${name}`, version: '0.1.0', type: 'module', exports: exportsField }, null, 2);

  for (const pkg of ['contracts', 'domain', 'ui', 'nodes', 'inspectors', 'canvas']) {
    const pkgDir = join(root, 'packages', pkg);
    mkdirSync(join(pkgDir, 'src'), { recursive: true });
    writeFileSync(
      join(pkgDir, 'package.json'),
      defaultPkgJson(
        pkg,
        pkg === 'domain'
          ? { '.': './src/index.ts', './testing': './src/testing/index.ts' }
          : { '.': './src/index.ts' },
      ),
      'utf8',
    );
  }

  for (const [rel, content] of Object.entries(files)) {
    const full = join(root, rel);
    mkdirSync(dirname(full), { recursive: true });
    writeFileSync(full, content, 'utf8');
  }
  return root;
}

afterEach(() => {
  while (tempDirs.length > 0) {
    rmSync(tempDirs.pop(), { recursive: true, force: true });
  }
});

void describe('check-hardening-guards: real workspace pass paths', () => {
  void it('passes DAG, SCC, and hygiene checks on the real repository in <2s', () => {
    const res = runHardeningGuards(REPO_ROOT, { bundle: false });
    assert.equal(res.ok, true, JSON.stringify(res.violations, null, 2));
    assert.equal(res.counts.dag, 0);
    assert.equal(res.counts.scc, 0);
    assert.equal(res.counts.hygiene, 0);
    assert.ok(res.filesScanned > 500, `expected >500 scanned prod files, got ${res.filesScanned}`);
    assert.ok(res.durationMs < 2000, `expected <2000ms, got ${res.durationMs}ms`);
  });

  void it('exits 0 via CLI on the real repository', () => {
    const run = spawnSync(process.execPath, [SCRIPT_PATH, REPO_ROOT], {
      encoding: 'utf8',
      timeout: 15_000,
    });
    assert.equal(run.status, 0, run.stdout + run.stderr);
    assert.match(run.stdout, /hardening-guards: ok/);
  });
});

void describe('check-hardening-guards: Check 1 (Package DAG invariant)', () => {
  void it('allows valid DAG imports and rejects forbidden workspace edges, deep imports, relative escapes, and testing imports', () => {
    const cleanRoot = makeTempWorkspace({
      'packages/contracts/src/index.ts': 'export type Id = string;\n',
      'packages/domain/src/index.ts': "import type { Id } from '@prometheon/contracts';\nexport const make = (id: Id): Id => id;\n",
      'packages/ui/src/index.ts': "import type { Id } from '@prometheon/contracts';\nexport const label = (id: Id): string => id;\n",
      'packages/nodes/src/index.ts': "import { label } from '@prometheon/ui';\nexport const nodeLabel = label;\n",
      'packages/inspectors/src/index.ts': "import { label } from '@prometheon/ui';\nexport const inspLabel = label;\n",
      'packages/canvas/src/index.ts': "import { make } from '@prometheon/domain';\nimport { nodeLabel } from '@prometheon/nodes';\nexport { make, nodeLabel };\n",
      'packages/canvas/src/demo.test.ts': "import { fixture } from '@prometheon/domain/testing';\nexport { fixture };\n",
    });
    const clean = checkPackageDag(cleanRoot);
    assert.equal(clean.ok, true, JSON.stringify(clean.violations));

    const badRoot = makeTempWorkspace({
      'packages/ui/src/badDomain.ts': "import { store } from '@prometheon/domain';\nexport { store };\n",
      'packages/nodes/src/badDomain.ts': "import { store } from '@prometheon/domain';\nexport { store };\n",
      'packages/inspectors/src/badDomain.ts': "export { store } from '@prometheon/domain';\n",
      'packages/canvas/src/badTesting.ts': "import { makeSession } from '@prometheon/domain/testing';\nexport { makeSession };\n",
      'packages/canvas/src/badDeep.ts': "import { x } from '@prometheon/domain/src/sessionStore';\nexport { x };\n",
      'packages/canvas/src/badRelative.ts': "import { y } from '../../domain/src/sessionStore';\nexport { y };\n",
    });
    const bad = checkPackageDag(badRoot);
    assert.equal(bad.ok, false);
    const rules = bad.violations.map((v) => `${v.file}:${v.rule}`);
    assert.ok(rules.includes('packages/ui/src/badDomain.ts:DAG-VIOLATION'));
    assert.ok(rules.includes('packages/nodes/src/badDomain.ts:DAG-VIOLATION'));
    assert.ok(rules.includes('packages/inspectors/src/badDomain.ts:DAG-VIOLATION'));
    assert.ok(rules.includes('packages/canvas/src/badTesting.ts:DAG-TESTING-IMPORT'));
    assert.ok(rules.includes('packages/canvas/src/badDeep.ts:DAG-DEEP-IMPORT'));
    assert.ok(rules.includes('packages/canvas/src/badRelative.ts:DAG-RELATIVE-ESCAPE'));
  });
});

void describe('check-hardening-guards: Check 2 (Tarjan SCC circular dependencies)', () => {
  void it('detects both runtime and type-only cycles while passing acyclic modules', () => {
    const cleanRoot = makeTempWorkspace({
      'packages/domain/src/a.ts': "import { b } from './b';\nexport const a = b + 1;\n",
      'packages/domain/src/b.ts': 'export const b = 1;\n',
    });
    assert.equal(checkCircularDependencies(cleanRoot).ok, true);

    const badRoot = makeTempWorkspace({
      'packages/canvas/src/rtA.ts': "import { rtB } from './rtB';\nexport const rtA = (): number => rtB();\n",
      'packages/canvas/src/rtB.ts': "import { rtA } from './rtA';\nexport const rtB = (): number => rtA();\n",
      'packages/domain/src/typeA.ts': "import type { TypeB } from './typeB';\nexport interface TypeA { readonly b: TypeB; }\n",
      'packages/domain/src/typeB.ts': "import type { TypeA } from './typeA';\nexport interface TypeB { readonly a: TypeA; }\n",
    });
    const res = checkCircularDependencies(badRoot);
    assert.equal(res.ok, false);
    assert.ok(res.violations.some((v) => v.rule === 'SCC-RUNTIME' && v.message.includes('rtA.ts')));
    assert.ok(res.violations.some((v) => v.rule === 'SCC-TYPE-ONLY' && v.message.includes('typeA.ts')));
  });
});

void describe('check-hardening-guards: Check 3 (Type/lint escapes and whole-store traps)', () => {
  void it('allows valid TS/TSX idioms (as const, JSX text, property named as, selector hooks, getState)', () => {
    const cleanRoot = makeTempWorkspace({
      'packages/ui/src/ok.tsx': [
        "import { foo as renamed } from './other';",
        'export interface BoxProps { readonly as?: string; readonly label: string; }',
        'export const MODES = ["light", "dark"] as const;',
        'export function Box({ as = "div", label }: BoxProps): unknown {',
        '  const obj = { as, any: 1 };',
        '  return <div data-as={as}>{label} saved as Draft: any text {String(renamed)} {obj.any}</div>;',
        '}',
        'export { MODES as THEME_MODES };',
      ].join('\n'),
      'packages/ui/src/other.ts': 'export const foo = 1;\n',
      'packages/canvas/src/okStore.tsx': [
        'export function Panel(): string {',
        '  const count = useSessionStore((s) => s.sessions.length);',
        '  useSessionStore.getState().reset();',
        '  return String(count);',
        '}',
      ].join('\n'),
      'packages/contracts/src/bindings.ts': 'export const generated: any = 1 as unknown;\n',
    });
    const res = checkTypeLintAndStoreTraps(cleanRoot);
    assert.equal(res.ok, true, JSON.stringify(res.violations, null, 2));
  });

  void it('detects explicit any, unsafe as casts, @ts-ignore/@ts-expect-error, oxlint/eslint-disable, and whole-store hooks', () => {
    const badRoot = makeTempWorkspace({
      'packages/domain/src/escapes.ts': [
        'export const a: any = 1;',
        'export const b = Array<any>();',
        'export const c = ("hi" as unknown) as number;',
        '// @ts-ignore legacy',
        'export const d = 2;',
        '/* @ts-expect-error broken */',
        'export const e = 3;',
        '// oxlint-disable-next-line no-unused-vars',
        'export const f = 4;',
        '/* eslint-disable no-console */',
        'export const g = 5;',
      ].join('\n'),
      'packages/canvas/src/badStore.tsx': [
        'export function BadPanel(): unknown {',
        '  const store = useSessionStore();',
        '  return store;',
        '}',
      ].join('\n'),
    });
    const res = checkTypeLintAndStoreTraps(badRoot);
    assert.equal(res.ok, false);
    const byRule = new Map();
    for (const v of res.violations) {
      byRule.set(v.rule, (byRule.get(v.rule) ?? 0) + 1);
    }
    assert.ok((byRule.get('NO-ANY') ?? 0) >= 2, `expected >=2 NO-ANY, got ${JSON.stringify(res.violations)}`);
    assert.ok((byRule.get('NO-AS-CAST') ?? 0) >= 2, `expected >=2 NO-AS-CAST, got ${JSON.stringify(res.violations)}`);
    assert.equal(byRule.get('TS-DIRECTIVE'), 2);
    assert.equal(byRule.get('LINT-DISABLE'), 2);
    assert.equal(byRule.get('NO-WHOLE-STORE'), 1);
  });
});

void describe('check-hardening-guards: Check 4 (Production bundle budget and dist hygiene)', () => {
  void it('passes a clean dist/ within budgets and fails on budget overrun, lazy payload leak, or disallowed dist artifacts', () => {
    const cleanRoot = makeTempWorkspace({
      'packages/canvas/dist/index.html':
        '<!doctype html><script type="module" src="/assets/index-AAA.js"></script><link rel="modulepreload" href="/assets/react-vendor-BBB.js">',
      'packages/canvas/dist/assets/index-AAA.js': 'console.log("ok");',
      'packages/canvas/dist/assets/react-vendor-BBB.js': 'export const r = 1;',
      'packages/canvas/dist/assets/definitionRegistry-CCC.js': 'const x = "flows/tpl_software_factory.json";',
    });
    const clean = checkProductionBundle(cleanRoot, {
      maxEagerJsBytes: 500,
      maxInitialChunkBytes: 400,
    });
    assert.equal(clean.ok, true, JSON.stringify(clean.violations));

    const badRoot = makeTempWorkspace({
      'packages/canvas/dist/index.html':
        '<!doctype html><script type="module" src="/assets/index-BIG.js"></script><link rel="modulepreload" href="/assets/xyflow-LEAK.js">',
      'packages/canvas/dist/assets/index-BIG.js':
        `${'x'.repeat(600)} "flows/tpl_software_factory.json" "harnesses/ClaudeCode.json"`,
      'packages/canvas/dist/assets/xyflow-LEAK.js': 'const cls = "react-flow__renderer";',
      'packages/canvas/dist/assets/index-BIG.js.map': '{}',
      'packages/canvas/dist/types.d.ts': 'export {};',
      'packages/canvas/dist/tsconfig.tsbuildinfo': '{}',
    });
    const bad = checkProductionBundle(badRoot, {
      maxEagerJsBytes: 500,
      maxInitialChunkBytes: 400,
    });
    assert.equal(bad.ok, false);
    const rules = new Set(bad.violations.map((v) => v.rule));
    assert.ok(rules.has('BUNDLE-EAGER-BUDGET'));
    assert.ok(rules.has('BUNDLE-CHUNK-BUDGET'));
    assert.ok(rules.has('BUNDLE-LAZY-LEAK'));
    assert.ok(rules.has('DIST-HYGIENE'));
    const distHygieneFiles = bad.violations.filter((v) => v.rule === 'DIST-HYGIENE').map((v) => v.file);
    assert.equal(distHygieneFiles.length, 3);

    // CLI exits non-zero on failing workspace
    const run = spawnSync(process.execPath, [SCRIPT_PATH, '--bundle', badRoot], {
      encoding: 'utf8',
      timeout: 15_000,
    });
    assert.equal(run.status, 1);
    assert.match(run.stdout, /hardening-guards: FAILED/);
  });
});
