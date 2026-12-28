import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import type { LabArm, LabExperiment, LabExperimentView, LabPreflight, LabRunEvent, LabRunRef, PluginHostApi } from '@prometheon/contracts';
import { findPluginUi, loadPluginUi } from '../pluginUiRegistry';
import { AGENT_LAB_SURFACE, COACH_PROPOSALS_SURFACE, PROMPT_LAB_SURFACE, createPromptLabUi } from './index';
import type { PromptLabClient, PromptLabTarget } from './PromptLabPage';
import { setLanguagePack, setLocale } from '@prometheon/ui';

const T: PromptLabTarget[] = [
  { key: 'system:a1', label: 'Writer · system prompt', agentId: 'a1', agentName: 'Writer', target: { kind: 'agent_system_prompt', agent_id: 'a1' }, current: 'Be brief.\nUse lists.' },
  { key: 'node:f1:n1', label: 'Flow · Draft', agentId: 'a1', agentName: 'Writer', target: { kind: 'flow_node_task', flow_id: 'f1', node_id: 'n1' }, current: 'Draft it.' },
];
const BASE: LabArm = { kind: 'baseline' };
const V1: LabArm = { kind: 'variant', variant_id: 'v1' };
const ref = (arm: LabArm): LabRunRef => ({ experiment_id: 'exp1', case_id: 'c1', arm });
const EXP: LabExperiment = {
  experiment_id: 'exp1', name: 'Brevity', target: { kind: 'agent_system_prompt', agent_id: 'a1' }, variants: [{ variant_id: 'v1', label: 'Shorter', text: 'Be brief.' }],
  cases: [{ case_id: 'c1', label: 'Greeting', input: { kind: 'written', text: 'Say hi' } }], scoring: { kind: 'checks_only' }, limits: { max_runs: 12, max_estimated_tokens: 400000 }, created_at_utc_ms: 1,
};
const view = (over: Partial<LabExperimentView> = {}): LabExperimentView => ({
  experiment: EXP, marks: [], running: false,
  cells: [
    { cell: ref(BASE), status: { kind: 'succeeded' }, run_id: 'r1', output_check: { findings: [] }, duration_ms: 2500, usage: { input_tokens: 1000, output_tokens: 234 }, estimated_cost_usd: 0.0123 },
    { cell: ref(V1), status: { kind: 'failed' }, run_id: 'r2', output_check: { findings: [{ severity: 'error', message: 'x' }] }, duration_ms: 1000, usage: null, estimated_cost_usd: null },
  ],
  verdicts: [{ experiment_id: 'exp1', case_id: 'c1', compared: [BASE, V1], outcome: { kind: 'winner', arm: V1 }, judge_agent_id: 'a1', judge_run_id: 'j1', scores: [{ arm: V1, criteria: [{ criterion: 'clarity', score: 4, out_of: 5, reason: 'clear' }] }], summary: 'Shorter reads better' }],
  ...over,
});
const preflight = (over: Partial<LabPreflight> = {}): LabPreflight => ({
  experiment_id: 'exp1', baseline_revision: 3, runs: [{ cell: ref(BASE), harness_id: 'claude' }, { cell: ref(V1), harness_id: 'claude' }], judge_runs: 1,
  runs_per_plan: [{ harness_id: 'claude', plan_label: 'Max', runs: 3 }], estimated_tokens: { input_tokens: 3000, output_tokens: 900 }, estimated_cost_usd: 0.05,
  estimated_from_past_runs: 4, exceeded_limits: [], preflight_hash: 'h1', ...over,
});

