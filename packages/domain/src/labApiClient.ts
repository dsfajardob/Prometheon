import type {
  AgentId, AgentProfile, CoachTrigger, EntityVersionSummary, ImpactRecord, LabProposalId, LabProposalsResponse, LabReview, LabReviewPreflight, LabReviewRequest, LabReviewSource, LabReviewStatus,
  Proposal, ProposalAcceptRequest, ProposalImpact, ProposalLimit, ProposalStatus, ProposalTarget, JudgeOutcome, JudgeVerdict, LabAdoptResponse, LabArm, LabCancelResponse, LabCase, LabCell, LabCellStatus, LabExperiment, LabExperimentId, LabExperimentSummary, LabExperimentView, LabJudgeRequest, LabLimitKind, LabLimits, LabMark, LabPreflight, LabRubric, LabRunEvent, LabRunRef, LabScoreCaution, LabStartRequest, LabStartResponse, LabStopReason, LabVariantId, LimitHoldReason, PluginOverride, ProjectId, PromptTarget, PromptVariant, RunId, TokenUsage, VariantScore, VersionOrigin,
} from '@prometheon/contracts';
import { createFlowApiClient, parseRunStatus } from './apiClient';
import { parseJsonValue } from './libraryApiClient';
import { createSpec002ApiClient } from './spec002ApiClient';
import { createTrialsApiClient } from './trialsApiClient';
import { createVersionsApiClient, parseEntityVersionSummary } from './versionsApiClient';
import {
  expectArray, expectBoolean, expectNumber, expectRecord, expectString, expectStringArray, fetchJson, fetchJsonWithEtag, normalizeBaseUrl,
  parseVersionDiffEntry,
} from './wireHelpers';

/** One prompt an experiment may vary, with its current saved text (the baseline). */
export interface LabTargetOption {
  readonly key: string;
  readonly label: string;
  readonly agentId: AgentId;
  readonly agentName: string;
  readonly target: PromptTarget;
  readonly current: string;
  /** True when the agent is a read-only writer whose contract outputs `proposals` (the default experiment reviewer). */
  readonly defaultReviewer?: boolean | undefined;
}

/**
 * Whether `agent` is a read-only prompt writer whose output contract produces `proposals`
 * (identifies the plugin's contributed improver by contract and metadata, never by id or name — HC1).
 */
export function isDefaultExperimentReviewer(agent: AgentProfile): boolean {
  if (agent.runtime.runtime_kind !== 'cli_harness') return false;
  const { tools } = agent.runtime;
  if (tools.edit || tools.shell || tools.web) return false;
  if (agent.ui_meta?.category !== 'Writer') return false;
  if (!(agent.ui_meta.capabilities?.includes('read-only-audit') ?? false)) return false;
  if (agent.output_contract.kind !== 'data') return false;
  return agent.output_contract.fields?.some((f) => f.name === 'proposals') ?? false;
}

