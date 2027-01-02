import { describe, expect, it } from 'vitest';
import type { AppSettings } from '@prometheon/contracts';
import { shouldConfirm, withConfirmation } from './confirmationRules';

describe('confirmation rules (D-069)', () => {
  it.each<[string, string, AppSettings, boolean]>([
    ['asks by default', 'delete_flow', {}, true],
    ['asks with an empty skip list', 'duplicate_flow', { confirmations: { skip: null } }, true],
    ['skips a listed action', 'delete_flow', { confirmations: { skip: ['delete_flow'] } }, false],
    ['asks for an action not listed', 'delete_nodes', { confirmations: { skip: ['delete_flow'] } }, true],
    ['always asks for an action that cannot be undone', 'delete_template', { confirmations: { skip: ['duplicate_flow', 'delete_flow', 'delete_nodes'] } }, true],
  ])('%s', (_label, action, settings, expected) => {
    expect(shouldConfirm(action, settings)).toBe(expected);
  });

  it('turns one confirmation on or off and keeps the others in a fixed order', () => {
    const settings: AppSettings = { confirmations: { skip: ['delete_nodes'] } };
    expect(withConfirmation(settings, 'duplicate_flow', false)).toEqual(['duplicate_flow', 'delete_nodes']);
    expect(withConfirmation(settings, 'delete_nodes', true)).toEqual([]);
  });
});
