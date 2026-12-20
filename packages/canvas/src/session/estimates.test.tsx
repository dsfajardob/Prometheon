import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { CardEstimate, FlowGraph, PreRunEstimateResponse, Project, SessionEstimate } from '@prometheon/contracts';
import { useSessionStore } from '@prometheon/domain';
import type { EstimateApiClient } from '@prometheon/domain';
import { makeSession } from '@prometheon/domain/testing';
import { NewSessionModal } from './NewSessionModal';
import { SessionWorkspace } from './SessionWorkspace';
import { EstimateRanges } from './EstimateRanges';
import { formatMinutesRange, formatTokenRange, formatUsdRange, isPartial, provenanceLabel, usdMissingLabel } from './estimateFormat';

const card = (over: Partial<CardEstimate> = {}): CardEstimate => ({
  size: 'S', duration_secs: { min: 120, max: 360 }, tokens: { min: 20_000, max: 80_000 }, usd: { min: 0.4, max: 1.2 },
  provenance: { source: 'harness_defaults', harness_id: 'ClaudeCode' }, ...over,
});
const total = (over: Partial<SessionEstimate> = {}): SessionEstimate => ({
  duration_secs: { min: 600, max: 1_500 }, tokens: { min: 1_000, max: 2_000 }, usd: { min: 1, max: 3 }, cards: {},
  unestimated_card_ids: [], computed_at_utc_ms: 0, ...over,
});

beforeEach(() => { window.innerWidth = 1440; window.innerHeight = 900; useSessionStore.getState().reset(); });
afterEach(() => { cleanup(); vi.unstubAllGlobals(); useSessionStore.getState().reset(); });

describe('estimate formatting (1440x900)', () => {
  it.each([
    ['a range', formatMinutesRange({ min: 120, max: 720 }), '2 to 12 min'],
    ['one value when both ends match', formatMinutesRange({ min: 300, max: 300 }), '5 min'],
    ['never 0 min: both ends under a minute', formatMinutesRange({ min: 10, max: 50 }), 'under 1 min'],
    ['never 0 min: only the low end under a minute', formatMinutesRange({ min: 20, max: 170 }), 'up to 3 min'],
    ['compact tokens', formatTokenRange({ min: 20_000, max: 80_000 }), '20k to 80k tokens'],
    ['USD', formatUsdRange({ min: 0.4, max: 1.2 }), '$0.40 to $1.20'],
    ['harness defaults', provenanceLabel({ source: 'harness_defaults', harness_id: 'Codex' }), 'Rough, from the harness defaults'],
    ['history with a model', provenanceLabel({ source: 'history', sample_count: 12, model: 'm-1' }), 'From 12 finished cards on m-1'],
    ['usage missing', usdMissingLabel({ reason: 'usage_missing', run_ids: ['r1', 'r2'] }), 'No USD: 2 runs reported no usage'],
    ['no price', usdMissingLabel({ reason: 'no_price', model: 'm-1' }), 'No price'],
  ])('%s', (_name, got, want) => { expect(got).toBe(want); });

  it('labels a total partial, and says why a token or USD range is missing instead of 0', () => {
    expect(isPartial(total({ unestimated_card_ids: ['crd_1'] }))).toBe(true);
    expect(isPartial(total())).toBe(false);
    render(<EstimateRanges estimate={card({ tokens: null, usd: null, usd_missing: { reason: 'usage_missing', run_ids: ['r1'] } })} />);
    const text = screen.getByTestId('estimate-ranges').textContent ?? '';
    expect(text).toBe('2 to 6 min · No tokens: usage missing · No USD: 1 run reported no usage · Rough, from the harness defaults');
    expect(text).not.toMatch(/\$0|\b0 tokens/);
    cleanup();
    render(<EstimateRanges estimate={total({ usd: null, unestimated_card_ids: ['crd_1'] })} />);
    expect(screen.getByTestId('estimate-ranges').textContent).toBe('10 to 25 min · 1k to 2k tokens · No price · partial');
  });
});

