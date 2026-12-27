import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type {
  CreateSessionRequest,
  FlowGraph,
  FlowNode,
  FlowTurnDef,
  Project,
  SessionPreflightCheck,
  SessionPreflightResponse,
  StepSkipCondition,
} from '@prometheon/contracts';
import { createSpec003ApiClient, findBuiltInFlowGraphTemplate, isFlowNodeDisabled, useAppSettingsStore } from '@prometheon/domain';
import { NewSessionModal } from './NewSessionModal';

function agentNode(id: string, label: string, step: string): FlowNode {
  return { id, label, position: { x: 0, y: 0 }, kind: { Agent: { agent_id: 'agt_a', output_globs: [] } }, inputs: [], outputs: [], ui_meta: { turn_id: step } };
}

function stepDef(id: string, order: number, skip: StepSkipCondition | null): FlowTurnDef {
  return { id, order_index: order, title: `Step ${id}`, description: '', skippable_when: skip };
}

function flowWith(skips: ReadonlyArray<StepSkipCondition | null>): FlowGraph {
  return {
    id: 'flw_launch',
    name: 'Launch flow',
    description: '',
    nodes: [agentNode('n_writer', 'Writer', 's0'), agentNode('n_off', 'Reviewer', 's1')],
    edges: [],
    ui_meta: { is_template: false, turns: skips.map((skip, idx) => stepDef(`s${String(idx)}`, idx + 1, skip)) },
  };
}

const project: Project = {
  id: 'prj_a', name: 'A', description: '', root_path: '/a', asset_output_subdir: 'assets', linked_folders: [],
  core_instruction: '', created_at_utc_ms: 0, updated_at_utc_ms: 0, settings: { disabled_node_ids: ['n_off'] },
};

function preflightOf(checks: SessionPreflightCheck[], defaults: Partial<CreateSessionRequest> = {}): SessionPreflightResponse {
  return {
    report: { can_launch: !checks.some((c) => c.status === 'Fail'), skipped_step_ids: [], checks },
    defaults: { title: '', brief: '', yolo_enabled: false, turns: [], ...defaults },
    inputs: [{ node_id: 'in_goal', label: 'Goal', media_kind: 'Text', value: { Text: 'flow goal' }, position: { x: 0, y: 0 } }],
  };
}

/**
 * Renders the modal against a fake daemon; returns the bodies the modal posted to create a
 * session. The bodies it posted to the preflight go to `preflights` when given.
 */
function renderLaunch(preflight: SessionPreflightResponse, flow: FlowGraph = flowWith(['input_is_spec', 'user_authored_cards']), preflights: unknown[] = [], launchProject: Project = project): unknown[] {
  const created: unknown[] = [];
  vi.stubGlobal('fetch', (url: string, init?: RequestInit): Promise<Response> => {
    const body: unknown = typeof init?.body === 'string' ? JSON.parse(init.body) : null;
    if (url.endsWith('/api/sessions/preflight')) {
      preflights.push(body);
      return Promise.resolve(new Response(JSON.stringify(preflight)));
    }
    if (url.endsWith('/api/sessions') && init?.method === 'POST') {
      created.push(body);
      return Promise.resolve(new Response('{"detail":"stop"}', { status: 422 }));
    }
    return Promise.resolve(new Response('[]'));
  });
  render(
    <NewSessionModal isOpen projects={[launchProject]} defaultProjectId="prj_a" agents={[]} flows={[flow]}
      spec003Client={createSpec003ApiClient('http://127.0.0.1:4999')} onClose={vi.fn()} onCreated={vi.fn()} />,
  );
  fireEvent.change(screen.getByTestId('new-session-title'), { target: { value: 'Launch' } });
  fireEvent.change(screen.getByTestId('new-session-flow-select'), { target: { value: flow.id } });
  return created;
}

