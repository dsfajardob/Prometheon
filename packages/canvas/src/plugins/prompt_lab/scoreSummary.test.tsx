import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import type { LabExperiment, LabRubric, PluginHostApi, VariantScore } from '@prometheon/contracts';
import { setLocale } from '@prometheon/ui';
import { PROMPT_LAB_SURFACE, createPromptLabUi } from './index';
import type { PromptLabClient } from './PromptLabPage';
import { RubricEditor } from './RubricEditor';
import { ScoreSummary } from './ScoreSummary';

const RUBRIC: LabRubric = { criteria: [{ criterion_id: 'clarity', label: 'Clarity', weight: 2, must_pass: true }] };
const EXP: LabExperiment = {
  experiment_id: 'exp1', name: 'Brevity', target: { kind: 'agent_system_prompt', agent_id: 'a1' }, variants: [{ variant_id: 'v1', label: 'Shorter', text: 'Be brief.' }],
  cases: [{ case_id: 'c1', label: 'Greeting', input: { kind: 'written', text: 'Say hi' } }], scoring: { kind: 'checks_only' }, limits: { max_runs: 12 }, created_at_utc_ms: 1, rubric: RUBRIC,
};
const score = (over: Partial<VariantScore>): VariantScore => ({
  arm: { kind: 'baseline' }, cases: 2, checks_run: 2, checks_passed: 1, rubric_mean: 3.5, rubric_criteria: [{ criterion_id: 'clarity', mean: 3.5, scored: 2, failed_must_pass: 1 }],
  judge_wins: 1, judge_losses: 0, judge_ties: 1, marks_good: 1, marks_bad: 0, mean_duration_ms: 2500, tokens: { input_tokens: 1200, output_tokens: 300 },
  estimated_cost_usd: 0.0123, cost_per_passing_output_usd: 0.0123, cautions: [], ...over,
});
const SCORES: VariantScore[] = [
  score({ arm: { kind: 'variant', variant_id: 'v1' }, rubric_mean: null, rubric_criteria: [], mean_duration_ms: null, estimated_cost_usd: null, cost_per_passing_output_usd: null, cautions: [{ kind: 'few_cases', cases: 2, needed: 5 }] }),
  score({ cautions: [{ kind: 'judge_disagrees_with_user', disagreed: 2, compared: 3 }] }),
];

