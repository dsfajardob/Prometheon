import type { ReactElement } from 'react';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  AttentionItem, CardEstimate, FlowAppetitePolicy, FlowGraph, OpenGate, Project, Session, SessionPlanResponse, SessionViewProps,
} from '@prometheon/contracts';
import { createSpec003ApiClient, useSessionStore } from '@prometheon/domain';
import type { EstimateApiClient } from '@prometheon/domain';
import { makeCard, makeSession, makeTurn } from '@prometheon/domain/testing';
import { HomeOverviewPage } from '../home/HomeOverviewPage';
import { EstimateClientContext } from './EstimateRanges';
import { NewSessionModal } from './NewSessionModal';
import { PlanView } from './PlanView';
import { TurnView } from './TurnView';

// Not the daemon's defaults, so a copied default would show.
const POLICY: FlowAppetitePolicy = { small_minutes: 20, medium_minutes: 90, large_minutes: 300, overflow_ratio: 1.5 };
const est = (min: number, max: number): CardEstimate => ({
  size: 'S', duration_secs: { min, max }, tokens: { min: 1_000, max: 2_000 }, usd: { min: 0.1, max: 0.2 },
  provenance: { source: 'harness_defaults', harness_id: 'ClaudeCode' },
});
const client = (): EstimateApiClient => ({
  preRun: vi.fn(() => Promise.resolve({ sizes: [est(120, 360)], appetite_policy: POLICY })),
  session: vi.fn(() => Promise.resolve({ estimate: { duration_secs: { min: 0, max: 0 }, cards: {}, computed_at_utc_ms: 1 }, actuals: {}, appetite_policy: POLICY })),
});
const flow = (id: string, turns: NonNullable<FlowGraph['ui_meta']>['turns']): FlowGraph => ({ id, name: id, description: '', nodes: [], edges: [], ui_meta: { is_template: false, turns } });
const SIZED = flow('flw_sized', [
  { id: 's_plan', order_index: 1, title: 'Plan', description: '', output_kind: 'Cards' },
  { id: 's_build', order_index: 2, title: 'Build', description: '', step_mode: 'per_card_loop' },
]);
const PLAIN = flow('flw_plain', [{ id: 's_text', order_index: 1, title: 'Write', description: '', output_kind: 'Text' }]);
const PROJECT: Project = { id: 'prj_a', name: 'A', description: '', root_path: '/a', asset_output_subdir: 'assets', linked_folders: [], core_instruction: '', created_at_utc_ms: 0, updated_at_utc_ms: 0 };

beforeEach(() => { window.innerWidth = 1440; window.innerHeight = 900; useSessionStore.getState().reset(); });
afterEach(() => { cleanup(); vi.unstubAllGlobals(); useSessionStore.getState().reset(); });

describe('New Session appetite (1440x900)', () => {
  function launch(flowId: string): { created: unknown[]; estimates: EstimateApiClient } {
    const created: unknown[] = [];
    const preflight = { report: { can_launch: true, skipped_step_ids: [], checks: [] }, defaults: { title: '', brief: '', yolo_enabled: false, turns: [] }, inputs: [] };
    vi.stubGlobal('fetch', (url: string, init?: RequestInit): Promise<Response> => {
      if (url.endsWith('/api/sessions/preflight')) return Promise.resolve(new Response(JSON.stringify(preflight)));
      if (url.endsWith('/api/sessions') && init?.method === 'POST') {
        created.push(typeof init.body === 'string' ? JSON.parse(init.body) : null);
        return Promise.resolve(new Response('{"detail":"stop"}', { status: 422 }));
      }
      return Promise.resolve(new Response('[]'));
    });
    const estimates = client();
    render(<NewSessionModal isOpen projects={[PROJECT]} defaultProjectId="prj_a" agents={[]} flows={[SIZED, PLAIN]} estimateClient={estimates}
      spec003Client={createSpec003ApiClient('http://127.0.0.1:1')} onClose={vi.fn()} onCreated={vi.fn()} />);
    fireEvent.change(screen.getByTestId('new-session-title'), { target: { value: 'Sized' } });
    fireEvent.change(screen.getByTestId('new-session-flow-select'), { target: { value: flowId } });
    return { created, estimates };
  }

  it.each([
    ['sends nothing for Auto', null, undefined],
    ['sends the size chosen', 'new-session-appetite-medium', 'medium'],
  ])('%s', async (_name, pick, sent) => {
    const { created, estimates } = launch('flw_sized');
    expect(screen.getByTestId('new-session-appetite-auto').getAttribute('aria-pressed')).toBe('true');
    expect(screen.getByTestId('new-session-appetite-auto').textContent).toBe('Let the team size it');
    await waitFor(() => { expect(screen.getByTestId('new-session-appetite-large').textContent).toBe('Large300 min'); });
    expect(screen.getByTestId('new-session-appetite-small').textContent).toBe('Small20 min');
    expect(screen.getByTestId('new-session-estimate')).toBeTruthy();
    if (pick !== null) fireEvent.click(screen.getByTestId(pick));
    fireEvent.click(screen.getByTestId('new-session-submit'));
    await waitFor(() => { expect(created).toHaveLength(1); });
    if (sent === undefined) expect(created[0]).not.toHaveProperty('appetite');
    else expect(created[0]).toHaveProperty('appetite', sent);
    // The estimate lines and the appetite minutes share one read.
    expect(estimates.preRun).toHaveBeenCalledTimes(1);
  });

  it('shows no choice and sends none for a flow that neither plans cards nor works card by card', async () => {
    const { created, estimates } = launch('flw_plain');
    expect(screen.queryByTestId('new-session-appetite')).toBeNull();
    fireEvent.click(screen.getByTestId('new-session-submit'));
    await waitFor(() => { expect(created).toHaveLength(1); });
    expect(created[0]).not.toHaveProperty('appetite');
    expect(estimates.preRun).not.toHaveBeenCalled();
  });
});

