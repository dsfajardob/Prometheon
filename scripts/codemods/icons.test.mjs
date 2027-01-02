import assert from 'node:assert/strict';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { iconImportSource, run, toContractIconName, transform } from './icons.mjs';

const CONTRACT = {
  names: new Set(['alert-triangle', 'check', 'help-circle', 'image', 'list', 'play', 'trash-2', 'x']),
  aliases: { 'triangle-alert': 'alert-triangle', 'circle-question-mark': 'help-circle' },
};

void test('toContractIconName normalizes Lucide PascalCase, digits, prefixes, suffixes, and aliases', () => {
  assert.equal(toContractIconName('Trash2', CONTRACT.aliases), 'trash-2');
  assert.equal(toContractIconName('TriangleAlert', CONTRACT.aliases), 'alert-triangle');
  assert.equal(toContractIconName('CircleQuestionMark', CONTRACT.aliases), 'help-circle');
  assert.equal(toContractIconName('ImageIcon', CONTRACT.aliases), 'image');
  assert.equal(toContractIconName('LucideCheck', CONTRACT.aliases), 'check');
});

void test('rewrites single-line, multi-line, aliased, and bare tags while preserving props, comments, and strings', () => {
  const input = [
    "import { Button } from '@prometheon/ui';",
    "import { Image as ImageIcon, Play, TriangleAlert, X } from 'lucide-react';",
    '',
    '// Play in comment and "ImageIcon" in string stay untouched',
    'export function Demo() {',
    '  const label = "Play";',
    '  return (',
    '    <Button>',
    '      <Play className="size-4" aria-hidden="true" />',
    '      <TriangleAlert',
    '        className="h-3.5 w-3.5"',
    '        strokeWidth={3}',
    '      />',
    '      <ImageIcon />',
    '      <X/>',
    '      <span>after closing tag</span><Play className="size-3" />',
    '      {label}',
    '    </Button>',
    '  );',
    '}',
    '',
  ].join('\n');

  const res = transform(input, 'packages/canvas/src/Demo.tsx', CONTRACT);
  assert.equal(res.unmapped.length, 0);
  assert.equal(res.nonJsx.length, 0);
  assert.equal(res.replaced.length, 5);
  assert.equal(
    res.out,
    [
      "import { Button, Icon } from '@prometheon/ui';",
      '',
      '// Play in comment and "ImageIcon" in string stay untouched',
      'export function Demo() {',
      '  const label = "Play";',
      '  return (',
      '    <Button>',
      '      <Icon name="play" className="size-4" aria-hidden="true" />',
      '      <Icon name="alert-triangle"',
      '        className="h-3.5 w-3.5"',
      '        strokeWidth={3}',
      '      />',
      '      <Icon name="image" />',
      '      <Icon name="x" />',
      '      <span>after closing tag</span><Icon name="play" className="size-3" />',
      '      {label}',
      '    </Button>',
      '  );',
      '}',
      '',
    ].join('\n'),
  );
  // Idempotent on second run
  const again = transform(res.out, 'packages/canvas/src/Demo.tsx', CONTRACT);
  assert.equal(again.out, res.out);
  assert.equal(again.replaced.length, 0);
});

void test('inserts Icon import before type-only @prometheon/ui import or in place when no ui import exists', () => {
  const typeOnly = [
    "import type { MessageKey } from '@prometheon/ui';",
    "import { Check } from 'lucide-react';",
    'export const A = (_k: MessageKey) => <Check className="h-4 w-4" />;',
  ].join('\n');
  const r1 = transform(typeOnly, 'packages/canvas/src/A.tsx', CONTRACT);
  assert.equal(
    r1.out,
    [
      "import { Icon } from '@prometheon/ui';",
      "import type { MessageKey } from '@prometheon/ui';",
      'export const A = (_k: MessageKey) => <Icon name="check" className="h-4 w-4" />;',
    ].join('\n'),
  );

  const noUi = [
    "import type { ReactElement } from 'react';",
    "import { Play } from 'lucide-react';",
    'export const B = (): ReactElement => <Play />;',
  ].join('\n');
  const r2 = transform(noUi, 'packages/canvas/src/B.tsx', CONTRACT);
  assert.equal(
    r2.out,
    [
      "import type { ReactElement } from 'react';",
      "import { Icon } from '@prometheon/ui';",
      'export const B = (): ReactElement => <Icon name="play" />;',
    ].join('\n'),
  );

  assert.equal(iconImportSource('packages/ui/src/theme.tsx'), './theming/Icon');
  assert.equal(iconImportSource('packages/ui/src/overlays/Dialog.tsx'), '../theming/Icon');
  assert.equal(iconImportSource('packages/canvas/src/App.tsx'), '@prometheon/ui');
});

void test('refuses unmapped icons and non-JSX identifier uses without modifying the file', () => {
  const badIcon = "import { NotAnIcon } from 'lucide-react';\nexport const C = () => <NotAnIcon />;\n";
  const r1 = transform(badIcon, 'packages/canvas/src/C.tsx', CONTRACT);
  assert.equal(r1.out, badIcon);
  assert.equal(r1.unmapped.length, 1);

  const nonJsx = "import { Play } from 'lucide-react';\nexport const IconComp = Play;\n";
  const r2 = transform(nonJsx, 'packages/canvas/src/D.tsx', CONTRACT);
  assert.equal(r2.out, nonJsx);
  assert.equal(r2.nonJsx.length, 1);
});

void test('run() skips Icon.tsx and test files and is idempotent on a temp repo', () => {
  const dir = mkdtempSync(join(tmpdir(), 'icons-codemod-'));
  try {
    mkdirSync(join(dir, 'definitions'), { recursive: true });
    mkdirSync(join(dir, 'packages/ui/src/theming'), { recursive: true });
    mkdirSync(join(dir, 'packages/canvas/src'), { recursive: true });
    writeFileSync(
      join(dir, 'definitions/theme-contract.json'),
      JSON.stringify({ icons: { names: ['check'] }, aliases: { icons: {} } }),
    );
    writeFileSync(join(dir, 'packages/ui/src/theming/Icon.tsx'), "import { Check } from 'lucide-react';\nexport const B = Check;\n");
    writeFileSync(join(dir, 'packages/canvas/src/Foo.tsx'), "import { Check } from 'lucide-react';\nexport const Foo = () => <Check />;\n");
    writeFileSync(join(dir, 'packages/canvas/src/Foo.test.tsx'), "import { Check } from 'lucide-react';\nexport const T = Check;\n");

    const first = run(dir, { write: true });
    assert.deepEqual(first.changed, ['packages/canvas/src/Foo.tsx']);
    assert.equal(first.replaced, 1);
    assert.match(readFileSync(join(dir, 'packages/ui/src/theming/Icon.tsx'), 'utf8'), /lucide-react/);
    assert.match(readFileSync(join(dir, 'packages/canvas/src/Foo.test.tsx'), 'utf8'), /lucide-react/);
    assert.doesNotMatch(readFileSync(join(dir, 'packages/canvas/src/Foo.tsx'), 'utf8'), /lucide-react/);

    const second = run(dir, { write: false });
    assert.deepEqual(second.changed, []);
    assert.equal(second.replaced, 0);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
