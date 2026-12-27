import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import type {
  AgentProfile, EnvStartPreview, FlowNode, HarnessCapabilities, HarnessOverview, InvocationDetailResponse, ProjectEnvPolicy, ProjectEnvironmentResponse,
} from '@prometheon/contracts';
import { Spec002ApiError, createEnvironmentApiClient, parseInvocationDetailResponse, useAgentRosterStore } from '@prometheon/domain';
import type { EnvironmentApiClient } from '@prometheon/domain';
import { loadInvocationInspectorDrawer } from '@prometheon/inspectors';
import { setLocale } from '@prometheon/ui';
import { EnvironmentStartLine, ProjectEnvironmentPanel, StartupWarningStrip, sessionHarnessIds } from './ProjectEnvironmentPanel';

const FORBIDDEN_CLASSES = /#[0-9a-f]{3,8}\b|\b(bg|text|border)-(zinc|slate|gray|neutral)-\d|\bbg-(black|white)\b|\bdark:|transition-all/i;
const KEY_SHAPED = 'sk-proj9f8e7d6c5b4a39281716';
const BILLING = { ClaudeCode: { billing_env_vars: [{ name: 'ANTHROPIC_API_KEY', effect: 'Bills your API account instead of your plan.' }] } };

function respond(policy: ProjectEnvPolicy, harnesses: ProjectEnvironmentResponse['harnesses'] = {}): ProjectEnvironmentResponse {
  return { policy, catalog: { schema_version: 1, secret_name_patterns: ['*KEY*'], strict_names: ['PATH'] }, harnesses };
}

function fakeClient(env: ProjectEnvironmentResponse, over: Partial<EnvironmentApiClient> = {}) {
  const putEnvironment = vi.fn((_id: string, policy: ProjectEnvPolicy) => Promise.resolve({ ...env, policy }));
  const client: EnvironmentApiClient = {
    getEnvironment: vi.fn(() => Promise.resolve(env)), putEnvironment,
    getStartPreview: vi.fn(() => Promise.reject(new Error('unused'))), getHealth: vi.fn(() => Promise.reject(new Error('unused'))),
    getHarnessFacts: vi.fn(() => Promise.reject(new Error('unused'))), ...over,
  };
  return { client, putEnvironment };
}

function addName(field: string, name: string): void {
  fireEvent.click(screen.getByTestId(`env-list-${field}-add`));
  const input = screen.getByTestId(`env-list-${field}-input`);
  fireEvent.change(input, { target: { value: name } });
  fireEvent.keyDown(input, { key: 'Enter' });
}

const agent = (id: string, name: string, provider: string): AgentProfile => ({
  id, name, role: '', created_at_utc_ms: 1, updated_at_utc_ms: 1, output_contract: { kind: 'any' }, budgets: { timeout_secs: 60 },
  runtime: { runtime_kind: 'cli_harness', provider, model: 'm', system_prompt: '', main_prompt: '', tools: { read: true, edit: false, shell: false, web: false, library_item_ids: [] } },
});
const CAPABILITIES: HarnessCapabilities = {
  structured_stream: false, system_prompt: false, resume: false, fork: false, reasoning_stream: false, mcp: false, sub_agents: false,
  plan_windows: false, list_models: false, asset_generation: false, reasoning: false, session_resume: false, session_fork: false,
  cost_reporting: false, web_tools: false, permission_rules: false, local_model_server: false,
};
const overview = (id: string, display: string): HarnessOverview => ({
  descriptor: { harness_id: id, harness_class: `${id}Harness`, display_name: display, binary_name: id, capabilities: CAPABILITIES, commands: [], models: [] },
  detection: { harness_id: id, installed: true, login: 'unknown' },
});

