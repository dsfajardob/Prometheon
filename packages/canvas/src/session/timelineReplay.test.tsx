import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { ReactElement } from 'react';
import type { ReplayFrame, SessionTimelineResponse, SessionViewProps, SubRunRecord } from '@prometheon/contracts';
import { createSpec003ApiClient, replayStateAt, useSessionStore } from '@prometheon/domain';
import { makeCard, makeSession } from '@prometheon/domain/testing';
import { setLocale } from '@prometheon/ui';
import { AssetsView } from './AssetsView';
import { PlanView } from './PlanView';
import { ReplayView } from './ReplayView';
import { SessionGraphView } from './SessionGraphView';
import { UsageView } from './UsageView';
import { appetiteLabel, gateWaitsNote, missingUsageText, partialLabel, provenanceLabel } from './estimateFormat';
import {
  formatAssetInProject, formatAssetKindLabel, formatAssetMeasures, formatAssetWay, formatInsideNotice, formatLeftRunning, formatMoreProcesses, formatProcessKind, formatSessionStatusLabel, formatStartedSubAgents,
  formatSubAgentTokens, formatSubRunMode, formatSubRunStartedBy, formatSubRunStatus, formatSubRunTitle, formatTokensInteger, formatUsd,
} from './sessionFormatters';
import { SessionInvocationContext } from './SessionWorkspace';
import { TimelineView } from './TimelineView';

const FORBIDDEN_TOKEN_RE = /\b(?:bg|text|border|ring)-(?:zinc|slate|gray|neutral|black|white)-|#[0-9a-fA-F]{3,8}\b|\bdark:|transition-all/;
const T0 = 1_760_000_000_000;
const session = makeSession({ id: 'ses_tl', created_at_utc_ms: T0, updated_at_utc_ms: T0 + 10_000, cards: [makeCard({ id: 'crd_1', code: 'C-1', session_id: 'ses_tl' })] });

const TIMELINE: SessionTimelineResponse = {
  lanes: [
    { name: 'Developer', spans: [{ kind: 'Work', label: 'Build the form', start_utc_ms: T0 + 1_000, end_utc_ms: T0 + 4_000, open: false, invocation_id: 'inv_dev' }] },
    { name: 'Tester', spans: [{ kind: 'QuestionAnswer', label: 'Answer about input', start_utc_ms: T0 + 2_000, end_utc_ms: T0 + 2_500, open: false }] },
    { name: 'You', spans: [{ kind: 'GateWait', label: 'Review C-1', start_utc_ms: T0 + 5_000, end_utc_ms: T0 + 8_000, open: false, card_code: 'C-1' }] },
  ],
  arrows: [{ thread_id: 'th_1', from_lane: 'Developer', to_lane: 'Tester', asked_at_utc_ms: T0 + 2_000, answered_at_utc_ms: T0 + 2_500, preview: 'Check on change?' }],
  marks: [
    { kind: 'Delivery', at_utc_ms: T0 + 9_000, label: 'Delivered to main', succeeded: true },
    { kind: 'Round', at_utc_ms: T0 + 1_000, label: 'Round 1' },
    { kind: 'Asset', at_utc_ms: T0 + 3_000, label: 'Developer asked for a picture: logo' },
  ],
};
const frame = (seq: number, atS: number, over: Partial<ReplayFrame>): ReplayFrame => ({ seq, at_utc_ms: T0 + atS * 1_000, kind: 'NodeState', round: 1, label: `frame ${String(seq)}`, ...over });
const FRAMES: readonly ReplayFrame[] = [
  frame(1, 0, { kind: 'RoundLine', round: 1, label: '4 events kept as one line', round_summary: { outputs: 2, output_bytes: 120 } }),
  frame(2, 1, { node_id: 'node_dev', node_status: 'Running', round: 2 }),
  frame(3, 4, { kind: 'CardMoved', card_id: 'crd_1', column: 'ToTest', round: 2 }),
  frame(4, 6, { kind: 'ValueEmitted', node_id: 'node_dev', label: 'code: 3 files', round: 2 }),
  frame(5, 10, { node_id: 'node_dev', node_status: 'Succeeded', round: 2 }),
];

