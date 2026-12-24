import type { ReactElement } from 'react';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { AgentProfile, AvailableRoutesResponse, FlowConfigFile, OpenGate, Project, RoundRosterNode, RouteTarget, Session, SessionPlanResponse, SessionViewProps } from '@prometheon/contracts';
import { Spec002ApiError, createSpec003ApiClient, useProjectStore, useSessionStore } from '@prometheon/domain';
import { makeCard, makeExec, makeSession, makeTurn } from '@prometheon/domain/testing';
import { BoardView } from './BoardView';
import { PlanView } from './PlanView';
import { SessionGraphView } from './SessionGraphView';

const S = 'ses_own';
const HARDCODED = /(bg|text|border|ring|from|to|via)-(zinc|slate|gray|neutral|black|white)|#[0-9a-fA-F]{6}\b|transition-all/;
const WEB: RouteTarget = { tag: 'web', node_id: 'n_web', agent_name: 'Web Dev', step_id: 'step_build' };
const DOCS: RouteTarget = { tag: null, node_id: 'n_docs', agent_name: 'Docs', step_id: 'step_build' };
const ROUTES: Record<string, RouteTarget[]> = { '': [WEB, DOCS], fld_api: [DOCS], fld_none: [] };
/** The step's roster: QA checks only Web Dev's work, so it never counts a Docs card. */
const ROSTER: RoundRosterNode[] = [{ node_id: 'n_docs', agent_name: 'Docs' }, { node_id: 'n_qa', agent_name: 'QA', checks: ['n_web'] }, { node_id: 'n_web', agent_name: 'Web Dev' }];
const WRITER: AgentProfile = {
  id: 'agt_writer', name: 'Writer', role: 'Worker', created_at_utc_ms: 0, updated_at_utc_ms: 0, output_contract: { kind: 'any' }, budgets: { timeout_secs: 60 },
  runtime: { runtime_kind: 'cli_harness', provider: 'Hermes', model: 'm', system_prompt: '', main_prompt: '', tools: { read: true, edit: false, shell: false, web: false, library_item_ids: [] } },
};
const REFUSAL = 'No agent takes card C-3 in this folder. Tag it with one of: any tag → Docs.';
const card = (code: string, extra = {}) => makeCard({ id: `crd_${code}`, session_id: S, code, title: `Card ${code}`, column: 'Backlog', round: 2, ...extra });
const FLOW: FlowConfigFile = {
  schema_version: 1, flow_id: 'flw_own', name: 'Own', description: '', is_template: false, engine_class: 'TurnRoundFlowEngine',
  start_node: { node_id: 'start', label: 'Start', position: { x: 0, y: 0 } }, end_node: { node_id: 'end', label: 'End', position: { x: 0, y: 0 } },
  turns: [], inputs: [], loops: [], connections: [],
  agents: [['n_web', 'Web Dev'], ['n_docs', 'Docs'], ['n_qa', 'QA']].map(([node_id = '', label = '']) => ({ node_id, label, turn_id: 'step_build', position: { x: 0, y: 0 } })),
};
const SESSION: Session = makeSession({
  id: S, project_id: 'prj_own', current_round: 2,
  launch_snapshot: { flow: FLOW, skipped_step_ids: [], launched_at_utc_ms: 1 },
  round_team: { round: 2, members: [{ node_id: 'n_web', agent_name: 'Web Dev', role: 'owner' }, { node_id: 'n_qa', agent_name: 'QA', role: 'verifier' }], off_round_node_ids: ['n_docs'] },
  cards: [card('C-1', { tags: ['web'], owner_tag: 'web' }), card('C-2', { tags: ['web'], owner_tag: 'web' }), card('C-3', { folder_id: 'fld_api' }), card('C-4', { folder_id: 'fld_none' })],
  turns: [makeTurn({ id: 'trn_build', session_id: S, round: 2, step_id: 'step_build', status: 'Running',
    agents: ['Web Dev', 'Docs', 'QA'].map((agent_name) => makeExec({ agent_id: null, agent_name, status: 'Pending' })) })],
});
const PLAN: SessionPlanResponse = { session_id: S, waves: [{ number: 1, card_codes: ['C-1', 'C-2', 'C-3', 'C-4'] }], edges: [], critical_path_codes: [], max_parallel_cards: null, later_codes: [], waiting_on_blocked_codes: [], preselected_codes: [] };
const GATE: OpenGate = { gate_id: 'gt_sel', session_id: S, kind: 'select_items', version: 1, prompt: 'Choose the cards', opened_at_utc_ms: 1 };
const PROJECT: Project = { id: 'prj_own', name: 'Own', description: '', root_path: '/own', asset_output_subdir: 'assets', core_instruction: '', created_at_utc_ms: 0, updated_at_utc_ms: 0,
  linked_folders: [{ id: 'fld_api', path: '/own/api', label: 'API', is_primary_output: false, access: 'ReadWrite', is_writable_on_disk: true, description: '' },
    { id: 'fld_none', path: '/own/none', label: 'None', is_primary_output: false, access: 'ReadWrite', is_writable_on_disk: true, description: '' }] };
