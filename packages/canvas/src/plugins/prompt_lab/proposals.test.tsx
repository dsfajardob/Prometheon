import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { selectPluginSurfaces } from '@prometheon/contracts';
import type {
  LabExperiment, LabExperimentView, LabProposalsResponse, LabReview, LabReviewPreflight, LabReviewSource, PluginHostApi, PluginSurfaceDef, PluginSurfaceScope, Proposal,
  ProposalImpact, ProposalTarget, ProposalView,
} from '@prometheon/contracts';
import { Spec002ApiError, createDefinitionRegistry, createLabApiClient, isDefaultExperimentReviewer, parsePluginManifest } from '@prometheon/domain';
import { PluginSettingsForm } from '@prometheon/ui';
import { COACH_PROPOSALS_SURFACE, PROMPT_LAB_SURFACE, createPromptLabUi } from './index';
import type { PromptLabClient, PromptLabTarget } from './PromptLabPage';
import type { ProposalsClient } from './ProposalsPanel';

const TARGETS: readonly ProposalTarget[] = [
  { kind: 'agent_system_prompt', agent_id: 'agt_w' }, { kind: 'agent_main_prompt', agent_id: 'agt_w' }, { kind: 'flow_node_task', flow_id: 'f1', node_id: 'n1' },
  { kind: 'talk_line', flow_id: 'f1', talk_line_id: 't1' }, { kind: 'agent_model', agent_id: 'agt_w' }, { kind: 'agent_effort', agent_id: 'agt_w' },
  { kind: 'limit', limit: { kind: 'agent_timeout_secs', agent_id: 'agt_w' } }, { kind: 'limit', limit: { kind: 'agent_max_turns', agent_id: 'agt_w' } },
  { kind: 'limit', limit: { kind: 'agent_max_consults', agent_id: 'agt_w' } }, { kind: 'limit', limit: { kind: 'loop_max_iterations', flow_id: 'f1', node_id: 'n2' } },
  { kind: 'limit', limit: { kind: 'talk_line_max_messages', flow_id: 'f1', talk_line_id: 't1' } },
];
const proposal = (over: Partial<Proposal> = {}): Proposal => ({
  proposal_id: 'p1', review_id: 'rv1', target: { kind: 'agent_system_prompt', agent_id: 'agt_w' }, before: 'Be brief.', proposed: 'Be brief.\nCite the run.',
  diff: '@@ -1 +1,2 @@\n Be brief.\n-Old line\n+Cite the run.', reason: 'Two outputs were refused for a missing source.',
  evidence: { kind: 'session', session_id: 'ses1', run_ids: ['run_a', 'run_b'] }, author_agent_id: 'agt_coach', status: 'pending', created_at_utc_ms: 5, ...over,
});
const record = (runs: number, succeeded: number): ProposalImpact => ({
  before: { runs, succeeded, outputs_refused: runs - succeeded, stuck: 0, fallback_moves: 1 }, after: { runs, succeeded: runs, outputs_refused: 0, stuck: 0, fallback_moves: 0 }, min_runs_threshold: 5,
});
const answer = (proposals: readonly ProposalView[], over: Partial<LabProposalsResponse> = {}): LabProposalsResponse => ({
  coach: { coach_agent_id: 'agt_coach', trigger: 'manual' }, reviews: [], proposals: [...proposals], ...over,
});
const PREFLIGHT: LabReviewPreflight = {
  source: { kind: 'session', session_id: 'ses1' }, agent_id: 'agt_coach', harness_id: 'claude', model: 'opus', plan_label: 'Max', runs: 1,
  estimated_tokens: { input_tokens: 12000, output_tokens: 1500 }, estimated_cost_usd: 0.25, preflight_hash: 'h1',
};
const REVIEW: LabReview = { review_id: 'rv2', source: PREFLIGHT.source, agent_id: 'agt_coach', status: 'running', run_id: 'run_rv', proposals: 0, requested_at_utc_ms: 9 };
const host: PluginHostApi = { loadData: vi.fn(), runAction: vi.fn(), loadTraces: vi.fn(), openSurface: vi.fn() };
const SURFACE: PluginSurfaceDef = { id: COACH_PROPOSALS_SURFACE, title: 'Coach proposals', slot: 'session_view_section', view: 'text', data_file: 'coach_proposals.json', session_view: 'summary' };
const SESSION: PluginSurfaceScope = { kind: 'session', workspace: '/w', sessionId: 'ses1', view: 'summary' };
const MANIFEST = Object.values(import.meta.glob<string>('../../../../../plugins/prompt-lab/prometheon-plugin.json', { query: '?raw', import: 'default', eager: true }))[0] ?? '';
const PLUGIN_AGENTS = Object.values(import.meta.glob<string>('../../../../../plugins/prompt-lab/definitions/agents/*.json', { query: '?raw', import: 'default', eager: true }));
const EXP: LabExperiment = {
  experiment_id: 'exp1', name: 'Brevity', target: { kind: 'agent_system_prompt', agent_id: 'agt_w' }, variants: [{ variant_id: 'v1', label: 'Shorter', text: 'Be brief.' }],
  cases: [{ case_id: 'c1', label: 'Hi', input: { kind: 'written', text: 'Say hi' } }], scoring: { kind: 'checks_only' }, limits: { max_runs: 12, max_estimated_tokens: 400000 }, created_at_utc_ms: 1,
};
const EXP_SOURCE: LabReviewSource = { kind: 'experiment', experiment_id: 'exp1' };
const EXP_PREFLIGHT: LabReviewPreflight = { ...PREFLIGHT, source: EXP_SOURCE, agent_id: 'agt_imp', model: 'sonnet', preflight_hash: 'he1' };
const EXP_REVIEW: LabReview = { ...REVIEW, review_id: 'rv_exp', source: EXP_SOURCE, agent_id: 'agt_imp', run_id: 'run_exp_rv' };
const expView = (over: Partial<LabExperimentView> = {}): LabExperimentView => ({
  experiment: EXP, marks: [], verdicts: [], running: false,
  cells: [{ cell: { experiment_id: 'exp1', case_id: 'c1', arm: { kind: 'baseline' } }, status: { kind: 'succeeded' }, run_id: 'r1' }], ...over,
});
const LAB_TARGETS: readonly PromptLabTarget[] = [
  { key: 'system:agt_w', label: 'Writer · system prompt', agentId: 'agt_w', agentName: 'Writer', target: EXP.target, current: 'Be brief.' },
  { key: 'system:agt_imp', label: 'Improver · system prompt', agentId: 'agt_imp', agentName: 'Improver', target: { kind: 'agent_system_prompt', agent_id: 'agt_imp' }, current: 'Review results.', defaultReviewer: true },
];
const NO_TARGETS: readonly PromptLabTarget[] = [];
const WRITER_ONLY: readonly PromptLabTarget[] = LAB_TARGETS.slice(0, 1);