/** The Prompt Lab routes (`/api/modules/prompt_lab`, in the open project) plus what the workbench reads around them. */
export interface LabApiClient {
  readonly listTargets: () => Promise<readonly LabTargetOption[]>;
  readonly listExperiments: () => Promise<readonly LabExperimentSummary[]>;
  readonly createExperiment: (exp: LabExperiment) => Promise<LabExperiment>;
  readonly getExperiment: (id: LabExperimentId) => Promise<LabExperimentView>;
  readonly putCase: (id: LabExperimentId, c: LabCase) => Promise<LabExperiment>;
  readonly deleteCase: (id: LabExperimentId, caseId: string) => Promise<LabExperiment>;
  readonly putVariant: (id: LabExperimentId, v: PromptVariant) => Promise<LabExperiment>;
  readonly deleteVariant: (id: LabExperimentId, variantId: string) => Promise<LabExperiment>;
  readonly preflight: (id: LabExperimentId) => Promise<LabPreflight>;
  readonly start: (id: LabExperimentId, req: LabStartRequest) => Promise<LabStartResponse>;
  /** The judge's own preflight: its runs, no cell runs. */
  readonly judgePreflight: (id: LabExperimentId, judgeAgentId: AgentId) => Promise<LabPreflight>;
  readonly startJudge: (id: LabExperimentId, req: LabJudgeRequest) => Promise<LabStartResponse>;
  readonly cancel: (id: LabExperimentId) => Promise<LabCancelResponse>;
  readonly putMark: (id: LabExperimentId, mark: LabMark) => Promise<LabMark>;
  /** Sets the rubric a judge scores (`null` removes it); a criteria change drops the verdicts. */
  readonly putRubric: (id: LabExperimentId, rubric: LabRubric | null) => Promise<LabExperiment>;
  /** Updates the experiment's caps without dropping stored cells, marks or verdicts. */
  readonly putLimits: (id: LabExperimentId, limits: LabLimits) => Promise<LabExperiment>;
  /** `score_experiment` over the stored cells, marks and verdicts: one row per arm, the baseline first. */
  readonly scores: (id: LabExperimentId) => Promise<readonly VariantScore[]>;
  /** A cell's output text, read through its trial run (`LabCell.output` stays empty). */
  readonly readOutput: (runId: RunId) => Promise<string>;
  /** Replays the experiment's events so far, then follows live ones until the daemon closes; returns the unsubscribe. */
  readonly follow: (id: LabExperimentId, onEvent: (ev: LabRunEvent) => void, onClose: () => void) => () => void;
  /** The versions where `target` changed, newest first, each with its origin and change (the one version store, D-087). */
  readonly promptHistory: (target: PromptTarget) => Promise<readonly EntityVersionSummary[]>;
  /** Restores the definition `target` belongs to as it was at `revision`, as a new version; with `ifMatch`, refused (409) when it was saved since. */
  readonly restoreVersion: (target: PromptTarget, revision: number, ifMatch?: number) => Promise<void>;
  /** Use this variant: the daemon writes the variant's stored text into the experiment's target prompt, as a version from the experiment. */
  /** `shown` is the prompt text the page compared against: refused when the prompt changed since. */
  readonly adoptVariant: (target: PromptTarget, experimentId: LabExperimentId, variantId: LabVariantId, shown: string) => Promise<LabAdoptResponse>;
  /** Without `confirmed_preflight_hash` the preflight (nothing starts); with the current one, the review it started. */
  readonly requestReview: (req: LabReviewRequest) => Promise<LabReviewPreflight | LabReview>;
  /** The reviews and proposals resting on `source`, or every one of the project (the inbox); newest first. */
  readonly listProposals: (source?: LabReviewSource) => Promise<LabProposalsResponse>;
  readonly acceptProposal: (id: LabProposalId, req: ProposalAcceptRequest) => Promise<Proposal>;
  readonly refuseProposal: (id: LabProposalId) => Promise<Proposal>;
  readonly undoProposal: (id: LabProposalId) => Promise<Proposal>;
  /** Stops a running review through its run's cancel route (`LabReview.run_id`). */
  readonly stopReview: (runId: RunId) => Promise<unknown>;
}

type P<T> = (v: unknown, f: string) => T;
const list = <T>(p: P<T>): P<T[]> => (v, f) => expectArray(v, f).map((x, i) => p(x, `${f}[${String(i)}]`));
const opt = <T>(p: P<T>): P<T | null> => (v, f) => (v == null ? null : p(v, f));
const oneOf = <T extends string>(all: readonly T[]): P<T> => (v, f) => {
  const hit = all.find((a) => a === v);
  if (hit === undefined) throw new Error(`Unexpected value for ${f}`);
  return hit;
};
const bad = (f: string): never => { throw new Error(`Unexpected kind for ${f}`); };
/** Reads `r[k]` with `p`, naming the field in the error. */
const at = <T>(r: Record<string, unknown>, k: string, p: P<T>, f: string): T => p(r[k], `${f}.${k}`);
const str: P<string> = expectString;
const num: P<number> = expectNumber;
const LIMITS: readonly LabLimitKind[] = ['runs', 'estimated_tokens', 'estimated_cost'];
const HOLDS: readonly LimitHoldReason[] = ['quota', 'outage', 'login_gone'];

