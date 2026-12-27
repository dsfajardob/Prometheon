import type {
  InvocationInsideResponse, InvocationSubAgentUsage, LiveWorkerState, ProcessKind, RunProcessRecord, SubAgentTokenAccounting,
  SubRunDetailResponse, SubRunLive, SubRunMode, SubRunRecord, SubRunState, SubRunTokens,
} from '@prometheon/contracts';

// The inside of a run (FTR-INSIDE): the sub-agents and the watched processes of one invocation, as
// the views read them. A word a newer daemon added reads as `null` ("not known"). A token count that
// was not reported stays `null`: nothing here turns it into 0 or adds it to the run's own figure.

/** A sub-agent as read. `state` or `mode` `null`: a word a newer daemon added, not known here. */
export type SubRunRead = Omit<SubRunRecord, 'state' | 'mode'> & { state: SubRunState | null; mode: SubRunMode | null };
/** A watched process as read. `kind` `null`: not known here (an unknown `ended_by` word reads as `null` too). */
export type RunProcessRead = Omit<RunProcessRecord, 'kind'> & { kind: ProcessKind | null };
/** How the run's usage stands to its sub-agents, as read. `accounting` `null`: not known, said as "sub-agents not reported". */
export type SubAgentUsageRead = Omit<InvocationSubAgentUsage, 'accounting'> & { accounting: SubAgentTokenAccounting | null };
/** The inside of one invocation (`GET /api/invocations/{id}/inside`), as read. */
export type InvocationInsideRead = Omit<InvocationInsideResponse, 'sub_runs' | 'usage' | 'processes'> & {
  sub_runs?: SubRunRead[];
  usage?: SubAgentUsageRead | null;
  processes?: RunProcessRead[];
};
/** One sub-agent in full (`GET /api/sub-runs/{id}`), as read. */
export type SubRunDetailRead = Omit<SubRunDetailResponse, 'sub_run'> & { sub_run: SubRunRead };

/** The inside of a watched invocation: being read, read (and kept current by the session's events), or not readable. */
export type InsideReadState =
  | { readonly status: 'loading' }
  | { readonly status: 'ready'; readonly inside: InvocationInsideRead }
  | { readonly status: 'failed'; readonly message: string };

/** What one session event changes: a sub-agent as it stands now, or a process left running. */
export type InsideChange = { readonly subRun: SubRunRead } | { readonly process: RunProcessRead };

/** The words of each stored state; also the states this client knows. */
export const SUB_RUN_STATE_WORDS: Readonly<Record<SubRunState, string>> = {
  starting: 'Starting', working: 'Working', done: 'Done', failed: 'Failed', stopped_with_run: 'Stopped with its run',
  end_not_reported: 'End not reported',
};
/** "Waited for": its starter waited for it; "Ran beside": it ran beside its starter. */
export const SUB_RUN_MODE_WORDS: Readonly<Record<SubRunMode, string>> = { sync: 'Waited for', background: 'Ran beside' };
export const PROCESS_KIND_WORDS: Readonly<Record<ProcessKind, string>> = {
  cli: 'the CLI itself', tool_server: 'tool server', shell: 'shell', git: 'git', tests: 'tests', package_manager: 'package manager',
  build: 'build', server: 'server', program: 'program',
};
/** The words beside the run's own tokens, by how they stand to its sub-agents. */
export const SUB_AGENT_TOKEN_WORDS: Readonly<Record<SubAgentTokenAccounting, string>> = {
  included_in_parent: 'of which sub-agents', added_separately: 'with its sub-agents', not_reported: 'sub-agents not reported',
};

/** Mirror of `SubRunState::is_active`: started and not ended. */
export function isActiveSubRunState(state: SubRunState): boolean {
  return state === 'starting' || state === 'working';
}

export function subRunStateLabel(state: SubRunState | null): string | null {
  return state === null ? null : SUB_RUN_STATE_WORDS[state];
}

export function subRunModeLabel(mode: SubRunMode | null): string | null {
  return mode === null ? null : SUB_RUN_MODE_WORDS[mode];
}

export function processKindLabel(kind: ProcessKind | null): string | null {
  return kind === null ? null : PROCESS_KIND_WORDS[kind];
}

/** "Left running" for a process alive when its run ended; `null` otherwise. */
export function processLeftRunningLabel(process: RunProcessRead): string | null {
  return process.left_running ? 'Left running' : null;
}

/** "12 more not listed" under the processes; `null` when every one is listed. */
export function moreProcessesLabel(more: number): string | null {
  return more > 0 ? `${String(more)} more not listed` : null;
}

