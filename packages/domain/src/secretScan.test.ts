/// <reference types="node" />
import { readFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';
import { findSecretPatternMatches, hasBearerToken } from './secretScan';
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

const REPO_ROOT = resolve(
  dirname(fileURLToPath(import.meta.url)),
  '..',
  '..',
  '..',
);

function loadSharedCases(): readonly SecretScanCase[] {
  const raw = readFileSync(
    join(REPO_ROOT, 'tests', 'fixtures', 'secret-scan-cases.json'),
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
    const filePatterns: unknown = JSON.parse(
      readFileSync(join(REPO_ROOT, 'definitions', 'secret-patterns.json'), 'utf8'),
    );
    expect(BUNDLED_SECRET_PATTERNS).toEqual(filePatterns);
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

describe('Bearer token rule', () => {
  it('keeps a sentence with Bearer and flags a word that looks like a token, as the daemon does', () => {
    for (const text of [
      'Add Bearer authentication to the API',
      'We use Bearer authentication.',
      'Bearer authentication... or Bearer authorization-)',
      'Bearer abcdefghijk=',
    ]) {
      expect(hasBearerToken(text), text).toBe(false);
    }
    const letters = 'abcdefghijklmnop';
    for (const token of [`${letters}${String(7 * 11)}`, `${letters}.${letters}`, `${letters}==`]) {
      expect(hasBearerToken(`Authorization: Bearer ${token}`), token).toBe(true);
    }
  });
});