describe('Plan selection gate appetite (1440x900)', () => {
  const S = 'ses_app';
  const card = (code: string, later = false) => makeCard({ id: `crd_${code}`, session_id: S, code, title: code, column: 'Backlog', later });
  const PLAN: SessionPlanResponse = {
    session_id: S, waves: [{ number: 1, card_codes: ['C-2', 'C-3'] }], edges: [], critical_path_codes: [], max_parallel_cards: 2,
    later_codes: ['C-4'], waiting_on_blocked_codes: [], preselected_codes: ['C-2'],
  };
  const GATE: OpenGate = { gate_id: 'gt_sel', session_id: S, kind: 'select_items', version: 1, prompt: 'Choose', opened_at_utc_ms: 1 };
  const props = (session: Session): SessionViewProps => ({ session, agents: [], flows: [], selectedTurnId: null, onSelectTurn: () => {}, onOpenView: () => {}, visibleViewIds: ['plan'], onAddTurn: () => {} });
  const session = (over: Partial<Session>, min = 120, max = 360): Session => makeSession({
    id: S, cards: [card('C-2'), card('C-3'), card('C-4', true)],
    current_estimate: { duration_secs: { min: 0, max: 0 }, cards: { 'crd_C-2': est(min, max) }, unestimated_card_ids: ['crd_C-3'], computed_at_utc_ms: 1 }, ...over,
  });
  const mount = (s: Session): ReactElement => <EstimateClientContext value={client()}><PlanView {...props(s)} /></EstimateClientContext>;

  beforeEach(() => {
    vi.stubGlobal('fetch', vi.fn(() => Promise.reject(new Error('no network in tests'))));
    const store = {
      ...createSpec003ApiClient('http://127.0.0.1:1'),
      listAttention: vi.fn(async () => { throw new Error('offline'); }),
      getSessionPlan: vi.fn(async () => PLAN),
      getSessionRoutes: vi.fn(async () => { throw new Error('offline'); }),
    };
    useSessionStore.setState({ client: store, gates: [GATE] });
  });

  it.each([
    ['puts the chosen work beside the appetite', session({ resolved_appetite: 'small' }), '2 to 6 min · Small appetite: 20 min', false],
    ['stays plain when only the upper end is above it', session({ resolved_appetite: 'small' }, 120, 1_800), '2 to 30 min · Small appetite: 20 min', false],
    ['takes the warning tone when the midpoint is above it', session({ resolved_appetite: 'small' }, 1_500, 1_800), '25 to 30 min · Above the Small appetite: 20 min', true],
    ['says the team sizes it while unresolved', session({}), '2 to 6 min · Appetite: the team sizes it', false],
  ])('%s', async (_name, s, want, warns) => {
    useSessionStore.setState({ sessions: [s] });
    render(mount(s));
    await waitFor(() => { expect(screen.getByTestId('plan-appetite').textContent).toBe(` · ${want}`); });
    expect(screen.getByTestId('plan-appetite').className.includes('text-status-warning')).toBe(warns);
    expect(screen.getByTestId('plan-select-gate').textContent).toContain('1 chosen · 1 put off for later');
    expect(screen.getByTestId('plan-implement-selected').hasAttribute('disabled')).toBe(false);
  });

  it('names the chosen cards that have no estimate instead of counting them as 0', async () => {
    const s = session({ resolved_appetite: 'medium' });
    useSessionStore.setState({ sessions: [s] });
    render(mount(s));
    await screen.findByTestId('plan-card-select-C-3');
    await waitFor(() => { expect(screen.getByTestId('plan-appetite').textContent).toContain('Medium appetite: 90 min'); });
    fireEvent.click(screen.getByTestId('plan-card-select-C-3'));
    expect(screen.getByTestId('plan-appetite').textContent).toBe(' · 2 to 6 min · 1 not estimated · Medium appetite: 90 min');
  });
});

