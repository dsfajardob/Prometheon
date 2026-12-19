import type { ReactElement } from 'react';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { FlowConfigFile, OpenGate, Project, RouteTarget, Session, SessionPlanResponse, SessionViewProps } from '@prometheon/contracts';
import { Spec002ApiError, createSpec003ApiClient, useProjectStore, useSessionStore } from '@prometheon/domain';
import { makeCard, makeExec, makeSession, makeTurn } from '@prometheon/domain/testing';
import { BoardView } from './BoardView';
import { PlanView } from './PlanView';
import { SessionGraphView } from './SessionGraphView';

const S = 'ses_own';
const HARDCODED = /(bg|text|border|ring|from|to|via)-(zinc|slate|gray|neutral|black|white)|#[0-9a-fA-F]{6}\b|transition-all/;
const WEB: RouteTarget = { tag: 'web', node_id: 'n_web', agent_name: 'Web Dev', step_id: 'step_build' };
const DOCS: RouteTarget = { tag: null, node_id: 'n_docs', agent_name: 'Docs', step_id: 'step_build' };
const ROUTES: Record<string, RouteTarget[]> = { '': [WEB, DOCS], fld_api: [DOCS] };
const REFUSAL = "No owner route of card 'C-3''s folder takes it; tag it with one of: any tag → Docs";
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
  cards: [card('C-1', { tags: ['web'], owner_tag: 'web' }), card('C-2', { tags: ['web'], owner_tag: 'web' }), card('C-3', { folder_id: 'fld_api' })],
  turns: [makeTurn({ id: 'trn_build', session_id: S, round: 2, step_id: 'step_build', status: 'Running',
    agents: ['Web Dev', 'Docs', 'QA'].map((agent_name) => makeExec({ agent_id: null, agent_name, status: 'Pending' })) })],
});
const PLAN: SessionPlanResponse = { session_id: S, waves: [{ number: 1, card_codes: ['C-1', 'C-2', 'C-3'] }], edges: [], critical_path_codes: [], max_parallel_cards: null, later_codes: [], waiting_on_blocked_codes: [], preselected_codes: [] };
const GATE: OpenGate = { gate_id: 'gt_sel', session_id: S, kind: 'select_items', version: 1, prompt: 'Choose the cards', opened_at_utc_ms: 1 };
const PROJECT: Project = { id: 'prj_own', name: 'Own', description: '', root_path: '/own', asset_output_subdir: 'assets', core_instruction: '', created_at_utc_ms: 0, updated_at_utc_ms: 0,
  linked_folders: [{ id: 'fld_api', path: '/own/api', label: 'API', is_primary_output: false, access: 'ReadWrite', is_writable_on_disk: true, description: '' }] };
const noRoute = (): Promise<Session> => Promise.reject(new Spec002ApiError(422, REFUSAL, [{ field: 'cards.C-3', code: 'no_owner_route', message: REFUSAL }]));
const client = {
  ...createSpec003ApiClient('http://daemon'),
  listAttention: vi.fn(async () => []),
  getSessionPlan: vi.fn(async () => PLAN),
  getSessionRoutes: vi.fn(async (session_id: string, folder: string | null) => ({ session_id, folder_id: folder, routes: ROUTES[folder ?? ''] ?? [] })),
  createSessionCard: vi.fn(noRoute),
  updateSessionCard: vi.fn(noRoute),
};
const props = (): SessionViewProps => ({ session: useSessionStore.getState().sessions[0] ?? SESSION, agents: [], flows: [], selectedTurnId: null, onSelectTurn: () => {}, onOpenView: () => {}, visibleViewIds: ['plan', 'board'], onAddTurn: () => {} });
function Live(p: { readonly board?: boolean }): ReactElement {
  useSessionStore((s) => s.sessions);
  return p.board === true ? <BoardView {...props()} /> : <PlanView {...props()} />;
}
const options = (testId: string): string[] => [...screen.getByTestId<HTMLSelectElement>(testId).options].map((o) => o.text);

beforeEach(() => {
  window.innerWidth = 1440;
  window.innerHeight = 900;
  vi.clearAllMocks();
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
    await waitFor(() => { expect(options('plan-card-owner-C-3')).toEqual(['Docs']); });
    expect(options('plan-card-owner-C-1')).toEqual(['Web Dev (web)', 'Docs']);
    fireEvent.change(screen.getByTestId('plan-card-owner-C-3'), { target: { value: '0' } });
    expect((await screen.findByTestId('plan-card-error-C-3')).textContent).toBe(REFUSAL);
    expect(client.updateSessionCard).toHaveBeenCalledWith(S, 'crd_C-3', { assigned_agent_name: 'Docs', tags: [] });
  });

  it('shows the round team with each member’s cards, counted again as ticks change without a daemon call', async () => {
    const { container } = render(<Live />);
    const count = (node: string): string | null | undefined => screen.getByTestId(`plan-round-member-${node}`).querySelector('.tabular-nums')?.textContent;
    await waitFor(() => { expect(count('n_web')).toBe('2'); });
    expect(screen.getByTestId('plan-round-member-n_web').textContent).toContain('Owner');
    expect(screen.getByTestId('plan-round-member-n_qa').textContent).toContain('Checks the work');
    act(() => { useSessionStore.setState({ gates: [GATE] }); });
    expect([count('n_web'), count('n_qa')]).toEqual(['0', '0']);
    const reads = [client.getSessionRoutes.mock.calls.length, client.getSessionPlan.mock.calls.length];
    fireEvent.click(screen.getByTestId('plan-card-select-C-1'));
    expect([count('n_web'), count('n_qa')]).toEqual(['1', '1']);
    fireEvent.click(screen.getByTestId('plan-card-select-C-3'));
    expect([count('n_web'), count('n_qa')]).toEqual(['1', '1']);
    expect([client.getSessionRoutes.mock.calls.length, client.getSessionPlan.mock.calls.length]).toEqual(reads);
    expect(container.innerHTML).not.toMatch(HARDCODED);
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
  });
});
