import type { ReactElement } from 'react';
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { FlowConfigFile, GateKind, Session, SessionViewTab, YoloConfig } from '@prometheon/contracts';
import { createSpec003ApiClient, createStarterAgents, isAutoGate, parseFlowGraph, turnRoundFlowEngine, useFlowGraphStore, useSessionStore } from '@prometheon/domain';
import type { PictureRequestApiClient, YoloFlip } from '@prometheon/domain';
import { makeCard, makeSession, makeTurn } from '@prometheon/domain/testing';
import { FlowCanvas } from '../FlowCanvas';
import { createDefaultPluginRegistry } from '../registry';
import { BoardView } from './BoardView';
import { SessionGraphView } from './SessionGraphView';
import { SessionTurnLine } from './SessionTurnLine';
import { TimelineView } from './TimelineView';
import { SessionWorkspace } from './index';

// The session's picture requests are read elsewhere: these tests count the session's own reads.
const NO_PICTURES: PictureRequestApiClient = {
  listPictureRequests: () => Promise.resolve([]),
  getPictureRequest: () => Promise.reject(new Error('none')),
  watchedFileUrl: () => '',
  uploadPicture: () => Promise.reject(new Error('none')),
  pickWatchedFile: () => Promise.reject(new Error('none')),
};

function Live(props: { readonly fallback: Session; readonly onChangeTab: (tab: SessionViewTab) => void }): ReactElement {
  const session = useSessionStore((s) => s.sessions[0]) ?? props.fallback;
  return <SessionWorkspace session={session} activeTab="summary" agents={createStarterAgents(1)} onChangeTab={props.onChangeTab} onBackToHome={() => {}} pictureClient={NO_PICTURES} />;
}

function patchedYolo(init?: RequestInit): YoloConfig {
  const body: unknown = JSON.parse(typeof init?.body === 'string' ? init.body : '{}');
  return typeof body === 'object' && body !== null && 'yolo' in body ? (body.yolo ?? {}) : {};
}

/** The daemon's answer to PATCH /yolo: the session keeps the switches while one is on. */
function answered(session: Session, yolo: YoloConfig): Response {
  const on = (yolo.auto_resolve_gates ?? []).length > 0 || yolo.auto_answer_questions === true;
  return new Response(JSON.stringify({ ...session, yolo_enabled: on, ...(on ? { yolo } : {}) }), { status: 200 });
}

function renderWorkspace(session: Session, onChangeTab: (tab: SessionViewTab) => void = () => {}): void {
  useSessionStore.getState().setSessions([session]);
  render(<Live fallback={session} onChangeTab={onChangeTab} />);
}

/** The turn line's own read, answered empty so these tests count only the YOLO requests. */
/** The summary GET is not part of these tests. */
const NO_SUMMARY = (): Response => new Response('{}', { status: 404 });
const EMPTY_TURN_LINE = (): Response => new Response(JSON.stringify({ turns: [], last_seq: 0, agent_names: {} }), { status: 200 });