const parseUsage: P<TokenUsage> = (v, f) => { const r = expectRecord(v, f); return { input_tokens: at(r, 'input_tokens', num, f), output_tokens: at(r, 'output_tokens', num, f) }; };
const parseTarget: P<PromptTarget> = (v, f) => {
  const r = expectRecord(v, f);
  switch (r['kind']) {
    case 'agent_system_prompt': return { kind: 'agent_system_prompt', agent_id: at(r, 'agent_id', str, f) };
    case 'agent_main_prompt': return { kind: 'agent_main_prompt', agent_id: at(r, 'agent_id', str, f) };
    case 'flow_node_task': return { kind: 'flow_node_task', flow_id: at(r, 'flow_id', str, f), node_id: at(r, 'node_id', str, f) };
    default: return bad(f);
  }
};
const parseArm: P<LabArm> = (v, f) => {
  const r = expectRecord(v, f);
  if (r['kind'] === 'baseline') return { kind: 'baseline' };
  return r['kind'] === 'variant' ? { kind: 'variant', variant_id: at(r, 'variant_id', str, f) } : bad(f);
};
const parseRef: P<LabRunRef> = (v, f) => {
  const r = expectRecord(v, f);
  return { experiment_id: at(r, 'experiment_id', str, f), case_id: at(r, 'case_id', str, f), arm: at(r, 'arm', parseArm, f) };
};
const parseStop: P<LabStopReason> = (v, f) => {
  const r = expectRecord(v, f);
  if (r['kind'] === 'user_stopped') return { kind: 'user_stopped' };
  return r['kind'] === 'limit' ? { kind: 'limit', limit: at(r, 'limit', oneOf(LIMITS), f) } : bad(f);
};
const parseStatus: P<LabCellStatus> = (v, f) => {
  const r = expectRecord(v, f);
  switch (r['kind']) {
    case 'queued': case 'running': case 'succeeded': case 'failed': return { kind: r['kind'] };
    case 'skipped': return { kind: 'skipped', reason: at(r, 'reason', parseStop, f) };
    default: return bad(f);
  }
};
const parseCell: P<LabCell> = (v, f) => {
  const r = expectRecord(v, f);
  const check = r['output_check'] == null ? null : {
    findings: at(expectRecord(r['output_check'], f), 'findings', list((x, g) => {
      const e = expectRecord(x, g);
      return { severity: at(e, 'severity', oneOf(['error', 'warning'] as const), g), message: at(e, 'message', str, g), path: at(e, 'path', opt(str), g) };
    }), f),
  };
  return {
    cell: at(r, 'cell', parseRef, f), status: at(r, 'status', parseStatus, f), run_id: at(r, 'run_id', opt(str), f), output_check: check,
    duration_ms: at(r, 'duration_ms', opt(num), f), usage: at(r, 'usage', opt(parseUsage), f), estimated_cost_usd: at(r, 'estimated_cost_usd', opt(num), f),
  };
};
const parseOverride: P<PluginOverride> = (v, f) => {
  const r = expectRecord(v, f);
  const settings = r['settings'] == null ? null : Object.fromEntries(Object.entries(expectRecord(r['settings'], f)).map(([k, x]) => [k, parseJsonValue(x, `${f}.settings.${k}`)]));
  return { enabled: at(r, 'enabled', opt(expectBoolean), f), settings, context_providers: at(r, 'context_providers', opt(expectStringArray), f) };
};
const parseOrigin: P<VersionOrigin | null> = (v, f) => {
  if (v == null) return null;
  const r = expectRecord(v, f);
  switch (r['kind']) {
    case 'manual_edit': case 'restore': case 'original': return { kind: r['kind'] };
    case 'lab_experiment': return { kind: 'lab_experiment', experiment_id: at(r, 'experiment_id', str, f) };
    case 'accepted_proposal': return { kind: 'accepted_proposal', proposal_id: at(r, 'proposal_id', str, f) };
    default: return null;
  }
};
const parseAdopt: P<LabAdoptResponse> = (v, f) => {
  const r = expectRecord(v, f);
  return {
    definition: parseJsonValue(r['definition'], `${f}.definition`), before: at(r, 'before', opt(num), f), after: at(r, 'after', num, f),
    changed: at(r, 'changed', expectBoolean, f),
  };
};
const parsePromptVersion: P<EntityVersionSummary> = (v, f) => {
  const r = expectRecord(v, f);
  const change = r['prompt_change'] == null ? null : parseVersionDiffEntry(r['prompt_change'], `${f}.prompt_change`);
  return { ...parseEntityVersionSummary(v, f), origin: at(r, 'origin', parseOrigin, f), prompt_change: change };
};
const parseVariant: P<PromptVariant> = (v, f) => {
  const r = expectRecord(v, f);
  const plugins = r['plugins'] == null ? null : Object.fromEntries(Object.entries(expectRecord(r['plugins'], f)).map(([k, x]) => [k, parseOverride(x, `${f}.plugins.${k}`)]));
  return {
    variant_id: at(r, 'variant_id', str, f), label: at(r, 'label', str, f), text: at(r, 'text', str, f),
    model: at(r, 'model', opt(str), f), effort: at(r, 'effort', opt(str), f), plugins,
  };
};
const parseCase: P<LabCase> = (v, f) => {
  const r = expectRecord(v, f);
  const i = expectRecord(r['input'], `${f}.input`);
  const input: LabCase['input'] = i['kind'] === 'written' ? { kind: 'written', text: at(i, 'text', str, f) }
    : i['kind'] === 'recorded_invocation' ? { kind: 'recorded_invocation', invocation_id: at(i, 'invocation_id', str, f) } : bad(f);
  return { case_id: at(r, 'case_id', str, f), label: at(r, 'label', str, f), input };
};
const parseRubric: P<LabRubric> = (v, f) => ({
  criteria: at(expectRecord(v, f), 'criteria', list((x, g) => {
    const c = expectRecord(x, g);
    return { criterion_id: at(c, 'criterion_id', str, g), label: at(c, 'label', str, g), weight: at(c, 'weight', num, g), must_pass: c['must_pass'] === true };
  }), f),
});
const parseCaution: P<LabScoreCaution> = (v, f) => {
  const r = expectRecord(v, f);
  if (r['kind'] === 'few_cases') return { kind: 'few_cases', cases: at(r, 'cases', num, f), needed: at(r, 'needed', num, f) };
  return r['kind'] === 'judge_disagrees_with_user' ? { kind: 'judge_disagrees_with_user', disagreed: at(r, 'disagreed', num, f), compared: at(r, 'compared', num, f) } : bad(f);
};
const parseScore: P<VariantScore> = (v, f) => {
  const r = expectRecord(v, f);
  return {
    arm: at(r, 'arm', parseArm, f), cases: at(r, 'cases', num, f), checks_run: at(r, 'checks_run', num, f), checks_passed: at(r, 'checks_passed', num, f),
    rubric_mean: at(r, 'rubric_mean', opt(num), f),
    rubric_criteria: at(r, 'rubric_criteria', list((x, g) => {
      const c = expectRecord(x, g);
      return { criterion_id: at(c, 'criterion_id', str, g), mean: at(c, 'mean', opt(num), g), scored: at(c, 'scored', num, g), failed_must_pass: at(c, 'failed_must_pass', num, g) };
    }), f),
    judge_wins: at(r, 'judge_wins', num, f), judge_losses: at(r, 'judge_losses', num, f), judge_ties: at(r, 'judge_ties', num, f),
    marks_good: at(r, 'marks_good', num, f), marks_bad: at(r, 'marks_bad', num, f), mean_duration_ms: at(r, 'mean_duration_ms', opt(num), f),
    tokens: at(r, 'tokens', parseUsage, f), estimated_cost_usd: at(r, 'estimated_cost_usd', opt(num), f),
    cost_per_passing_output_usd: at(r, 'cost_per_passing_output_usd', opt(num), f), cautions: at(r, 'cautions', list(parseCaution), f),
  };
};
const parseExperiment: P<LabExperiment> = (v, f) => {
  const r = expectRecord(v, f);
  const s = expectRecord(r['scoring'], `${f}.scoring`);
  const l = expectRecord(r['limits'], `${f}.limits`);
  return {
    experiment_id: at(r, 'experiment_id', str, f), name: at(r, 'name', str, f), target: at(r, 'target', parseTarget, f),
    variants: at(r, 'variants', list(parseVariant), f), cases: at(r, 'cases', list(parseCase), f),
    scoring: s['kind'] === 'checks_only' ? { kind: 'checks_only' }
      : s['kind'] === 'blind_judge' ? { kind: 'blind_judge', judge_agent_id: at(s, 'judge_agent_id', str, f) } : bad(f),
    limits: {
      max_runs: at(l, 'max_runs', num, f), max_estimated_tokens: at(l, 'max_estimated_tokens', opt(num), f),
      max_estimated_cost_usd: at(l, 'max_estimated_cost_usd', opt(num), f), run_timeout_secs: at(l, 'run_timeout_secs', opt(num), f),
    },
    created_at_utc_ms: at(r, 'created_at_utc_ms', num, f), rubric: at(r, 'rubric', opt(parseRubric), f),
  };
};
const parseOutcome: P<JudgeOutcome> = (v, f) => {
  const r = expectRecord(v, f);
  switch (r['kind']) {
    case 'winner': return { kind: 'winner', arm: at(r, 'arm', parseArm, f) };
    case 'tie': return { kind: 'tie' };
    case 'no_verdict': return { kind: 'no_verdict', reason: at(r, 'reason', str, f) };
    default: return bad(f);
  }
};
const parseVerdict: P<JudgeVerdict> = (v, f) => {
  const r = expectRecord(v, f);
  const [a, b] = at(r, 'compared', list(parseArm), f);
  if (a === undefined || b === undefined) return bad(`${f}.compared`);
  const scores = at(r, 'scores', opt(list((x, g) => {
    const s = expectRecord(x, g);
    return {
      arm: at(s, 'arm', parseArm, g),
      criteria: at(s, 'criteria', list((y, h) => {
        const c = expectRecord(y, h);
        return { criterion: at(c, 'criterion', str, h), score: at(c, 'score', num, h), out_of: at(c, 'out_of', num, h), reason: at(c, 'reason', str, h) };
      }), g),
    };
  })), f);
  return {
    experiment_id: at(r, 'experiment_id', str, f), case_id: at(r, 'case_id', str, f), compared: [a, b], outcome: at(r, 'outcome', parseOutcome, f),
    judge_agent_id: at(r, 'judge_agent_id', str, f), judge_run_id: at(r, 'judge_run_id', str, f), summary: at(r, 'summary', str, f),
    ...(scores !== null ? { scores } : {}),
  };
};
const parseMark: P<LabMark> = (v, f) => {
  const r = expectRecord(v, f);
  return { cell: at(r, 'cell', parseRef, f), mark: at(r, 'mark', oneOf(['good', 'bad'] as const), f), note: at(r, 'note', opt(str), f), marked_at_utc_ms: at(r, 'marked_at_utc_ms', num, f) };
};
const parseView: P<LabExperimentView> = (v, f) => {
  const r = expectRecord(v, f);
  return {
    experiment: at(r, 'experiment', parseExperiment, f), cells: at(r, 'cells', list(parseCell), f), marks: at(r, 'marks', list(parseMark), f),
    verdicts: at(r, 'verdicts', list(parseVerdict), f), running: at(r, 'running', expectBoolean, f),
  };
};
const parseSummary: P<LabExperimentSummary> = (v, f) => {
  const r = expectRecord(v, f);
  return {
    experiment_id: at(r, 'experiment_id', str, f), name: at(r, 'name', str, f), target: at(r, 'target', parseTarget, f), case_count: at(r, 'case_count', num, f),
    variant_count: at(r, 'variant_count', num, f), created_at_utc_ms: at(r, 'created_at_utc_ms', num, f), running: at(r, 'running', expectBoolean, f),
  };
};
const parsePreflight: P<LabPreflight> = (v, f) => {
  const r = expectRecord(v, f);
  return {
    experiment_id: at(r, 'experiment_id', str, f), baseline_revision: at(r, 'baseline_revision', num, f),
    runs: at(r, 'runs', list((x, g) => { const e = expectRecord(x, g); return { cell: at(e, 'cell', parseRef, g), harness_id: at(e, 'harness_id', str, g), model: at(e, 'model', opt(str), g) }; }), f),
    judge_runs: at(r, 'judge_runs', num, f),
    runs_per_plan: at(r, 'runs_per_plan', list((x, g) => { const e = expectRecord(x, g); return { harness_id: at(e, 'harness_id', str, g), plan_label: at(e, 'plan_label', opt(str), g), runs: at(e, 'runs', num, g) }; }), f),
    estimated_tokens: at(r, 'estimated_tokens', parseUsage, f), estimated_cost_usd: at(r, 'estimated_cost_usd', opt(num), f),
    estimated_from_past_runs: at(r, 'estimated_from_past_runs', opt(num), f), exceeded_limits: at(r, 'exceeded_limits', list(oneOf(LIMITS)), f),
    preflight_hash: at(r, 'preflight_hash', str, f),
  };
};
const TRIGGERS: readonly CoachTrigger[] = ['manual', 'offer_after_session'];
const REVIEW_STATES: readonly LabReviewStatus[] = ['running', 'succeeded', 'failed', 'discarded', 'cancelled'];
const PROPOSAL_STATES: readonly ProposalStatus[] = ['pending', 'accepted', 'accepted_after_edit', 'refused', 'undone'];
const parseSource: P<LabReviewSource> = (v, f) => {
  const r = expectRecord(v, f);
  if (r['kind'] === 'session') return { kind: 'session', session_id: at(r, 'session_id', str, f) };
  return r['kind'] === 'experiment' ? { kind: 'experiment', experiment_id: at(r, 'experiment_id', str, f) } : bad(f);
};
const parseLimit: P<ProposalLimit> = (v, f) => {
  const r = expectRecord(v, f);
  switch (r['kind']) {
    case 'agent_timeout_secs': case 'agent_max_turns': case 'agent_max_consults': return { kind: r['kind'], agent_id: at(r, 'agent_id', str, f) };
    case 'loop_max_iterations': return { kind: 'loop_max_iterations', flow_id: at(r, 'flow_id', str, f), node_id: at(r, 'node_id', str, f) };
    case 'talk_line_max_messages': return { kind: 'talk_line_max_messages', flow_id: at(r, 'flow_id', str, f), talk_line_id: at(r, 'talk_line_id', str, f) };
    default: return bad(f);
  }
};
const parseProposalTarget: P<ProposalTarget> = (v, f) => {
  const r = expectRecord(v, f);
  switch (r['kind']) {
    case 'agent_model': case 'agent_effort': return { kind: r['kind'], agent_id: at(r, 'agent_id', str, f) };
    case 'talk_line': return { kind: 'talk_line', flow_id: at(r, 'flow_id', str, f), talk_line_id: at(r, 'talk_line_id', str, f) };
    case 'limit': return { kind: 'limit', limit: at(r, 'limit', parseLimit, f) };
    default: return parseTarget(v, f);
  }
};
const parseImpactRecord: P<ImpactRecord> = (v, f) => {
  const r = expectRecord(v, f);
  const n = (k: string): number => at(r, k, num, f);
  return { runs: n('runs'), succeeded: n('succeeded'), outputs_refused: n('outputs_refused'), stuck: n('stuck'), fallback_moves: n('fallback_moves') };
};
const parseImpact: P<ProposalImpact> = (v, f) => {
  const r = expectRecord(v, f);
  const around = r['runs_around'] === true ? { runs_around: true } : {};
  return { before: at(r, 'before', parseImpactRecord, f), after: at(r, 'after', parseImpactRecord, f), min_runs_threshold: at(r, 'min_runs_threshold', num, f), ...around };
};
const parseProposal: P<Proposal> = (v, f) => {
  const r = expectRecord(v, f);
  const e = expectRecord(r['evidence'], `${f}.evidence`);
  return {
    proposal_id: at(r, 'proposal_id', str, f), review_id: at(r, 'review_id', str, f), target: at(r, 'target', parseProposalTarget, f),
    before: at(r, 'before', opt(str), f), proposed: at(r, 'proposed', str, f), applied: at(r, 'applied', opt(str), f), diff: at(r, 'diff', str, f),
    reason: at(r, 'reason', str, f),
    evidence: e['kind'] === 'session' ? { kind: 'session', session_id: at(e, 'session_id', str, f), run_ids: at(e, 'run_ids', expectStringArray, f) }
      : e['kind'] === 'experiment' ? { kind: 'experiment', experiment_id: at(e, 'experiment_id', str, f) } : bad(`${f}.evidence`),
    author_agent_id: at(r, 'author_agent_id', str, f), status: at(r, 'status', oneOf(PROPOSAL_STATES), f),
    produced_revision: at(r, 'produced_revision', opt(num), f), undo_revision: at(r, 'undo_revision', opt(num), f), created_at_utc_ms: at(r, 'created_at_utc_ms', num, f),
    accepted_at_utc_ms: at(r, 'accepted_at_utc_ms', opt(num), f), settled_at_utc_ms: at(r, 'settled_at_utc_ms', opt(num), f),
  };
};
const parseReview: P<LabReview> = (v, f) => {
  const r = expectRecord(v, f);
  return {
    review_id: at(r, 'review_id', str, f), source: at(r, 'source', parseSource, f), agent_id: at(r, 'agent_id', str, f), status: at(r, 'status', oneOf(REVIEW_STATES), f),
    run_id: at(r, 'run_id', opt(str), f), proposals: at(r, 'proposals', num, f), detail: at(r, 'detail', opt(str), f),
    requested_at_utc_ms: at(r, 'requested_at_utc_ms', num, f), finished_at_utc_ms: at(r, 'finished_at_utc_ms', opt(num), f),
  };
};
const parseReviewPreflight: P<LabReviewPreflight> = (v, f) => {
  const r = expectRecord(v, f);
  return {
    source: at(r, 'source', parseSource, f), agent_id: at(r, 'agent_id', str, f), harness_id: at(r, 'harness_id', str, f), model: at(r, 'model', opt(str), f),
    plan_label: at(r, 'plan_label', opt(str), f), runs: at(r, 'runs', num, f), estimated_tokens: at(r, 'estimated_tokens', parseUsage, f),
    estimated_cost_usd: at(r, 'estimated_cost_usd', opt(num), f), preflight_hash: at(r, 'preflight_hash', str, f),
    file_access: at(r, 'file_access', opt(str), f),
  };
};
/** `POST /reviews` answers 200 with the preflight or 202 with the review it started; a review has a `review_id`. */
const parseReviewAnswer: P<LabReviewPreflight | LabReview> = (v, f) => (expectRecord(v, f)['review_id'] === undefined ? parseReviewPreflight(v, f) : parseReview(v, f));
const parseLabProposals: P<LabProposalsResponse> = (v, f) => {
  const r = expectRecord(v, f);
  const c = expectRecord(r['coach'], `${f}.coach`);
  return {
    coach: { coach_agent_id: at(c, 'coach_agent_id', opt(str), f), trigger: at(c, 'trigger', oneOf(TRIGGERS), f) },
    reviews: at(r, 'reviews', list(parseReview), f),
    proposals: at(r, 'proposals', list((x, g) => {
      const e = expectRecord(x, g);
      return { proposal: at(e, 'proposal', parseProposal, g), impact: at(e, 'impact', opt(parseImpact), g) };
    }), f),
  };
};
export const parseLabRunEvent: P<LabRunEvent> = (v, f) => {
  const r = expectRecord(v, f);
  switch (r['kind']) {
    case 'cell_changed': return { kind: 'cell_changed', cell: at(r, 'cell', parseCell, f) };
    case 'verdict_recorded': return { kind: 'verdict_recorded', verdict: at(r, 'verdict', parseVerdict, f) };
    case 'paused': return { kind: 'paused', experiment_id: at(r, 'experiment_id', str, f), reason: at(r, 'reason', oneOf(HOLDS), f) };
    case 'finished': return {
      kind: 'finished', experiment_id: at(r, 'experiment_id', str, f), status: parseRunStatus(r['status'], `${f}.status`), stopped: at(r, 'stopped', opt(parseStop), f),
    };
    default: return bad(f);
  }
};