describe('new-session dialog pre-run estimate', () => {
  // Only a flow with a per-card step has cards to estimate.
  const cardsFlow = (id: string, name: string): FlowGraph => ({
    id, name, description: '', nodes: [], edges: [],
    ui_meta: { is_template: false, turns: [{ id: 'step_impl', order_index: 1, title: 'Build', description: '', step_mode: 'per_card_loop' }] },
  });
  const flow = cardsFlow('flw_e', 'Estimated flow');
  const plain: FlowGraph = { id: 'flw_plain', name: 'Plain flow', description: '', nodes: [], edges: [], ui_meta: { is_template: false, turns: [] } };
  const project: Project = {
    id: 'prj_e', name: 'E', description: '', root_path: '/e', asset_output_subdir: 'assets', linked_folders: [],
    core_instruction: '', created_at_utc_ms: 0, updated_at_utc_ms: 0,
  };
  const fetchSpy = vi.fn((_url: string) => Promise.resolve(new Response('[]')));
  function mount(preRun: EstimateApiClient['preRun'] | null): void {
    vi.stubGlobal('fetch', fetchSpy);
    const client: EstimateApiClient | undefined = preRun === null ? undefined : { preRun, session: () => Promise.reject(new Error('unused')) };
    render(<NewSessionModal isOpen projects={[project]} defaultProjectId="prj_e" agents={[]} flows={[flow, plain, cardsFlow('tpl_software_factory', 'Factory')]} estimateClient={client} onClose={vi.fn()} onCreated={vi.fn()} />);
  }
  function open(answer: PreRunEstimateResponse): ReturnType<typeof vi.fn> {
    const preRun = vi.fn(() => Promise.resolve(answer));
    mount(preRun);
    fireEvent.change(screen.getByTestId('new-session-flow-select'), { target: { value: 'flw_e' } });
    return preRun;
  }

  it('shows the S, M and L ranges of the chosen flow with their provenance, and that its cards are known after Planning', async () => {
    const preRun = open({ sizes: [card(), card({ size: 'M', provenance: { source: 'history', sample_count: 9 } }), card({ size: 'L' })] });
    const shown = await screen.findByTestId('new-session-estimate');
    expect(preRun).toHaveBeenCalledWith('flw_e', 'prj_e');
    const lines = Array.from(shown.querySelectorAll('p'), (p) => p.textContent);
    expect(lines).toEqual([
      'S2 to 6 min · 20k to 80k tokens · $0.40 to $1.20 · Rough, from the harness defaults',
      'M2 to 6 min · 20k to 80k tokens · $0.40 to $1.20 · From 9 finished cards',
      'L2 to 6 min · 20k to 80k tokens · $0.40 to $1.20 · Rough, from the harness defaults',
      'The cards are known after Planning',
    ]);
  });

  it('shows nothing for a flow with no sizes (it never has cards), not that cards are known after Planning', async () => {
    open({ sizes: [] });
    await waitFor(() => { expect(screen.queryByTestId('new-session-estimate-loading')).toBeNull(); });
    expect(screen.queryByTestId('new-session-estimate')).toBeNull();
    expect(screen.queryByText(/known after Planning/)).toBeNull();
  });

  it('neither reads nor reserves space for a flow with no per-card step', () => {
    const preRun = vi.fn(() => Promise.resolve({ sizes: [card()] }));
    mount(preRun);
    fireEvent.change(screen.getByTestId('new-session-flow-select'), { target: { value: 'flw_plain' } });
    expect(screen.queryByTestId('new-session-estimate-loading')).toBeNull();
    expect(screen.queryByTestId('new-session-estimate')).toBeNull();
    expect(preRun).not.toHaveBeenCalledWith('flw_plain', 'prj_e');
  });

  it('reads nothing without a client of its own', () => {
    fetchSpy.mockClear();
    mount(null);
    fireEvent.change(screen.getByTestId('new-session-flow-select'), { target: { value: 'flw_e' } });
    expect(screen.queryByTestId('new-session-estimate-loading')).toBeNull();
    expect(fetchSpy.mock.calls.some(([url]) => url.includes('estimate'))).toBe(false);
  });

  it('shows the estimate of the flow a template names', async () => {
    const preRun = vi.fn(() => Promise.resolve({ sizes: [card()] }));
    mount(preRun);
    fireEvent.change(screen.getByTestId('new-session-template-select'), { target: { value: 'tpl_session_software_factory' } });
    expect(await screen.findByTestId('new-session-estimate')).toBeTruthy();
    expect(preRun).toHaveBeenCalledWith('tpl_software_factory', 'prj_e');
  });

  it('holds its lines\' height while the read is out, and collapses when it fails', async () => {
    let fail: (e: Error) => void = () => {};
    const preRun = vi.fn(() => new Promise<PreRunEstimateResponse>((_resolve, reject) => { fail = reject; }));
    mount(preRun);
    fireEvent.change(screen.getByTestId('new-session-flow-select'), { target: { value: 'flw_e' } });
    expect(screen.getByTestId('new-session-estimate-loading').className).toContain('min-h-17.5');
    fail(new Error('down'));
    await waitFor(() => { expect(screen.queryByTestId('new-session-estimate-loading')).toBeNull(); });
    expect(screen.queryByTestId('new-session-estimate')).toBeNull();
  });
});

describe('session header', () => {
  const header = (estimate: SessionEstimate | null): string | null => {
    render(<SessionWorkspace session={makeSession({ id: 'ses_e', current_estimate: estimate })} activeTab="summary" agents={[]} onChangeTab={vi.fn()} onBackToHome={vi.fn()} />);
    return screen.queryByTestId('session-estimate-left')?.parentElement?.textContent ?? null;
  };

  it('shows the minutes left as a range from current_estimate, partial when cards are unestimated', () => {
    const text = header(total({ unestimated_card_ids: ['crd_1'] }));
    expect(screen.getByTestId('session-estimate-left').textContent).toBe('10 to 25 min left');
    expect(screen.getByTestId('session-estimate-left').className).toContain('tabular-nums');
    expect(text).toContain('partial');
    cleanup();
    expect(header(total())).not.toContain('partial');
    cleanup();
    expect(header(null)).toBeNull();
    cleanup();
    // Every card left is unestimated: the total is 0 to 0 and says nothing.
    expect(header(total({ duration_secs: { min: 0, max: 0 }, unestimated_card_ids: ['crd_1'] }))).toBeNull();
  });
});