describe('session YOLO controls', () => {
  beforeEach(() => { useSessionStore.getState().reset(); });
  afterEach(() => { cleanup(); vi.unstubAllGlobals(); useSessionStore.getState().reset(); });

  it('patches each of the four switches live through PATCH /api/sessions/{id}/yolo', async () => {
    const session = makeSession({ id: 'ses_yolo', status: 'Running' });
    const bodies: YoloConfig[] = [];
    const fetchMock = vi.fn((url: string, init?: RequestInit): Promise<Response> => {
      if (url.endsWith('/turn-line')) return Promise.resolve(EMPTY_TURN_LINE());
      if (url.endsWith('/summary')) return Promise.resolve(NO_SUMMARY());
      expect(url).toBe('http://daemon.test/api/sessions/ses_yolo/yolo');
      expect(init?.method).toBe('PATCH');
      const yolo = patchedYolo(init);
      bodies.push(yolo);
      return Promise.resolve(answered(session, yolo));
    });
    vi.stubGlobal('fetch', fetchMock);
    useSessionStore.getState().setClient(createSpec003ApiClient('http://daemon.test'));
    renderWorkspace(session);
    fireEvent.click(screen.getByTestId('session-yolo-toggle'));
    expect(screen.getByTestId('session-yolo-toggle-popover').textContent).toContain('may decide it at once');

    const kinds: readonly GateKind[] = ['approve_output', 'select_items', 'approve_card', 'approve_fix'];
    for (const [i, kind] of kinds.entries()) {
      fireEvent.click(screen.getByTestId(`session-yolo-toggle-switch-${kind}`));
      await waitFor(() => { expect(bodies).toHaveLength(i + 1); });
      // Each switch adds only itself; the ones turned on before stay.
      expect(bodies[i]?.auto_resolve_gates).toEqual(kinds.slice(0, i + 1));
    }
    fireEvent.click(screen.getByTestId('session-yolo-toggle-switch-select_items'));
    await waitFor(() => { expect(bodies).toHaveLength(5); });
    expect(bodies[4]?.auto_resolve_gates).toEqual(['approve_output', 'approve_card', 'approve_fix']);
    expect(useSessionStore.getState().sessions[0]?.yolo_enabled).toBe(true);
  });

  it('reads the switches the session keeps and a flip keeps the others', async () => {
    const session = makeSession({
      id: 'ses_kept',
      yolo_enabled: true,
      yolo: { auto_resolve_gates: ['approve_card'], auto_answer_questions: true },
    });
    const bodies: YoloConfig[] = [];
    vi.stubGlobal('fetch', vi.fn((_url: string, init?: RequestInit): Promise<Response> => {
      if (_url.endsWith('/turn-line')) return Promise.resolve(EMPTY_TURN_LINE());
      if (_url.endsWith('/summary')) return Promise.resolve(NO_SUMMARY());
      if (_url.endsWith('/assets/report-manifest')) return Promise.resolve(new Response(JSON.stringify({ entries: [], inlined_bytes: 0, truncated: false }), { status: 200 }));
      const yolo = patchedYolo(init);
      bodies.push(yolo);
      return Promise.resolve(answered(session, yolo));
    }));
    useSessionStore.getState().setClient(createSpec003ApiClient('http://daemon.test'));
    renderWorkspace(session);
    expect(screen.getByTestId('session-yolo-toggle').textContent).toContain('YOLO on');
    fireEvent.click(screen.getByTestId('session-yolo-toggle'));
    const cardSwitch = screen.getByTestId<HTMLInputElement>('session-yolo-toggle-switch-approve_card');
    expect(cardSwitch.checked).toBe(true);
    fireEvent.click(screen.getByTestId('session-yolo-toggle-switch-approve_fix'));
    await waitFor(() => { expect(bodies).toHaveLength(1); });
    expect(bodies[0]).toEqual({ auto_resolve_gates: ['approve_card', 'approve_fix'], auto_answer_questions: true });
  });

  it('sends fast clicks one after another, each with the switches before it', async () => {
    const session = makeSession({ id: 'ses_fast', status: 'Running' });
    const bodies: YoloConfig[] = [];
    const answers: (() => void)[] = [];
    vi.stubGlobal('fetch', vi.fn((_url: string, init?: RequestInit): Promise<Response> => {
      if (_url.endsWith('/turn-line')) return Promise.resolve(EMPTY_TURN_LINE());
      if (_url.endsWith('/summary')) return Promise.resolve(NO_SUMMARY());
      if (_url.endsWith('/assets/report-manifest')) return Promise.resolve(new Response(JSON.stringify({ entries: [], inlined_bytes: 0, truncated: false }), { status: 200 }));
      const yolo = patchedYolo(init);
      bodies.push(yolo);
      return new Promise((resolve) => { answers.push(() => { resolve(answered(session, yolo)); }); });
    }));
    useSessionStore.getState().setClient(createSpec003ApiClient('http://daemon.test'));
    renderWorkspace(session);
    fireEvent.click(screen.getByTestId('session-yolo-toggle'));
    fireEvent.click(screen.getByTestId('session-yolo-toggle-switch-approve_output'));
    fireEvent.click(screen.getByTestId('session-yolo-toggle-switch-approve_fix'));
    // Both show at once; only the first change is on its way.
    expect(screen.getByTestId<HTMLInputElement>('session-yolo-toggle-switch-approve_output').checked).toBe(true);
    expect(screen.getByTestId<HTMLInputElement>('session-yolo-toggle-switch-approve_fix').checked).toBe(true);
    await waitFor(() => { expect(bodies).toHaveLength(1); });
    expect(bodies[0]?.auto_resolve_gates).toEqual(['approve_output']);
    fireEvent.click(screen.getByTestId('session-yolo-toggle-switch-select_items'));
    // The next change waits for the answer and then carries every flip made meanwhile.
    answers[0]?.();
    await waitFor(() => { expect(bodies).toHaveLength(2); });
    expect(bodies[1]?.auto_resolve_gates).toEqual(['approve_output', 'approve_fix', 'select_items']);
    answers[1]?.();
    await waitFor(() => { expect(useSessionStore.getState().yoloFlips['ses_fast']).toEqual([]); });
    expect(useSessionStore.getState().sessions[0]?.yolo?.auto_resolve_gates).toEqual(['approve_output', 'approve_fix', 'select_items']);
  });

  it('says in plain words when the session was busy and reads the session again', async () => {
    const session = makeSession({ id: 'ses_busy', status: 'Running' });
    const calls: string[] = [];
    vi.stubGlobal('fetch', vi.fn((url: string, init?: RequestInit): Promise<Response> => {
      if (url.endsWith('/turn-line')) return Promise.resolve(EMPTY_TURN_LINE());
      if (url.endsWith('/summary')) return Promise.resolve(NO_SUMMARY());
      calls.push(`${init?.method ?? 'GET'} ${url}`);
      if (init?.method === 'PATCH') {
        const busy = { error: 'conflict', detail: 'The session was busy, so the change may take a moment to apply.' };
        return Promise.resolve(new Response(JSON.stringify(busy), { status: 409 }));
      }
      return Promise.resolve(new Response(JSON.stringify(session), { status: 200 }));
    }));
    useSessionStore.getState().setClient(createSpec003ApiClient('http://daemon.test'));
    renderWorkspace(session);
    fireEvent.click(screen.getByTestId('session-yolo-toggle'));
    fireEvent.click(screen.getByTestId('session-yolo-toggle-switch-approve_output'));
    const alert = await screen.findByTestId('session-yolo-toggle-error');
    expect(alert.getAttribute('role')).toBe('alert');
    expect(alert.textContent).toContain('YOLO did not change. Try again.');
    await waitFor(() => { expect(calls).toContain('GET http://daemon.test/api/sessions/ses_busy'); });
    expect(screen.getByTestId<HTMLInputElement>('session-yolo-toggle-switch-approve_output').checked).toBe(false);
  });

  it('sends a switch clicked while the busy session is read again, keeping the failure shown until then', async () => {
    const session = makeSession({ id: 'ses_reload', status: 'Running' });
    const bodies: YoloConfig[] = [];
    const reads: (() => void)[] = [];
    vi.stubGlobal('fetch', vi.fn((_url: string, init?: RequestInit): Promise<Response> => {
      if (_url.endsWith('/turn-line')) return Promise.resolve(EMPTY_TURN_LINE());
      if (_url.endsWith('/summary')) return Promise.resolve(NO_SUMMARY());
      if (_url.endsWith('/assets/report-manifest')) return Promise.resolve(new Response(JSON.stringify({ entries: [], inlined_bytes: 0, truncated: false }), { status: 200 }));
      if (init?.method !== 'PATCH') {
        return new Promise((resolve) => { reads.push(() => { resolve(new Response(JSON.stringify(session), { status: 200 })); }); });
      }
      const yolo = patchedYolo(init);
      bodies.push(yolo);
      if (bodies.length === 1) return Promise.resolve(new Response(JSON.stringify({ error: 'conflict', detail: 'busy' }), { status: 409 }));
      return Promise.resolve(answered(session, yolo));
    }));
    useSessionStore.getState().setClient(createSpec003ApiClient('http://daemon.test'));
    renderWorkspace(session);
    fireEvent.click(screen.getByTestId('session-yolo-toggle'));
    fireEvent.click(screen.getByTestId('session-yolo-toggle-switch-approve_output'));
    await waitFor(() => { expect(reads).toHaveLength(1); });
    // Clicked while the session is read again: the failure stays until this change is sent.
    fireEvent.click(screen.getByTestId('session-yolo-toggle-switch-approve_card'));
    expect(screen.getByTestId('session-yolo-toggle-error').textContent).toContain('Try again');
    expect(bodies).toHaveLength(1);
    reads[0]?.();
    await waitFor(() => { expect(bodies).toHaveLength(2); });
    expect(bodies[1]?.auto_resolve_gates).toEqual(['approve_card']);
    await waitFor(() => { expect(screen.queryByTestId('session-yolo-toggle-error')).toBeNull(); });
    expect(useSessionStore.getState().sessions[0]?.yolo?.auto_resolve_gates).toEqual(['approve_card']);
  });

  it('lists the cards YOLO approved under Review later and opens their detail', () => {
    renderWorkspace(makeSession({
      cards: [
        makeCard({ code: 'C-1', title: 'Parser', auto_approved: true, column: 'Done' }),
        makeCard({ code: 'C-2', title: 'Plotter', auto_approved: false }),
      ],
    }));
    fireEvent.click(screen.getByTestId('session-review-later'));
    const drawer = screen.getByTestId('session-review-later-drawer');
    expect(within(drawer).getByTestId('session-review-later-card-C-1')).toBeTruthy();
    expect(within(drawer).queryByTestId('session-review-later-card-C-2')).toBeNull();
    fireEvent.click(within(drawer).getByTestId('session-review-later-card-C-1'));
    const detail = screen.getByTestId('session-card-detail-drawer');
    expect(detail.textContent).toContain('C-1 · Parser');
    expect(detail.textContent).toContain('Approved by YOLO');
  });

  it('shows Blocked: needs you with the held cards and their QA flags, each linking to the Board', () => {
    const onChangeTab = vi.fn<(tab: SessionViewTab) => void>();
    renderWorkspace(makeSession({
      status: 'BlockedNeedsYou',
      blocked_by: ['crd_C-3'],
      cards: [
        makeCard({ code: 'C-3', title: 'Axis labels', column: 'HumanReview', qa_not_passed_flag: true }),
        makeCard({ code: 'C-4', title: 'Zoom', column: 'Done' }),
      ],
    }), onChangeTab);
    const banner = screen.getByTestId('session-blocked-banner');
    expect(banner.textContent).toContain('Blocked: needs you');
    expect(within(banner).getByTestId('session-blocked-card-C-3').textContent).toContain('QA not passed');
    expect(within(banner).queryByTestId('session-blocked-card-C-4')).toBeNull();
    fireEvent.click(within(banner).getByTestId('session-blocked-card-C-3'));
    expect(onChangeTab).toHaveBeenCalledWith('board');
  });
});

