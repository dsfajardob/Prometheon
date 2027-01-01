import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import type { FlowNode } from '@prometheon/contracts';
import { describe, expect, it } from 'vitest';
import { clampConversationTurns, cleanOutputName, pickLinkPorts } from './stepRules';

interface LinkCase {
  readonly name: string;
  readonly from: FlowNode;
  readonly to: FlowNode;
  readonly expect: readonly [string, string] | null;
}

function isLinkCases(value: unknown): value is { readonly cases: readonly LinkCase[] } {
  return typeof value === 'object' && value !== null && 'cases' in value && Array.isArray(value.cases);
}

describe('the rules a step change follows in the flow editor and in a session', () => {
  it('joins the ports the daemon joins, case by case from the shared fixture', () => {
    const doc: unknown = JSON.parse(readFileSync(join(__dirname, '../../../tests/fixtures/link-ports.json'), 'utf8'));
    if (!isLinkCases(doc)) throw new Error('no cases');
    for (const c of doc.cases) {
      const got = pickLinkPorts(c.from, c.to);
      expect(got === null ? null : [got.sourcePort, got.targetPort], c.name).toEqual(c.expect);
    }
  });

  it('keeps an output name and talking turns as the daemon keeps them', () => {
    expect(cleanOutputName(' two words!')).toBe('two_words');
    expect(cleanOutputName(' !? ')).toBe('');
    expect([clampConversationTurns(1), clampConversationTurns(3.7), clampConversationTurns(99), clampConversationTurns(null)]).toEqual([null, 3, 20, null]);
  });
});
