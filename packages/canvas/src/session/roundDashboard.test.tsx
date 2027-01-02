import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { SessionDashboardResponse, SessionViewProps } from '@prometheon/contracts';
import {
  createBlankTurnAwareFlow,
  createSpec003ApiClient,
  turnRoundFlowEngine,
  useFlowGraphStore,
  useSessionStore,
} from '@prometheon/domain';
import type { Spec003ApiClient, UpdateSessionPinsRequest } from '@prometheon/domain';
import { makeSession } from '@prometheon/domain/testing';
import { createDefaultPluginRegistry } from '../registry';
import { DedicatedFlowGraphView } from '../flows/DedicatedFlowGraphView';
import { FlowDefaultPinsDialog } from '../flows/FlowDefaultPinsDialog';
import { RoundDashboardView } from './RoundDashboardView';
import { formatDateTimeStamp } from './sessionFormatters';
import { STARTER_SESSION_VIEW_PLUGINS } from './sessionViews';
import { SummaryView } from './SummaryView';

const RAW_UI_SOURCES = import.meta.glob<string>(
  ['./RoundDashboardView.tsx', '../flows/FlowDefaultPinsDialog.tsx'],
  { query: '?raw', import: 'default', eager: true },
);
const FORBIDDEN_TOKENS = /#[0-9a-fA-F]{3,8}\b|\b(?:bg|text|border|ring|from|to|via)-(?:zinc|slate|gray|neutral|black|white)(?:-\d+)?\b|\bdark:|\btransition-all\b/;
const T1 = Date.UTC(2026, 4, 1, 10, 0, 0);
const T2 = Date.UTC(2026, 4, 1, 10, 15, 0);
const T3 = Date.UTC(2026, 4, 1, 10, 30, 0);

const summaryProps = (session: SessionViewProps['session']): SessionViewProps => ({
  session, agents: [], flows: [], selectedTurnId: null, visibleViewIds: ['summary'],
  onSelectTurn: vi.fn(), onOpenView: vi.fn(), onAddTurn: vi.fn(),
});

function makeDashboard(over: Partial<SessionDashboardResponse> = {}): SessionDashboardResponse {
  return {
    session_id: 'ses_dash',
    pins: [
      { pin_name: 'pass_rate', label: 'Pass rate', unit: '%', is_default: true, pinned_at_utc_ms: T1 },
      { pin_name: 'top_blockers', label: 'Blockers', is_default: false, pinned_at_utc_ms: T1 },
    ],
    points: [
      { session_id: 'ses_dash', round: 1, pin_name: 'pass_rate', value_json: '72', value_kind: 'number', unit: '%', recorded_at_utc_ms: T1 },
      { session_id: 'ses_dash', round: 2, pin_name: 'pass_rate', value_json: '91', value_kind: 'number', unit: '%', recorded_at_utc_ms: T2 },
      { session_id: 'ses_dash', round: 3, pin_name: 'pass_rate', value_json: '91', value_kind: 'number', unit: '%', recorded_at_utc_ms: T3 },
      { session_id: 'ses_dash', round: 1, pin_name: 'top_blockers', value_json: '["lint"]', value_kind: 'list', recorded_at_utc_ms: T1 },
      { session_id: 'ses_dash', round: 2, pin_name: 'top_blockers', value_json: '["flaky test","timeout"]', value_kind: 'list', recorded_at_utc_ms: T2 },
    ],
    available_unpinned_kpis: ['latency_ms'],
    ...over,
  };
}

beforeEach(() => {
  window.innerWidth = 1440;
  window.innerHeight = 900;
  useSessionStore.getState().reset();
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  useSessionStore.getState().reset();
});

