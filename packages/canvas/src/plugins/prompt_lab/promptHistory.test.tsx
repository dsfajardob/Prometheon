import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import type { EntityVersionSummary, LabExperiment, VersionOrigin, PluginHostApi, PluginListEntry, PluginScopeEntry, PromptTarget } from '@prometheon/contracts';
import { usePluginsStore } from '@prometheon/domain';
import { Toaster, clearToasts } from '@prometheon/ui';
import { ScopedPluginSlot } from '../AgentPluginsSection';
import { AgentLabSection } from './AgentLabSection';
import { PROMPT_LAB_SURFACE, createPromptLabUi } from './index';
import { PromptHistoryPanel } from './PromptHistoryPanel';
import type { PromptLabClient } from './PromptLabPage';

const SYS: PromptTarget = { kind: 'agent_system_prompt', agent_id: 'a1' };
const V = (revision: number, origin: VersionOrigin, restored_from?: number): EntityVersionSummary => ({
  revision, saved_at_utc_ms: revision * 1000, summary: 'Changed the prompt', origin, ...(restored_from === undefined ? {} : { restored_from }),
  prompt_change: { field: 'system_prompt', before: `Old ${String(revision)}`, after: `New ${String(revision)}` },
});
const HISTORY = [V(2, { kind: 'manual_edit' }), V(5, { kind: 'restore' }, 2), V(4, { kind: 'accepted_proposal', proposal_id: 'p1' }), V(3, { kind: 'lab_experiment', experiment_id: 'exp1' })];
const EXP: LabExperiment = {
  experiment_id: 'exp1', name: 'Brevity', target: SYS, variants: [{ variant_id: 'v1', label: 'Shorter', text: 'Be brief.' }],
  cases: [{ case_id: 'c1', label: 'Greeting', input: { kind: 'written', text: 'Say hi' } }], scoring: { kind: 'checks_only' }, limits: { max_runs: 12 }, created_at_utc_ms: 1,
};
function fake(over: Partial<PromptLabClient> = {}): PromptLabClient {
  const none = vi.fn(() => Promise.reject(new Error('unused')));
  return {
    listTargets: vi.fn(() => Promise.resolve([{ key: 'system:a1', label: 'Writer · system prompt', agentId: 'a1', agentName: 'Writer', target: SYS, current: 'Be thorough.' }])),
    listExperiments: vi.fn(() => Promise.resolve([{ experiment_id: 'exp1', name: 'Brevity', target: SYS, case_count: 1, variant_count: 1, created_at_utc_ms: 1, running: false }])),
    getExperiment: vi.fn(() => Promise.resolve({ experiment: EXP, cells: [], marks: [], verdicts: [], running: false })),
    createExperiment: none, putCase: none, deleteCase: none, putVariant: none, deleteVariant: none, preflight: none, start: none, judgePreflight: none,
    startJudge: none, cancel: none, putMark: none, readOutput: none, follow: vi.fn(() => (): void => undefined),
    promptHistory: vi.fn(() => Promise.resolve(HISTORY)), restoreVersion: vi.fn(() => Promise.resolve()), adoptVariant: vi.fn(() => Promise.resolve(3)),
    ...over,
  };
}
const host: PluginHostApi = { loadData: vi.fn(), runAction: vi.fn(), loadTraces: vi.fn(), openSurface: vi.fn() };
const texts = (id: string): (string | null)[] => screen.getAllByTestId(id).map((e) => e.textContent);