/** `projectId` is read at each call: the lab keeps experiments in the open project's workspace. */
export function createLabApiClient(baseUrl: string, projectId: () => ProjectId | null): LabApiClient {
  const base = normalizeBaseUrl(baseUrl);
  const flows = createFlowApiClient(base);
  const agents = createSpec002ApiClient(base);
  const trials = createTrialsApiClient(base);
  const versions = createVersionsApiClient(base);
  const owner = (t: PromptTarget): { readonly kind: 'agent' | 'flow'; readonly id: string } =>
    t.kind === 'flow_node_task' ? { kind: 'flow', id: t.flow_id } : { kind: 'agent', id: t.agent_id };
  /** The definition's current revision, from its `ETag`. */
  const revisionOf = async (t: PromptTarget): Promise<number | null> => {
    const { kind, id } = owner(t);
    return (await fetchJsonWithEtag(`${base}/api/${kind}s/${encodeURIComponent(id)}`, { method: 'GET' }, () => null)).revision;
  };
  /** A route of the module in the open project; `query` goes after `project_id`. */
  const mod = (path: string, query = ''): string => {
    const project = projectId();
    if (project === null) throw new Error('Open a project to use the Prompt Lab.');
    return `${base}/api/modules/prompt_lab${path}?project_id=${encodeURIComponent(project)}${query}`;
  };
  const url = (id: LabExperimentId | null, tail = ''): string => mod(`/experiments${id === null ? '' : `/${encodeURIComponent(id)}`}${tail}`);
  const proposal = (id: LabProposalId, act: string): string => mod(`/proposals/${encodeURIComponent(id)}/${act}`);
  const send = <T>(method: string, u: string, body: unknown, p: P<T>): Promise<T> =>
    fetchJson(u, { method, headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) }, (raw) => p(raw, 'body'));
  const read = <T>(u: string, p: P<T>): Promise<T> => fetchJson(u, { method: 'GET' }, (raw) => p(raw, 'body'));
  const del = (u: string): Promise<LabExperiment> => fetchJson(u, { method: 'DELETE' }, (raw) => parseExperiment(raw, 'body'));
  const started: P<LabStartResponse> = (v, f) => ({ experiment_id: at(expectRecord(v, f), 'experiment_id', str, f) });
  const listTargets = async (): Promise<readonly LabTargetOption[]> => {
      const project = projectId();
      const [all, summaries] = await Promise.all([agents.listAgents(project ?? undefined), flows.listFlows()]);
      const cli = all.flatMap((a) => (a.runtime.runtime_kind === 'cli_harness' ? [{ a, rt: a.runtime }] : []));
      const out: LabTargetOption[] = cli.flatMap(({ a, rt }) => [
        {
          key: `system:${a.id}`, label: `${a.name} · system prompt`, agentId: a.id, agentName: a.name,
          target: { kind: 'agent_system_prompt', agent_id: a.id }, current: rt.system_prompt,
          ...(isDefaultExperimentReviewer(a) ? { defaultReviewer: true } : {}),
        },
        { key: `main:${a.id}`, label: `${a.name} · task prompt`, agentId: a.id, agentName: a.name, target: { kind: 'agent_main_prompt', agent_id: a.id }, current: rt.main_prompt },
      ]);
      for (const g of await Promise.all(summaries.map((s) => flows.getFlow(s.id)))) {
        for (const n of g.nodes) {
          const node = n.kind.Agent;
          const agent = cli.find((c) => c.a.id === node?.agent_id);
          if (node == null || agent === undefined) continue;
          out.push({
            key: `node:${g.id}:${n.id}`, label: `${g.name} · ${n.label}`, agentId: agent.a.id, agentName: agent.a.name,
            target: { kind: 'flow_node_task', flow_id: g.id, node_id: n.id }, current: node.overrides?.main_prompt ?? agent.rt.main_prompt,
          });
        }
      }
      return out;
  };
  return {
    listTargets,
    listExperiments: async () => read(url(null), list(parseSummary)),
    createExperiment: async (exp) => send('POST', url(null), exp, parseExperiment),
    getExperiment: async (id) => read(url(id), parseView),
    putCase: async (id, c) => send('POST', url(id, '/cases'), c, parseExperiment),
    deleteCase: async (id, caseId) => del(url(id, `/cases/${encodeURIComponent(caseId)}`)),
    putVariant: async (id, v) => send('POST', url(id, '/variants'), v, parseExperiment),
    deleteVariant: async (id, variantId) => del(url(id, `/variants/${encodeURIComponent(variantId)}`)),
    preflight: async (id) => send('POST', url(id, '/preflight'), {}, parsePreflight),
    start: async (id, req) => send('POST', url(id, '/start'), req, started),
    judgePreflight: async (id, judgeAgentId) => send('POST', url(id, '/judge'), { judge_agent_id: judgeAgentId, confirmed_preflight_hash: null }, parsePreflight),
    startJudge: async (id, req) => send('POST', url(id, '/judge'), req, started),
    cancel: async (id) => send('POST', url(id, '/cancel'), {}, (v, f) => ({ cancelled: at(expectRecord(v, f), 'cancelled', expectBoolean, f) })),
    putMark: async (id, mark) => send('PUT', url(id, '/marks'), mark, parseMark),
    putRubric: async (id, rubric) => send('PUT', url(id, '/rubric'), rubric, parseExperiment),
    putLimits: async (id, limits) => send('PUT', url(id, '/limits'), limits, parseExperiment),
    scores: async (id) => read(url(id, '/scores'), list(parseScore)),
    readOutput: async (runId) => {
      const view = await trials.getTrialRun(runId);
      const out = view.run.nodes.find((n) => n.node_id === 'trial_agent')?.outputs['text'];
      return typeof out === 'object' && 'Text' in out ? out.Text : '';
    },
    follow: (id, onEvent, onClose) => {
      const ws = new URL(url(id, '/ws'), globalThis.location?.href);
      ws.protocol = ws.protocol === 'https:' ? 'wss:' : 'ws:';
      const socket = new WebSocket(ws.toString());
      socket.onmessage = (m: MessageEvent<unknown>): void => {
        if (typeof m.data !== 'string') return;
        try { onEvent(parseLabRunEvent(JSON.parse(m.data), 'LabRunEvent')); } catch { /* a message this client cannot read is skipped */ }
      };
      socket.onclose = (): void => { onClose(); };
      return (): void => { socket.onclose = null; socket.close(); };
    },
    promptHistory: async (t) => {
      const { kind, id } = owner(t);
      const qs = new URLSearchParams(t.kind === 'flow_node_task' ? { prompt_target: t.kind, node_id: t.node_id } : { prompt_target: t.kind });
      return read(`${base}/api/${kind}s/${encodeURIComponent(id)}/versions?${qs.toString()}`, list(parsePromptVersion));
    },
    restoreVersion: async (t, revision, ifMatch) => {
      const { kind, id } = owner(t);
      await versions.restoreVersion(kind, id, revision, ifMatch);
    },
    adoptVariant: async (t, experimentId, variantId, shown) => {
      // The revision first, then the text: a write between the two moves the revision past it, so
      // the adopt's If-Match refuses it; a text unlike the one shown is refused here.
      const revision = await revisionOf(t);
      if (revision === null) throw new Error('This prompt has no revision to check against: reload the page.');
      const now = (await listTargets()).find((o) => JSON.stringify(o.target) === JSON.stringify(t));
      if (now === undefined || now.current !== shown) {
        throw Object.assign(new Error('This prompt changed since the page loaded: look at it again before using a variant.'), { status: 409 });
      }
      const u = url(experimentId, `/variants/${encodeURIComponent(variantId)}/adopt`);
      const headers = { 'If-Match': `"${String(revision)}"` };
      return fetchJson(u, { method: 'POST', headers }, (raw) => parseAdopt(raw, 'body'));
    },
    requestReview: async (req) => send('POST', mod('/reviews'), req, parseReviewAnswer),
    listProposals: async (source) => {
      const query = source === undefined ? '' : source.kind === 'session' ? `&session_id=${encodeURIComponent(source.session_id)}`
        : `&experiment_id=${encodeURIComponent(source.experiment_id)}`;
      return read(mod('/proposals', query), parseLabProposals);
    },
    acceptProposal: async (id, req) => send('POST', proposal(id, 'accept'), req, parseProposal),
    refuseProposal: async (id) => send('POST', proposal(id, 'refuse'), {}, parseProposal),
    undoProposal: async (id) => send('POST', proposal(id, 'undo'), {}, parseProposal),
    stopReview: async (runId) => flows.cancelRun(runId),
  };
}