function fake(over: Partial<PromptLabClient> = {}): { client: PromptLabClient; emit: (ev: LabRunEvent) => void; close: () => void } {
  let on: (ev: LabRunEvent) => void = () => undefined;
  let closed: () => void = () => undefined;
  const client: PromptLabClient = {
    listTargets: vi.fn(() => Promise.resolve(T)),
    listExperiments: vi.fn(() => Promise.resolve([{ experiment_id: 'exp1', name: 'Brevity', target: EXP.target, case_count: 1, variant_count: 1, created_at_utc_ms: 1, running: false }])),
    createExperiment: vi.fn((e: LabExperiment) => Promise.resolve(e)),
    getExperiment: vi.fn(() => Promise.resolve(view())),
    putCase: vi.fn(() => Promise.resolve(EXP)), deleteCase: vi.fn(() => Promise.resolve(EXP)),
    putVariant: vi.fn(() => Promise.resolve(EXP)), deleteVariant: vi.fn(() => Promise.resolve(EXP)),
    preflight: vi.fn(() => Promise.resolve(preflight())),
    start: vi.fn(() => Promise.resolve({ experiment_id: 'exp1' })),
    judgePreflight: vi.fn(() => Promise.resolve(preflight({ runs: [], preflight_hash: 'hj' }))),
    startJudge: vi.fn(() => Promise.resolve({ experiment_id: 'exp1' })),
    cancel: vi.fn(() => Promise.resolve({ cancelled: true })),
    putMark: vi.fn((_id, m) => Promise.resolve(m)),
    putRubric: vi.fn(() => Promise.resolve(EXP)),
    scores: vi.fn(() => Promise.resolve([])),
    readOutput: vi.fn(() => Promise.resolve('hello output')),
    follow: vi.fn((_id, handler: (ev: LabRunEvent) => void, onClose: () => void) => { on = handler; closed = onClose; return (): void => undefined; }),
    promptHistory: vi.fn(() => Promise.resolve([])), restoreVersion: vi.fn(() => Promise.resolve()), adoptVariant: vi.fn(() => Promise.resolve({ definition: null, before: null, after: 0, changed: false })),
    ...over,
  };
  return { client, emit: (ev) => { act(() => { on(ev); }); }, close: () => { act(() => { closed(); }); } };
}
const host: PluginHostApi = { loadData: vi.fn(), runAction: vi.fn(), loadTraces: vi.fn(), openSurface: vi.fn() };

async function openLab(client: PromptLabClient): Promise<void> {
  const Page = createPromptLabUi(client).components[PROMPT_LAB_SURFACE];
  if (Page === undefined) throw new Error('no page');
  render(<Page pluginId="prompt-lab" surface={{ id: 'lab', title: 'Prompt Lab', slot: 'app_page', view: 'text', data_file: 'lab.json' }} scope={{ kind: 'app' }} host={host} />);
  await screen.findByRole('option', { name: 'Brevity' });
  fireEvent.change(screen.getByTestId('lab-experiment'), { target: { value: 'exp1' } });
  await screen.findByTestId('lab-matrix');
}
const text = (id: string): string => screen.getByTestId(id).textContent ?? '';