const fetchMock = vi.fn((_url: string, _init?: RequestInit): Promise<Response> => Promise.reject(new Error('offline')));
function installClient(): { readonly timeline: ReturnType<typeof vi.fn>; readonly replay: ReturnType<typeof vi.fn> } {
  const timeline = vi.fn(() => Promise.resolve(TIMELINE));
  const replay = vi.fn(() => Promise.resolve({ frames: [...FRAMES] }));
  useSessionStore.setState({ client: { ...createSpec003ApiClient('http://daemon.test'), getSessionTimeline: timeline, getSessionReplay: replay } });
  return { timeline, replay };
}
const noop = (): void => undefined;
function scrubbed(): number {
  const el = screen.getByTestId('replay-scrubber');
  if (!(el instanceof HTMLInputElement)) throw new Error('the scrubber is a range input');
  return Number(el.value);
}
const viewProps: SessionViewProps = { session, agents: [], flows: [], selectedTurnId: null, visibleViewIds: ['timeline', 'replay'], onSelectTurn: noop, onOpenView: noop, onAddTurn: noop };

beforeEach(() => {
  window.innerWidth = 1440;
  window.innerHeight = 900;
  fetchMock.mockClear();
  vi.stubGlobal('fetch', fetchMock);
});
afterEach(() => { cleanup(); vi.useRealTimers(); vi.unstubAllGlobals(); useSessionStore.getState().reset(); });

