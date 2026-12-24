import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import type {
  AgentProfile, CoordinatorCommandKind, CoordinatorSettings, CoordinatorSettingsResponse, CoordinatorUnavailable, HarnessCapabilities, HarnessOverview,
} from '@prometheon/contracts';
import { Spec002ApiError, createSettingsApiClient, useAgentRosterStore } from '@prometheon/domain';
import type { SettingsApiClient } from '@prometheon/domain';
import OrchestratorSection from './OrchestratorSection';
import { orchestratorSectionPlugin } from './builtinSections';
import { SettingsClientsContext } from './SettingsPage';
import { searchSettings } from './settingsSearch';

const FORBIDDEN_CLASSES = /#[0-9a-f]{3,8}\b|\b(bg|text|border)-(zinc|slate|gray|neutral)-\d|\bbg-(black|white)\b|\bdark:|transition-all/i;
const ALL: readonly CoordinatorCommandKind[] = ['session_state', 'read_artifact', 'pause_session', 'resume_session', 'create_card', 'return_card_to_backlog', 'request_cards_step'];

function caps(mcp: boolean): HarnessCapabilities {
  return { structured_stream: false, system_prompt: false, resume: false, fork: false, reasoning_stream: false, mcp, sub_agents: false, plan_windows: false, list_models: false, asset_generation: false, reasoning: false, session_resume: false, session_fork: false, cost_reporting: false, web_tools: false, permission_rules: false, local_model_server: false };
}
function harness(id: string, holdsToolLimits = false): HarnessOverview {
  return {
    descriptor: {
      harness_id: id, harness_class: `${id}Harness`, display_name: `${id} CLI`, binary_name: id.toLowerCase(), capabilities: { ...caps(true), holds_tool_limits: holdsToolLimits }, commands: [],
      models: [{ id: `${id}-m1`, label: `${id} M1`, efforts: ['low', 'high'] }, { id: `${id}-m2`, label: `${id} M2`, efforts: [] }],
    },
    detection: { harness_id: id, installed: true, login: 'unknown' },
  };
}
const HARNESSES = [harness('Alpha'), harness('Beta', true)];

function agent(id: string, name: string, commands: CoordinatorCommandKind[] | null, projectId: string | null = null): AgentProfile {
  return {
    id, project_id: projectId, name, role: '',
    runtime: { runtime_kind: 'cli_harness', provider: 'Alpha', model: 'Alpha-m1', system_prompt: '', main_prompt: '', tools: { read: true, edit: false, shell: false, web: false, library_item_ids: [] } },
    output_contract: { kind: 'text', expected_files: [] }, budgets: { timeout_secs: 60, max_turns: null, max_consults: null },
    ui_meta: { category: 'Dev', archived: false, brain_write: false, stop_on_repeat: false, fallback_models: [], fallback_when_judging: false, quota_windows: [], coordinator_commands: commands },
    created_at_utc_ms: 0, updated_at_utc_ms: 0,
  };
}
const AGENTS = [
  agent('agt_b', 'Planner', ['create_card', 'session_state', 'create_card']), agent('agt_a', 'Answerer', ['session_state', 'pause_session']),
  agent('agt_c', 'Worker', null), agent('agt_p', 'Project helper', ['session_state'], 'prj_1'),
];