describe('RoundDashboardView & FlowDefaultPinsDialog (1440x900)', () => {
  it('keeps exactly 9 fixed session views and embeds RoundDashboardView in SummaryView with numeric SVG lines and non-numeric lists', async () => {
    expect(STARTER_SESSION_VIEW_PLUGINS.map((v) => v.id)).toEqual([
      'summary', 'turn', 'board', 'plan', 'graph', 'usage', 'assets', 'timeline', 'replay',
    ]);
    const data = makeDashboard();
    const client: Spec003ApiClient = {
      ...createSpec003ApiClient('http://127.0.0.1:4100'),
      getSessionDashboard: vi.fn(() => Promise.resolve(data)),
      updateSessionPins: vi.fn(() => Promise.resolve(data)),
    };
    useSessionStore.getState().setClient(client);

    const session = makeSession({ id: 'ses_dash', flow_id: 'flw_dash' });
    const { container } = render(<SummaryView {...summaryProps(session)} />);

    expect(await screen.findByTestId('round-dashboard-section')).toBeTruthy();
    expect(container.innerHTML).not.toMatch(FORBIDDEN_TOKENS);
    expect(screen.getByTestId('pin-latest-pass_rate').textContent).toBe('91%');
    // Value changed at R2 (T2) and held steady at R3 (T3) -> last-changed timestamp is T2.
    expect(screen.getByTestId('pin-changed-pass_rate').textContent).toContain(formatDateTimeStamp(T2));
    const chart = screen.getByTestId('pin-chart-pass_rate');
    expect(chart.tagName.toLowerCase()).toBe('svg');
    expect(chart.querySelector('polyline')?.getAttribute('stroke')).toBe('var(--primary)');
    expect(chart.querySelectorAll('circle')).toHaveLength(3);

    expect(screen.getByTestId('pin-latest-top_blockers').textContent).toBe('flaky test, timeout');
    const items = Array.from(screen.getByTestId('pin-list-top_blockers').querySelectorAll('li'), (li) => li.textContent);
    expect(items).toEqual(['R2flaky test, timeout', 'R1lint']);
  });

  it('supports in-session pin (available KPI + custom field), unpin, and spec003ApiClient wire round-trip', async () => {
    let state = makeDashboard();
    const calls: UpdateSessionPinsRequest[] = [];
    const client: Spec003ApiClient = {
      ...createSpec003ApiClient('http://127.0.0.1:4100'),
      getSessionDashboard: vi.fn(() => Promise.resolve(state)),
      updateSessionPins: vi.fn((_sid: string, body: UpdateSessionPinsRequest) => {
        calls.push(body);
        if ('pin_name' in body && body.pinned) {
          state = {
            ...state,
            pins: [...state.pins, { pin_name: body.pin_name, label: body.label ?? null, unit: body.unit ?? null, is_default: false, pinned_at_utc_ms: T3 }],
            points: body.pin_name === 'latency_ms'
              ? [...state.points, { session_id: 'ses_dash', round: 1, pin_name: 'latency_ms', value_json: '120', value_kind: 'number', unit: 'ms', recorded_at_utc_ms: T1 }]
              : state.points,
            available_unpinned_kpis: (state.available_unpinned_kpis ?? []).filter((k) => k !== body.pin_name),
          };
        } else if ('pin_name' in body && !body.pinned) {
          state = { ...state, pins: state.pins.filter((p) => p.pin_name !== body.pin_name) };
        }
        return Promise.resolve(state);
      }),
    };
    useSessionStore.getState().setClient(client);

    render(<SummaryView {...summaryProps(makeSession({ id: 'ses_dash', flow_id: 'flw_dash' }))} />);

    fireEvent.click(await screen.findByTestId('dashboard-pin-kpi-latency_ms'));
    expect(await screen.findByTestId('pin-chart-latency_ms')).toBeTruthy();

    fireEvent.click(screen.getByTestId('dashboard-pin-custom-trigger'));
    fireEvent.change(screen.getByTestId('dashboard-pin-name-input'), { target: { value: 'coverage' } });
    fireEvent.change(screen.getByTestId('dashboard-pin-label-input'), { target: { value: 'Coverage' } });
    fireEvent.change(screen.getByTestId('dashboard-pin-unit-input'), { target: { value: '%' } });
    fireEvent.click(screen.getByTestId('dashboard-pin-submit'));
    expect(await screen.findByTestId('dashboard-pin-card-coverage')).toBeTruthy();

    fireEvent.click(screen.getByTestId('dashboard-unpin-top_blockers'));
    await waitFor(() => { expect(screen.queryByTestId('dashboard-pin-card-top_blockers')).toBeNull(); });
    expect(calls).toEqual([
      { pin_name: 'latency_ms', pinned: true },
      { pin_name: 'coverage', pinned: true, label: 'Coverage', unit: '%' },
      { pin_name: 'top_blockers', pinned: false },
    ]);

    const fetchMock = vi.fn((_url: string, _init?: RequestInit) => Promise.resolve(new Response(JSON.stringify(state), { status: 200 })));
    vi.stubGlobal('fetch', fetchMock);
    const api = createSpec003ApiClient('http://127.0.0.1:4100');
    const fetched = await api.getSessionDashboard?.('ses_dash');
    expect(fetched?.session_id).toBe('ses_dash');
    await api.updateSessionPins?.('ses_dash', { pin_name: 'latency_ms', pinned: false });
    expect(fetchMock).toHaveBeenNthCalledWith(1, 'http://127.0.0.1:4100/api/sessions/ses_dash/dashboard', expect.objectContaining({ method: 'GET' }));
    expect(fetchMock).toHaveBeenNthCalledWith(2, 'http://127.0.0.1:4100/api/sessions/ses_dash/pins', expect.objectContaining({ method: 'PUT' }));
  });

  it('opens FlowDefaultPinsDialog from DedicatedFlowGraphView ActionMenu and round-trips default_pins + default_responder_agent_id in a single undo step', async () => {
    const blank = createBlankTurnAwareFlow('Test Flow');
    const firstStepId = blank.ui_meta?.turns[0]?.id ?? 'turn_1';
    useFlowGraphStore.getState().loadFlow({
      ...blank,
      nodes: [
        ...blank.nodes,
        {
          id: 'node_resp',
          label: 'Lead Responder',
          position: { x: 240, y: 0 },
          inputs: [],
          outputs: [],
          kind: { Agent: { agent_id: 'agt_resp', output_globs: [] } },
          ui_meta: { turn_id: firstStepId },
        },
      ],
    });
    expect(useFlowGraphStore.getState().undoStack).toHaveLength(0);

    render(
      <DedicatedFlowGraphView
        registry={createDefaultPluginRegistry()}
        apiBaseUrl="http://127.0.0.1:4100"
        rosterAgents={[]} savedFlows={[]}
        edgeMode="Forward" edgeInteraction="OutputHandoff"
        activeTurnFilter={null} hideTalkLines={false}
        isSaving={false} isStartingRun={false} isCancellingRun={false}
        selectedNode={null} bannerTitle="" bannerMessages={[]} canDismissBanner={false}
        onBackToFlows={vi.fn()} onChangeEdgeMode={vi.fn()} onChangeEdgeInteraction={vi.fn()}
        onChangeTurnFilter={vi.fn()} onToggleHideTalkLines={vi.fn()} onRefreshSavedFlows={vi.fn()}
        onSave={vi.fn()} onRun={vi.fn(() => Promise.resolve())} onCancel={vi.fn()}
        onBrowseDirectory={vi.fn(() => Promise.reject(new Error('unused')))}
        onCloseInspector={vi.fn()} onUpdateNode={vi.fn()} onDeleteNode={vi.fn()} onDismissBanner={vi.fn()}
      />,
    );

    fireEvent.click(screen.getByTestId('toolbar-more-actions'));
    fireEvent.click(await screen.findByTestId('toolbar-default-pins'));
    expect(screen.getByTestId('flow-default-pins-dialog')).toBeTruthy();

    fireEvent.change(screen.getByTestId('flow-chat-responder'), { target: { value: 'agt_resp' } });

    fireEvent.click(screen.getByTestId('default-pins-add-btn'));
    fireEvent.change(screen.getByTestId('default-pin-name-0'), { target: { value: 'pass_rate' } });
    fireEvent.change(screen.getByTestId('default-pin-label-0'), { target: { value: 'Pass rate' } });
    fireEvent.change(screen.getByTestId('default-pin-unit-0'), { target: { value: '%' } });
    fireEvent.change(screen.getByTestId('default-pin-kpi-name-0'), { target: { value: 'pass_rate' } });
    fireEvent.change(screen.getByTestId('default-pin-value-kind-0'), { target: { value: 'number' } });

    fireEvent.click(screen.getByTestId('default-pins-add-btn'));
    fireEvent.change(screen.getByTestId('default-pin-name-1'), { target: { value: 'summary_note' } });
    fireEvent.change(screen.getByTestId('default-pin-source-kind-1'), { target: { value: 'step_output' } });
    fireEvent.change(screen.getByTestId('default-pin-step-id-1'), { target: { value: firstStepId } });
    fireEvent.change(screen.getByTestId('default-pin-field-path-1'), { target: { value: 'summary.note' } });
    fireEvent.click(screen.getByTestId('default-pins-save-btn'));

    const expectedPins = [
      { name: 'pass_rate', label: 'Pass rate', source: { kind: 'kpi' as const, kpi_name: 'pass_rate' }, value_kind: 'number' as const, unit: '%' },
      { name: 'summary_note', source: { kind: 'step_output' as const, step_id: firstStepId, field_path: 'summary.note' } },
    ];
    const config = turnRoundFlowEngine.extractConfigFile(useFlowGraphStore.getState().toFlowGraph());
    expect(config.default_pins).toEqual(expectedPins);
    expect(config.default_responder_agent_id).toBe('agt_resp');
    expect(useFlowGraphStore.getState().undoStack).toHaveLength(1);

    // Re-applying identical defaults pushes 0 extra undo steps.
    useFlowGraphStore.getState().setSessionDefaults({ default_pins: expectedPins, default_responder_agent_id: 'agt_resp' });
    expect(useFlowGraphStore.getState().undoStack).toHaveLength(1);

    // One undo restores both default_pins and default_responder_agent_id together.
    useFlowGraphStore.getState().undoGraphMutation();
    const undone = turnRoundFlowEngine.extractConfigFile(useFlowGraphStore.getState().toFlowGraph());
    expect(undone.default_pins).toBeUndefined();
    expect(undone.default_responder_agent_id).toBeUndefined();
  });

  it('enforces DESIGN.md semantic OKLCH token compliance across new UI files', () => {
    const sources = Object.entries(RAW_UI_SOURCES);
    expect(sources.length).toBe(2);
    for (const [, src] of sources) {
      expect(src).not.toMatch(FORBIDDEN_TOKENS);
    }
    const dashSrc = RAW_UI_SOURCES['./RoundDashboardView.tsx'] ?? '';
    expect(dashSrc).toContain('tabular-nums');
    expect(dashSrc).toContain('var(--primary)');
  });

  it('guards RoundDashboardView against stale GET responses and cross-session in-flight mutations', async () => {
    let resolveSlowGet!: (val: SessionDashboardResponse) => void;
    let resolveMutA!: (val: SessionDashboardResponse) => void;
    const dashA = makeDashboard({ session_id: 'ses_a' });
    const dashAMutated = makeDashboard({
      session_id: 'ses_a',
      pins: [...dashA.pins, { pin_name: 'latency_ms', label: 'Latency', unit: 'ms', is_default: false, pinned_at_utc_ms: T3 }],
      available_unpinned_kpis: [],
    });
    const dashB: SessionDashboardResponse = {
      session_id: 'ses_b',
      pins: [{ pin_name: 'other_pin', label: 'Other', is_default: false, pinned_at_utc_ms: T1 }],
      points: [{ session_id: 'ses_b', round: 1, pin_name: 'other_pin', value_json: '5', value_kind: 'number', recorded_at_utc_ms: T1 }],
      available_unpinned_kpis: ['b_kpi'],
    };

    const getSessionDashboard = vi.fn((sid: string) =>
      sid === 'ses_a'
        ? new Promise<SessionDashboardResponse>((r) => { resolveSlowGet = r; })
        : Promise.resolve(dashB),
    );
    const updateSessionPins = vi.fn((sid: string) =>
      sid === 'ses_a'
        ? new Promise<SessionDashboardResponse>((r) => { resolveMutA = r; })
        : Promise.resolve(dashB),
    );
    const client = { getSessionDashboard, updateSessionPins };

    const { rerender } = render(<RoundDashboardView sessionId="ses_a" client={client} initialDashboard={dashA} />);

    // Start mutation on ses_a while initial GET is still pending, then switch to ses_b.
    fireEvent.click(screen.getByTestId('dashboard-pin-kpi-latency_ms'));
    expect(screen.getByTestId('dashboard-pin-kpi-latency_ms').hasAttribute('disabled')).toBe(true);

    rerender(<RoundDashboardView sessionId="ses_b" client={client} />);
    expect(await screen.findByTestId('dashboard-pin-card-other_pin')).toBeTruthy();
    // Session B's pin button must not be disabled by session A's in-flight mutation.
    expect(screen.getByTestId('dashboard-pin-kpi-b_kpi').hasAttribute('disabled')).toBe(false);

    // Late resolution of session A's GET and mutation must not overwrite session B's view.
    resolveSlowGet(dashA);
    resolveMutA(dashAMutated);
    await waitFor(() => {
      expect(screen.getByTestId('dashboard-pin-card-other_pin')).toBeTruthy();
      expect(screen.queryByTestId('dashboard-pin-card-latency_ms')).toBeNull();
    });

    // Also verify ses_a -> ses_b -> ses_a while PUT is in-flight never deadlocks busyState.
    let resolveMutBounce!: (val: SessionDashboardResponse) => void;
    const bounceClient = {
      getSessionDashboard: vi.fn((sid: string) => Promise.resolve(sid === 'ses_b' ? dashB : dashA)),
      updateSessionPins: vi.fn(() => new Promise<SessionDashboardResponse>((r) => { resolveMutBounce = r; })),
    };
    rerender(<RoundDashboardView sessionId="ses_a" client={bounceClient} initialDashboard={dashA} />);
    fireEvent.click(await screen.findByTestId('dashboard-pin-kpi-latency_ms'));
    expect(screen.getByTestId('dashboard-pin-kpi-latency_ms').hasAttribute('disabled')).toBe(true);
    rerender(<RoundDashboardView sessionId="ses_b" client={bounceClient} />);
    expect(await screen.findByTestId('dashboard-pin-card-other_pin')).toBeTruthy();
    rerender(<RoundDashboardView sessionId="ses_a" client={bounceClient} initialDashboard={dashA} />);
    expect(await screen.findByTestId('dashboard-pin-kpi-latency_ms')).toBeTruthy();
    resolveMutBounce(dashAMutated);
    await waitFor(() => {
      expect(screen.getByTestId('dashboard-pin-kpi-latency_ms').hasAttribute('disabled')).toBe(false);
    });

    // Also verify monotonic reqSeqRef: on a single session, a slower GET settling after a faster mutation does not clobber it.
    let resolveSlowGet2!: (val: SessionDashboardResponse) => void;
    const singleClient = {
      getSessionDashboard: vi.fn(() => new Promise<SessionDashboardResponse>((r) => { resolveSlowGet2 = r; })),
      updateSessionPins: vi.fn(() => Promise.resolve(dashAMutated)),
    };
    rerender(<RoundDashboardView sessionId="ses_c" client={singleClient} initialDashboard={dashA} />);
    fireEvent.click(screen.getByTestId('dashboard-pin-kpi-latency_ms'));
    expect(await screen.findByTestId('dashboard-pin-card-latency_ms')).toBeTruthy();
    resolveSlowGet2(dashA);
    await waitFor(() => {
      expect(screen.getByTestId('dashboard-pin-card-latency_ms')).toBeTruthy();
    });
  });

  it('rejects secrets and UTF-8 byte overflows inline in FlowDefaultPinsDialog', () => {
    const onSave = vi.fn();
    const onClose = vi.fn();
    render(
      <FlowDefaultPinsDialog
        isOpen
        defaultPins={[]}
        steps={[]}
        nodes={[]}
        onSave={onSave}
        onClose={onClose}
      />,
    );

    const fakeKey = ['sk', '-', 'a1'.repeat(14)].join('');
    fireEvent.click(screen.getByTestId('default-pins-add-btn'));

    // Secret in label
    fireEvent.change(screen.getByTestId('default-pin-name-0'), { target: { value: 'metric_a' } });
    fireEvent.change(screen.getByTestId('default-pin-label-0'), { target: { value: fakeKey } });
    fireEvent.change(screen.getByTestId('default-pin-kpi-name-0'), { target: { value: 'metric_a' } });
    fireEvent.click(screen.getByTestId('default-pins-save-btn'));
    expect(screen.getByTestId('default-pins-error').textContent).toContain('secret');
    expect(onSave).not.toHaveBeenCalled();

    // Multi-byte UTF-8 overflow: 65 'é' characters = 130 UTF-8 bytes (> 128 cap) despite string.length === 65
    fireEvent.change(screen.getByTestId('default-pin-label-0'), { target: { value: 'é'.repeat(65) } });
    fireEvent.click(screen.getByTestId('default-pins-save-btn'));
    expect(screen.getByTestId('default-pins-error').textContent).toContain('128 bytes');
    expect(onSave).not.toHaveBeenCalled();

    // Unit overflow: 33 'é' characters = 66 UTF-8 bytes (> 64 cap)
    fireEvent.change(screen.getByTestId('default-pin-label-0'), { target: { value: 'Clean' } });
    fireEvent.change(screen.getByTestId('default-pin-unit-0'), { target: { value: 'é'.repeat(33) } });
    fireEvent.click(screen.getByTestId('default-pins-save-btn'));
    expect(screen.getByTestId('default-pins-error').textContent).toContain('64 bytes');
    expect(onSave).not.toHaveBeenCalled();

    // KPI name overflow (> 128 UTF-8 bytes)
    fireEvent.change(screen.getByTestId('default-pin-unit-0'), { target: { value: '%' } });
    fireEvent.change(screen.getByTestId('default-pin-kpi-name-0'), { target: { value: 'é'.repeat(65) } });
    fireEvent.click(screen.getByTestId('default-pins-save-btn'));
    expect(screen.getByTestId('default-pins-error').textContent).toContain('128 bytes');
    expect(onSave).not.toHaveBeenCalled();
  });
});
