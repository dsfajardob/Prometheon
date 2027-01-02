import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { FlowConfigFile, FlowGraph, FlowTurnDef, GateKind, OpenGate, OutputKind, Project, Session, YoloConfig } from '@prometheon/contracts';
import { createSpec003ApiClient, turnRoundFlowEngine, useSessionStore, yoloCanDecide } from '@prometheon/domain';
import { makeSession, makeTurn } from '@prometheon/domain/testing';
import { NewSessionModal } from './NewSessionModal';
import { SessionTurnLine, turnGateKind } from './SessionTurnLine';
import { TurnView } from './TurnView';

const FORBIDDEN_CLASSES = /#[0-9a-f]{3,8}\b|\b(bg|text|border|ring|fill)-(zinc|slate|gray|neutral|black|white)\b|\bdark:|transition-all/i;

const EVERY_YOLO_SWITCH: YoloConfig = {
  auto_resolve_gates: ['approve_output', 'select_items', 'approve_card', 'approve_fix', 'node_human_review', 'confirm_delivery', 'limit_decision', 'pre_turn_wait_for_me'],
  auto_answer_questions: true,
};

function flowConfig(secondStep: Partial<FlowTurnDef>): FlowConfigFile {
  return {
    schema_version: 1, flow_id: 'flw_custom', name: 'Custom', description: '', is_template: false, engine_class: turnRoundFlowEngine.className,
    start_node: { node_id: 'start', label: 'Start', position: { x: 0, y: 0 } }, end_node: { node_id: 'end', label: 'End', position: { x: 600, y: 0 } },
    turns: [{ id: 'turn_1', order_index: 1, title: 'Draft', description: '' }, { id: 'turn_2', order_index: 2, title: 'Publish', description: '', ...secondStep }],
    inputs: [], agents: [], loops: [], connections: [],
  };
}

function sessionForFlow(secondStep: Partial<FlowTurnDef>, secondStatus: Session['turns'][number]['status'] = 'Pending'): Session {
  return makeSession({
    id: 'ses_custom', yolo_enabled: true, yolo: EVERY_YOLO_SWITCH,
    launch_snapshot: { flow: flowConfig(secondStep), skipped_step_ids: [], launched_at_utc_ms: 1 },
    turns: [
      makeTurn({ id: 'trn_1', session_id: 'ses_custom', step_id: 'turn_1', title: 'Draft', order_index: 0, status: 'Done' }),
      makeTurn({ id: 'trn_2', session_id: 'ses_custom', step_id: 'turn_2', title: 'Publish', order_index: 1, status: secondStatus, human_gate: false }),
    ],
  });
}

function flowGraph(id: string, name: string, outputKind: OutputKind, stepOutputKind?: OutputKind): FlowGraph {
  return {
    id, name, description: '', edges: [],
    nodes: [{ id: `n_${id}`, label: 'Worker', position: { x: 0, y: 0 }, kind: { Agent: { agent_id: null, required_output: outputKind, output_globs: [] } }, inputs: [], outputs: [], ui_meta: { turn_id: 'turn_1' } }],
    ui_meta: { is_template: false, turns: [{ id: 'turn_1', order_index: 1, title: 'Work', description: '', ...(stepOutputKind !== undefined ? { output_kind: stepOutputKind } : {}) }] },
  };
}