const noRoute = (): Promise<Session> => Promise.reject(new Spec002ApiError(422, REFUSAL, [{ field: 'cards.C-3', code: 'no_owner_route', message: REFUSAL }]));
const checkedRoutes = async (session_id: string, folder: string | null): Promise<AvailableRoutesResponse> => ({ session_id, folder_id: folder, routes: ROUTES[folder ?? ''] ?? [], owners_checked: true });
const client = {
  ...createSpec003ApiClient('http://daemon'),
  listAttention: vi.fn(async () => ({ items: [], notices: [], activity: [] })),
  getSessionPlan: vi.fn(async () => PLAN),
  getSessionRoutes: vi.fn(checkedRoutes),
  createSessionCard: vi.fn(noRoute),
  updateSessionCard: vi.fn(noRoute),
};
const props = (): SessionViewProps => ({ session: useSessionStore.getState().sessions[0] ?? SESSION, agents: [WRITER], flows: [], selectedTurnId: null, onSelectTurn: () => {}, onOpenView: () => {}, visibleViewIds: ['plan', 'board'], onAddTurn: () => {} });
function Live(p: { readonly board?: boolean }): ReactElement {
  useSessionStore((s) => s.sessions);
  return p.board === true ? <BoardView {...props()} /> : <PlanView {...props()} />;
}
const options = (testId: string): string[] => [...screen.getByTestId<HTMLSelectElement>(testId).options].map((o) => o.text);
const shown = (testId: string): string | undefined => { const el = screen.getByTestId<HTMLSelectElement>(testId); return el.options[el.selectedIndex]?.text; };
const withSession = (change: Partial<Session>): void => { act(() => { useSessionStore.setState({ sessions: [{ ...(useSessionStore.getState().sessions[0] ?? SESSION), ...change }] }); }); };

beforeEach(() => {
  window.innerWidth = 1440;
  window.innerHeight = 900;
  vi.clearAllMocks();
  client.getSessionRoutes.mockImplementation(checkedRoutes);
  useSessionStore.getState().reset();
  useSessionStore.setState({ sessions: [SESSION], client, gates: [] });
  useProjectStore.setState({ projects: [PROJECT] });
});
afterEach(() => { cleanup(); useSessionStore.getState().reset(); });