const FORBIDDEN_TOKEN_RE = /\b(?:bg|text|border|ring|fill)-(?:zinc|slate|gray|neutral|black|white)\b|#[0-9a-fA-F]{3,8}\b|\bdark:|transition-all/;

/** Plan waits for its output to be approved, Pick for the cards to build, Ship goes on. */
const GATED_FLOW: FlowConfigFile = {
  schema_version: 1, flow_id: 'flw_gated', name: 'Gated', description: '', is_template: false, engine_class: turnRoundFlowEngine.className,
  start_node: { node_id: 'start', label: 'Start', position: { x: 0, y: 0 } },
  end_node: { node_id: 'end', label: 'End', position: { x: 900, y: 0 } },
  turns: [
    { id: 's_plan', order_index: 1, title: 'Plan', description: '', gate: { kind: 'approve_output' } },
    { id: 's_pick', order_index: 2, title: 'Pick', description: '', gate: { kind: 'select_items' } },
    { id: 's_ship', order_index: 3, title: 'Ship', description: '' },
  ],
  inputs: [], agents: [], loops: [], connections: [],
};

function gatedSession(yolo: YoloConfig | null, status: Session['turns'][number]['status'] = 'Done'): Session {
  return makeSession({
    id: 'ses_gated',
    yolo_enabled: yolo !== null,
    ...(yolo !== null ? { yolo } : {}),
    launch_snapshot: { flow: GATED_FLOW, skipped_step_ids: [], launched_at_utc_ms: 1 },
    turns: GATED_FLOW.turns.map((t, i) => makeTurn({ id: `trn_${t.id}`, session_id: 'ses_gated', step_id: t.id, title: t.title, order_index: i, human_gate: t.gate != null, status })),
  });
}