describe('Custom turns in session screens (1440x900)', () => {
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { configurable: true, writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { configurable: true, writable: true, value: 900 });
    useSessionStore.getState().reset();
  });
  afterEach(() => { cleanup(); vi.unstubAllGlobals(); useSessionStore.getState().reset(); });

  it('TurnView shows Try again on a failed turn and Continue / Stop here from an open Wait-for-me gate even with every YOLO switch on', async () => {
    expect(yoloCanDecide('pre_turn_wait_for_me')).toBe(false);
    let openGates: OpenGate[] = [];
    const posts: { readonly url: string; readonly body: unknown }[] = [];
    const failedSession = sessionForFlow({ wait_for_me: true }, 'Failed');
    vi.stubGlobal('fetch', vi.fn(async (url: string, init?: RequestInit): Promise<Response> => {
      if (url.endsWith('/api/attention')) {
        // The route answers the three lists (items, notices, activity) since EPC-011.
        return new Response(JSON.stringify({ items: openGates.map((g) => ({
          id: `attn-${g.gate_id}`, kind: 'HumanReviewGate', session_id: g.session_id, session_title: 'Custom', project_name: 'demo',
          turn_id: g.turn_id, card_code: null, sentence: g.prompt, action_label: 'Continue', waiting_since_utc_ms: 1, gate: g,
        })), notices: [], activity: [] }), { status: 200 });
      }
      if (init?.method === 'POST') posts.push({ url, body: typeof init.body === 'string' && init.body.length > 0 ? JSON.parse(init.body) : null });
      return new Response(JSON.stringify(failedSession), { status: 200 });
    }));
    useSessionStore.setState({ sessions: [failedSession], client: createSpec003ApiClient('http://daemon.test') });

    const baseProps = { agents: [], flows: [], selectedTurnId: 'trn_2', onSelectTurn: vi.fn(), onOpenView: vi.fn(), visibleViewIds: ['turn'] as const, onAddTurn: vi.fn() };
    const { container, rerender } = render(<TurnView {...baseProps} session={failedSession} />);
    const retryBtn = screen.getByTestId('turn-retry-button');
    expect(retryBtn.textContent?.trim()).toBe('Try again');
    fireEvent.click(retryBtn);
    await waitFor(() => { expect(posts).toHaveLength(1); });
    expect(posts[0]?.url).toBe('http://daemon.test/api/sessions/ses_custom/turns/trn_2/retry');
    expect(container.innerHTML).not.toMatch(FORBIDDEN_CLASSES);

    const doneSession = sessionForFlow({ wait_for_me: true }, 'Done');
    rerender(<TurnView {...baseProps} session={doneSession} />);
    await waitFor(() => { expect(useSessionStore.getState().gates).toEqual([]); });
    expect(screen.queryByText('Waits for you')).toBeNull();

    openGates = [{
      gate_id: 'gate_wait', session_id: 'ses_custom', kind: 'pre_turn_wait_for_me', version: 1,
      prompt: "'Publish' waits for you before it starts. Continue lets this step run for this round, every card and every rerun; Stop here ends the session",
      turn_id: 'trn_2', card_id: null, opened_at_utc_ms: 2,
    }];
    await act(async () => { await useSessionStore.getState().loadGates(); });
    rerender(<TurnView {...baseProps} session={doneSession} />);
    expect(await screen.findByText('Waits for you')).toBeTruthy();
    expect(screen.getByTestId('turn-gate-go-on').textContent).toBe('Continue');
    fireEvent.click(screen.getByTestId('turn-gate-go-on'));
    await waitFor(() => { expect(posts).toHaveLength(2); });
    expect(posts[1]).toEqual({ url: 'http://daemon.test/api/sessions/ses_custom/gates/gate_wait/decide', body: { expected_version: 1, round: 1, decision: { decision: 'approve' } } });

    fireEvent.click(screen.getByTestId('turn-gate-menu'));
    fireEvent.click(screen.getByTestId('turn-gate-stop'));
    fireEvent.click(await screen.findByTestId('turn-gate-stop-accept'));
    await waitFor(() => { expect(posts).toHaveLength(3); });
    expect(posts[2]).toEqual({ url: 'http://daemon.test/api/sessions/ses_custom/gates/gate_wait/decide', body: { expected_version: 1, round: 1, decision: { decision: 'stop' } } });
    expect(container.innerHTML).not.toMatch(FORBIDDEN_CLASSES);
  });

  it('SessionTurnLine::turnGateKind reads stepWaitsForMe so wait_for_me and the legacy gate spelling render identically', () => {
    const cases: ReadonlyArray<readonly [Partial<FlowTurnDef>, GateKind | null]> = [
      [{}, null], [{ wait_for_me: false }, null], [{ wait_for_me: true }, 'pre_turn_wait_for_me'],
      [{ gate: { kind: 'pre_turn_wait_for_me' } }, 'pre_turn_wait_for_me'],
      [{ wait_for_me: true, gate: { kind: 'approve_output' } }, 'pre_turn_wait_for_me'],
      [{ gate: { kind: 'approve_output' } }, 'approve_output'],
    ];
    for (const [patch, expected] of cases) {
      const session = sessionForFlow(patch);
      const secondTurn = session.turns[1];
      expect(secondTurn).toBeDefined();
      if (secondTurn !== undefined) expect(turnGateKind(session, secondTurn)).toBe(expected);
    }

    const first = render(<SessionTurnLine session={sessionForFlow({ wait_for_me: true })} selectedTurnId={null} onSelectTurn={vi.fn()} />);
    const fieldGate = screen.getByTestId('turn-line-gate-trn_2');
    expect(fieldGate.getAttribute('data-gate-kind')).toBe('pre_turn_wait_for_me');
    expect(fieldGate.getAttribute('data-auto')).toBe('false');
    // Not reached yet: it will wait there, it does not wait now.
    expect(fieldGate.getAttribute('title')).toBe('Will wait for you here');
    const fieldHtml = fieldGate.outerHTML;
    expect(first.container.innerHTML).not.toMatch(FORBIDDEN_CLASSES);
    first.unmount();

    const second = render(<SessionTurnLine session={sessionForFlow({ gate: { kind: 'pre_turn_wait_for_me' } })} selectedTurnId={null} onSelectTurn={vi.fn()} />);
    expect(screen.getByTestId('turn-line-gate-trn_2').outerHTML).toBe(fieldHtml);
    expect(second.container.innerHTML).not.toMatch(FORBIDDEN_CLASSES);
  });

  it('NewSessionModal heads non-code flows with "Folders its agents may read" and omits target branches while keeping code flows unchanged', async () => {
    const project: Project = {
      id: 'prj_1', name: 'Workspace', description: '', root_path: '/repo', asset_output_subdir: 'assets', core_instruction: '',
      created_at_utc_ms: 0, updated_at_utc_ms: 0,
      linked_folders: [{ id: 'fld_app', path: '/repo/app', label: 'App', is_primary_output: true, access: 'ReadWrite', is_writable_on_disk: true, git_branch: 'main', default_target_branch: 'main', description: '', is_git_repo: true, link_status: 'Ready' }],
    };
    const flows = [flowGraph('flw_notes', 'Research notes', 'Text', 'Text'), flowGraph('flw_code', 'Build feature', 'Code')];
    const listBranches = vi.fn(async (): Promise<readonly string[]> => ['main', 'release']);
    vi.stubGlobal('fetch', vi.fn(async (): Promise<Response> => new Response(JSON.stringify({ report: { can_launch: true, skipped_step_ids: [], checks: [] }, defaults: { title: '', brief: '', yolo_enabled: false, turns: [] }, inputs: [] }), { status: 200 })));

    const { container } = render(<NewSessionModal isOpen projects={[project]} defaultProjectId="prj_1" agents={[]} flows={flows} listFolderBranches={listBranches} onClose={vi.fn()} onCreated={vi.fn()} />);
    await waitFor(() => { expect(listBranches).toHaveBeenCalledWith('fld_app'); });

    fireEvent.change(screen.getByTestId('new-session-flow-select'), { target: { value: 'flw_notes' } });
    const scope = screen.getByTestId('new-session-folder-scope');
    expect(within(scope).getByText('Folders its agents may read')).toBeTruthy();
    expect(within(scope).queryByText('Linked folders')).toBeNull();
    expect(within(scope).getByText('ReadWrite')).toBeTruthy();
    expect(screen.queryByTestId('new-session-delivery')).toBeNull();
    expect(screen.queryByTestId('new-session-folder-branch-trigger-fld_app')).toBeNull();
    expect(container.innerHTML).not.toMatch(FORBIDDEN_CLASSES);

    fireEvent.change(screen.getByTestId('new-session-flow-select'), { target: { value: 'flw_code' } });
    expect(within(scope).getByText('Linked folders')).toBeTruthy();
    expect(within(scope).queryByText('Folders its agents may read')).toBeNull();
    expect(screen.getByTestId('new-session-delivery-summary').textContent).toContain('App → main');
    fireEvent.click(screen.getByTestId('new-session-delivery-toggle'));
    expect(screen.getByTestId('new-session-folder-branch-trigger-fld_app')).toBeTruthy();

    // Turning off the only Code agent switches the heading and hides target branches.
    fireEvent.click(screen.getByTestId('new-session-change-toggle'));
    fireEvent.click(screen.getByTestId('new-session-node-n_flw_code'));
    expect(within(scope).getByText('Folders its agents may read')).toBeTruthy();
    expect(screen.queryByTestId('new-session-delivery')).toBeNull();
    expect(container.innerHTML).not.toMatch(FORBIDDEN_CLASSES);
  });
});