function proposalsClient(lists: readonly LabProposalsResponse[], over: Partial<ProposalsClient> = {}): ProposalsClient {
  let n = 0;
  return {
    listProposals: vi.fn(() => Promise.resolve(lists[Math.min(n++, lists.length - 1)] ?? answer([]))),
    requestReview: vi.fn(() => Promise.resolve(PREFLIGHT)),
    acceptProposal: vi.fn(() => Promise.resolve(proposal({ status: 'accepted' }))),
    refuseProposal: vi.fn(() => Promise.resolve(proposal({ status: 'refused' }))),
    undoProposal: vi.fn(() => Promise.resolve(proposal({ status: 'undone' }))),
    stopReview: vi.fn(() => Promise.resolve({ run_id: 'run_rv', cancelled: true })),
    ...over,
  };
}
function labClient(over: ProposalsClient, extra: Partial<PromptLabClient> = {}): PromptLabClient {
  return {
    listTargets: vi.fn(() => Promise.resolve([])), listExperiments: vi.fn(() => Promise.resolve([])), createExperiment: vi.fn(), getExperiment: vi.fn(), putCase: vi.fn(),
    deleteCase: vi.fn(), putVariant: vi.fn(), deleteVariant: vi.fn(), preflight: vi.fn(), start: vi.fn(), judgePreflight: vi.fn(), startJudge: vi.fn(), cancel: vi.fn(),
    putMark: vi.fn(), putRubric: vi.fn(), scores: vi.fn(() => Promise.resolve([])), readOutput: vi.fn(), follow: vi.fn(() => (): void => undefined),
    promptHistory: vi.fn(() => Promise.resolve([])), restoreVersion: vi.fn(() => Promise.resolve()), adoptVariant: vi.fn(), ...over, ...extra,
  };
}
async function openFinishedExperiment(proposals: ProposalsClient, extra: Partial<PromptLabClient> = {}): Promise<PromptLabClient> {
  const client = labClient(proposals, {
    listTargets: vi.fn(() => Promise.resolve(LAB_TARGETS)),
    listExperiments: vi.fn(() => Promise.resolve([{ experiment_id: 'exp1', name: 'Brevity', target: EXP.target, case_count: 1, variant_count: 1, created_at_utc_ms: 1, running: false }])),
    getExperiment: vi.fn(() => Promise.resolve(expView())),
    ...extra,
  });
  const Page = createPromptLabUi(client).components[PROMPT_LAB_SURFACE];
  if (Page === undefined) throw new Error('no page');
  render(<Page pluginId="prompt-lab" surface={{ id: 'lab', title: 'Prompt Lab', slot: 'app_page', view: 'text', data_file: 'lab.json' }} scope={{ kind: 'app' }} host={host} />);
  await screen.findByRole('option', { name: 'Brevity' });
  fireEvent.change(screen.getByTestId('lab-experiment'), { target: { value: 'exp1' } });
  await screen.findByTestId('lab-matrix');
  return client;
}
function mount(client: ProposalsClient): void {
  const Panel = createPromptLabUi(labClient(client)).components[COACH_PROPOSALS_SURFACE];
  if (Panel === undefined) throw new Error('no panel');
  render(<Panel pluginId="prompt-lab" surface={SURFACE} scope={SESSION} host={host} />);
}
const text = (id: string): string => screen.getByTestId(id).textContent ?? '';
const json = (body: unknown, status = 200): Response => new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } });

describe('Coach proposals (1440x900)', () => {
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { writable: true, value: 900 });
  });
  afterEach(() => { cleanup(); vi.useRealTimers(); vi.unstubAllGlobals(); vi.restoreAllMocks(); });

  it('the lab client reads every target kind, tells a preflight from a started review, and posts to the module routes', async () => {
    const views = TARGETS.map((target, i) => ({ proposal: proposal({ proposal_id: `p${String(i)}`, target }), impact: i === 0 ? record(6, 4) : null }));
    const bodies = [json(answer(views, { reviews: [REVIEW] })), json(PREFLIGHT), json(REVIEW, 202), json(proposal({ status: 'accepted_after_edit', applied: 'Mine' })),
      json(proposal({ status: 'refused' })), json(proposal({ status: 'undone', undo_revision: 4 })), json({ run_id: 'run_rv', cancelled: true }), json({ ...answer([]), coach: { trigger: 'always' } })];
    const spy = vi.fn((_u: string, _i?: RequestInit) => Promise.resolve(bodies.shift() ?? json(null)));
    vi.stubGlobal('fetch', spy);
    const c = createLabApiClient('http://d.test/', () => 'prj');
    const listed = await c.listProposals({ kind: 'session', session_id: 'ses1' });
    expect(listed.proposals.map((v) => v.proposal.target)).toEqual(TARGETS);
    expect(listed.proposals[0]?.impact).toEqual(record(6, 4));
    expect(listed.reviews).toEqual([{ ...REVIEW, detail: null, finished_at_utc_ms: null }]);
    expect('preflight_hash' in await c.requestReview({ source: PREFLIGHT.source })).toBe(true);
    expect(await c.requestReview({ source: PREFLIGHT.source, confirmed_preflight_hash: 'h1' })).toMatchObject({ review_id: 'rv2', status: 'running' });
    expect((await c.acceptProposal('p1', { edited_value: 'Mine' })).status).toBe('accepted_after_edit');
    expect((await c.refuseProposal('p1')).status).toBe('refused');
    expect((await c.undoProposal('p1')).undo_revision).toBe(4);
    await c.stopReview('run_rv');
    await expect(c.listProposals()).rejects.toThrow(/trigger/);
    expect(spy.mock.calls.map(([u, i]) => `${i?.method ?? 'GET'} ${u}${typeof i?.body === 'string' ? ` ${i.body}` : ''}`)).toEqual([
      'GET http://d.test/api/modules/prompt_lab/proposals?project_id=prj&session_id=ses1',
      'POST http://d.test/api/modules/prompt_lab/reviews?project_id=prj {"source":{"kind":"session","session_id":"ses1"}}',
      'POST http://d.test/api/modules/prompt_lab/reviews?project_id=prj {"source":{"kind":"session","session_id":"ses1"},"confirmed_preflight_hash":"h1"}',
      'POST http://d.test/api/modules/prompt_lab/proposals/p1/accept?project_id=prj {"edited_value":"Mine"}',
      'POST http://d.test/api/modules/prompt_lab/proposals/p1/refuse?project_id=prj {}',
      'POST http://d.test/api/modules/prompt_lab/proposals/p1/undo?project_id=prj {}',
      'POST http://d.test/api/runs/run_rv/cancel',
      'GET http://d.test/api/modules/prompt_lab/proposals?project_id=prj',
    ]);
  });

  it('Review this session states its one run, shows the preflight, and starts only on the confirming click', async () => {
    const client = proposalsClient([answer([]), answer([]), answer([]), answer([], { reviews: [REVIEW] })]);
    vi.mocked(client.requestReview).mockResolvedValueOnce(PREFLIGHT)
      .mockRejectedValueOnce(new Spec002ApiError(409, 'Changed', [{ field: 'confirmed_preflight_hash', code: 'preflight_changed', message: 'Changed' }]))
      .mockResolvedValueOnce({ ...PREFLIGHT, preflight_hash: 'h2' }).mockResolvedValueOnce(REVIEW);
    mount(client);
    expect(await screen.findByText('Coach proposals')).toBeTruthy();
    expect(screen.getByText('1 run')).toBeTruthy();
    expect(screen.queryByTestId('coach-offer')).toBeNull();
    fireEvent.click(screen.getByTestId('coach-review'));
    expect(await screen.findByTestId('review-preflight')).toBeTruthy();
    expect(text('review-preflight-run')).toBe('1 run of agt_coach on claude · opus · Max');
    expect(text('review-preflight')).toContain('Estimated tokens: 12,000 in, 1,500 out (an estimate)');
    expect(client.requestReview).toHaveBeenLastCalledWith({ source: PREFLIGHT.source });
    fireEvent.click(screen.getByTestId('review-confirm'));
    expect(await screen.findByText('The figures changed since you looked: these are the new ones.')).toBeTruthy();
    fireEvent.click(screen.getByTestId('review-confirm'));
    expect(await screen.findByTestId('coach-running')).toBeTruthy();
    expect(vi.mocked(client.requestReview).mock.calls.map(([r]) => r.confirmed_preflight_hash ?? null)).toEqual([null, 'h1', null, 'h2']);
    expect(screen.queryByTestId('coach-review')).toBeNull();
    expect(screen.queryByTestId('review-preflight')).toBeNull();
  });

  it('a preflight whose CLI can still read the project says so instead of claiming it reads only the record', async () => {
    const files = "Codex can still read this project's files during the review: its reading cannot be turned off.";
    const client = proposalsClient([answer([])], { requestReview: vi.fn(() => Promise.resolve({ ...PREFLIGHT, file_access: files })) });
    mount(client);
    fireEvent.click(await screen.findByTestId('coach-review'));
    expect(await screen.findByTestId('review-preflight')).toBeTruthy();
    expect(text('review-preflight-files')).toBe(files);
    expect(text('review-preflight')).toContain('It is given this session\u2019s record and changes nothing');
    expect(text('review-preflight')).not.toContain('It reads this session');
  });

  const CHANGED = 'Files in this project changed while the review ran.';
  it.each([
    ['unset coach', answer([], { coach: { trigger: 'offer_after_session' } }), 'coach-unset', false, null],
    ['offer after a session', answer([], { coach: { coach_agent_id: 'agt_coach', trigger: 'offer_after_session' } }), 'coach-offer', true, 'No proposals yet.'],
    ['failed review', answer([], { reviews: [{ ...REVIEW, status: 'failed', detail: 'The reply held no JSON' }] }), 'coach-ended', true, 'No proposals yet.'],
    ['succeeded review with a note', answer([], { reviews: [{ ...REVIEW, status: 'succeeded', detail: CHANGED }] }), 'coach-ended', true, 'No proposals yet.'],
  ])('%s: the line it shows, and the button only with a coach', async (_label, list, line, button, none) => {
    const client = proposalsClient([list]);
    mount(client);
    expect(await screen.findByTestId(line)).toBeTruthy();
    expect(screen.queryByTestId('coach-review') !== null).toBe(button);
    // "found nothing to change" only for a succeeded review with nothing to say.
    expect(screen.queryByTestId('coach-none')?.textContent ?? null).toBe(none);
    if (list.reviews[0]?.status === 'succeeded') expect(text('coach-ended')).toBe(`Notes from the last review: ${CHANGED}`);
    expect(client.requestReview).not.toHaveBeenCalled();
  });

  it('a running review is read again after a failed read, and Stop asks its run to stop once', async () => {
    vi.useFakeTimers();
    let release = (): void => {};
    const running = answer([], { reviews: [REVIEW] });
    const client = proposalsClient([], {
      listProposals: vi.fn().mockResolvedValueOnce(running).mockRejectedValueOnce(new Error('The daemon did not answer.')).mockResolvedValueOnce(running)
        .mockResolvedValue(answer([], { reviews: [{ ...REVIEW, status: 'cancelled' }] })),
      stopReview: vi.fn(() => new Promise<unknown>((r) => { release = (): void => { r({ run_id: 'run_rv', cancelled: true }); }; })),
    });
    mount(client);
    const wait = async (ms: number): Promise<void> => { await act(async () => { await vi.advanceTimersByTimeAsync(ms); }); };
    await wait(0);
    expect(screen.getByTestId('coach-running')).toBeTruthy();
    await wait(4000);
    expect(screen.getByTestId('coach-proposals-error').textContent).toContain('The daemon did not answer.');
    await wait(4000);
    expect(client.listProposals).toHaveBeenCalledTimes(2);
    await wait(4000);
    expect(client.listProposals).toHaveBeenCalledTimes(3);
    fireEvent.click(screen.getByTestId('coach-stop'));
    expect(client.stopReview).toHaveBeenCalledWith('run_rv');
    expect(screen.getByTestId('coach-stop').hasAttribute('disabled')).toBe(true);
    release();
    await wait(0);
    expect(text('coach-ended')).toBe('The last review was stopped.');
    expect(screen.queryByTestId('coach-stop')).toBeNull();
    expect(client.stopReview).toHaveBeenCalledTimes(1);
  });

  it('a card shows the diff by line, the reason and its runs; Accept is visible, Edit and Refuse in the menu', async () => {
    const client = proposalsClient([answer([{ proposal: proposal() }])], {
      acceptProposal: vi.fn().mockRejectedValueOnce(new Spec002ApiError(409, 'x', [{ field: 'target', code: 'target_changed', message: 'x' }]))
        .mockResolvedValue(proposal({ status: 'accepted_after_edit' })),
    });
    mount(client);
    const diff = await screen.findByTestId('proposal-diff-p1');
    expect([...diff.children].map((l) => [l.textContent, l.className])).toEqual([
      ['@@ -1 +1,2 @@', 'text-muted-foreground'], [' Be brief.', ''], ['-Old line', 'text-status-error'], ['+Cite the run.', 'text-status-success'],
    ]);
    expect(screen.getByText('Two outputs were refused for a missing source.')).toBeTruthy();
    expect(text('proposal-evidence')).toBe('Rests on runs run_a, run_b');
    expect(screen.queryByTestId('proposal-refuse-p1')).toBeNull();
    fireEvent.click(screen.getByTestId('proposal-accept-p1'));
    expect((await screen.findByTestId('proposal-error-p1')).textContent).toBe('This changed since the proposal was made.');
    // Refuse cannot be undone: it asks first, and Cancel refuses nothing.
    for (const button of ['proposal-refuse-cancel', 'proposal-refuse-confirm']) {
      fireEvent.click(screen.getByTestId('proposal-menu-p1'));
      fireEvent.click(screen.getByTestId('proposal-refuse-p1'));
      expect(text('proposal-refuse-dialog')).toContain('a new review, which is another paid run');
      expect(client.refuseProposal).not.toHaveBeenCalled();
      fireEvent.click(screen.getByTestId(button));
      await waitFor(() => { expect(screen.queryByTestId('proposal-refuse-dialog')).toBeNull(); });
    }
    await waitFor(() => { expect(client.refuseProposal).toHaveBeenCalledWith('p1'); });
    // The fake still answers it as pending: edit it and accept the user's own value.
    fireEvent.click(await screen.findByTestId('proposal-menu-p1'));
    fireEvent.click(screen.getByTestId('proposal-edit-p1'));
    fireEvent.change(screen.getByTestId('proposal-edit-value-p1'), { target: { value: 'Mine' } });
    fireEvent.click(screen.getByTestId('proposal-accept-edit-p1'));
    await waitFor(() => { expect(client.acceptProposal).toHaveBeenLastCalledWith('p1', { edited_value: 'Mine' }); });
    expect(vi.mocked(client.acceptProposal).mock.calls[0]).toEqual(['p1', {}]);
  });

  it.each([
    [3, false, false], [6, true, false], [6, false, true],
  ])('an accepted proposal offers Undo and its record before and after as counts (%i runs a side, rate shown: %s, runs around it: %s)', async (runs, rated, around) => {
    const impact = { ...record(runs, runs - 1), ...(around ? { runs_around: true } : {}) };
    const client = proposalsClient([answer([{ proposal: proposal({ status: 'accepted', applied: 'Be brief.\nCite the run.' }), impact }])]);
    mount(client);
    const table = await screen.findByTestId('proposal-impact');
    expect(text('proposal-status-p1')).toBe('Accepted');
    expect(screen.queryByTestId('proposal-accept-p1')).toBeNull();
    expect(table.className).toContain('tabular-nums');
    const cells = [...table.querySelectorAll('tbody tr')].map((r) => [...r.children].map((c) => c.textContent));
    const n = String(runs);
    const rate = (r: string): readonly string[] => (rated ? [r] : []);
    expect(cells).toEqual([['Before', n, String(runs - 1), '1', '0', '1', ...rate('83%')], ['After', n, n, '0', '0', '0', ...rate('100%')]]);
    expect(screen.queryByText(/Under 5 runs on a side/) === null).toBe(runs >= 5);
    expect(screen.queryByText(/no rate is drawn/) === null).toBe(!around);
    fireEvent.click(screen.getByTestId('proposal-undo-p1'));
    await waitFor(() => { expect(client.undoProposal).toHaveBeenCalledWith('p1'); });
  });

  it('the Prompt Lab page lists every proposal of the project as an inbox, and shows nothing when there is none', async () => {
    for (const [lists, shown] of [[[answer([{ proposal: proposal() }])], true], [[answer([])], false]] as const) {
      const client = proposalsClient(lists);
      const Page = createPromptLabUi(labClient(client)).components[PROMPT_LAB_SURFACE];
      if (Page === undefined) throw new Error('no page');
      const { unmount } = render(<Page pluginId="prompt-lab" surface={{ id: 'lab', title: 'Prompt Lab', slot: 'app_page', view: 'text', data_file: 'lab.json' }} scope={{ kind: 'app' }} host={host} />);
      await waitFor(() => { expect(client.listProposals).toHaveBeenCalledWith(undefined); });
      if (shown) expect(await screen.findByTestId('proposal-diff-p1')).toBeTruthy();
      else expect(screen.queryByTestId('coach-proposals')).toBeNull();
      expect(screen.queryByTestId('coach-review')).toBeNull();
      unmount();
    }
  });

  it('the manifest puts the section in the Summary view only, and its coach settings use the platform form', () => {
    const manifest = parsePluginManifest(JSON.parse(MANIFEST), 'manifest');
    const entry = { manifest, state: 'on' as const, compatibility: { status: 'compatible' as const }, review_hash: 'h', env: [],
      trust_review: { runs: [], reads_env: [], writes: [], network_hosts: [], uses_grants: [], spends_quota: true, script_files: [] } };
    const effective = { plugin_id: 'prompt-lab', enabled: true, settings: {}, defaulted_keys: [], forced_safe_keys: [] };
    const at = (view: 'summary' | 'board'): readonly string[] =>
      selectPluginSurfaces([{ entry, effective }], 'session_view_section', { ...SESSION, view }).map((s) => `${s.surface.id}:${s.surface.title}`);
    expect([at('summary'), at('board')]).toEqual([[`${COACH_PROPOSALS_SURFACE}:Coach proposals`], []]);
    const coach = manifest.settings_schema.filter((f) => f.key.startsWith('coach_'));
    render(<PluginSettingsForm schema={coach} values={{}} onChange={vi.fn()} />);
    expect(screen.getByText('Coach agent')).toBeTruthy();
    expect(screen.getByTestId('plugin-settings-form').textContent).toContain('offer_after_session: a finished session offers a review, which still starts only on your click.');
    expect(MANIFEST).not.toMatch(/retrospective/i);
  });

  it('listTargets marks only the shipped improver by contract and requestReview sends agent_id for an experiment', async () => {
    const reg = createDefinitionRegistry();
    const loaded = PLUGIN_AGENTS.flatMap((raw) => {
      const parsed = reg.registerAgentJson(raw, 1);
      const file: unknown = JSON.parse(raw);
      const outputContract = typeof file === 'object' && file !== null && 'output_contract' in file ? file.output_contract : undefined;
      return parsed.ok ? [{ profile: parsed.profile, wire: { ...parsed.profile, ...(outputContract === undefined ? {} : { output_contract: outputContract }) } }] : [];
    });
    expect(loaded).toHaveLength(3);
    const writerPluginAgent = loaded.find((x) => x.profile.ui_meta?.category === 'Writer')?.profile;
    if (writerPluginAgent === undefined) throw new Error('missing writer plugin agent');
    const schemaOnlyWriter = { ...writerPluginAgent, id: 'agt_writer_schema', name: 'Schema Writer', output_contract: { kind: 'data' as const, json_schema: null } };
    const otherFieldWriter = {
      ...writerPluginAgent, id: 'agt_writer_notes', name: 'Notes Writer',
      output_contract: { kind: 'data' as const, json_schema: null, fields: [{ name: 'notes', field_type: 'text' as const }] },
    };
    expect(isDefaultExperimentReviewer(schemaOnlyWriter)).toBe(false);
    expect(isDefaultExperimentReviewer(otherFieldWriter)).toBe(false);
    const bodies = [json([...loaded.map((x) => x.wire), schemaOnlyWriter, otherFieldWriter]), json([]), json(EXP_PREFLIGHT), json(EXP_REVIEW, 202), json(answer([], { reviews: [EXP_REVIEW] }))];
    const spy = vi.fn((_u: string, _i?: RequestInit) => Promise.resolve(bodies.shift() ?? json(null)));
    vi.stubGlobal('fetch', spy);
    const c = createLabApiClient('http://d.test/', () => 'prj');
    const defaults = (await c.listTargets()).filter((t) => t.defaultReviewer === true);
    expect(defaults.map((t) => t.agentId)).toEqual([writerPluginAgent.id]);
    await c.requestReview({ source: EXP_SOURCE, agent_id: 'a_pick' });
    await c.requestReview({ source: EXP_SOURCE, agent_id: 'a_pick', confirmed_preflight_hash: 'he1' });
    await c.listProposals(EXP_SOURCE);
    expect(spy.mock.calls.slice(2).map(([u, i]) => `${i?.method ?? 'GET'} ${u}${typeof i?.body === 'string' ? ` ${i.body}` : ''}`)).toEqual([
      'POST http://d.test/api/modules/prompt_lab/reviews?project_id=prj {"source":{"kind":"experiment","experiment_id":"exp1"},"agent_id":"a_pick"}',
      'POST http://d.test/api/modules/prompt_lab/reviews?project_id=prj {"source":{"kind":"experiment","experiment_id":"exp1"},"agent_id":"a_pick","confirmed_preflight_hash":"he1"}',
      'GET http://d.test/api/modules/prompt_lab/proposals?project_id=prj&experiment_id=exp1',
    ]);
  });

  it('only a finished experiment offers Review this experiment, defaults to the improver, allows picking any agent, shows preflight and Stop', async () => {
    for (const unfinished of [expView({ cells: [] }), expView({ running: true })]) {
      const p = proposalsClient([answer([])]);
      await openFinishedExperiment(p, { getExperiment: vi.fn(() => Promise.resolve(unfinished)) });
      expect(screen.queryByTestId('experiment-review-section')).toBeNull();
      cleanup();
    }
    const expReviews: LabReview[][] = [[], [EXP_REVIEW], [{ ...EXP_REVIEW, agent_id: 'agt_w', status: 'cancelled' }]];
    const p = proposalsClient([], {
      listProposals: vi.fn((s) => Promise.resolve(answer([], s?.kind === 'experiment' ? { reviews: expReviews.shift() ?? [] } : {}))),
      requestReview: vi.fn().mockResolvedValueOnce({ ...EXP_PREFLIGHT, agent_id: 'agt_w' })
        .mockRejectedValueOnce(new Spec002ApiError(409, 'Changed', [{ field: 'confirmed_preflight_hash', code: 'preflight_changed', message: 'Changed' }]))
        .mockResolvedValueOnce({ ...EXP_PREFLIGHT, agent_id: 'agt_w', preflight_hash: 'he2' })
        .mockResolvedValueOnce({ ...EXP_REVIEW, agent_id: 'agt_w' }),
    });
    await openFinishedExperiment(p);
    expect(screen.getByTestId<HTMLSelectElement>('experiment-reviewer').value).toBe('agt_imp');
    fireEvent.change(screen.getByTestId('experiment-reviewer'), { target: { value: 'agt_w' } });
    fireEvent.click(screen.getByTestId('experiment-review'));
    expect(await screen.findByTestId('review-preflight')).toBeTruthy();
    expect(text('review-preflight-run')).toBe('1 run of Writer on claude · sonnet · Max');
    expect(text('review-preflight')).toContain('Estimated tokens: 12,000 in, 1,500 out (an estimate)');
    expect(text('review-preflight')).toContain('reads this experiment\u2019s results and changes nothing');
    expect(p.requestReview).toHaveBeenLastCalledWith({ source: EXP_SOURCE, agent_id: 'agt_w' });
    fireEvent.click(screen.getByTestId('review-confirm'));
    expect(await screen.findByText('The figures changed since you looked: these are the new ones.')).toBeTruthy();
    fireEvent.click(screen.getByTestId('review-confirm'));
    expect(await screen.findByTestId('experiment-review-running')).toBeTruthy();
    expect(vi.mocked(p.requestReview).mock.calls).toEqual([
      [{ source: EXP_SOURCE, agent_id: 'agt_w' }],
      [{ source: EXP_SOURCE, agent_id: 'agt_w', confirmed_preflight_hash: 'he1' }],
      [{ source: EXP_SOURCE, agent_id: 'agt_w' }],
      [{ source: EXP_SOURCE, agent_id: 'agt_w', confirmed_preflight_hash: 'he2' }],
    ]);
    fireEvent.click(screen.getByTestId('experiment-review-stop'));
    expect(p.stopReview).toHaveBeenCalledWith('run_exp_rv');
    expect(await screen.findByTestId('experiment-review-ended')).toBeTruthy();
    expect(text('experiment-review-ended')).toBe('The last review was stopped.');
  });

  it('proposals from an experiment review appear in the lab inbox naming the experiment, and accept, edit, refuse and undo work', async () => {
    const expProposal = proposal({ proposal_id: 'p_exp', evidence: { kind: 'experiment', experiment_id: 'exp1' }, author_agent_id: 'agt_imp' });
    let inbox: readonly ProposalView[] = [];
    const expStates: LabReview[][] = [[], [EXP_REVIEW], [{ ...EXP_REVIEW, status: 'succeeded', proposals: 1, detail: 'One proposal left out.' }]];
    const p = proposalsClient([], {
      listProposals: vi.fn((s) => Promise.resolve(s?.kind === 'experiment' ? answer([], { reviews: expStates.shift() ?? [] }) : answer(inbox))),
      requestReview: vi.fn().mockResolvedValueOnce(EXP_PREFLIGHT).mockImplementationOnce(() => {
        inbox = [{ proposal: expProposal }];
        return Promise.resolve(EXP_REVIEW);
      }),
      acceptProposal: vi.fn((_id, req) => {
        const status = req.edited_value === undefined ? 'accepted' : 'accepted_after_edit';
        inbox = [{ proposal: { ...expProposal, status, applied: req.edited_value ?? expProposal.proposed }, impact: record(5, 5) }];
        return Promise.resolve(inbox[0]?.proposal ?? expProposal);
      }),
      undoProposal: vi.fn(() => {
        inbox = [{ proposal: { ...expProposal, status: 'undone', undo_revision: 7 } }];
        return Promise.resolve(inbox[0]?.proposal ?? expProposal);
      }),
    });
    const client = await openFinishedExperiment(p);
    vi.useFakeTimers();
    const wait = async (ms: number): Promise<void> => { await act(async () => { await vi.advanceTimersByTimeAsync(ms); }); };
    await wait(0);
    fireEvent.click(screen.getByTestId('experiment-review'));
    await wait(0);
    fireEvent.click(screen.getByTestId('review-confirm'));
    await wait(0);
    expect(screen.getByTestId('experiment-review-running')).toBeTruthy();
    await wait(4000);
    expect(text('experiment-review-ended')).toBe('Notes from the last review: One proposal left out.');
    expect(text('proposal-evidence')).toBe('Rests on experiment exp1');
    fireEvent.click(screen.getByTestId('proposal-menu-p_exp'));
    fireEvent.click(screen.getByTestId('proposal-edit-p_exp'));
    fireEvent.change(screen.getByTestId('proposal-edit-value-p_exp'), { target: { value: 'Edited from lab' } });
    fireEvent.click(screen.getByTestId('proposal-accept-edit-p_exp'));
    await wait(0);
    expect(p.acceptProposal).toHaveBeenCalledWith('p_exp', { edited_value: 'Edited from lab' });
    expect(text('proposal-status-p_exp')).toBe('Accepted after edit');
    fireEvent.click(screen.getByTestId('proposal-undo-p_exp'));
    await wait(0);
    expect(p.undoProposal).toHaveBeenCalledWith('p_exp');
    expect(text('proposal-status-p_exp')).toBe('Undone');
    expect(vi.mocked(client.listTargets).mock.calls.length).toBeGreaterThanOrEqual(3);
  });

  it('refusing an experiment proposal in the lab inbox requires confirmation before refusing', async () => {
    const expProposal = proposal({ proposal_id: 'p_exp', evidence: { kind: 'experiment', experiment_id: 'exp1' }, author_agent_id: 'agt_imp' });
    const p = proposalsClient([answer([{ proposal: expProposal }]), answer([{ proposal: { ...expProposal, status: 'refused' } }])]);
    await openFinishedExperiment(p);
    expect(await screen.findByTestId('proposal-evidence')).toBeTruthy();
    expect(text('proposal-evidence')).toBe('Rests on experiment exp1');
    fireEvent.click(screen.getByTestId('proposal-menu-p_exp'));
    fireEvent.click(screen.getByTestId('proposal-refuse-p_exp'));
    expect(screen.getByTestId('proposal-refuse-dialog')).toBeTruthy();
    expect(p.refuseProposal).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId('proposal-refuse-confirm'));
    await waitFor(() => { expect(p.refuseProposal).toHaveBeenCalledWith('p_exp'); });
    expect(await screen.findByTestId('proposal-status-p_exp')).toBeTruthy();
    expect(text('proposal-status-p_exp')).toBe('Refused');
  });

  const NO_REVIEWER_CASES: readonly (readonly [string, readonly PromptLabTarget[], string, string | null])[] = [
    ['empty roster', NO_TARGETS, 'No agent in this project can review', null],
    ['no reviewer chosen yet', WRITER_ONLY, 'Choose an agent to review', null],
    ['CLI not read-only', LAB_TARGETS, 'Review this experiment', 'Pi cannot be held to reading only; the Coach needs a CLI that can: Claude Code.'],
  ];
  it.each(NO_REVIEWER_CASES)('with no agent that can review (%s), states why clearly and starts nothing', async (_case, targets, buttonText, refusalMsg) => {
    const p = proposalsClient([answer([])], refusalMsg === null ? {} : {
      requestReview: vi.fn(() => Promise.reject(new Spec002ApiError(422, 'Refused', [{ field: 'agent_id', code: 'cli_not_read_only', message: refusalMsg }]))),
    });
    await openFinishedExperiment(p, { listTargets: vi.fn(() => Promise.resolve(targets)) });
    const btn = screen.getByTestId<HTMLButtonElement>('experiment-review');
    expect(btn.textContent).toBe(buttonText);
    if (refusalMsg === null) {
      expect(btn.disabled).toBe(true);
      fireEvent.click(btn);
      expect(p.requestReview).not.toHaveBeenCalled();
    } else {
      fireEvent.click(btn);
      expect((await screen.findByTestId('experiment-review-error')).textContent).toContain(refusalMsg);
      expect(screen.queryByTestId('review-preflight')).toBeNull();
    }
  });
});
