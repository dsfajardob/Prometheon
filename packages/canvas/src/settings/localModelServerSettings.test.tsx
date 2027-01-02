import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import type { AgentProfile, AppSettings, HarnessOverview, LocalServerProbe } from '@prometheon/contracts';
import { useLocalModelsStore } from '@prometheon/domain';
import type { WorkerApiClient } from '@prometheon/domain';
import { AgentProfileForm, LocalChatModelsProvider } from '@prometheon/nodes';
import { LocalModelServerSettings } from './LocalModelServerSettings';

type Client = Pick<WorkerApiClient, 'getSettings' | 'patchSettings' | 'checkLocalModels'>;
const fakeClient = (probe: LocalServerProbe, saved: AppSettings = {}): Client => ({
  getSettings: vi.fn<Client['getSettings']>().mockResolvedValue(saved),
  patchSettings: vi.fn<Client['patchSettings']>((patch) => Promise.resolve(patch)),
  checkLocalModels: vi.fn<Client['checkLocalModels']>().mockResolvedValue(probe),
});
const FORBIDDEN_CLASSES = /#[0-9a-f]{3,8}\b|\b(bg|text|border)-(zinc|slate|gray|neutral)-\d|\bbg-(black|white)\b|\bdark:|transition-all/i;

const harness = (id: string, local: boolean): HarnessOverview => ({
  descriptor: {
    harness_id: id, harness_class: `${id}Harness`, display_name: id, binary_name: id.toLowerCase(),
    capabilities: { structured_stream: true, local_model_server: local }, commands: [],
    models: [{ id: `${id}-m`, label: `${id} model`, efforts: [] }], default_model: `${id}-m`,
  },
  detection: { harness_id: id, installed: true, login: 'signed_in' },
});
const program: AgentProfile = {
  id: 'agt_prog', project_id: null, name: 'Program', role: 'Runs', avatar_cas_hash: null,
  runtime: { runtime_kind: 'custom_program', source_path: '/tmp/p.py', approved_hash: null, recognized_framework: 'Python', enabled: false },
  output_contract: { kind: 'any' }, budgets: { timeout_secs: 60, max_turns: null, max_consults: null },
  ui_meta: { category: 'Dev', archived: false, stop_on_repeat: true, fallback_models: [], fallback_when_judging: true, quota_windows: [] },
  created_at_utc_ms: 1, updated_at_utc_ms: 1,
};
const optionTexts = (selectId: string): string[] =>
  Array.from(document.querySelectorAll(`#${selectId} option`)).map((o) => o.textContent);

describe('Settings > Local model server (1440x900)', () => {
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { writable: true, value: 900 });
    useLocalModelsStore.setState({ probe: null, checking: false });
  });
  afterEach(() => { cleanup(); });

  it.each([
    {
      name: 'reachable', probe: { status: 'reachable', chat_models: ['qwen-coder'], embedding_models: ['nomic-embed'] } satisfies LocalServerProbe,
      expectReadout: (): void => {
        expect(screen.getByTestId('local-model-server-chat').textContent).toContain('qwen-coder');
        expect(screen.getByTestId('local-model-server-chat').textContent).not.toContain('nomic-embed');
        expect(screen.getByTestId('local-model-server-embedding').textContent).toContain('nomic-embed');
      },
    },
    {
      name: 'unreachable', probe: { status: 'unreachable', message: 'refused' } satisfies LocalServerProbe,
      expectReadout: (): void => {
        expect(screen.getByTestId('local-model-server-readout').textContent?.toLowerCase()).toContain('the local model server does not answer');
      },
    },
  ])('shows an address-only form and the $name readout', async ({ probe, expectReadout }) => {
    const client = fakeClient(probe);
    const { container } = render(<LocalModelServerSettings workerClient={client} />);
    const input = screen.getByTestId('local-model-server-url');
    expect(input.getAttribute('placeholder')).toBe('http://127.0.0.1:1234/v1');
    expect(container.querySelectorAll('input[type="password"]').length).toBe(0);
    expect(screen.queryByText(/api key|token/i)).toBeNull();

    fireEvent.change(input, { target: { value: 'http://127.0.0.1:1234/v1' } });
    fireEvent.click(screen.getByTestId('local-model-server-check'));
    await waitFor(() => { expect(screen.getByTestId('local-model-server-readout')).toBeTruthy(); });
    expect(client.checkLocalModels).toHaveBeenCalledWith('http://127.0.0.1:1234/v1');
    expectReadout();

    fireEvent.click(screen.getByTestId('local-model-server-save'));
    await waitFor(() => { expect(client.patchSettings).toHaveBeenCalledWith({ local_model_server_url: 'http://127.0.0.1:1234/v1' }); });
    const classes = Array.from(container.querySelectorAll('[class]')).map((el) => el.getAttribute('class') ?? '');
    expect(classes.filter((c) => FORBIDDEN_CLASSES.test(c))).toEqual([]);
  });

  it('offers probed chat models tagged local only to harnesses and programs that can use them', async () => {
    const harnesses = [harness('Capable', true), harness('Plain', false)];
    const onSubmit = vi.fn();
    const { rerender } = render(
      <LocalChatModelsProvider models={['qwen-coder']}>
        <AgentProfileForm harnesses={harnesses} existingAgents={[]} onSubmit={onSubmit} onCancel={vi.fn()} />
      </LocalChatModelsProvider>,
    );
    await waitFor(() => { expect(optionTexts('agent-model')).toContain('qwen-coder · local (local/qwen-coder)'); });
    fireEvent.change(document.querySelector('#agent-provider') ?? document.body, { target: { value: 'Plain' } });
    await waitFor(() => { expect(optionTexts('agent-model')).toEqual(['CLI default (Plain model)', 'Plain model (Plain-m)', 'Custom model...']); });

    rerender(
      <LocalChatModelsProvider models={['qwen-coder']}>
        <AgentProfileForm initialAgent={program} harnesses={harnesses} existingAgents={[program]} onSubmit={onSubmit} onCancel={vi.fn()} />
      </LocalChatModelsProvider>,
    );
    expect(optionTexts('agent-local-model')).toEqual(['As the program declares', 'qwen-coder · local']);
  });
});