/** "started 3 sub-agents"; `null` when it started none. */
export function startedSubAgentsLabel(count: number): string | null {
  return count > 0 ? `started ${String(count)} ${count === 1 ? 'sub-agent' : 'sub-agents'}` : null;
}

/** The name to show: its name, else its kind as the CLI names it, else "Sub-agent". */
export function subRunTitle(subRun: SubRunRead): string {
  return subRun.name ?? subRun.kind ?? 'Sub-agent';
}

/** "Started by <name>": the sub-agent above it, or the run's own agent at the top; `null`: its starter is not in the list. */
export function subRunStartedBy(subRuns: readonly SubRunRead[], subRun: SubRunRead, agentName: string): string | null {
  const parentId = subRun.parent_sub_run_id ?? null;
  if (parentId === null) return `Started by ${agentName}`;
  const parent = subRuns.find((r) => r.id === parentId);
  return parent === undefined ? null : `Started by ${subRunTitle(parent)}`;
}

/** What a sub-agent at work does, from the live picture: "thinking", "calling <tool>", or `null` (just "Working"). */
export function subRunDoingLabel(state: LiveWorkerState): string | null {
  switch (state.kind) {
    case 'thinking': return 'thinking';
    case 'tool_call': return `calling ${state.tool_name}`;
    case 'starting': case 'writing': case 'waiting_answer': case 'waiting_plan': case 'checking_output': case 'stuck': return null;
    default: return state satisfies never;
  }
}

/** What a sub-agent at work does, from the live picture; the screen says it in its language. */
export type SubRunDoing = { readonly kind: 'thinking' } | { readonly kind: 'calling'; readonly tool: string };

export interface SubRunStatus {
  /** Its state; `null`: not known, nothing is shown. */
  readonly state: SubRunState | null;
  /** While at work: thinking, or calling a tool. */
  readonly doing: SubRunDoing | null;
}

/** Where a sub-agent stands: its stored state, or while it is at work the live picture laid over it. */
export function subRunStatus(subRun: SubRunRead, live: SubRunLive | null): SubRunStatus {
  if (live === null || (subRun.state !== null && !isActiveSubRunState(subRun.state))) return { state: subRun.state, doing: null };
  if (live.state.kind === 'starting') return { state: 'starting', doing: null };
  const doing: SubRunDoing | null = live.state.kind === 'thinking' ? { kind: 'thinking' } : live.state.kind === 'tool_call' ? { kind: 'calling', tool: live.state.tool_name } : null;
  return { state: 'working', doing };
}

/** What is said with the list: why it is empty, and the sub-agents started while they were turned off. */
export type InsideNotice = { readonly code: 'not_recorded' } | { readonly code: 'cli_silent' } | { readonly code: 'started_while_off'; readonly count: number };

export function insideNotices(inside: InvocationInsideRead): readonly InsideNotice[] {
  if (!inside.recorded) return [{ code: 'not_recorded' }];
  const count = inside.usage?.sub_agents ?? inside.sub_runs?.length ?? 0;
  const notes: InsideNotice[] = [];
  if (!inside.cli_reports_sub_agents && count === 0) notes.push({ code: 'cli_silent' });
  if (inside.started_while_off) notes.push({ code: 'started_while_off', count });
  return notes;
}

/** Mirror of `SubRunTokens::total`: input plus output where either was given, else the CLI's one figure; `null`: not reported. */
export function subRunTokensTotal(tokens: SubRunTokens | null | undefined): number | null {
  if (tokens === null || tokens === undefined) return null;
  const input = tokens.input_tokens ?? null, output = tokens.output_tokens ?? null;
  if (input === null) return output ?? tokens.total_tokens ?? null;
  return output === null ? input : input + output;
}

export interface SubAgentTokensPart {
  /** "of which sub-agents", "with its sub-agents" or "sub-agents not reported". */
  readonly label: string;
  /** The sub-agents' tokens, a part of the run's own figure; `null`: not reported, said in words. */
  readonly tokens: number | null;
}

/** The sub-agents' share of a run's tokens, by how the run counts them; `null`: no sub-agent was seen, or not recorded. */
export function subAgentTokensPart(usage: SubAgentUsageRead | null | undefined): SubAgentTokensPart | null {
  if (usage === null || usage === undefined || usage.sub_agents === 0) return null;
  switch (usage.accounting) {
    case 'included_in_parent':
    case 'added_separately':
      return { label: SUB_AGENT_TOKEN_WORDS[usage.accounting], tokens: subRunTokensTotal(usage.tokens) };
    case 'not_reported':
    case null:
      return { label: SUB_AGENT_TOKEN_WORDS.not_reported, tokens: null };
    default:
      return usage.accounting satisfies never;
  }
}