describe('prompt history (1440x900)', () => {
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { writable: true, value: 900 });
    usePluginsStore.setState({ installed: [] });
  });
  afterEach(() => { cleanup(); clearToasts(); vi.unstubAllGlobals(); vi.restoreAllMocks(); });

  it('lists versions newest first with their origin in words and the change, and restores only after the confirmation', async () => {
    const client = fake();
    render(<PromptHistoryPanel client={client} targets={[SYS]} />);
    await waitFor(() => { expect(screen.getAllByTestId('prompt-version')).toHaveLength(4); });
    expect(texts('prompt-version-origin')).toEqual(['Restored from version 2', 'From an accepted proposal', 'From an experiment', 'Edited by hand']);
    expect(texts('prompt-version-diff')[0]).toBe('- Old 5+ New 5');
    fireEvent.click(screen.getByTestId('prompt-version-menu-3'));
    fireEvent.click(screen.getByTestId('prompt-version-restore-3'));
    expect(within(screen.getByTestId('prompt-restore-dialog')).getByText('Restore version 3?')).toBeTruthy();
    expect(client.restoreVersion).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId('prompt-restore-confirm'));
    await waitFor(() => { expect(client.restoreVersion).toHaveBeenCalledWith(SYS, 3); });
    await waitFor(() => { expect(client.promptHistory).toHaveBeenCalledTimes(2); });
  });

  it('Use this variant writes it as a version from the experiment, and Undo in the toast restores the version before', async () => {
    const client = fake();
    const Page = createPromptLabUi(client).components[PROMPT_LAB_SURFACE];
    if (Page === undefined) throw new Error('no page');
    render(<><Page pluginId="prompt-lab" surface={{ id: 'lab', title: 'Prompt Lab', slot: 'app_page', view: 'text', data_file: 'lab.json' }} scope={{ kind: 'app' }} host={host} /><Toaster /></>);
    await screen.findByRole('option', { name: 'Brevity' });
    fireEvent.change(screen.getByTestId('lab-experiment'), { target: { value: 'exp1' } });
    fireEvent.click(await screen.findByTestId('lab-adopt-v1'));
    await waitFor(() => { expect(client.adoptVariant).toHaveBeenCalledWith(SYS, 'Be brief.', 'exp1'); });
    expect(await screen.findByText('Shorter is now the current version')).toBeTruthy();
    fireEvent.click(screen.getByRole('button', { name: 'Undo' }));
    await waitFor(() => { expect(client.restoreVersion).toHaveBeenCalledWith(SYS, 3); });
    await waitFor(() => { expect(client.listTargets).toHaveBeenCalledTimes(3); });
  });

  it('adds Open in Prompt Lab and the last three versions to the agent editor, only while the plugin is on', async () => {
    const manifest = Object.values(import.meta.glob<string>('../../../../../plugins/prompt-lab/prometheon-plugin.json', { query: '?raw', import: 'default', eager: true }))[0] ?? '';
    expect(manifest).toContain('{ "id": "agent_lab", "title": "Prompt Lab", "slot": "agent_section"');
    vi.stubGlobal('fetch', vi.fn(() => Promise.resolve(new Response(JSON.stringify(HISTORY)))));
    const entry: PluginListEntry = {
      manifest: {
        schema_version: 2, plugin_id: 'prompt-lab', name: 'Prompt Lab', version: '1.0.0', description: '', capabilities: [], env_names: [], settings_schema: [], ui_module: 'prompt_lab',
        contributes: { surfaces: [{ id: 'agent_lab', title: 'Prompt Lab', slot: 'agent_section', view: 'text', data_file: 'agent_lab.json' }] },
      },
      state: 'on', compatibility: { status: 'compatible' }, review_hash: 'h', env: [],
      trust_review: { runs: [], reads_env: [], writes: [], network_hosts: [], uses_grants: [], spends_quota: true, script_files: [] },
    };
    usePluginsStore.setState({ installed: [entry] });
    for (const enabled of [false, true]) {
      const entries: PluginScopeEntry[] = [{ plugin_id: 'prompt-lab', effective: { plugin_id: 'prompt-lab', enabled, deciding_layer: 'app', settings: {}, defaulted_keys: [], forced_safe_keys: [] } }];
      const { container, unmount } = render(<ScopedPluginSlot slot="agent_section" scope={{ kind: 'agent', workspace: '/w', agentId: 'a1' }} projectId="proj" entries={entries} />);
      if (enabled) {
        expect(await screen.findByTestId('agent-lab-open')).toBeTruthy();
        await waitFor(() => { expect(texts('prompt-version-origin')).toHaveLength(3); });
      } else expect(container.innerHTML).toBe('');
      unmount();
    }
    const client = fake();
    render(<AgentLabSection pluginId="prompt-lab" surface={{ id: 'agent_lab', title: 'Prompt Lab', slot: 'agent_section', view: 'text', data_file: 'agent_lab.json' }}
      scope={{ kind: 'agent', workspace: '/w', agentId: 'a1' }} host={host} client={client} />);
    fireEvent.click(screen.getByTestId('agent-lab-open'));
    await waitFor(() => { expect(screen.getByTestId<HTMLSelectElement>('lab-target').value).toBe('system:a1'); });
  });
});
