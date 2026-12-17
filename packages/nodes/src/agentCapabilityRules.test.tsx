import { afterEach, describe, expect, it } from 'vitest';
import { cleanup, render, screen } from '@testing-library/react';
import type { HarnessCapabilities, HarnessOverview } from '@prometheon/contracts';
import { resolveAgentControlAvailability } from './agentCapabilityRules';
import { AgentProfileForm } from './AgentProfileForm';

function harness(id: string, capabilities: HarnessCapabilities): HarnessOverview {
  return {
    descriptor: {
      harness_id: id,
      harness_class: `${id}Harness`,
      display_name: id,
      binary_name: id.toLowerCase(),
      capabilities,
      commands: [],
      models: [
        { id: 'with-effort', label: 'With effort', efforts: ['Low', 'High'] },
        { id: 'no-effort', label: 'No effort', efforts: [] },
      ],
    },
    detection: { harness_id: id, installed: true, login: 'unknown' },
  };
}

const HARNESSES: readonly HarnessOverview[] = [
  harness('Full', { resume: true, mcp: true }),
  harness('SessionOnly', { session_resume: true }),
  harness('Bare', {}),
];

describe('PROVIDER-05 capability grey-out (1440x900)', () => {
  afterEach(cleanup);

  it.each([
    ['Full', 'with-effort', { effort: true, resume: true, mcp: true }],
    ['Full', 'no-effort', { effort: false, resume: true, mcp: true }],
    ['Full', 'custom-model', { effort: true, resume: true, mcp: true }],
    ['SessionOnly', 'with-effort', { effort: true, resume: true, mcp: false }],
    ['Bare', 'no-effort', { effort: false, resume: false, mcp: false }],
    [null, '', { effort: true, resume: true, mcp: true }],
  ] as const)('%s / %s', (provider, model, expected) => {
    expect(resolveAgentControlAvailability(HARNESSES, provider, model)).toEqual(expected);
  });

  it('disables Effort, Resume and MCP in the form for a bare harness', () => {
    render(
      <AgentProfileForm
        harnesses={[harness('Bare', {})]}
        existingAgents={[]}
        onCancel={(): void => {}}
        onSubmit={async (): Promise<void> => {}}
        initialAgent={{
          id: 'agt_bare',
          project_id: null,
          name: 'Bare agent',
          role: '',
          avatar_cas_hash: null,
          runtime: {
            runtime_kind: 'cli_harness',
            provider: 'Bare',
            model: 'no-effort',
            effort: null,
            system_prompt: '',
            main_prompt: '{{brief}}',
            tools: { read: true, edit: false, shell: false, web: false, library_item_ids: [] },
          },
          output_contract: { kind: 'any' },
          budgets: { timeout_secs: 300, max_turns: 10, max_consults: 2 },
          created_at_utc_ms: 0,
          updated_at_utc_ms: 0,
        }}
      />,
    );
    expect(document.getElementById('agent-effort')?.hasAttribute('disabled')).toBe(true);
    expect(screen.getByTestId('agent-context-mode-resume').hasAttribute('disabled')).toBe(true);
    expect(screen.getByTestId('agent-context-mode-fresh').hasAttribute('disabled')).toBe(false);
    expect(screen.getByTestId('agent-mcp-servers').textContent).toContain('does not take MCP servers');
  });
});