describe('Prompt Lab rubric and scores (1440x900)', () => {
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { writable: true, value: 900 });
  });
  afterEach(() => { cleanup(); vi.restoreAllMocks(); });

  it.each([
    ['an empty list', null, { criteria: [{ label: 'Tone', weight: 1.5, must_pass: true }] }],
    ['the experiment\'s rubric', RUBRIC, { criteria: [{ criterion_id: 'clarity', label: 'Clarity', weight: 2, must_pass: true }, { label: 'Tone', weight: 1.5, must_pass: true }] }],
  ] as const)('the rubric editor starts from %s and saves criteria, weights and must-pass flags', (_name, rubric, saved) => {
    const onSave = vi.fn();
    render(<RubricEditor rubric={rubric} disabled={false} onSave={onSave} />);
    expect(screen.queryAllByTestId('lab-rubric-row')).toHaveLength(rubric === null ? 0 : 1);
    fireEvent.click(screen.getByTestId('lab-rubric-add'));
    const row = within(screen.getAllByTestId('lab-rubric-row').at(-1) ?? document.body);
    // Blank/whitespace criterion label disables Save.
    expect(screen.getByTestId('lab-rubric-save')).toHaveProperty('disabled', true);
    fireEvent.change(row.getByLabelText('Criterion'), { target: { value: '   ' } });
    expect(screen.getByTestId('lab-rubric-save')).toHaveProperty('disabled', true);
    fireEvent.change(row.getByLabelText('Criterion'), { target: { value: ' Tone ' } });
    fireEvent.change(row.getByLabelText('Weight'), { target: { value: '1.5' } });
    fireEvent.click(row.getByLabelText('Must pass'));
    fireEvent.click(screen.getByTestId('lab-rubric-save'));
    expect(onSave).toHaveBeenCalledWith({ criteria: saved.criteria.map((c) => expect.objectContaining(c)) });
    // Removing every criterion saves no rubric: the judge then scores general quality.
    for (const b of screen.getAllByRole('button', { name: 'Remove' })) fireEvent.click(b);
    fireEvent.click(screen.getByTestId('lab-rubric-save'));
    expect(onSave).toHaveBeenLastCalledWith(null);
  });

  it('the summary lists the baseline first, every figure in tabular-nums, cautions in words, a dash with a reason, and no winner', () => {
    render(<ScoreSummary scores={SCORES} variants={EXP.variants} rubric={RUBRIC} />);
    const rows = screen.getAllByTestId('lab-score-row');
    expect(rows.map((r) => r.querySelector('td')?.querySelector('span')?.textContent)).toEqual(['Current version', 'Shorter']);
    for (const r of rows) expect(r.className).toContain('tabular-nums');
    expect(rows[0]?.textContent).toContain('1 of 2');
    expect(rows[0]?.textContent).toContain('3.50 (2 scored, 1 failed)');
    expect(rows[0]?.textContent).toContain('1,200 / 300');
    expect(screen.getAllByTestId('lab-score-caution').map((c) => c.textContent)).toEqual([
      'The judge disagrees with your marks on 2 of 3 cases.', 'Only 2 of the 5 cases needed finished: too few to trust yet.',
    ]);
    const dashes = within(rows[1] ?? document.body).getAllByText('—').map((d) => d.getAttribute('title'));
    expect(dashes).toEqual(['No judge scored the rubric yet', 'No judge scored this criterion yet', 'No runs finished yet',
      'Usage or a catalog price is missing for a run', 'No passing output, or usage is missing']);
    expect(screen.getByTestId('lab-scores').textContent).not.toMatch(/winner|best/i);
  });

  it('says the scores and the rubric in Spanish, with Spanish numbers and dollars, and names as given', () => {
    setLocale('es');
    try {
      render(<ScoreSummary scores={SCORES} variants={EXP.variants} rubric={RUBRIC} />);
      const rows = screen.getAllByTestId('lab-score-row');
      expect(rows.map((r) => r.querySelector('td')?.querySelector('span')?.textContent)).toEqual(['Versión actual', 'Shorter']);
      const dollars = new Intl.NumberFormat('es', { style: 'currency', currency: 'USD', minimumFractionDigits: 4 }).format(0.0123);
      for (const text of ['1 de 2', '3,50 (2 puntuados, 1 fallidos)', '1200 / 300', '2,5 s', dollars]) expect(rows[0]?.textContent).toContain(text);
      expect(screen.getAllByTestId('lab-score-caution')[0]?.textContent).toBe('El juez no está de acuerdo con tus marcas en 2 de 3 casos.');
      cleanup();
      render(<RubricEditor rubric={RUBRIC} disabled={false} onSave={vi.fn()} />);
      expect(screen.getByTestId('lab-rubric-save').textContent).toBe('Guardar rúbrica');
      expect(screen.getByDisplayValue('Clarity')).toBeDefined();
    } finally {
      setLocale(null);
    }
  });

  it('scoring by judge states the runs it adds before it starts, and scores refresh after a rubric save', async () => {
    const client: PromptLabClient = {
      listTargets: vi.fn(() => Promise.resolve([{ key: 'system:a1', label: 'Writer · system prompt', agentId: 'a1', agentName: 'Writer', target: EXP.target, current: 'Be brief.' }])),
      listExperiments: vi.fn(() => Promise.resolve([{ experiment_id: 'exp1', name: 'Brevity', target: EXP.target, case_count: 1, variant_count: 1, created_at_utc_ms: 1, running: false }])),
      createExperiment: vi.fn((e: LabExperiment) => Promise.resolve(e)),
      getExperiment: vi.fn(() => Promise.resolve({ experiment: EXP, cells: [], marks: [], verdicts: [], running: false })),
      putCase: vi.fn(() => Promise.resolve(EXP)), deleteCase: vi.fn(() => Promise.resolve(EXP)), putVariant: vi.fn(() => Promise.resolve(EXP)), deleteVariant: vi.fn(() => Promise.resolve(EXP)),
      preflight: vi.fn(), start: vi.fn(), cancel: vi.fn(), readOutput: vi.fn(), follow: vi.fn(() => (): void => undefined),
      promptHistory: vi.fn(() => Promise.resolve([])), restoreVersion: vi.fn(() => Promise.resolve()), adoptVariant: vi.fn(),
      judgePreflight: vi.fn(() => Promise.resolve({
        experiment_id: 'exp1', baseline_revision: 1, runs: [], judge_runs: 1, runs_per_plan: [], estimated_tokens: { input_tokens: 10, output_tokens: 5 }, exceeded_limits: [], preflight_hash: 'hj',
      })),
      startJudge: vi.fn(() => Promise.resolve({ experiment_id: 'exp1' })),
      putMark: vi.fn(),
      putRubric: vi.fn(() => Promise.resolve(EXP)),
      scores: vi.fn(() => Promise.resolve(SCORES)),
    };
    const Page = createPromptLabUi(client).components[PROMPT_LAB_SURFACE];
    if (Page === undefined) throw new Error('no page');
    const host: PluginHostApi = { loadData: vi.fn(), runAction: vi.fn(), loadTraces: vi.fn(), openSurface: vi.fn() };
    render(<Page pluginId="prompt-lab" surface={{ id: 'lab', title: 'Prompt Lab', slot: 'app_page', view: 'text', data_file: 'lab.json' }} scope={{ kind: 'app' }} host={host} />);
    await screen.findByRole('option', { name: 'Brevity' });
    fireEvent.change(screen.getByTestId('lab-experiment'), { target: { value: 'exp1' } });
    expect(await screen.findAllByTestId('lab-score-row')).toHaveLength(2);
    expect(client.scores).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByTestId('lab-rubric-save'));
    await waitFor(() => { expect(client.putRubric).toHaveBeenCalledWith('exp1', RUBRIC); });
    await waitFor(() => { expect(client.scores).toHaveBeenCalledTimes(2); });
    // The save dropped verdicts on the server: the page reads the experiment again.
    expect(client.getExperiment).toHaveBeenCalledTimes(2);
    fireEvent.change(screen.getByTestId('lab-judge-agent'), { target: { value: 'a1' } });
    fireEvent.click(screen.getByTestId('lab-judge'));
    expect((await screen.findByTestId('lab-preflight-judge')).textContent).toBe('Scoring by judge adds 1 run.');
    expect(client.startJudge).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId('lab-confirm'));
    await waitFor(() => { expect(client.startJudge).toHaveBeenCalledWith('exp1', { judge_agent_id: 'a1', confirmed_preflight_hash: 'hj' }); });
  });

  it('asks for confirmation before a rubric save drops verdicts, shows loading/error/zero dashes, and keeps the newest scores response', async () => {
    const onSave = vi.fn();
    render(<RubricEditor rubric={RUBRIC} disabled={false} hasVerdicts onSave={onSave} />);
    fireEvent.click(screen.getByTestId('lab-rubric-add'));
    const row = within(screen.getAllByTestId('lab-rubric-row').at(-1) ?? document.body);
    fireEvent.change(row.getByLabelText('Criterion'), { target: { value: 'Style' } });
    fireEvent.click(screen.getByTestId('lab-rubric-save'));
    expect(screen.getByTestId('lab-rubric-drop-dialog')).toBeTruthy();
    expect(onSave).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId('lab-rubric-drop-cancel'));
    expect(onSave).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId('lab-rubric-save'));
    fireEvent.click(screen.getByTestId('lab-rubric-drop-confirm'));
    expect(onSave).toHaveBeenCalledTimes(1);
    cleanup();

    // Separate loading and failed lines.
    render(<ScoreSummary scores={[]} variants={EXP.variants} rubric={RUBRIC} loading />);
    expect(screen.getByTestId('lab-scores-loading').textContent).toBe('Loading scores…');
    cleanup();
    render(<ScoreSummary scores={[]} variants={EXP.variants} rubric={RUBRIC} error="boom" />);
    expect(screen.getByTestId('lab-scores-error').textContent).toContain('boom');
    cleanup();

    // Em dash for zero counts (judge, marks, tokens).
    const zeroRow = score({
      judge_wins: 0, judge_losses: 0, judge_ties: 0, marks_good: 0, marks_bad: 0,
      tokens: { input_tokens: 0, output_tokens: 0 },
    });
    render(<ScoreSummary scores={[zeroRow]} variants={EXP.variants} rubric={RUBRIC} />);
    const titles = screen.getAllByText('—').map((el) => el.getAttribute('title'));
    expect(titles).toContain('No judge compared this version yet');
    expect(titles).toContain('No outputs marked yet');
    expect(titles).toContain('No token usage recorded yet');
    cleanup();

    // Newest-response-wins in PromptLabPage scores loading.
    let resolveFirst: (rows: readonly VariantScore[]) => void = () => undefined;
    let resolveSecond: (rows: readonly VariantScore[]) => void = () => undefined;
    const scores = vi.fn<PromptLabClient['scores']>()
      .mockImplementationOnce(() => new Promise((r) => { resolveFirst = r; }))
      .mockImplementationOnce(() => new Promise((r) => { resolveSecond = r; }));
    const client: PromptLabClient = {
      listTargets: vi.fn(() => Promise.resolve([])),
      listExperiments: vi.fn(() => Promise.resolve([{ experiment_id: 'exp1', name: 'Brevity', target: EXP.target, case_count: 1, variant_count: 1, created_at_utc_ms: 1, running: false }])),
      createExperiment: vi.fn((e: LabExperiment) => Promise.resolve(e)),
      getExperiment: vi.fn(() => Promise.resolve({ experiment: EXP, cells: [], marks: [], verdicts: [], running: false })),
      putCase: vi.fn(() => Promise.resolve(EXP)), deleteCase: vi.fn(() => Promise.resolve(EXP)), putVariant: vi.fn(() => Promise.resolve(EXP)), deleteVariant: vi.fn(() => Promise.resolve(EXP)),
      preflight: vi.fn(), start: vi.fn(), judgePreflight: vi.fn(), startJudge: vi.fn(), cancel: vi.fn(),
      putMark: vi.fn(), putRubric: vi.fn(() => Promise.resolve(EXP)), scores, readOutput: vi.fn(),
      follow: vi.fn(() => (): void => undefined), promptHistory: vi.fn(() => Promise.resolve([])), restoreVersion: vi.fn(() => Promise.resolve()), adoptVariant: vi.fn(),
    };
    const Page = createPromptLabUi(client).components[PROMPT_LAB_SURFACE];
    if (Page === undefined) throw new Error('no page');
    const host: PluginHostApi = { loadData: vi.fn(), runAction: vi.fn(), loadTraces: vi.fn(), openSurface: vi.fn() };
    render(<Page pluginId="prompt-lab" surface={{ id: 'lab', title: 'Prompt Lab', slot: 'app_page', view: 'text', data_file: 'lab.json' }} scope={{ kind: 'app' }} host={host} />);
    await screen.findByRole('option', { name: 'Brevity' });
    fireEvent.change(screen.getByTestId('lab-experiment'), { target: { value: 'exp1' } });
    await screen.findByTestId('lab-scores-loading');
    // Trigger a second scores fetch before the first settles.
    fireEvent.click(screen.getByTestId('lab-rubric-save'));
    await waitFor(() => { expect(scores).toHaveBeenCalledTimes(2); });
    resolveSecond([score({ cases: 9 })]);
    await waitFor(() => { expect(screen.getByTestId('lab-score-row').textContent).toContain('9'); });
    resolveFirst([score({ cases: 1 })]);
    await waitFor(() => { expect(screen.getByTestId('lab-score-row').textContent).toContain('9'); });
    expect(screen.getByTestId('lab-score-row').textContent).not.toContain('Current version1');
  });
});