/** Answers the frozen bodies as the daemon would: the lowest id answers by default, on Alpha unless a CLI is chosen. */
function fakeDaemon(initial: CoordinatorSettings = {}, unavailable?: CoordinatorUnavailable) {
  let stored = initial;
  const answer = (): CoordinatorSettingsResponse => {
    if (unavailable !== undefined) return { settings: stored, commands: [], unavailable };
    const a = AGENTS.find((x) => x.id === (stored.agent_id ?? 'agt_a'));
    const harnessId = stored.default_harness_id ?? 'Alpha';
    const model = stored.model_override ?? (harnessId === 'Alpha' ? 'Alpha-m1' : null);
    return {
      settings: stored, commands: ALL.filter((k) => a?.ui_meta?.coordinator_commands?.includes(k) === true),
      resolved: { agent_id: a?.id ?? '', agent_name: a?.name ?? '', harness_id: harnessId, harness_display_name: `${harnessId} CLI`, ...(model !== null ? { model_id: model } : {}) },
      ...(stored.effort_override != null ? { resolved_effort: stored.effort_override } : {}),
    };
  };
  const update = vi.fn<SettingsApiClient['updateCoordinatorSettings']>((s) => { stored = s; return Promise.resolve(answer()); });
  const client: SettingsApiClient = { getCoordinatorSettings: vi.fn(() => Promise.resolve(answer())), updateCoordinatorSettings: update };
  return { client, update };
}

function mount(client: SettingsApiClient): void {
  render(
    <SettingsClientsContext.Provider value={{ harnesses: HARNESSES, settingsApiClient: client }}>
      <OrchestratorSection onDirtyChange={vi.fn()} focusedEntryId={null} />
    </SettingsClientsContext.Provider>,
  );
}
const select = (name: string): HTMLSelectElement => screen.getByTestId<HTMLSelectElement>(`settings-orchestrator-${name}`);
const options = (name: string): string[] => within(select(name)).getAllByRole('option').map((o) => o.textContent ?? '');
const row = (name: string): string => screen.getByTestId(`settings-orchestrator-${name}`).textContent ?? '';
const commandsShown = (): string[] => within(screen.getByTestId('settings-orchestrator-commands')).getAllByRole('listitem').map((li) => li.dataset['testid'] ?? '');
const loaded = (): Promise<void> => waitFor(() => { expect(select('agent-select').disabled).toBe(false); });
const change = (name: string, value: string): void => { fireEvent.change(select(name), { target: { value } }); };