function checkbox(testId: string): HTMLInputElement {
  const el = screen.getByTestId(testId);
  if (!(el instanceof HTMLInputElement)) throw new Error(`${testId} is not an input`);
  return el;
}

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe('NewSessionModal flow launch', () => {
  it('starts from the prior session of this project and flow, with named inputs and toggles from the flow', async () => {
    renderLaunch(preflightOf([], {
      delivery_policy: 'Manual', yolo_enabled: true, cards_by: 'user', input_is_spec: true, max_rounds: 3,
      named_inputs: { in_goal: 'prior goal' },
    }));
    await waitFor(() => expect(checkbox('new-session-cards-by-user').checked).toBe(true));
    expect(checkbox('new-session-input-is-spec').checked).toBe(true);
    expect(screen.getByTestId('new-session-input-in_goal')).toHaveProperty('value', 'prior goal');
    expect(screen.getByText('Goal')).toBeTruthy();
    expect(screen.getByTestId('new-session-yolo').textContent).toContain('YOLO on');
    expect(screen.getByTestId('new-session-launch-summary').textContent).toContain('Runs 3 rounds at most.');
  });

  it('starts YOLO from the user default when neither the project nor the flow sets it', async () => {
    useAppSettingsStore.setState({ settings: { default_yolo: { auto_resolve_gates: ['approve_card'] } } });
    try {
      renderLaunch(preflightOf([]));
      expect(screen.getByTestId('new-session-yolo').textContent).toContain('YOLO on');
      await waitFor(() => expect(screen.getByTestId('new-session-input-in_goal')).toHaveProperty('value', 'flow goal'));
      fireEvent.click(screen.getByTestId('new-session-yolo'));
      expect(checkbox('new-session-yolo-switch-approve_card').checked).toBe(true);
    } finally {
      useAppSettingsStore.setState({ settings: {} });
    }
  });

  it('shows only the toggles the flow steps declare', async () => {
    renderLaunch(preflightOf([]), flowWith([null, null]));
    await waitFor(() => expect(screen.getByTestId('new-session-input-in_goal')).toHaveProperty('value', 'flow goal'));
    expect(screen.queryByTestId('new-session-input-is-spec')).toBeNull();
    expect(screen.queryByTestId('new-session-cards-by-user')).toBeNull();
  });

  it('renders preflight checks as alerts and blocks a launch only on a failure', async () => {
    const cases: ReadonlyArray<[SessionPreflightCheck, boolean]> = [
      [{ id: 'local_model_server', status: 'Warn', summary: 'The local model server is unreachable' }, false],
      [{ id: 'harness_missing:n_writer', status: 'Fail', summary: 'The CLI is not installed' }, true],
    ];
    for (const [check, blocked] of cases) {
      renderLaunch(preflightOf([check]));
      const alert = await screen.findByTestId(`new-session-preflight-${check.id}`);
      expect(alert.getAttribute('role')).toBe('alert');
      expect(alert.textContent).toContain(check.summary);
      expect(screen.getByTestId('new-session-submit').hasAttribute('disabled')).toBe(blocked);
      cleanup();
    }
  });

  it('re-enables a node the project turned off and confirms the impact of a node turned off', async () => {
    const created = renderLaunch(preflightOf([]));
    await screen.findByTestId('new-session-input-in_goal');
    fireEvent.click(screen.getByTestId('new-session-change-toggle'));
    expect(checkbox('new-session-node-n_off').checked).toBe(false);
    fireEvent.click(checkbox('new-session-node-n_off'));
    expect(checkbox('new-session-node-n_off').checked).toBe(true);
    fireEvent.click(checkbox('new-session-node-n_writer'));
    fireEvent.change(screen.getByTestId('new-session-input-in_goal'), { target: { value: 'typed goal' } });
    fireEvent.change(screen.getByTestId('new-session-attach'), { target: { files: [new File(['hi'], 'notes.txt', { type: 'text/plain' })] } });
    await screen.findByTestId('new-session-attachment');
    fireEvent.click(screen.getByTestId('new-session-submit'));
    fireEvent.click(await screen.findByText('Start anyway'));
    await waitFor(() => expect(created).toHaveLength(1));
    expect(created[0]).toMatchObject({
      turns: [],
      flow_id: 'flw_launch',
      disabled_node_ids: ['n_writer'],
      node_overrides: [{ node_id: 'n_off', changes: { enabled: true } }],
      named_inputs: { in_goal: 'typed goal' },
      attachments: [{ name: 'notes.txt', kind: 'Text', path: expect.stringMatching(/^data:text\/plain;base64,/) }],
    });
  });

  it('shows a node the daemon reports off as off, and lets the session turn it back on', async () => {
    const created = renderLaunch(preflightOf([{ id: 'node_turned_off:n_writer', status: 'Warn', summary: 'Writer is off', node_id: 'n_writer' }]));
    await screen.findByTestId('new-session-input-in_goal');
    fireEvent.click(screen.getByTestId('new-session-change-toggle'));
    await waitFor(() => expect(checkbox('new-session-node-n_writer').checked).toBe(false));
    fireEvent.click(checkbox('new-session-node-n_writer'));
    expect(checkbox('new-session-node-n_writer').checked).toBe(true);
    fireEvent.click(checkbox('new-session-node-n_off'));
    fireEvent.click(screen.getByTestId('new-session-submit'));
    await waitFor(() => expect(created).toHaveLength(1));
    expect(created[0]).toMatchObject({ node_overrides: [{ node_id: 'n_writer', changes: { enabled: true } }, { node_id: 'n_off', changes: { enabled: true } }] });
  });

  it('keeps files out of the checks, refuses files over the limit and offers files only for a flow launch', async () => {
    const preflights: unknown[] = [];
    renderLaunch(preflightOf([], { disabled_node_ids: ['n_writer'] }), undefined, preflights);
    await screen.findByTestId('new-session-input-in_goal');
    const attach = screen.getByTestId('new-session-attach');
    fireEvent.change(attach, { target: { files: [new File([new Uint8Array(10 * 1024 * 1024 + 1)], 'huge.bin')] } });
    expect(screen.getByTestId('new-session-launch-error').textContent).toContain('huge.bin is larger than 10 MiB');
    fireEvent.change(attach, { target: { files: [new File(['hi'], 'notes.txt', { type: 'text/plain' })] } });
    await screen.findByTestId('new-session-attachment');
    fireEvent.click(screen.getByTestId('new-session-cards-by-user'));
    await waitFor(() => expect(preflights.length).toBeGreaterThan(1));
    expect(preflights.every((b) => typeof b === 'object' && b !== null && !('attachments' in b))).toBe(true);
    fireEvent.click(screen.getByTestId('new-session-change-toggle'));
    expect(checkbox('new-session-node-n_writer').checked).toBe(false);
    fireEvent.change(screen.getByTestId('new-session-flow-select'), { target: { value: '' } });
    expect(screen.queryByTestId('new-session-attach')).toBeNull();
  });
});

