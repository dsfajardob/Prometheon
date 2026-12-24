import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render } from '@testing-library/react';
import type { AgentProfile, DefaultCli, HarnessCapabilities, HarnessOverview } from '@prometheon/contracts';
import { InsideAgentEditor } from '../InsideAgentEditor';
import { buildSubmissionPayload, createInitialFormValues } from './helpers';

const CAPS: HarnessCapabilities = {
  structured_stream: true, system_prompt: true, resume: false, fork: false, reasoning_stream: false, mcp: false, sub_agents: false,
  plan_windows: false, list_models: false, asset_generation: false, reasoning: false, session_resume: false, session_fork: false,
  cost_reporting: false, web_tools: false, permission_rules: false, local_model_server: false,
};
function harness(id: string, installed: boolean): HarnessOverview {
  return {
    descriptor: {
      harness_id: id, harness_class: `${id}Harness`, display_name: `${id} CLI`, binary_name: id.toLowerCase(), capabilities: CAPS, commands: [],
      default_model: `${id}-m1`,
      models: [{ id: `${id}-m1`, label: `${id} M1`, efforts: ['low', 'high'] }, { id: `${id}-m2`, label: `${id} M2`, efforts: ['low', 'high'] }],
    },
    detection: { harness_id: id, installed, login: 'unknown' },
  };
}
const HARNESSES = [harness('Alpha', true), harness('Beta', true), harness('Gamma', false)];

describe('a new agent starts from the default CLI (1440x900)', () => {
  afterEach(() => { cleanup(); });

  it.each([
    ['no default', null, { provider: 'Alpha', catalogModelId: 'Alpha-m1', effort: null }],
    ['installed default', { harness_id: 'Beta', model: 'Beta-m2', effort: 'high' }, { provider: 'Beta', catalogModelId: 'Beta-m2', effort: 'high' }],
    ['installed default, CLI model', { harness_id: 'Beta' }, { provider: 'Beta', catalogModelId: 'Beta-m1', effort: null }],
    ['default not installed', { harness_id: 'Gamma', model: 'Gamma-m2', effort: 'high' }, { provider: 'Alpha', catalogModelId: 'Alpha-m1', effort: null }],
  ] as const)('%s', (_name, cli: DefaultCli | null, expected) => {
    const values = createInitialFormValues(null, null, HARNESSES, cli);
    expect({ provider: values.provider, catalogModelId: values.catalogModelId, effort: values.effort }).toEqual(expected);
  });

  it('InsideAgentEditor passes the default CLI to a new agent form only', () => {
    Object.defineProperty(window, 'innerWidth', { writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { writable: true, value: 900 });
    const cli: DefaultCli = { harness_id: 'Beta', model: 'Beta-m2' };
    const { container } = render(<InsideAgentEditor harnesses={HARNESSES} defaultCli={cli} existingAgents={[]} onSubmit={vi.fn()} onCancel={vi.fn()} />);
    expect(container.querySelector<HTMLSelectElement>('#agent-provider')?.value).toBe('Beta');
    expect(container.querySelector<HTMLSelectElement>('#agent-model')?.value).toBe('Beta-m2');
  });

  describe('the fallback note under the CLI select (D-065)', () => {
    const NOTE = 'Gamma CLI is not installed. This agent starts from Alpha CLI · its default model instead.';
    const existing: AgentProfile = {
      id: 'agt_note_01', project_id: null, name: 'Reviewer', role: 'Reviews', avatar_cas_hash: null,
      runtime: {
        runtime_kind: 'cli_harness', provider: 'Alpha', model: 'Alpha-m1', effort: null, system_prompt: '', main_prompt: '',
        tools: { read: true, edit: false, shell: false, web: false, library_item_ids: [] },
      },
      output_contract: { kind: 'any' },
      budgets: { timeout_secs: 300, max_turns: 10, max_consults: 2 },
      ui_meta: {
        category: 'Research', archived: false, icon_glyph: null, icon_color: 'blue', brain_write: false, stop_on_repeat: true,
        fallback_models: [], fallback_when_judging: false, quota_windows: [], context_mode: 'fresh', env_names: [], avatar_file: null,
      },
      created_at_utc_ms: 1700000000000,
      updated_at_utc_ms: 1700000000000,
    };
    const note = (container: HTMLElement): string | null => container.querySelector('[data-testid="agent-provider-fallback-note"]')?.textContent ?? null;

    it.each([
      ['a new agent shows it', null, NOTE, NOTE],
      ['a new agent without a fallback shows none', null, undefined, null],
      ['an agent being edited never shows it', existing, NOTE, null],
    ] as const)('%s', (_name, agent, defaultCliNote, expected) => {
      const { container } = render(
        <InsideAgentEditor agent={agent} harnesses={HARNESSES} defaultCliNote={defaultCliNote} existingAgents={[]} onSubmit={vi.fn()} onCancel={vi.fn()} />,
      );
      expect(note(container)).toBe(expected);
    });

    it('is read with the CLI select and goes once a person picks a CLI', () => {
      const { container } = render(
        <InsideAgentEditor agent={null} harnesses={HARNESSES} defaultCliNote={NOTE} existingAgents={[]} onSubmit={vi.fn()} onCancel={vi.fn()} />,
      );
      const select = container.querySelector<HTMLSelectElement>('#agent-provider');
      expect(select?.getAttribute('aria-describedby')?.split(' ')).toContain('agent-provider-fallback-note');
      if (select === null) throw new Error('no CLI select');
      fireEvent.change(select, { target: { value: select.value } });
      expect(note(container)).toBeNull();
      expect(select.getAttribute('aria-describedby') ?? '').not.toContain('agent-provider-fallback-note');
    });

    it("an agent's asset settings go back unchanged when the form saves it, and a plain agent sends none", () => {
      const block = { ways: ['template' as const], output_path: 'art', max_tries: 3, candidate_count: 1 };
      const plain = existing.runtime;
      if (plain.runtime_kind !== 'cli_harness') throw new Error('the fixture is a CLI agent');
      for (const [runtime, expected] of [
        [{ ...plain, asset_worker: block }, block],
        [plain, undefined],
      ] as const) {
        const values = createInitialFormValues({ ...existing, runtime }, null, HARNESSES);
        const sent = buildSubmissionPayload(values, true, null, null, existing.ui_meta).runtime;
        expect(sent.runtime_kind === 'cli_harness' ? sent.asset_worker : 'not a CLI agent').toEqual(expected);
        expect('asset_worker' in sent).toBe(expected !== undefined);
      }
    });
  });
});