export interface RunTokensWithSubAgents {
  /** The run's own figure: the one any session or run total sums, never with the part added. */
  readonly total: number | null;
  readonly subAgents: SubAgentTokensPart | null;
}

/** A run's tokens as a screen shows them: its own figure, and its sub-agents' part beside it (counted once). */
export function runTokensWithSubAgents(runTokens: number | null, usage: SubAgentUsageRead | null | undefined): RunTokensWithSubAgents {
  return { total: runTokens, subAgents: subAgentTokensPart(usage) };
}

/** Levels a tree is nested to unless a view asks for fewer; deeper sub-agents are counted on the last level. */
export const SUB_RUN_TREE_MAX_DEPTH: number = 8;

export interface SubRunTreeNode {
  readonly subRun: SubRunRead;
  /** The live picture of it while it is at work; `null`: not at work, or not in the picture. */
  readonly live: SubRunLive | null;
  /** Its starter is not in the list: it is shown at the top, never dropped. */
  readonly parentMissing: boolean;
  readonly children: readonly SubRunTreeNode[];
  /** Sub-agents below it past the depth bound: counted, not nested. */
  readonly hiddenBelow: number;
}

/**
 * The flat list (parents first, as the daemon gives it) as a tree, with the live window laid over
 * the sub-agents at work. A sub-agent whose starter is missing, or that sits in a loop of starters,
 * goes to the top. At most `maxDepth` levels are nested.
 */
export function buildSubRunTree(
  subRuns: readonly SubRunRead[],
  working: readonly SubRunLive[] = [],
  maxDepth: number = SUB_RUN_TREE_MAX_DEPTH,
): readonly SubRunTreeNode[] {
  const ids = new Set(subRuns.map((r) => r.id));
  const liveById = new Map(working.map((w) => [w.sub_run_id, w]));
  const childrenOf = new Map<string, SubRunRead[]>();
  const tops: SubRunRead[] = [];
  for (const r of subRuns) {
    const parent = r.parent_sub_run_id ?? null;
    if (parent === null || parent === r.id || !ids.has(parent)) tops.push(r);
    else childrenOf.set(parent, [...(childrenOf.get(parent) ?? []), r]);
  }
  const seen = new Set<string>();
  const below = (r: SubRunRead): readonly SubRunRead[] => (childrenOf.get(r.id) ?? []).filter((c) => !seen.has(c.id));
  const countBelow = (list: readonly SubRunRead[]): number =>
    list.reduce((sum, c) => { seen.add(c.id); return sum + 1 + countBelow(below(c)); }, 0);
  const build = (r: SubRunRead, level: number, parentMissing: boolean): SubRunTreeNode => {
    seen.add(r.id);
    const kids = below(r);
    const live = r.state === null || isActiveSubRunState(r.state) ? liveById.get(r.id) ?? null : null;
    if (level >= maxDepth) return { subRun: r, live, parentMissing, children: [], hiddenBelow: countBelow(kids) };
    return { subRun: r, live, parentMissing, children: kids.map((c) => build(c, level + 1, false)), hiddenBelow: 0 };
  };
  const tree = tops.map((r) => build(r, 1, (r.parent_sub_run_id ?? null) !== null));
  for (const r of subRuns) if (!seen.has(r.id)) tree.push(build(r, 1, true));
  return tree;
}

/**
 * One event's change laid over the inside read: a sub-agent or a process is added or replaced
 * (a process is one by pid and first sight). An ended sub-agent keeps its end: an older picture of
 * it, as an event that came while a read was out can be, changes nothing.
 */
export function applyInsideChange(inside: InvocationInsideRead, change: InsideChange): InvocationInsideRead {
  if ('subRun' in change) {
    const next = change.subRun, list = inside.sub_runs ?? [];
    const at = list.findIndex((r) => r.id === next.id), prev = list[at];
    if (prev === undefined) return { ...inside, sub_runs: [...list, next] };
    const reopened = prev.state !== null && !isActiveSubRunState(prev.state) && next.state !== null && isActiveSubRunState(next.state);
    return reopened ? inside : { ...inside, sub_runs: list.map((r, i) => (i === at ? next : r)) };
  }
  const next = change.process, list = inside.processes ?? [];
  const at = list.findIndex((p) => p.pid === next.pid && p.first_seen_utc_ms === next.first_seen_utc_ms);
  return { ...inside, processes: at < 0 ? [...list, next] : list.map((p, i) => (i === at ? next : p)) };
}