describe('Project run environment (1440x900)', () => {
  beforeEach(() => {
    useAgentRosterStore.setState({ agents: [agent('a1', 'Reviewer', 'Codex')], harnesses: [overview('ClaudeCode', 'Claude Code')] });
  });
  afterEach(() => { cleanup(); useAgentRosterStore.getState().reset(); vi.restoreAllMocks(); vi.unstubAllGlobals(); });

  it('loads, edits every kind of list and strict, and saves the whole policy with the keys it does not know', async () => {
    const { client, putEnvironment } = fakeClient(respond({ ...{ later_key: 1 }, strict_mode: false, pass: ['JAVA_HOME'], hold_back: [], agents: {}, check: null, preview: null, billing_opt_in: [] }));
    render(<ProjectEnvironmentPanel projectId="p1" client={client} />);
    await screen.findByTestId('env-panel');
    expect(screen.queryByTestId('env-billing')).toBeNull();
    expect(screen.queryByTestId('env-list-check.pass')).toBeNull();
    fireEvent.click(screen.getByTestId('env-strict'));
    addName('pass', 'CARGO_*');
    addName('hold_back', 'AWS_*');
    fireEvent.click(screen.getByTestId('env-list-pass-remove-JAVA_HOME'));
    fireEvent.click(screen.getByTestId('env-more'));
    addName('check.pass', 'CI');
    addName('preview.hold_back', 'DEBUG_*');
    fireEvent.change(screen.getByTestId('env-add-agent'), { target: { value: 'a1' } });
    addName('agents.a1.pass', 'NODE_OPTIONS');
    fireEvent.click(screen.getByTestId('env-save'));
    await screen.findByTestId('env-saved');
    expect(putEnvironment).toHaveBeenCalledWith('p1', {
      later_key: 1, strict_mode: true, pass: ['CARGO_*'], hold_back: ['AWS_*'], agents: { a1: { pass: ['NODE_OPTIONS'] } },
      check: { pass: ['CI'] }, preview: { hold_back: ['DEBUG_*'] }, billing_opt_in: [],
    });
    const classes = Array.from(document.querySelectorAll('[class]')).flatMap((el) => (el.getAttribute('class') ?? '').split(/\s+/));
    expect(classes.filter((c) => FORBIDDEN_CLASSES.test(c))).toEqual([]);
    expect(document.querySelectorAll('input[type="password"]')).toHaveLength(0);
  });

  it('does not offer an archived agent for names of its own', async () => {
    const archived: AgentProfile = { ...agent('a2', 'Old helper', 'Codex'), ui_meta: { category: 'Dev', archived: true, brain_write: false, stop_on_repeat: false, fallback_models: [], fallback_when_judging: false, quota_windows: [] } };
    useAgentRosterStore.setState({ agents: [agent('a1', 'Reviewer', 'Codex'), archived] });
    const { client } = fakeClient(respond({ strict_mode: false, pass: [], hold_back: [], agents: {}, check: null, preview: null, billing_opt_in: [] }));
    render(<ProjectEnvironmentPanel projectId="p1" client={client} />);
    await screen.findByTestId('env-panel');
    fireEvent.click(screen.getByTestId('env-more'));
    const options = within(screen.getByTestId('env-add-agent')).getAllByRole('option').map((o) => o.textContent);
    expect(options).toEqual(['Add an agent…', 'Reviewer']);
  });

  it('shows a refused save at the list it names and keeps every edit', async () => {
    const refusal = new Spec002ApiError(422, 'A name pattern has 1 to 128 characters.', [{ field: 'hold_back[0]', code: 'invalid_env_pattern', message: 'A name pattern has 1 to 128 characters.' }]);
    const putEnvironment = vi.fn(() => Promise.reject(refusal));
    const { client } = fakeClient(respond({}), { putEnvironment });
    render(<ProjectEnvironmentPanel projectId="p1" client={client} />);
    await screen.findByTestId('env-panel');
    addName('hold_back', 'AWS_*');
    fireEvent.click(screen.getByTestId('env-save'));
    expect((await screen.findByTestId('env-list-hold_back-error')).textContent).toContain('1 to 128');
    expect(screen.getByTestId('env-list-hold_back').textContent).toContain('AWS_*');
    expect(screen.queryByTestId('env-error')).toBeNull();
    expect(screen.getByTestId('env-save')).toHaveProperty('disabled', false);
    expect(putEnvironment).toHaveBeenCalledTimes(1);
  });

  it('refuses a pasted secret in place: it is neither kept, shown nor sent', async () => {
    const { client, putEnvironment } = fakeClient(respond({}));
    render(<ProjectEnvironmentPanel projectId="p1" client={client} />);
    await screen.findByTestId('env-panel');
    for (const pasted of [KEY_SHAPED, `OPENAI_API_KEY=${KEY_SHAPED}`]) {
      fireEvent.click(screen.queryByTestId('env-list-pass-add') ?? screen.getByTestId('env-list-pass-input'));
      fireEvent.change(screen.getByTestId('env-list-pass-input'), { target: { value: pasted } });
      expect(screen.getByTestId('env-list-pass-input')).toHaveProperty('value', '');
      expect(screen.getByTestId('env-list-pass-error').textContent).toContain("variable's name only");
    }
    expect(document.body.innerHTML).not.toContain(KEY_SHAPED);
    fireEvent.change(screen.getByTestId('env-list-pass-input'), { target: { value: 'GOPATH' } });
    fireEvent.keyDown(screen.getByTestId('env-list-pass-input'), { key: 'Enter' });
    fireEvent.click(screen.getByTestId('env-save'));
    await waitFor(() => { expect(putEnvironment).toHaveBeenCalledTimes(1); });
    expect(JSON.stringify(putEnvironment.mock.calls)).not.toContain(KEY_SHAPED);
    expect(putEnvironment.mock.calls[0]?.[1].pass).toEqual(['GOPATH']);
  });

  it('offers a tick only for a key that bills which is set on this machine or already ticked, naming its CLI and the rule, and a stale tick to untick', async () => {
    const clis = [['ClaudeCode', 'Claude Code'], ['Pi', 'Pi'], ['Codex', 'Codex'], ['OpenCode', 'OpenCode'], ['Hermes', 'Hermes']] as const;
    useAgentRosterStore.setState({ harnesses: clis.map(([id, name]) => overview(id, name)) });
    // Codex has no list, OpenCode an empty one, Hermes no facts at all.
    const harnesses = {
      ...BILLING,
      Pi: { billing_env_vars: [{ name: 'OPENAI_API_KEY', effect: 'Bills that OpenAI account.' }, { name: 'GEMINI_API_KEY', effect: 'Bills that Gemini account.' }] },
      Codex: { billing_undeclared: true }, OpenCode: {},
    };
    const preview: EnvStartPreview = {
      strict_mode: false, held_back_count: 2,
      cli_read: [{ harness_id: 'Pi', name: 'OPENAI_API_KEY', reason: 'billing' }, { harness_id: 'ClaudeCode', name: 'CLAUDE_CODE_OAUTH_TOKEN', reason: 'project_rule' }],
    };
    const getStartPreview = vi.fn(() => Promise.resolve(preview));
    const { client, putEnvironment } = fakeClient(respond({ hold_back: ['OPENAI_*'], billing_opt_in: ['GEMINI_API_KEY', 'GONE_KEY'] }, harnesses), { getStartPreview });
    render(<ProjectEnvironmentPanel projectId="p1" client={client} />);
    await screen.findByTestId('env-billing-OPENAI_API_KEY');
    expect(getStartPreview).toHaveBeenCalledWith('p1', ['ClaudeCode', 'Pi']);
    const box = within(screen.getByTestId('env-billing'));
    // Set on this machine, and already ticked; the Claude Code key is neither, so no box.
    expect(screen.getByTestId('env-billing-GEMINI_API_KEY')).toHaveProperty('checked', true);
    expect(screen.queryByTestId('env-billing-ANTHROPIC_API_KEY')).toBeNull();
    expect(box.getByText('Bills that OpenAI account.')).toBeTruthy();
    expect(box.getAllByText(/· Pi/)).toHaveLength(2);
    expect(screen.getByTestId('env-billing-rule').textContent).toBe('Held back from Pi unless you tick it here; agents on another CLI, code steps and checks get it only if their own settings or a tool server name it, or you pass it on above.'
      + ' With no list of their own, Codex and Hermes are held to every key here unless ticked. One tick gives the key to every CLI that is held to it, named here or not.'
      + ' A CLI that an agent starts by itself gets whatever that agent was given.');
    // A tick no CLI declares any more (the daemon refuses it) has a row to untick.
    expect(box.getByText('No CLI declares this name any more: untick it to save.')).toBeTruthy();
    fireEvent.click(screen.getByTestId('env-billing-stale-GONE_KEY'));
    fireEvent.click(screen.getByTestId('env-billing-OPENAI_API_KEY'));
    expect(box.getByText(/although a held-back name matches it/)).toBeTruthy();
    fireEvent.click(screen.getByTestId('env-billing-GEMINI_API_KEY'));
    expect(screen.getByTestId('env-billing-GEMINI_API_KEY')).toHaveProperty('checked', false);
    fireEvent.click(screen.getByTestId('env-save'));
    await waitFor(() => { expect(putEnvironment.mock.calls[0]?.[1].billing_opt_in).toEqual(['OPENAI_API_KEY']); });
    expect(document.body.innerHTML).not.toContain('CLAUDE_CODE_OAUTH_TOKEN');
  });

  it('speaks Spanish around the names, which stay as typed', async () => {
    setLocale('es');
    try {
      const { client } = fakeClient(respond({ strict_mode: true, pass: ['JAVA_HOME'], hold_back: [] }));
      render(<ProjectEnvironmentPanel projectId="p1" client={client} />);
      expect((await screen.findByTestId('env-panel')).textContent).toContain('Entorno de ejecución');
      expect(screen.getByTestId('env-list-pass-remove-JAVA_HOME').getAttribute('aria-label')).toBe('Quitar JAVA_HOME de pasadas');
      addName('pass', '*');
      expect(screen.getByTestId('env-list-pass-error').textContent).toBe('* solo coincidiría con todas las variables: nombra las variables.');
      expect(screen.getByTestId('env-more').textContent).toBe('Nombres para un agente, comprobaciones y vistas previas');
    } finally {
      setLocale(null);
    }
  });

  it('says in one start line how many variables are held back and which a CLI is held to, and nothing when the read fails', async () => {
    const preview: EnvStartPreview = { strict_mode: false, held_back_count: 4, cli_read: [{ harness_id: 'ClaudeCode', name: 'ANTHROPIC_API_KEY', reason: 'billing' }] };
    const getStartPreview = vi.fn(() => Promise.resolve(preview));
    const { client } = fakeClient(respond({}), { getStartPreview });
    const { rerender } = render(<EnvironmentStartLine projectId="p1" harnessIds={['ClaudeCode']} client={client} />);
    expect((await screen.findByTestId('new-session-environment')).textContent).toBe('4 of your variables held back, including ANTHROPIC_API_KEY held back from Claude Code');
    expect(getStartPreview).toHaveBeenCalledWith('p1', ['ClaudeCode']);
    const failing = fakeClient(respond({}), { getStartPreview: vi.fn(() => Promise.reject(new Error('404'))) }).client;
    rerender(<EnvironmentStartLine projectId="p1" harnessIds={['Codex']} client={failing} />);
    await waitFor(() => { expect(screen.queryByTestId('new-session-environment')).toBeNull(); });
    const node: FlowNode = { id: 'n1', label: 'Review', position: { x: 0, y: 0 }, inputs: [], outputs: [], kind: { Agent: { agent_id: 'a1', output_globs: [] } }, ui_meta: { override_patch: { provider: 'Pi' } } };
    expect(sessionHarnessIds([agent('a1', 'Reviewer', 'Codex'), agent('a2', 'Writer', 'ClaudeCode')], [node], ['Writer', 'Writer'])).toEqual(['ClaudeCode', 'Pi']);
  });

  it('lists the passed and held-back names of an invocation from its audit, and nothing for one without', async () => {
    const { default: Drawer } = await loadInvocationInspectorDrawer();
    const base = parseInvocationDetailResponse({
      id: 'inv_1', run_id: 'r', node_id: 'n', agent_id: 'a1', iteration: 1, is_demo: false, succeeded: true, started_at_utc_ms: 1,
      duration_ms: 1, input_tokens: 0, output_tokens: 0, incomplete_metrics: false,
      env_audit: { scope: 'agent', strict_mode: true, passed: ['HOME', 'PATH'], held_back: [{ name: 'GITHUB_TOKEN', reason: 'secret_name' }, { name: 'X', reason: 'later_reason' }] },
    });
    const { rerender } = render(<Drawer detail={base} apiBaseUrl="http://daemon.test" onClose={(): void => undefined} />);
    expect(screen.getByTestId('invocation-env-counts').textContent).toBe('2 passed on · 1 held back · strict');
    fireEvent.click(screen.getByTestId('invocation-env-toggle'));
    expect(screen.getByTestId('invocation-env-passed').textContent).toBe('HOMEPATH');
    expect(screen.getByTestId('invocation-env-held-back').textContent).toBe('GITHUB_TOKEN · Looks like a secret');
    const { env_audit: _audit, ...older }: InvocationDetailResponse = base;
    rerender(<Drawer detail={older} apiBaseUrl="http://daemon.test" onClose={(): void => undefined} />);
    expect(screen.queryByTestId('invocation-env-panel')).toBeNull();
  });

  it('shows the start warning as one dismissible line', async () => {
    const getHealth = vi.fn(() => Promise.resolve({ status: 'ok', startup_warnings: [{ kind: 'data_dir_in_git_repo' as const, message: 'The app data folder is inside a Git repository.', path: '/repo/data' }] }));
    render(<StartupWarningStrip client={{ getHealth }} />);
    expect((await screen.findByTestId('startup-warning-strip')).textContent).toContain('/repo/data');
    fireEvent.click(screen.getByTestId('startup-warning-dismiss'));
    expect(screen.queryByTestId('startup-warning-strip')).toBeNull();
  });

  it('calls the frozen routes and answers a 422 as a typed error naming the field', async () => {
    const fetchMock = vi.fn((url: string, init?: RequestInit) => Promise.resolve(init?.method === 'PUT'
      ? new Response(JSON.stringify({ status: 422, detail: 'Refused', fields: [{ field: 'check.pass[0]', code: 'invalid_env_pattern', message: 'Refused' }] }), { status: 422 })
      : new Response(JSON.stringify(url.includes('/preview') ? { strict_mode: true, held_back_count: 2 }
        : url.endsWith('/environment') ? { policy: { pass: ['A'], later_key: 1 }, catalog: { schema_version: 1, secret_name_patterns: [], strict_names: [] }, harnesses: { Codex: { billing_undeclared: true }, Pi: {} } } : { status: 'ok' }))));
    vi.stubGlobal('fetch', fetchMock);
    const api = createEnvironmentApiClient('http://daemon.test/');
    expect(await api.getStartPreview('p 1', ['ClaudeCode', 'Codex'])).toEqual({ strict_mode: true, held_back_count: 2, cli_read: [] });
    expect(fetchMock.mock.calls[0]?.[0]).toBe('http://daemon.test/api/projects/p%201/environment/preview?harnesses=ClaudeCode,Codex');
    expect(await api.getHealth()).toEqual({ status: 'ok', startup_warnings: [] });
    const refused = await api.putEnvironment('p1', { strict_mode: true }).catch((err: unknown) => err);
    expect(refused).toBeInstanceOf(Spec002ApiError);
    expect(refused instanceof Spec002ApiError ? refused.fields.map((f) => f.field) : []).toEqual(['check.pass[0]']);
    expect(fetchMock.mock.calls[2]?.[1]).toMatchObject({ method: 'PUT', body: '{"strict_mode":true}' });
    const read = await api.getEnvironment('p1');
    expect(read.policy).toMatchObject({ later_key: 1, pass: ['A'], hold_back: [], check: null, strict_mode: false });
    expect([read.harnesses?.['Codex']?.billing_undeclared, read.harnesses?.['Pi']?.billing_undeclared]).toEqual([true, undefined]);
  });
});