describe('Timeline and Replay (1440x900)', () => {
  it('draws hatched gate waits, question arrows, delivery markers, tooltips and an accessible table, and opens a run on click', async () => {
    const { timeline } = installClient();
    const onInspectInvocation = vi.fn();
    const { container } = render(
      <div style={{ width: 1440, height: 900 }}>
        <SessionInvocationContext value={{ onInspectInvocation, invocations: [] }}><TimelineView {...viewProps} /></SessionInvocationContext>
      </div>,
    );
    const arrow = await screen.findByTestId('timeline-arrow-th_1');
    expect(timeline).toHaveBeenCalledWith('ses_tl');
    expect(arrow.getAttribute('data-direction')).toBe('down');
    expect(arrow.getAttribute('data-answered')).toBe('true');
    expect(arrow.getAttribute('aria-label')).toContain('Developer asked Tester');
    expect(screen.getByTestId('timeline-mark-delivery-0').className).toContain('bg-status-success');
    expect(screen.getByTestId('timeline-mark-round-1')).toBeTruthy();
    // A picture asked for is a quiet row under the lanes, never a line over them.
    expect(screen.queryByTestId('timeline-mark-asset-2')).toBeNull();
    const pictureRow = within(screen.getByTestId('timeline-activity-section')).getByTestId('timeline-activity-asset_2');
    expect([pictureRow.getAttribute('data-activity-kind'), pictureRow.textContent?.includes('Developer asked for a picture: logo')]).toEqual(['asset', true]);
    expect(within(pictureRow).getByText('Developer asked for a picture: logo').className).toContain('text-muted-foreground');

    const gate = screen.getByTestId('timeline-span-You:0');
    expect(gate.getAttribute('data-span-kind')).toBe('GateWait');
    expect(gate.className).toContain('repeating-linear-gradient');

    const work = screen.getByTestId('timeline-span-Developer:0');
    fireEvent.mouseEnter(work);
    expect(screen.getByRole('tooltip').textContent).toContain('Build the form');
    fireEvent.click(work);
    expect(onInspectInvocation).toHaveBeenCalledWith('inv_dev');

    const table = screen.getByTestId('timeline-table');
    expect(table.querySelector('caption')).toBeTruthy();
    expect(within(table).getAllByRole('columnheader')).toHaveLength(6);
    expect(within(table).getAllByRole('rowheader').map((th) => th.textContent)).toEqual(['Developer', 'Tester', 'You']);
    expect(FORBIDDEN_TOKEN_RE.test(container.innerHTML)).toBe(false);
  });

  it('plays stored frames at 1x to 100x with a scrubber and runs nothing', async () => {
    const { replay } = installClient();
    render(<div style={{ width: 1440, height: 900 }}><ReplayView {...viewProps} /></div>);
    await screen.findByTestId('replay-stored');
    expect(replay).toHaveBeenCalledWith('ses_tl');

    const scrubber = screen.getByTestId('replay-scrubber');
    fireEvent.change(scrubber, { target: { value: '0' } });
    expect(screen.getByTestId('replay-round-line-1').textContent).toContain('2 outputs');
    expect(screen.queryByTestId('replay-node-node_dev')).toBeNull();

    expect(['1', '5', '20', '100'].map((s) => screen.getByTestId(`replay-speed-${s}`).getAttribute('aria-pressed'))).toEqual(['true', 'false', 'false', 'false']);
    vi.useFakeTimers();
    fireEvent.click(screen.getByTestId('replay-play-toggle'));
    act(() => { vi.advanceTimersByTime(100); });
    expect(scrubbed()).toBeCloseTo(1, 5);
    fireEvent.click(screen.getByTestId('replay-speed-20'));
    act(() => { vi.advanceTimersByTime(100); });
    expect(scrubbed()).toBeCloseTo(21, 5);
    expect(screen.getByTestId('replay-node-node_dev').getAttribute('data-status')).toBe('Running');
    fireEvent.click(screen.getByTestId('replay-speed-100'));
    expect(screen.getByTestId('replay-speed-100').getAttribute('aria-pressed')).toBe('true');
    act(() => { vi.advanceTimersByTime(800); });
    expect(String(scrubbed())).toBe('100');
    vi.useRealTimers();

    await waitFor(() => { expect(screen.getByTestId('replay-node-node_dev').getAttribute('data-status')).toBe('Succeeded'); });
    expect(screen.getByTestId('replay-card-crd_1').getAttribute('data-column')).toBe('ToTest');
    expect(screen.getByTestId('replay-value-4').textContent).toBe('code: 3 files');
    // Zero executions: the replay only reads; nothing was sent to the daemon besides reads.
    expect(fetchMock.mock.calls.filter(([, init]) => (init?.method ?? 'GET') !== 'GET')).toEqual([]);
  });

  it('coalesces re-reads of the timeline while the session keeps saving, and stays live', async () => {
    vi.useFakeTimers();
    const answers: Array<(timeline: SessionTimelineResponse) => void> = [];
    const timeline = vi.fn(() => new Promise<SessionTimelineResponse>((resolve) => { answers.push(resolve); }));
    useSessionStore.setState({ client: { ...createSpec003ApiClient('http://daemon.test'), getSessionTimeline: timeline } });
    const view = (savedAt: number): ReactElement => <TimelineView {...viewProps} session={{ ...session, updated_at_utc_ms: savedAt }} />;
    const { rerender } = render(view(T0 + 10_000));
    for (let save = 1; save <= 6; save += 1) rerender(view(T0 + 10_000 + save));
    expect(timeline).toHaveBeenCalledTimes(1);

    // The first read answers; the saves made meanwhile wait for one second and then read once.
    await act(async () => { answers[0]?.(TIMELINE); await vi.advanceTimersByTimeAsync(0); });
    expect(timeline).toHaveBeenCalledTimes(1);
    await act(async () => { await vi.advanceTimersByTimeAsync(1_000); });
    expect(timeline).toHaveBeenCalledTimes(2);
    await act(async () => { answers[1]?.(TIMELINE); await vi.advanceTimersByTimeAsync(5_000); });
    expect(timeline).toHaveBeenCalledTimes(2);
    expect(screen.getByTestId('timeline-arrow-th_1')).toBeTruthy();

    // A later save reads again at once.
    rerender(view(T0 + 20_000));
    expect(timeline).toHaveBeenCalledTimes(3);
  });

  it('plays two summarized rounds as two lines that each name their round once', async () => {
    const lines = [
      frame(0, 0, { kind: 'RoundLine', round: 1, label: '', round_summary: { outputs: 2, output_bytes: 1 } }),
      frame(0, 1, { kind: 'RoundLine', round: 2, label: '', round_summary: { outputs: 3, output_bytes: 1 } }),
    ];
    useSessionStore.setState({ client: { ...createSpec003ApiClient('http://daemon.test'), getSessionReplay: vi.fn(() => Promise.resolve({ frames: lines })) } });
    const errors = vi.spyOn(console, 'error').mockImplementation(noop);
    render(<ReplayView {...viewProps} />);
    await screen.findByTestId('replay-stored');
    fireEvent.change(screen.getByTestId('replay-scrubber'), { target: { value: '100' } });
    expect(['1', '2'].map((round) => screen.getByTestId(`replay-round-line-${round}`).textContent)).toEqual(['Round 1 · 2 outputs', 'Round 2 · 3 outputs']);
    expect(errors.mock.calls.filter((call) => call.some((part) => String(part).includes('same key')))).toEqual([]);
    errors.mockRestore();
  });

  it('keeps every node, card and value of the frames up to a moment', () => {
    const at = replayStateAt(FRAMES, T0 + 5_000);
    expect([at.shown, at.nodes.get('node_dev'), at.cards.get('crd_1'), at.values.length, at.roundLines.length]).toEqual([3, 'Running', 'ToTest', 0, 1]);
  });

  it('speaks Spanish in the Plan, Graph, Usage, Assets, Timeline and Replay views', async () => {
    installClient();
    setLocale('es');
    try {
      const views: readonly (readonly [ReactElement, readonly string[]])[] = [
        [<PlanView key="plan" {...viewProps} />, ['Cadena más larga', 'Agrupar por carpeta']],
        [<SessionGraphView key="graph" session={session} selectedTurnId={null} onSelectTurn={noop} onOpenTurnTab={noop} onOpenAddTurn={noop} />, ['Enfocar', 'Todos los turnos', 'Pausas']],
        [<UsageView key="usage" session={session} usageClient={{ sessionUsage: () => Promise.reject(new Error('offline')) }} />, ['Totales', 'Tiempo real', 'Todavía no se ha ejecutado nada en esta sesión.']],
        [<AssetsView key="assets" {...viewProps} />, ['Por flujo', 'Todos los tipos']],
        [<TimelineView key="timeline" {...viewProps} />, ['Respuesta a una pregunta', 'Como tabla', 'Agente']],
        [<ReplayView key="replay" {...viewProps} />, ['Reproducir', 'Revisar ejecuciones', 'Tarjetas completadas']],
      ];
      for (const [view, words] of views) {
        const { container, unmount } = render(view);
        await waitFor(() => { for (const w of words) expect(container.textContent).toContain(w); });
        unmount();
      }
      expect([formatTokensInteger(12_345), formatUsd(1.5)]).toEqual(['12.345', '1,50\u00a0US$']);
    } finally {
      setLocale(null);
    }
  });

  it('names asset kinds, ways, sizes and session states in Spanish', () => {
    setLocale('es');
    try {
      const cases: readonly (readonly [string | null, string])[] = [
        [formatAssetKindLabel('Model3d'), 'Modelo 3D'],
        [formatAssetMeasures({ width_px: 4, height_px: 2, file_count: 2 }), '4 × 2 · 2 archivos'],
        [formatAssetWay('by_hand'), 'A mano'],
        [formatAssetInProject('not_there'), 'Ya no está en la carpeta'],
        [appetiteLabel('small'), 'Pequeño'],
        [partialLabel(), 'parcial'],
        [gateWaitsNote(), 'No se cuentan las esperas en los puntos de control'],
        [missingUsageText(['r1', 'r2']), '2 ejecuciones no informaron uso'],
        [provenanceLabel({ source: 'history', sample_count: 1, model: 'm1' }), 'De 1 tarjeta terminada con m1'],
        [formatSessionStatusLabel('StoppedAtLimit'), 'Detenida en el límite'],
        [formatSubRunStatus({ state: 'working', doing: { kind: 'calling', tool: 'Bash' } }).doing, 'llamando a Bash'],
        [formatInsideNotice({ code: 'started_while_off', count: 2 }), 'Los subagentes están desactivados para este agente, y inició 2'],
      ];
      expect(cases.map(([got]) => got)).toEqual(cases.map(([, want]) => want));
    } finally {
      setLocale(null);
    }
  });

  it('words the sub-agent and process codes in English and in Spanish', () => {
    const subRunOf = (id: string): SubRunRecord => ({ id, invocation_id: 'inv', depth: 1, state: 'done', mode: 'sync', started_at_utc_ms: 1, tokens_incomplete: false });
    const words = (): readonly (string | null)[] => [
      formatSubRunMode('sync'), formatSubRunMode('background'), formatSubRunMode(null), formatProcessKind('cli'), formatProcessKind('package_manager'),
      formatProcessKind(null), formatLeftRunning(true), formatLeftRunning(false), formatMoreProcesses(12), formatMoreProcesses(0),
      formatStartedSubAgents(3), formatStartedSubAgents(1), formatStartedSubAgents(0), formatSubRunTitle({ ...subRunOf('sr_c'), name: null, kind: null }),
      formatSubRunStartedBy({ kind: 'agent' }, 'Agent'), formatSubRunStartedBy({ kind: 'sub_agent', subRun: { ...subRunOf('sr_a'), name: 'reader' } }, 'Agent'),
      formatSubRunStartedBy(null, 'Agent'), formatSubAgentTokens('included_in_parent'), formatSubAgentTokens('not_reported'),
    ];
    expect(words()).toEqual([
      'Waited for', 'Ran beside', null, 'the CLI itself', 'package manager', null, 'Left running', null, '12 more not listed', null,
      'started 3 sub-agents', 'started 1 sub-agent', null, 'Sub-agent', 'Started by Agent', 'Started by reader', null, 'of which sub-agents',
      'sub-agents not reported',
    ]);
    setLocale('es');
    try {
      expect(words()).toEqual([
        'Se le esperó', 'Corrió al lado', null, 'el propio CLI', 'gestor de paquetes', null, 'Siguió en marcha', null, '12 más sin listar', null,
        'inició 3 subagentes', 'inició 1 subagente', null, 'Subagente', 'Iniciado por Agent', 'Iniciado por reader', null, 'de ellos, subagentes',
        'subagentes sin informar',
      ]);
    } finally {
      setLocale(null);
    }
  });
});