describe('Owner routing', () => {
  it('offers only the routes of the chosen folder on Board and Plan, and shows a missing route at the form', async () => {
    const { container } = render(<Live board />);
    fireEvent.click(screen.getByTestId('board-add-card-toggle'));
    await waitFor(() => { expect(options('board-add-card-owner')).toEqual(['Any owner', 'Web Dev (web)', 'Docs']); });
    fireEvent.change(screen.getByTestId('board-add-card-folder'), { target: { value: 'fld_api' } });
    await waitFor(() => { expect(options('board-add-card-owner')).toEqual(['Any owner', 'Docs']); });
    expect(client.getSessionRoutes).toHaveBeenLastCalledWith(S, 'fld_api');
    fireEvent.change(screen.getByPlaceholderText('Card title...'), { target: { value: 'Docs page' } });
    fireEvent.change(screen.getByTestId('board-add-card-owner'), { target: { value: '0' } });
    fireEvent.submit(screen.getByTestId('board-add-card-owner'));
    expect((await screen.findByTestId('board-add-card-owner-error')).textContent).toBe(REFUSAL);
    expect(client.createSessionCard).toHaveBeenCalledWith(S, expect.objectContaining({ folder_id: 'fld_api', assigned_agent_name: 'Docs' }));
    expect(screen.queryByTestId('board-error-banner')).toBeNull();
    expect(container.innerHTML).not.toMatch(HARDCODED);

    cleanup();
    render(<Live />);
    await waitFor(() => { expect(options('plan-card-owner-C-3')).toEqual(['Any owner', 'Docs']); });
    expect(options('plan-card-owner-C-1')).toEqual(['Any owner', 'Web Dev (web)', 'Docs']);
    // A card with no owner name has Any owner, not the first route its folder offers.
    expect([shown('plan-card-owner-C-1'), shown('plan-card-owner-C-3')]).toEqual(['Any owner', 'Any owner']);
    // A folder no agent takes cards in says so in plain words.
    expect(screen.getByTestId('plan-card-no-owner-C-4').textContent).toBe('No agent can take cards in this folder');
    fireEvent.change(screen.getByTestId('plan-card-owner-C-3'), { target: { value: '0' } });
    expect((await screen.findByTestId('plan-card-error-C-3')).textContent).toBe(REFUSAL);
    expect(client.updateSessionCard).toHaveBeenCalledWith(S, 'crd_C-3', { assigned_agent_name: 'Docs', tags: [] });
  });

  it('counts each member’s cards from the daemon’s card ids, a checker only the cards it checks', async () => {
    // Round 2's team as the daemon used it: C-2 is of round 2 but was not selected.
    withSession({ round_team: { round: 2, off_round_node_ids: [], roster: ROSTER, members: [
      { node_id: 'n_docs', agent_name: 'Docs', role: 'owner', card_ids: ['crd_C-3'] },
      { node_id: 'n_qa', agent_name: 'QA', role: 'verifier', card_ids: ['crd_C-1'] },
      { node_id: 'n_web', agent_name: 'Web Dev', role: 'owner', card_ids: ['crd_C-1'] },
    ] } });
    render(<Live />);
    const count = (node: string): string | null | undefined => screen.getByTestId(`plan-round-member-${node}`).querySelector('.tabular-nums')?.textContent;
    await waitFor(() => { expect([count('n_web'), count('n_docs'), count('n_qa')]).toEqual(['1', '1', '1']); });
  });

  it('works the team out from the ticked cards and the roster while the cards are being chosen', async () => {
    // At round start the daemon writes only the roster: no member and nothing off the round.
    // A later per-card step's agent is not on the routed step's team, before or after dispatch.
    const turns = [['step_build', 1], ['step_ship', 2]].map(([id = '', order_index = 0]) => ({ id: String(id), order_index: Number(order_index), title: String(id), description: '', step_mode: 'per_card_loop' as const }));
    const roster = [...ROSTER.map((n) => ({ ...n, step_id: 'step_build' })), { node_id: 'n_rev', agent_name: 'Reviewer', step_id: 'step_ship', checks: ['n_web'] }];
    withSession({ launch_snapshot: { flow: { ...FLOW, turns }, skipped_step_ids: [], launched_at_utc_ms: 1 }, round_team: { round: 2, members: [], off_round_node_ids: [], roster } });
    const { container } = render(<Live />);
    const count = (node: string): string | null | undefined => screen.queryByTestId(`plan-round-member-${node}`)?.querySelector('.tabular-nums')?.textContent;
    await waitFor(() => { expect(client.listAttention).toHaveBeenCalled(); });
    await act(async () => { await Promise.resolve(); });
    act(() => { useSessionStore.setState({ gates: [GATE] }); });
    await waitFor(() => { expect(screen.getByTestId<HTMLInputElement>('plan-card-select-C-1').disabled).toBe(false); });
    for (const code of ['C-1', 'C-2', 'C-3', 'C-4']) {
      const box = screen.getByTestId<HTMLInputElement>(`plan-card-select-${code}`);
      if (box.checked) fireEvent.click(box);
    }
    expect(screen.queryByTestId('plan-round-team')).toBeNull();
    const reads = [client.getSessionRoutes.mock.calls.length, client.getSessionPlan.mock.calls.length];
    fireEvent.click(screen.getByTestId('plan-card-select-C-1'));
    expect([count('n_web'), count('n_qa'), count('n_docs')]).toEqual(['1', '1', undefined]);
    expect(screen.getByTestId('plan-round-member-n_web').textContent).toContain('Owner');
    expect(screen.getByTestId('plan-round-member-n_qa').textContent).toContain('Checks the work');
    fireEvent.click(screen.getByTestId('plan-card-select-C-3'));
    expect([count('n_web'), count('n_qa'), count('n_docs')]).toEqual(['1', '1', '1']);
    expect(screen.queryByTestId('plan-round-member-n_rev')).toBeNull();
    expect([client.getSessionRoutes.mock.calls.length, client.getSessionPlan.mock.calls.length]).toEqual(reads);
    expect(container.innerHTML).not.toMatch(HARDCODED);
  });

  it('reads the routes again only when the cards’ folders, the bindings or the flow change', async () => {
    render(<Live />);
    await waitFor(() => { expect(client.getSessionRoutes).toHaveBeenCalledTimes(3); });
    withSession({ updated_at_utc_ms: 99, cards: (useSessionStore.getState().sessions[0]?.cards ?? []).map((c) => ({ ...c, title: `${c.title}!` })) });
    withSession({ cards: [...(useSessionStore.getState().sessions[0]?.cards ?? [])].reverse() });
    await act(async () => { await Promise.resolve(); });
    expect(client.getSessionRoutes).toHaveBeenCalledTimes(3);
    withSession({ cards: [...(useSessionStore.getState().sessions[0]?.cards ?? []), card('C-5', { folder_id: 'fld_new' })] });
    await waitFor(() => { expect(client.getSessionRoutes).toHaveBeenCalledTimes(7); });
    expect(client.getSessionRoutes).toHaveBeenCalledWith(S, 'fld_new');
  });

  it('offers the session’s agents when the session checks no owners', async () => {
    client.getSessionRoutes.mockImplementation(async (session_id: string, folder: string | null) => ({ session_id, folder_id: folder, routes: [] }));
    render(<Live board />);
    fireEvent.click(screen.getByTestId('board-add-card-toggle'));
    await waitFor(() => { expect(options('board-add-card-owner')).toEqual(['Any owner', 'Writer']); });
    expect(screen.queryByTestId('board-add-card-no-owner')).toBeNull();
    cleanup();
    render(<Live />);
    await waitFor(() => { expect(options('plan-card-owner-C-4')).toEqual(['Any owner', 'Writer']); });
    expect(screen.queryByTestId('plan-card-no-owner-C-4')).toBeNull();
  });

  it('says plainly that no agent takes cards in a checked folder with no route', async () => {
    render(<Live board />);
    fireEvent.click(screen.getByTestId('board-add-card-toggle'));
    fireEvent.change(screen.getByTestId('board-add-card-folder'), { target: { value: 'fld_none' } });
    expect((await screen.findByTestId('board-add-card-no-owner')).textContent).toBe('No agent can take cards in this folder.');
    expect(options('board-add-card-owner')).toEqual(['Any owner']);
  });

  it('dims the graph’s agents off the round with a No card this round badge', () => {
    const { container } = render(<SessionGraphView session={SESSION} agents={[]} selectedTurnId={null} onSelectTurn={vi.fn()} onOpenTurnTab={vi.fn()} onOpenAddTurn={vi.fn()} />);
    const docs = screen.getByTestId('graph-turn-agent-trn_build-Docs');
    expect(docs.className).toContain('opacity-50');
    expect(screen.getByTestId('graph-agent-off-round-trn_build-Docs').textContent).toBe('No card this round');
    expect(screen.getByTestId('graph-agent-off-round-trn_build-Docs').className).toContain('text-muted-foreground');
    for (const on of ['Web Dev', 'QA']) {
      expect(screen.getByTestId(`graph-turn-agent-trn_build-${on}`).className).not.toContain('opacity-50');
      expect(screen.queryByTestId(`graph-agent-off-round-trn_build-${on}`)).toBeNull();
    }
    expect(container.innerHTML).not.toMatch(HARDCODED);
    // While the cards are being chosen nothing is dimmed.
    cleanup();
    act(() => { useSessionStore.setState({ gates: [GATE] }); });
    render(<SessionGraphView session={SESSION} agents={[]} selectedTurnId={null} onSelectTurn={vi.fn()} onOpenTurnTab={vi.fn()} onOpenAddTurn={vi.fn()} />);
    expect(screen.getByTestId('graph-turn-agent-trn_build-Docs').className).not.toContain('opacity-50');
    expect(screen.queryByTestId('graph-agent-off-round-trn_build-Docs')).toBeNull();
  });
});