describe('NewSessionModal launch of a shipped template with a node off in its file (1440x900)', () => {
  const team = findBuiltInFlowGraphTemplate('tpl_software_factory');
  const designedOff = team.nodes.filter((n) => 'Agent' in n.kind && isFlowNodeDisabled(n)).map((n) => n.id);
  const repo: Project = {
    ...project,
    settings: {},
    linked_folders: [{ id: 'fld_app', path: '/a', label: 'App', is_primary_output: true, access: 'ReadWrite', is_writable_on_disk: true, git_branch: 'main', default_target_branch: 'main', description: '', is_git_repo: true, link_status: 'Ready' }],
  };
  const overridesOf = (body: unknown): unknown => (typeof body === 'object' && body !== null && 'node_overrides' in body ? body.node_overrides : []);

  it('starts on one click with no warning, and its switch turns the node on in the request', async () => {
    expect(window.innerWidth).toBe(1440);
    expect(designedOff).toHaveLength(1);
    const off = designedOff[0] ?? '';
    const created = renderLaunch(preflightOf([]), team, [], repo);
    await screen.findByTestId('new-session-input-in_goal');
    expect(screen.getByTestId('new-session-launch-summary').textContent).not.toContain('warning');
    fireEvent.click(screen.getByTestId('new-session-submit'));
    await waitFor(() => expect(created).toHaveLength(1));
    expect(screen.queryByText('Start anyway')).toBeNull();
    expect(overridesOf(created[0]) ?? []).toEqual([]);

    fireEvent.click(screen.getByTestId('new-session-change-toggle'));
    expect(checkbox(`new-session-node-${off}`).checked).toBe(false);
    fireEvent.click(checkbox(`new-session-node-${off}`));
    expect(checkbox(`new-session-node-${off}`).checked).toBe(true);
    fireEvent.click(screen.getByTestId('new-session-submit'));
    await waitFor(() => expect(created).toHaveLength(2));
    expect(screen.queryByText('Start anyway')).toBeNull();
    expect(overridesOf(created[1])).toEqual([{ node_id: off, changes: { enabled: true } }]);
  });

  it('counts a node switched on and back off as untouched: no warning, nothing named', async () => {
    const off = designedOff[0] ?? '';
    const created = renderLaunch(preflightOf([]), team, [], repo);
    await screen.findByTestId('new-session-input-in_goal');
    fireEvent.click(screen.getByTestId('new-session-change-toggle'));
    fireEvent.click(checkbox(`new-session-node-${off}`));
    fireEvent.click(checkbox(`new-session-node-${off}`));
    expect(checkbox(`new-session-node-${off}`).checked).toBe(false);
    expect(screen.getByTestId('new-session-launch-summary').textContent).not.toContain('Leaves out');
    fireEvent.click(screen.getByTestId('new-session-submit'));
    await waitFor(() => expect(created).toHaveLength(1));
    expect(screen.queryByText('Start anyway')).toBeNull();
    expect(overridesOf(created[0]) ?? []).toEqual([]);
    expect(created[0]).not.toMatchObject({ disabled_node_ids: expect.arrayContaining([off]) });
  });

  it('still asks before a session that turns one of its nodes off', async () => {
    const other = team.nodes.find((n) => 'Agent' in n.kind && !isFlowNodeDisabled(n))?.id ?? '';
    const created = renderLaunch(preflightOf([]), team, [], repo);
    await screen.findByTestId('new-session-input-in_goal');
    fireEvent.click(screen.getByTestId('new-session-change-toggle'));
    fireEvent.click(checkbox(`new-session-node-${other}`));
    fireEvent.click(screen.getByTestId('new-session-submit'));
    fireEvent.click(await screen.findByText('Start anyway'));
    await waitFor(() => expect(created).toHaveLength(1));
    expect(created[0]).toMatchObject({ disabled_node_ids: [other] });
  });
});