describe('Prompt Lab workbench (1440x900)', () => {
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { writable: true, value: 900 });
  });
  afterEach(() => { cleanup(); vi.restoreAllMocks(); });

  it('picks a target, writes a variant beside the current text with a diff, and adds written and recorded cases', async () => {
    const { client } = fake();
    await openLab(client);
    fireEvent.change(screen.getByTestId('lab-target'), { target: { value: 'node:f1:n1' } });
    fireEvent.click(screen.getByTestId('lab-create'));
    await waitFor(() => { expect(client.createExperiment).toHaveBeenCalledWith(expect.objectContaining({ target: T[1]?.target, scoring: { kind: 'checks_only' } })); });
    expect(text('lab-current')).toBe('Be brief.\nUse lists.');
    fireEvent.change(screen.getByTestId('lab-draft'), { target: { value: 'Be brief.\nUse tables.' } });
    expect(text('lab-diff')).toBe('- Use lists.+ Use tables.');
    fireEvent.click(screen.getByTestId('lab-save-variant'));
    expect(client.putVariant).toHaveBeenCalledWith('exp1', expect.objectContaining({ text: 'Be brief.\nUse tables.' }));
    for (const [recorded, value, input] of [[false, 'Say bye', { kind: 'written', text: 'Say bye' }], [true, 'inv_9', { kind: 'recorded_invocation', invocation_id: 'inv_9' }]] as const) {
      if (recorded) fireEvent.click(screen.getByTestId('lab-case-recorded'));
      fireEvent.change(screen.getByLabelText(recorded ? 'Recorded invocation id' : 'Case text'), { target: { value } });
      fireEvent.click(screen.getByTestId('lab-add-case'));
      await waitFor(() => { expect(client.putCase).toHaveBeenLastCalledWith('exp1', expect.objectContaining({ input })); });
    }
  });

  it.each([
    ['experiment', 'lab-run', '3 runs: 2 prompt runs and 1 judge runs'],
    ['judge', 'lab-judge', '1 run: 0 prompt runs and 1 judge runs'],
  ] as const)('%s: the preflight comes first and only its confirmation starts runs', async (kind, button, runs) => {
    const { client } = fake();
    await openLab(client);
    if (kind === 'judge') fireEvent.change(screen.getByTestId('lab-judge-agent'), { target: { value: 'a1' } });
    fireEvent.click(screen.getByTestId(button));
    expect(await screen.findByTestId('lab-preflight-runs')).toBeTruthy();
    expect(text('lab-preflight-runs')).toBe(runs);
    expect(text('lab-preflight')).toContain('claude · Max · 3 runs');
    expect(text('lab-preflight')).toContain('(an estimate from 4 past runs)');
    expect(text('lab-preflight')).toContain('Limits: at most 12 runs, 400,000 tokens');
    expect(client.start).not.toHaveBeenCalled();
    expect(client.startJudge).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId('lab-confirm'));
    await waitFor(() => {
      if (kind === 'judge') expect(client.startJudge).toHaveBeenCalledWith('exp1', { judge_agent_id: 'a1', confirmed_preflight_hash: 'hj' });
      else expect(client.start).toHaveBeenCalledWith('exp1', { confirmed_preflight_hash: 'h1' });
    });
  });

  it('saves an empty label as the English default and says only the shown default in the pack\'s words (LANGUAGE-FIX)', async () => {
    // A made-up pack (`qps` is a private-use code): the core's tests read no real language.
    setLanguagePack({ language: 'qps', name: 'Pseudo', messages_hash: 'h', messages: { 'promptLab.variantN': '[Variant {n}]', 'promptLab.caseN': '[Case {n}]' } });
    setLocale('qps');
    try {
      const exp: LabExperiment = { ...EXP, variants: [{ variant_id: 'v1', label: 'Variant 1', text: 'Be brief.' }], cases: [{ case_id: 'c1', label: 'Case 1', input: { kind: 'written', text: 'Say hi' } }] };
      const { client } = fake({ getExperiment: vi.fn(() => Promise.resolve(view({ experiment: exp }))) });
      await openLab(client);
      expect(screen.getAllByTestId('lab-matrix-column').map((c) => c.textContent)).toContain('[Variant 1]');
      expect(text('lab-matrix')).toContain('[Case 1]');
      fireEvent.change(screen.getByTestId('lab-draft'), { target: { value: 'Be short.' } });
      fireEvent.click(screen.getByTestId('lab-save-variant'));
      expect(client.putVariant).toHaveBeenCalledWith('exp1', expect.objectContaining({ label: 'Variant 2' }));
    } finally {
      setLanguagePack(null);
      setLocale(null);
    }
  });

  it('refuses to confirm over a limit and shows a refused judge request as plain copy', async () => {
    const nothing = 'No case has both the current version\'s and a draft\'s output to compare yet';
    const { client } = fake({ preflight: vi.fn(() => Promise.resolve(preflight({ exceeded_limits: ['estimated_tokens'] }))), judgePreflight: vi.fn(() => Promise.reject(new Error(nothing))) });
    await openLab(client);
    fireEvent.click(screen.getByTestId('lab-run'));
    expect((await screen.findByRole('alert')).textContent).toContain('Over its limits (estimated tokens)');
    expect(screen.getByTestId<HTMLButtonElement>('lab-confirm').disabled).toBe(true);
    fireEvent.click(screen.getByText('Back'));
    fireEvent.change(screen.getByTestId('lab-judge-agent'), { target: { value: 'a1' } });
    fireEvent.click(screen.getByTestId('lab-judge'));
    expect(await screen.findByText(nothing)).toBeTruthy();
  });

  it('shows the current version first, checks, metrics in tabular-nums, outputs on demand, marks and the judge\'s verdicts', async () => {
    const { client } = fake();
    await openLab(client);
    expect(screen.getAllByTestId('lab-matrix-column').map((c) => c.textContent)).toEqual(['Current version', 'Shorter']);
    expect(text('lab-cell-c1-current')).toContain('Check passed');
    expect(text('lab-cell-c1-v1')).toContain('Check failed');
    expect(text('lab-metrics-c1-current')).toBe('2.5 s · 1,234 tokens · $0.0123 est.');
    expect(screen.getByTestId('lab-metrics-c1-v1').className).toContain('tabular-nums');
    fireEvent.click(screen.getByTestId('lab-output-c1-current'));
    expect(await screen.findByText('hello output')).toBeTruthy();
    expect(client.readOutput).toHaveBeenCalledWith('r1');
    fireEvent.click(screen.getByTestId('lab-mark-good-c1-v1'));
    await waitFor(() => { expect(screen.getByTestId('lab-mark-good-c1-v1').getAttribute('aria-pressed')).toBe('true'); });
    expect(client.putMark).toHaveBeenCalledWith('exp1', expect.objectContaining({ cell: ref(V1), mark: 'good' }));
    expect(text('lab-verdict')).toContain('The judge\'s verdict Writer: Shorter is better');
    expect(text('lab-verdict')).toContain('Shorter · clarity: 4 / 5 clear');
  });

  it('follows a running experiment live, disables edits, cancels and reloads when it finishes', async () => {
    const { client, emit, close } = fake({ getExperiment: vi.fn(() => Promise.resolve(view({ running: true, cells: [], verdicts: [] }))) });
    await openLab(client);
    expect(client.follow).toHaveBeenCalledWith('exp1', expect.any(Function), expect.any(Function));
    expect(text('lab-progress')).toContain('0 of 2 runs done');
    expect(screen.queryByTestId('lab-run')).toBeNull();
    expect(screen.getByTestId<HTMLTextAreaElement>('lab-draft').disabled).toBe(true);
    expect(screen.getByTestId<HTMLSelectElement>('lab-experiment').disabled).toBe(true);
    expect(screen.getByTestId<HTMLButtonElement>('lab-create').disabled).toBe(true);
    emit({ kind: 'cell_changed', cell: { cell: ref(BASE), status: { kind: 'succeeded' }, duration_ms: 900 } });
    expect(text('lab-progress')).toContain('1 of 2 runs done');
    emit({ kind: 'paused', experiment_id: 'exp1', reason: 'quota' });
    expect(text('lab-progress')).toContain('Paused while the CLI is held (out of quota)');
    fireEvent.click(screen.getByTestId('lab-cancel'));
    expect(client.cancel).toHaveBeenCalledWith('exp1');
    emit({ kind: 'finished', experiment_id: 'exp1', status: 'Cancelled', stopped: { kind: 'user_stopped' } });
    close();
    await waitFor(() => { expect(client.getExperiment).toHaveBeenCalledTimes(2); });
  });

  it('shows the new figures with a note when the start finds the preflight changed', async () => {
    const changed = Object.assign(new Error('The experiment changed since this preflight'), {
      status: 409, fields: [{ field: 'confirmed_preflight_hash', code: 'preflight_changed', message: 'changed' }],
    });
    const fresh = preflight({ runs_per_plan: [{ harness_id: 'claude', runs: 2 }], judge_runs: 0, preflight_hash: 'h2' });
    const start = vi.fn().mockRejectedValueOnce(changed).mockResolvedValue({ experiment_id: 'exp1' });
    const { client } = fake({ start, preflight: vi.fn().mockResolvedValueOnce(preflight()).mockResolvedValue(fresh) });
    await openLab(client);
    fireEvent.click(screen.getByTestId('lab-run'));
    await screen.findByTestId('lab-preflight');
    expect(screen.queryByTestId('lab-preflight-changed')).toBeNull();
    fireEvent.click(screen.getByTestId('lab-confirm'));
    expect(await screen.findByTestId('lab-preflight-changed')).toBeTruthy();
    expect(text('lab-preflight-runs')).toBe('2 runs: 2 prompt runs and 0 judge runs');
    expect(text('lab-preflight')).toContain('claude · 2 runs');
    expect(text('lab-preflight')).not.toContain('plan not reported');
    expect(screen.queryByTestId('lab-error')).toBeNull();
    fireEvent.click(screen.getByTestId('lab-confirm'));
    await waitFor(() => { expect(start).toHaveBeenLastCalledWith('exp1', { confirmed_preflight_hash: 'h2' }); });
  });

  it('hides a cell\'s loaded output once the cell runs again', async () => {
    const cell = { cell: ref(BASE), status: { kind: 'succeeded' }, run_id: 'r1' } as const;
    const { client, emit } = fake({ getExperiment: vi.fn(() => Promise.resolve(view({ running: true, cells: [cell], verdicts: [] }))) });
    await openLab(client);
    fireEvent.click(screen.getByTestId('lab-output-c1-current'));
    expect(await screen.findByText('hello output')).toBeTruthy();
    emit({ kind: 'cell_changed', cell: { ...cell, status: { kind: 'running' }, run_id: 'r9' } });
    expect(screen.queryByText('hello output')).toBeNull();
    expect(text('lab-output-c1-current')).toBe('Output');
  });

  it('is registered for the manifest\'s ui_module and page surface, its client injected by the registry', async () => {
    const manifest = Object.values(import.meta.glob<string>('../../../../../plugins/prompt-lab/prometheon-plugin.json', { query: '?raw', import: 'default', eager: true }))[0] ?? '';
    expect(manifest).toContain('"ui_module": "prompt_lab"');
    expect(manifest).toContain(`{ "id": "${PROMPT_LAB_SURFACE}", "title": "Prompt Lab", "slot": "app_page"`);
    const ui = findPluginUi('prompt_lab');
    if (ui === undefined) throw new Error('not registered');
    expect(Object.keys((await loadPluginUi(ui)).components)).toEqual([PROMPT_LAB_SURFACE, AGENT_LAB_SURFACE, COACH_PROPOSALS_SURFACE]);
  });

  it('renders an unknown judge id in mono and saves editable lab limits', async () => {
    const putLimits = vi.fn<NonNullable<PromptLabClient['putLimits']>>(() => Promise.resolve(EXP));
    const firstVerdict = view().verdicts[0];
    if (firstVerdict === undefined) throw new Error('missing verdict');
    const unknownVerdict = { ...firstVerdict, judge_agent_id: 'agt_missing_judge' };
    const { client } = fake({
      putLimits,
      getExperiment: vi.fn(() => Promise.resolve(view({ verdicts: [unknownVerdict] }))),
    });
    await openLab(client);
    const judgeNode = screen.getByTestId('lab-verdict').querySelector('span.font-mono');
    expect(judgeNode?.textContent).toBe('agt_missing_judge');

    fireEvent.change(screen.getByTestId('lab-limits-max-runs'), { target: { value: '20' } });
    fireEvent.change(screen.getByTestId('lab-limits-max-tokens'), { target: { value: '500000' } });
    fireEvent.click(screen.getByTestId('lab-save-limits'));
    await waitFor(() => {
      expect(putLimits).toHaveBeenCalledWith('exp1', expect.objectContaining({ max_runs: 20, max_estimated_tokens: 500000 }));
    });
  });
});