describe('YOLO marks across the session views', () => {
  afterEach(() => { cleanup(); useSessionStore.getState().reset(); });

  it('draws the turn line diamonds and the YOLO badge from the live switches', () => {
    const rows: readonly { readonly yolo: YoloConfig | null; readonly flips?: readonly YoloFlip[]; readonly badge: boolean; readonly auto: readonly [string, string] }[] = [
      { yolo: null, badge: false, auto: ['false', 'false'] },
      { yolo: { auto_resolve_gates: ['approve_output'] }, badge: true, auto: ['true', 'false'] },
      { yolo: { auto_answer_questions: true }, badge: true, auto: ['false', 'false'] },
      // A flip still on its way already shows.
      { yolo: { auto_resolve_gates: ['approve_output'] }, flips: [{ kind: 'select_items', on: true }, { kind: 'approve_output', on: false }], badge: true, auto: ['false', 'true'] },
    ];
    for (const row of rows) {
      useSessionStore.setState({ yoloFlips: { ses_gated: row.flips ?? [] } });
      // Stops still ahead: one the session went past reads as passed, whoever decided it.
      const { container, unmount } = render(<SessionTurnLine session={gatedSession(row.yolo, 'Pending')} selectedTurnId={null} onSelectTurn={() => {}} />);
      expect(screen.queryByTestId('turn-line-yolo-badge') !== null).toBe(row.badge);
      expect(screen.getByTestId('turn-line-gate-trn_s_pick').getAttribute('data-gate-kind')).toBe('approve_output');
      expect(screen.getByTestId('turn-line-gate-trn_s_pick').getAttribute('data-auto')).toBe(row.auto[0]);
      expect(screen.getByTestId('turn-line-gate-trn_s_ship').getAttribute('data-auto')).toBe(row.auto[1]);
      expect(container.textContent?.includes('auto')).toBe(row.auto.includes('true'));
      unmount();
    }
  });

  it('marks automated gates as auto diamonds on the session graph and on the flow graph', () => {
    render(<SessionGraphView session={gatedSession({ auto_resolve_gates: ['select_items'] })} agents={[]} selectedTurnId={null} onSelectTurn={vi.fn()} onOpenTurnTab={vi.fn()} onOpenAddTurn={vi.fn()} />);
    expect(screen.queryByTestId('graph-auto-gate-trn_s_plan')).toBeNull();
    expect(screen.getByTestId('graph-gate-note-trn_s_plan').textContent).toContain('Asks you at this step');
    expect(screen.getByTestId('graph-auto-gate-trn_s_pick').textContent).toContain('Auto');
    cleanup();

    // The flow's settings are its launch defaults; they reach the canvas through the graph the daemon sends.
    const compiled = turnRoundFlowEngine.compileConfigToGraph({ ...GATED_FLOW, settings: { auto_resolve_gates: ['approve_output'], max_rounds: 2 } });
    act(() => { useFlowGraphStore.getState().loadFlow(parseFlowGraph(JSON.parse(JSON.stringify(compiled)), 'graph')); });
    render(<div style={{ width: 1440, height: 900 }}><FlowCanvas registry={createDefaultPluginRegistry()} edgeMode="Forward" /></div>);
    expect(screen.getByTestId('flow-step-auto-gate-s_plan').getAttribute('data-gate-kind')).toBe('approve_output');
    expect(screen.queryByTestId('flow-step-auto-gate-s_pick')).toBeNull();
    expect(screen.queryByTestId('flow-step-auto-gate-s_ship')).toBeNull();
  });

  it('never marks delivery or limit gates as auto: YOLO always leaves them to the user', () => {
    const flow: FlowConfigFile = {
      ...GATED_FLOW,
      turns: [
        { id: 's_plan', order_index: 1, title: 'Plan', description: '', gate: { kind: 'confirm_delivery' } },
        { id: 's_pick', order_index: 2, title: 'Pick', description: '', gate: { kind: 'limit_decision' } },
        { id: 's_ship', order_index: 3, title: 'Ship', description: '', gate: { kind: 'approve_output' } },
      ],
    };
    const everyGate: GateKind[] = ['confirm_delivery', 'limit_decision', 'approve_output'];
    expect(everyGate.map((kind) => isAutoGate(kind, { auto_resolve_gates: everyGate }))).toEqual([false, false, true]);

    const compiled = turnRoundFlowEngine.compileConfigToGraph({ ...flow, settings: { auto_resolve_gates: everyGate } });
    act(() => { useFlowGraphStore.getState().loadFlow(parseFlowGraph(JSON.parse(JSON.stringify(compiled)), 'graph')); });
    render(<div style={{ width: 1440, height: 900 }}><FlowCanvas registry={createDefaultPluginRegistry()} edgeMode="Forward" /></div>);
    expect(screen.queryByTestId('flow-step-auto-gate-s_plan')).toBeNull();
    expect(screen.queryByTestId('flow-step-auto-gate-s_pick')).toBeNull();
    expect(screen.getByTestId('flow-step-auto-gate-s_ship').getAttribute('data-gate-kind')).toBe('approve_output');
    cleanup();

    const session = makeSession({
      id: 'ses_gated', yolo_enabled: true, yolo: { auto_resolve_gates: everyGate },
      launch_snapshot: { flow, skipped_step_ids: [], launched_at_utc_ms: 1 },
      turns: flow.turns.map((t, i) => makeTurn({ id: `trn_${t.id}`, session_id: 'ses_gated', step_id: t.id, title: t.title, order_index: i })),
    });
    render(<SessionTurnLine session={session} selectedTurnId={null} onSelectTurn={() => {}} />);
    expect(screen.getByTestId('turn-line-gate-trn_s_pick').getAttribute('data-gate-kind')).toBe('confirm_delivery');
    expect(screen.getByTestId('turn-line-gate-trn_s_pick').getAttribute('data-auto')).toBe('false');
    expect(screen.getByTestId('turn-line-gate-trn_s_ship').getAttribute('data-gate-kind')).toBe('limit_decision');
    expect(screen.getByTestId('turn-line-gate-trn_s_ship').getAttribute('data-auto')).toBe('false');
  });

  it('shows Auto-approved on the Board cards and the Timeline spans of cards YOLO approved', () => {
    const session = makeSession({
      cards: [makeCard({ code: 'C-1', auto_approved: true, column: 'Done' }), makeCard({ code: 'C-2', column: 'Done' })],
      timeline: [
        { id: 'sp0', agent_name: 'Dev', card_code: 'C-1', kind: 'Work', label: 'Parser', start_utc_ms: 1_700_000_000_000, end_utc_ms: 1_700_000_020_000 },
        { id: 'sp1', agent_name: 'Dev', card_code: 'C-1', kind: 'GateWait', label: 'Review', start_utc_ms: 1_700_000_020_000, end_utc_ms: 1_700_000_030_000 },
        { id: 'sp2', agent_name: 'Dev', card_code: 'C-2', kind: 'GateWait', label: 'Review', start_utc_ms: 1_700_000_030_000, end_utc_ms: 1_700_000_060_000 },
      ],
    });
    const props = { session, agents: [], flows: [], selectedTurnId: null, visibleViewIds: ['board', 'timeline'] as const, onSelectTurn: vi.fn(), onAddTurn: vi.fn(), onOpenView: vi.fn() };
    const rows = [
      { View: BoardView, marked: 'board-card-auto-approved-C-1', unmarked: 'board-card-auto-approved-C-2' },
      { View: TimelineView, marked: 'timeline-table-auto-approved-sp1', unmarked: 'timeline-table-auto-approved-sp2' },
    ];
    for (const { View, marked, unmarked } of rows) {
      const { unmount } = render(<View {...props} />);
      const badge = screen.getByTestId(marked);
      expect(badge.textContent).toContain('Auto-approved');
      expect(screen.queryByTestId(unmarked)).toBeNull();
      for (const el of [badge, ...Array.from(badge.querySelectorAll('[class]'))]) {
        expect(el.getAttribute('class') ?? '').not.toMatch(FORBIDDEN_TOKEN_RE);
      }
      unmount();
    }
    render(<TimelineView {...props} />);
    expect(screen.getByTestId('timeline-span-sp1').getAttribute('data-auto-approved')).toBe('true');
    // Only the gate wait of the approved card: not its work, not another card's gate wait.
    expect(screen.getByTestId('timeline-span-sp0').getAttribute('data-auto-approved')).toBeNull();
    expect(screen.getByTestId('timeline-span-sp2').getAttribute('data-auto-approved')).toBeNull();
    expect(screen.queryByTestId('timeline-table-auto-approved-sp0')).toBeNull();
    fireEvent.click(screen.getByTestId('timeline-span-sp1'));
    expect(screen.getByTestId('timeline-selected-auto-approved').textContent).toContain('Auto-approved');
  });
});
