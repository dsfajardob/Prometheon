/// <reference types="node" />
import { readFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';
import { findSecretPatternMatches } from './definitionRegistry';
import { BUNDLED_SECRET_PATTERNS } from './generatedDefinitions';
import {
  expectArray,
  expectNullableString,
  expectRecord,
  expectString,
} from './wireHelpers';

interface SecretScanCase {
  readonly text: string;
  readonly expected: string | null;
}

function loadSharedCases(): readonly SecretScanCase[] {
  const repoRoot = resolve(
    dirname(fileURLToPath(import.meta.url)),
    '..',
    '..',
    '..',
  );
  const raw = readFileSync(
    join(repoRoot, 'tests', 'fixtures', 'secret-scan-cases.json'),
    'utf8',
  );
  const parsed: unknown = JSON.parse(raw);
  return expectArray(parsed, 'secret-scan-cases').map((item, idx) => {
    const rec = expectRecord(item, `case[${String(idx)}]`);
    return {
      text: expectString(rec['text'], `case[${String(idx)}].text`),
      expected: expectNullableString(
        rec['expected'],
        `case[${String(idx)}].expected`,
      ),
    };
  });
}

describe('shared secret pattern scanner', () => {
  it('matches every row in tests/fixtures/secret-scan-cases.json using the bundled definition', () => {
    expect(BUNDLED_SECRET_PATTERNS.schema_version).toBe(1);
    const cases = loadSharedCases();
    expect(cases.length).toBeGreaterThan(0);

    for (const row of cases) {
      const hits = findSecretPatternMatches(row.text);
      const firstHit = hits[0] ?? null;
      expect(firstHit, `case text=${JSON.stringify(row.text)}`).toBe(
        row.expected,
      );
    }
  });
});