describe('Orchestrator section (1440x900)', () => {
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { writable: true, value: 900 });
    useAgentRosterStore.setState({ agents: AGENTS });
  });
  afterEach(() => { cleanup(); useAgentRosterStore.getState().reset(); vi.unstubAllGlobals(); vi.restoreAllMocks(); });

  it('shows who answers when nothing is set, offers only global agents that declare commands, in app words and tokens only', async () => {
    mount(fakeDaemon().client);
    await loaded();
    expect(row('agent')).toContain('Not set: Answerer.');
    expect(row('cli')).toContain('Not set: Alpha CLI.');
    expect(row('model')).toContain('Not set: Alpha M1.');
    expect(row('effort')).toContain('Not set: the model’s default.');
    expect(row('fallbacks')).toContain('Not set: the agent has none.');
    expect(options('agent-select')).toEqual(['Default', 'Planner', 'Answerer']);
    expect(screen.getByTestId('settings-orchestrator-never').textContent).toContain('Choose cards in the session');
    expect(document.body.textContent).toContain('the orchestrator only answers plain chat messages and uses the commands below');
    expect(document.body.textContent).not.toMatch(/coordinator|MCP|ticket|consult|dispatch/i);
    const classes = Array.from(document.querySelectorAll('[class]')).flatMap((el) => (el.getAttribute('class') ?? '').split(/\s+/));
    expect(classes.filter((c) => FORBIDDEN_CLASSES.test(c))).toEqual([]);
  });

  it('shows the commands of each chosen agent, in order and without repeats', async () => {
    const { client, update } = fakeDaemon();
    mount(client);
    await loaded();
    expect(commandsShown()).toEqual(['settings-orchestrator-command-session_state', 'settings-orchestrator-command-pause_session']);
    change('agent-select', 'agt_b');
    expect(commandsShown()).toEqual(['settings-orchestrator-command-session_state', 'settings-orchestrator-command-create_card']);
    await waitFor(() => { expect(update).toHaveBeenLastCalledWith({ agent_id: 'agt_b' }); });
    await waitFor(() => { expect(row('agent')).toContain('Only agents that declare commands are offered.'); });
    expect(commandsShown()).toEqual(['settings-orchestrator-command-session_state', 'settings-orchestrator-command-create_card']);
  });

  it('saves CLI, model, effort and fallbacks as one whole object; a reload shows the same; Default and None send what they mean', async () => {
    const { client, update } = fakeDaemon();
    mount(client);
    await loaded();
    change('cli-select', 'Beta');
    expect(options('model-select')).toEqual(['Default', 'Beta M1', 'Beta M2']);
    change('model-select', 'Beta-m1');
    expect(options('effort-select')).toEqual(['Default', 'low', 'high']);
    change('effort-select', 'high');
    // The orchestrator's own CLI is never its fallback.
    expect(options('fallback-0')).toEqual(['Default', 'None', 'Alpha M1 · Alpha CLI', 'Alpha M2 · Alpha CLI']);
    change('fallback-0', 'Alpha::Alpha-m2');
    const saved = { default_harness_id: 'Beta', model_override: 'Beta-m1', effort_override: 'high', fallback_models: [{ harness_id: 'Alpha', model: 'Alpha-m2' }] };
    await waitFor(() => { expect(update).toHaveBeenLastCalledWith(saved); });
    expect(options('fallback-1')).toEqual(['None', 'Alpha M1 · Alpha CLI']);
    cleanup();
    mount(client);
    await loaded();
    expect([select('cli-select').value, select('model-select').value, select('effort-select').value, select('fallback-0').value]).toEqual(['Beta', 'Beta-m1', 'high', 'Alpha::Alpha-m2']);
    change('fallback-0', 'none');
    await waitFor(() => { expect(update).toHaveBeenLastCalledWith({ ...saved, fallback_models: [] }); });
    change('fallback-0', '');
    change('model-select', '');
    await waitFor(() => { expect(update).toHaveBeenLastCalledWith({ default_harness_id: 'Beta' }); });
    await waitFor(() => { expect(row('model')).toContain('Not set: the CLI’s own default model.'); });
  });

  const UNAVAILABLE: readonly (readonly [CoordinatorUnavailable, string])[] = [
    [{ kind: 'no_agent' }, 'No agent declares commands for this yet, so nobody answers plain chat messages.'],
    [{ kind: 'unknown_agent', agent_id: 'agt_gone' }, 'The chosen agent no longer exists, so nobody answers. Choose another.'],
    [{ kind: 'not_runnable', reason: { HarnessNotInstalled: { harness_id: 'Beta' } } }, 'Beta CLI is not installed or not signed in, so nobody answers.'],
    [{ kind: 'no_tool_server', harness_id: 'Alpha' }, 'Alpha CLI cannot keep a chat reply to reading only, so nobody answers. Choose another CLI.'],
    [{ kind: 'no_tool_server', harness_id: 'Beta' }, 'Beta CLI cannot be given the orchestrator’s commands, so it answers in words only.'],
  ];
  it.each(UNAVAILABLE)('says in one sentence why nobody answers (%o) and still lets the user edit', async (unavailable, text) => {
    mount(fakeDaemon({ agent_id: 'agt_gone' }, unavailable).client);
    await loaded();
    expect(screen.getByTestId('settings-orchestrator-status').textContent).toBe(text);
    expect(options('agent-select')).toContain('agt_gone (no longer offered)');
    expect(within(screen.getByTestId('settings-orchestrator-commands')).getByText('Nothing.')).toBeDefined();
  });

  it('shows a refused value at its field and keeps the edit', async () => {
    const { client, update } = fakeDaemon();
    mount(client);
    await loaded();
    update.mockRejectedValueOnce(new Spec002ApiError(422, 'Refused', [{ field: 'model_override', code: 'invalid_field', message: 'Alpha CLI does not offer that model.' }]));
    change('model-select', 'Alpha-m2');
    await waitFor(() => { expect(screen.getByTestId('settings-orchestrator-model-error').textContent).toBe('Alpha CLI does not offer that model.'); });
    expect(select('model-select').value).toBe('Alpha-m2');
    expect(screen.queryByTestId('settings-orchestrator-agent-error')?.textContent ?? '').toBe('');
  });

  it('the client reads the body field by field, refuses an unknown command and sends no unset key', async () => {
    const body = { settings: { agent_id: 'agt_a', fallback_models: [] }, resolved: { agent_id: 'agt_a', agent_name: 'Answerer', harness_id: 'Alpha', harness_display_name: 'Alpha CLI', model_id: null }, resolved_effort: 'HIGH', commands: ['session_state'], unavailable: null };
    const fetchMock = vi.fn((_url: string, _init?: RequestInit) => Promise.resolve(new Response(JSON.stringify(body))));
    vi.stubGlobal('fetch', fetchMock);
    const api = createSettingsApiClient('http://127.0.0.1:1/');
    expect(await api.getCoordinatorSettings()).toEqual({ ...body, resolved: { agent_id: 'agt_a', agent_name: 'Answerer', harness_id: 'Alpha', harness_display_name: 'Alpha CLI' }, resolved_effort: 'high', unavailable: undefined });
    await api.updateCoordinatorSettings({ agent_id: 'agt_a', model_override: null });
    expect(fetchMock).toHaveBeenLastCalledWith('http://127.0.0.1:1/api/settings/orchestrator', expect.objectContaining({ method: 'PATCH', body: '{"agent_id":"agt_a"}' }));
    fetchMock.mockResolvedValueOnce(new Response(JSON.stringify({ ...body, commands: ['approve'] })));
    await expect(api.getCoordinatorSettings()).rejects.toThrow(/CoordinatorCommandKind/);
  });

  it('is one section of Settings at order 25 that "orchestrator", "coordinator" and "chat" find', () => {
    expect(orchestratorSectionPlugin.order).toBe(25);
    for (const query of ['orchestrator', 'coordinator', 'chat']) {
      expect(searchSettings([orchestratorSectionPlugin], query).map((h) => h.sectionId)).toContain('orchestrator');
    }
  });

  it('discloses Codex read-only sandbox and reachable local Codex MCP servers/plugins only when Codex is active', async () => {
    const codex: HarnessOverview = {
      descriptor: {
        harness_id: 'Codex',
        harness_class: 'CodexHarness',
        display_name: 'Codex',
        binary_name: 'codex',
        capabilities: { ...caps(false), holds_tool_limits: true },
        commands: [],
        models: [{ id: 'gpt-5.4', label: 'GPT-5.4', efforts: ['low', 'high'] }],
      },
      detection: { harness_id: 'Codex', installed: true, login: 'signed_in' },
    };
    const harnessesWithCodex = [...HARNESSES, codex];
    const { client } = fakeDaemon({ default_harness_id: 'Codex' }, { kind: 'no_tool_server', harness_id: 'Codex' });
    render(
      <SettingsClientsContext.Provider value={{ harnesses: harnessesWithCodex, settingsApiClient: client }}>
        <OrchestratorSection onDirtyChange={vi.fn()} focusedEntryId={null} />
      </SettingsClientsContext.Provider>,
    );
    await loaded();
    expect(screen.getByTestId('settings-orchestrator-status').textContent).toBe(
      'Codex cannot be given the orchestrator’s commands, so it answers in words only.',
    );
    expect(screen.getByTestId('settings-orchestrator-codex-note').textContent).toBe(
      'Codex runs under its read-only shell sandbox; local Codex MCP servers and plugins in your Codex config remain reachable.',
    );
    const classes = Array.from(document.querySelectorAll('[class]')).flatMap((el) => (el.getAttribute('class') ?? '').split(/\s+/));
    expect(classes.filter((c) => FORBIDDEN_CLASSES.test(c))).toEqual([]);

    cleanup();
    mount(fakeDaemon().client);
    await loaded();
    expect(screen.queryByTestId('settings-orchestrator-codex-note')).toBeNull();
  });
});
