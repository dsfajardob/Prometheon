import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import type { EntityVersionSummary, PromptTarget, VersionOrigin } from '@prometheon/contracts';
import { clearToasts } from '@prometheon/ui';
import { PromptHistoryPanel } from './PromptHistoryPanel';
import type { PromptHistoryClient } from './PromptHistoryPanel';

const SYS: PromptTarget = { kind: 'agent_system_prompt', agent_id: 'a1' };
const MAIN: PromptTarget = { kind: 'agent_main_prompt', agent_id: 'a1' };
const V = (revision: number, origin: VersionOrigin, restored_from?: number): EntityVersionSummary => ({
  revision, saved_at_utc_ms: revision * 1000, summary: 'Changed the prompt', origin, ...(restored_from === undefined ? {} : { restored_from }),
  prompt_change: { field: 'system_prompt', before: `Old ${String(revision)}`, after: `New ${String(revision)}` },
});
const HISTORY = [
  V(2, { kind: 'manual_edit' }), V(5, { kind: 'restore' }, 2), V(4, { kind: 'accepted_proposal', proposal_id: 'p1' }), V(3, { kind: 'lab_experiment', experiment_id: 'exp1' }),
  V(1, { kind: 'original' }),
];

function fake(over: Partial<PromptHistoryClient> = {}): PromptHistoryClient {
  return {
    promptHistory: vi.fn(() => Promise.resolve(HISTORY)),
    restoreVersion: vi.fn(() => Promise.resolve()),
    ...over,
  };
}
const texts = (id: string): (string | null)[] => screen.getAllByTestId(id).map((e) => e.textContent);

describe('prompt history (1440x900)', () => {
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { writable: true, value: 900 });
  });
  afterEach(() => { cleanup(); clearToasts(); vi.restoreAllMocks(); });

  it('lists versions newest first with their origin in words and the change, and restores only after the confirmation', async () => {
    const client = fake();
    render(<PromptHistoryPanel client={client} targets={[SYS]} />);
    await waitFor(() => { expect(screen.getAllByTestId('prompt-version')).toHaveLength(5); });
    expect(texts('prompt-version-origin')).toEqual(['Restored from version 2', 'From an accepted proposal', 'From an experiment', 'Edited by hand', 'Original']);
    expect(texts('prompt-version-diff')[0]).toBe('- Old 5+ New 5');
    fireEvent.click(screen.getByTestId('prompt-version-menu-3'));
    fireEvent.click(screen.getByTestId('prompt-version-restore-3'));
    expect(within(screen.getByTestId('prompt-restore-dialog')).getByText('Restore version 3?')).toBeTruthy();
    expect(client.restoreVersion).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId('prompt-restore-confirm'));
    await waitFor(() => { expect(client.restoreVersion).toHaveBeenCalledWith(SYS, 3); });
    await waitFor(() => { expect(client.promptHistory).toHaveBeenCalledTimes(2); });
  });

  it('merges the system and task prompt changes of one version into one row with both diffs', async () => {
    const main = { ...V(3, { kind: 'manual_edit' }), prompt_change: { field: 'main_prompt', before: 'Do A', after: 'Do B' } };
    const client = fake({ promptHistory: vi.fn((t: PromptTarget) => Promise.resolve(t.kind === 'agent_main_prompt' ? [main] : [V(3, { kind: 'manual_edit' }), V(2, { kind: 'manual_edit' })])) });
    render(<PromptHistoryPanel client={client} targets={[SYS, MAIN]} />);
    await waitFor(() => { expect(screen.getAllByTestId('prompt-version')).toHaveLength(2); });
    expect(texts('prompt-version-target')).toEqual(['System prompt', 'Task prompt', 'System prompt']);
    expect(texts('prompt-version-diff').slice(0, 2)).toEqual(['- Old 3+ New 3', '- Do A+ Do B']);
  });
});