describe('the appetite notice (1440x900)', () => {
  const NOTE = 'The cards have taken 25 min of active work, past the Small appetite of 20 min. Work goes on.';

  it('shows the daemon\'s note once in the activity, in the warning tone, and no other note that names the appetite', () => {
    const turn = makeTurn({ id: 'trn_a', session_id: 'ses_n', activity: [
      { id: 'a1', text: 'Started Build', timestamp_utc_ms: 5 }, { id: 'a2', text: NOTE, timestamp_utc_ms: 11 },
      { id: 'a3', text: 'Spec revised to v3: stay within the small appetite', timestamp_utc_ms: 12 },
      { id: 'a4', text: 'Cards C-7 did not fit the appetite (at most 135 minutes) and were put off for later.', timestamp_utc_ms: 13 },
    ] });
    const s = makeSession({ id: 'ses_n', turns: [turn], appetite_warned_at_utc_ms: 10, active_turn_id: 'trn_a' });
    useSessionStore.setState({ sessions: [s] });
    render(<TurnView session={s} agents={[]} flows={[]} selectedTurnId="trn_a" onSelectTurn={() => {}} onOpenView={() => {}} visibleViewIds={['turn']} onAddTurn={() => {}} />);
    expect(screen.getAllByText(NOTE)).toHaveLength(1);
    expect(screen.getAllByTestId('turn-activity-appetite').map((el) => el.textContent)).toEqual([NOTE]);
    expect(screen.getByTestId('turn-activity-appetite').className).toContain('text-status-warning');
    expect(screen.getByText(/stay within the small appetite/).className).not.toContain('text-status-warning');
    expect(screen.getByText(/did not fit the appetite/).className).not.toContain('text-status-warning');
    expect(screen.getByText('Started Build').className).not.toContain('text-status-warning');
  });

  it('lists it on Home with the warning dot and a link to its session, uncounted and with no action', () => {
    const notice: AttentionItem = {
      id: 'att_appetite_ses_n', kind: 'AppetiteExceeded', session_id: 'ses_n', session_title: 'Sized', project_id: null, project_name: 'demo',
      turn_id: 'trn_a', card_code: null, sentence: 'The work has taken more than its Small appetite of 20 min; it goes on.', action_label: 'Open session', waiting_since_utc_ms: 10,
    };
    useSessionStore.setState({ daemonNotices: [notice] });
    const onOpenSession = vi.fn();
    const { container } = render(<HomeOverviewPage sessions={[]} agents={[]} projects={[]} onOpenSession={onOpenSession} onOpenProject={vi.fn()} onCreateProject={vi.fn().mockResolvedValue(null)} onDeleteProject={vi.fn()} />);
    const row = screen.getByTestId('attention-item-att_appetite_ses_n');
    expect(row.textContent).toContain('Small appetite of 20 min');
    expect(row.querySelector('.bg-status-warning')).not.toBeNull();
    expect(screen.queryByTestId('home-needs-you-count')).toBeNull();
    expect(screen.queryByTestId('attention-resolve-att_appetite_ses_n')).toBeNull();
    fireEvent.click(screen.getByTestId('attention-open-session-att_appetite_ses_n'));
    expect(onOpenSession).toHaveBeenCalledWith('ses_n', 'turn');
    expect(container.innerHTML).not.toMatch(/#[0-9a-f]{3,8}\b|bg-(zinc|gray|slate|neutral|black|white)|dark:|transition-all/i);
  });
});
