import type { ReactElement } from 'react';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  AttentionItem, CardEstimate, FlowAppetitePolicy, FlowGraph, OpenGate, Project, Session, SessionPlanResponse, SessionViewProps,
} from '@prometheon/contracts';
import { createSpec003ApiClient, useAttentionStore, useSessionStore } from '@prometheon/domain';
import type { EstimateApiClient } from '@prometheon/domain';
import { makeCard, makeSession, makeTurn } from '@prometheon/domain/testing';
import { HomeOverviewPage } from '../home/HomeOverviewPage';
import { EstimateClientContext } from './EstimateRanges';
import { formatAppetiteMinutes } from './estimateFormat';
import { NewSessionModal } from './NewSessionModal';
import { PlanView } from './PlanView';
import { APPETITE_NOTE_START, TurnView } from './TurnView';

// Not the daemon's defaults, so a copied default would show.
const POLICY: FlowAppetitePolicy = { small_minutes: 20, medium_minutes: 90, large_minutes: 300, overflow_ratio: 1.5 };
const est = (min: number, max: number): CardEstimate => ({
  size: 'S', duration_secs: { min, max }, tokens: { min: 1_000, max: 2_000 }, usd: { min: 0.1, max: 0.2 },
  provenance: { source: 'harness_defaults', harness_id: 'ClaudeCode' },
});
const client = (policy: FlowAppetitePolicy = POLICY): EstimateApiClient => ({
  preRun: vi.fn(() => Promise.resolve({ sizes: [est(120, 360)], appetite_policy: policy })),
  session: vi.fn(() => Promise.resolve({ estimate: { duration_secs: { min: 0, max: 0 }, cards: {}, computed_at_utc_ms: 1 }, actuals: {}, appetite_policy: policy })),
});
// The daemon's sentence beginning, shared with the Rust test of the overrun note.
const NOTE_FIXTURE = Object.values(import.meta.glob<string>('../../../../tests/fixtures/appetite-note.json', { query: '?raw', import: 'default', eager: true }))[0] ?? '{}';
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
    // The minutes read as the daemon's sentences say them.
    await waitFor(() => { expect(screen.getByTestId('new-session-appetite-large').textContent).toBe('Large5 h'); });
    expect(screen.getByTestId('new-session-appetite-medium').textContent).toBe('Medium1 h 30 min');
    expect(screen.getByTestId('new-session-appetite-small').textContent).toBe('Small20 min');
    // The label sits above its control, like every other field of the dialog.
    const label = screen.getByText('Appetite', { selector: 'span' });
    expect(label.className.split(/\s+/)).toContain('block');
    expect(label.nextElementSibling).toBe(screen.getByTestId('new-session-appetite'));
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
  /** C-2 estimated; C-3 estimated too when `both` (each card takes min to max), else not estimated. */
  const session = (over: Partial<Session>, min = 120, max = 360, both = false): Session => makeSession({
    id: S, cards: [card('C-2'), card('C-3'), card('C-4', true)],
    current_estimate: both
      ? { duration_secs: { min: 0, max: 0 }, cards: { 'crd_C-2': est(min, max), 'crd_C-3': est(min, max) }, computed_at_utc_ms: 1 }
      : { duration_secs: { min: 0, max: 0 }, cards: { 'crd_C-2': est(min, max) }, unestimated_card_ids: ['crd_C-3'], computed_at_utc_ms: 1 },
    ...over,
  });
  // Ratio 1.25, not the default 1.5: the warning starts at 25 min for Small, 112.5 min for Medium.
  const RATIO: FlowAppetitePolicy = { ...POLICY, overflow_ratio: 1.25 };
  const mount = (s: Session): ReactElement => <EstimateClientContext value={client(RATIO)}><PlanView {...props(s)} /></EstimateClientContext>;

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
    ['puts the chosen work beside the appetite', session({ resolved_appetite: 'small' }), '2 min to 6 min · Small appetite of 20 min', false],
    ['stays plain past the appetite until the plan check refuses', session({ resolved_appetite: 'small' }, 1_200, 1_500), '20 min to 25 min · Small appetite of 20 min', false],
    ['stays plain at the limit itself', session({ resolved_appetite: 'small' }, 1_500, 1_500), '25 min · Small appetite of 20 min', false],
    ['one card over the limit stays plain', session({ resolved_appetite: 'small' }, 1_500, 1_530), '25 min to 26 min · Small appetite of 20 min', false],
    ['takes the warning tone past the limit', session({ resolved_appetite: 'small' }, 750, 765, true), '25 min to 26 min · Too big for the Small appetite of 20 min', true],
    ['shows the size chosen before the team resolves it', session({ appetite: 'large' }), '2 min to 6 min · Large appetite of 5 h', false],
    ['says Medium is counted while the team has not sized the work', session({ appetite: 'auto' }), '2 min to 6 min · Not sized yet, counted as the Medium appetite of 1 h 30 min', false],
    ['warns at the Medium limit while not sized', session({}, 3_000, 3_800, true), '1 h 40 min to 2 h 7 min · Too big for the Medium appetite of 1 h 30 min (not sized yet)', true],
  ])('%s', async (_name, s, want, warns) => {
    useSessionStore.setState({ sessions: [s] });
    render(mount(s));
    const both = s.current_estimate?.cards['crd_C-3'] !== undefined;
    if (both) fireEvent.click(await screen.findByTestId('plan-card-select-C-3'));
    await waitFor(() => { expect(screen.getByTestId('plan-appetite').textContent).toBe(` · ${want}`); });
    expect(screen.getByTestId('plan-appetite').className.includes('text-status-warning')).toBe(warns);
    expect(screen.getByTestId('plan-select-gate').textContent).toContain(`${both ? '2' : '1'} chosen · 1 put off for later`);
    expect(screen.getByTestId('plan-implement-selected').hasAttribute('disabled')).toBe(false);
  });

  it('names the chosen cards that have no estimate instead of counting them as 0', async () => {
    const s = session({ resolved_appetite: 'medium' });
    useSessionStore.setState({ sessions: [s] });
    render(mount(s));
    await screen.findByTestId('plan-card-select-C-3');
    await waitFor(() => { expect(screen.getByTestId('plan-appetite').textContent).toContain('Medium appetite of 1 h 30 min'); });
    fireEvent.click(screen.getByTestId('plan-card-select-C-3'));
    expect(screen.getByTestId('plan-appetite').textContent).toBe(' · 2 min to 6 min · 1 not estimated · Medium appetite of 1 h 30 min');
  });

  it('shows the size once after launch with no selection open', async () => {
    useSessionStore.setState({ gates: [] });
    const s = session({ appetite: 'small', resolved_appetite: 'small' });
    useSessionStore.setState({ sessions: [s] });
    render(mount(s));
    await waitFor(() => { expect(screen.getByTestId('plan-appetite').textContent).toBe('Small appetite of 20 min'); });
    expect(screen.getAllByTestId('plan-appetite')).toHaveLength(1);
    expect(screen.queryByTestId('plan-select-gate')).toBeNull();
  });

  it.each([[15, '15 min'], [60, '1 h'], [90, '1 h 30 min'], [240, '4 h']])('formats %i minutes as the daemon does: %s', (minutes, want) => {
    expect(formatAppetiteMinutes(minutes)).toBe(want);
  });
});

describe('the appetite notice (1440x900)', () => {
  const NOTE = 'The cards have taken 25 min of active work, past the Small appetite of 20 min. Work goes on.';

  it("knows the daemon's note by the words the daemon's own test pins", () => {
    const fixture: unknown = JSON.parse(NOTE_FIXTURE);
    expect(fixture).toEqual({ warning_start: APPETITE_NOTE_START });
    expect(NOTE.startsWith(APPETITE_NOTE_START)).toBe(true);
  });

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
    useAttentionStore.setState({ notices: [notice], loaded: true });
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
