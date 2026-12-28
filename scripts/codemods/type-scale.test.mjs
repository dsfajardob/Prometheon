// Checks of the type-scale codemod (TOKENS-02). Run: node --test scripts/codemods/type-scale.test.mjs
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { after, test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { inClassString, openingTags, run, sourceFiles, transform } from './type-scale.mjs';

const here = dirname(fileURLToPath(import.meta.url));
const script = join(here, 'type-scale.mjs');
const scratch = mkdtempSync(join(tmpdir(), 'type-scale-'));
after(() => rmSync(scratch, { recursive: true, force: true }));

const out = (src, file = 'packages/ui/src/X.tsx') => transform(src, file).out;

void test('maps each exact step and keeps variants and the important mark', () => {
  assert.equal(out('<p className="text-[9px] text-[10px] text-[11px] text-[13px]" />'), '<p className="text-4xs text-3xs text-2xs text-mid" />');
  assert.equal(out("cn('rounded-[4px] border', 'rounded-[3px]')"), "cn('rounded-sm border', 'rounded-xs')");
  assert.equal(out('`hover:text-[11px] md:!text-[13px] text-[10px]! group-hover:rounded-[4px]`'), '`hover:text-2xs md:!text-mid text-3xs! group-hover:rounded-sm`');
  assert.equal(out("const C = 'px-1 text-[11px]';\nconst D = \"text-[9px]\";"), "const C = 'px-1 text-2xs';\nconst D = \"text-4xs\";");
});

void test('leaves sizes and radii that have no exact step, and lists them', () => {
  const src = '<p className="text-[10.5px] text-[9.5px] text-[12px] text-[0.9em] rounded-[2px] rounded-[1.5px] rounded-[5px] text-[11px]/4" />';
  const r = transform(src, 'packages/ui/src/X.tsx');
  assert.equal(r.out, src);
  assert.deepEqual(r.left.map((x) => x.token), ['text-[10.5px]', 'text-[9.5px]', 'text-[12px]', 'text-[0.9em]', 'rounded-[2px]', 'rounded-[1.5px]', 'rounded-[5px]']);
  assert.equal(r.replaced.length, 0);
});

void test('--round moves the values with no exact step to the nearest step, and keeps 0.9em', () => {
  const src = '<p className="text-[9.5px] md:text-[10.5px] text-[11.5px] text-[12px] text-[0.9em] rounded-[1.5px] rounded-[2px] rounded-[5px] text-[11px]" />';
  const r = transform(src, 'packages/ui/src/X.tsx', { round: true });
  assert.equal(r.out, '<p className="text-3xs md:text-2xs text-2xs text-xs text-[0.9em] rounded-xs rounded-xs rounded-sm text-2xs" />');
  assert.deepEqual(r.left.map((x) => x.token), ['text-[0.9em]']);
  assert.equal(transform(r.out, 'packages/ui/src/X.tsx', { round: true }).out, r.out);
  assert.equal(out(src), src.replace('text-[11px]', 'text-2xs'));
});

void test('maps a bare rounded only inside a class string', () => {
  assert.equal(out('<span className="rounded bg-muted px-1.5 font-mono" />'), '<span className="rounded-sm bg-muted px-1.5 font-mono" />');
  assert.equal(out("joinClassNames('rounded border px-1.5 hover:!bg-accent', x)"), "joinClassNames('rounded-sm border px-1.5 hover:!bg-accent', x)");
  assert.equal(out('className={`h-6 rounded px-1.5 ${on ? \'bg-card\' : \'\'}`}'), 'className={`h-6 rounded-sm px-1.5 ${on ? \'bg-card\' : \'\'}`}');
  const kept = [
    'const rounded = Math.round(clamped);',
    '<span>{`${String(rounded)}%`}</span>',
    '/** "0:42", or "1:05:00" from an hour: what is left of the wait, rounded up to the second. */',
    "const shape = 'rounded';",
    "const copy = 'Values are rounded to the nearest x-axis tick';",
    '<i className="rounded-md rounded-full rounded-t-md rounded-sm rounded-pill" />',
  ];
  for (const src of kept) assert.equal(out(src), src, src);
  assert.equal(inClassString('x = "flex rounded";', 10, 17), true);
  assert.equal(inClassString('x = flex rounded;', 9, 16), false);
});

void test('keeps the held classes: Badge’s own size, and a rounded passed to PopoverTrigger in FlowCanvas', () => {
  const badge = "className={cn('rounded-pill border px-2 text-[11px] leading-4', className)}";
  assert.equal(out(badge, 'packages/ui/src/Badge.tsx'), badge);
  assert.equal(transform(badge, 'packages/ui/src/Badge.tsx').held.length, 1);
  assert.equal(out(badge, 'packages/ui/src/Other.tsx'), badge.replace('text-[11px]', 'text-2xs'));

  const canvas = [
    '<Badge className="max-w-full px-1.5 text-[10px]">x</Badge>',
    '<PopoverTrigger testId="t" className={open ? \'h-[15px] rounded px-1 font-mono\' : \'h-[15px] rounded px-0.5\'} onClick={() => { a > b; }}>',
    '<button className="shrink-0 rounded p-1 text-muted-foreground" />',
  ].join('\n');
  const r = transform(canvas, 'packages/canvas/src/FlowCanvas.tsx');
  assert.equal(r.out, [
    '<Badge className="max-w-full px-1.5 text-3xs">x</Badge>',
    '<PopoverTrigger testId="t" className={open ? \'h-[15px] rounded px-1 font-mono\' : \'h-[15px] rounded px-0.5\'} onClick={() => { a > b; }}>',
    '<button className="shrink-0 rounded-sm p-1 text-muted-foreground" />',
  ].join('\n'));
  assert.deepEqual(r.held.map((x) => x.line), [2, 2]);
  const [[a, b]] = openingTags(canvas, 'PopoverTrigger');
  assert.equal(canvas.slice(a, b).endsWith('}}>'), true);
});

/** A small tree with sources, a test file and a stylesheet under the four roots. */
function makeTree(name) {
  const root = join(scratch, name);
  const put = (rel, text) => { mkdirSync(dirname(join(root, rel)), { recursive: true }); writeFileSync(join(root, rel), text); };
  put('packages/ui/src/A.tsx', 'export const A = () => <b className="rounded text-[11px] px-1">a</b>;\n');
  put('packages/nodes/src/b/B.ts', "export const B = 'text-[13px] rounded-[3px] text-[10.5px]';\n");
  put('packages/canvas/src/C.test.tsx', 'const t = "text-[11px] rounded px-1";\n');
  put('packages/canvas/src/styles.css', '.x { } /* text-[11px] */\n');
  put('packages/inspectors/src/D.tsx', 'export const D = 1;\n');
  return root;
}

void test('rewrites only non-test .ts and .tsx files, and a second run changes nothing', () => {
  const root = makeTree('tree');
  assert.deepEqual(sourceFiles(root), ['packages/ui/src/A.tsx', 'packages/nodes/src/b/B.ts', 'packages/inspectors/src/D.tsx']);
  const first = run(root, { write: true });
  assert.deepEqual(first.changed, ['packages/ui/src/A.tsx', 'packages/nodes/src/b/B.ts']);
  assert.equal(readFileSync(join(root, 'packages/ui/src/A.tsx'), 'utf8'), 'export const A = () => <b className="rounded-sm text-2xs px-1">a</b>;\n');
  assert.equal(readFileSync(join(root, 'packages/nodes/src/b/B.ts'), 'utf8'), "export const B = 'text-mid rounded-xs text-[10.5px]';\n");
  assert.equal(readFileSync(join(root, 'packages/canvas/src/C.test.tsx'), 'utf8'), 'const t = "text-[11px] rounded px-1";\n');
  assert.equal(readFileSync(join(root, 'packages/canvas/src/styles.css'), 'utf8'), '.x { } /* text-[11px] */\n');
  const second = run(root, { write: true });
  assert.deepEqual(second.changed, []);
  assert.equal(second.replaced.size, 0);
  assert.deepEqual(second.left.map((x) => x.token), ['text-[10.5px]']);
});

void test('--check writes nothing and exits 1 while a file would change; the same input gives the same output', () => {
  const root = makeTree('cli');
  const copy = join(scratch, 'cli-copy');
  cpSync(root, copy, { recursive: true });
  const check = spawnSync(process.execPath, [script, '--check', root], { encoding: 'utf8' });
  assert.equal(check.status, 1, check.stdout + check.stderr);
  assert.match(check.stdout, /would replace 4 classes in 2 files/);
  assert.equal(readFileSync(join(root, 'packages/ui/src/A.tsx'), 'utf8').includes('text-[11px]'), true);
  for (const dir of [root, copy]) assert.equal(spawnSync(process.execPath, [script, dir]).status, 0);
  for (const f of sourceFiles(root)) assert.equal(readFileSync(join(root, f), 'utf8'), readFileSync(join(copy, f), 'utf8'), f);
  assert.equal(spawnSync(process.execPath, [script, '--check', root]).status, 0);
  assert.equal(spawnSync(process.execPath, [script, '--bogus']).status, 2);
});
