import type {
  FailureInfo,
  FailureKind,
  Session,
  SessionTurn,
  TurnAgentExecution,
} from './bindings';

// The error catalog: what each kind of failure (`flow_contracts::FailureKind`) means for the
// person, as message keys of the UI's catalog (`failure.<kind>.*` in `en.ts`): a short label, a
// title, why it usually happens and what to do next. Pure; the screens translate the keys and
// keep the raw words of `FailureInfo` (`summary`, `detail`, `log_tail`) behind "Details".

/** Every kind, in the order of `flow_contracts::FailureKind`. */
export const FAILURE_KINDS: readonly FailureKind[] = [
  'cli_exit',
  'cli_not_found',
  'cli_auth',
  'rate_limit',
  'provider_unavailable',
  'timeout',
  'cancelled',
  'integration_refused',
  'merge_conflict',
  'git_error',
  'output_missing',
  'output_invalid',
  'tool_error',
  'internal',
];

/** The message keys of one kind. `next` is the sentence used when no detail fills `nextWith`. */
export interface FailureCatalogEntry {
  readonly short: `failure.${FailureKind}.short`;
  readonly title: `failure.${FailureKind}.title`;
  /** The kind's own; a CLI that stopped on a refused permission says that instead. */
  readonly why: `failure.${FailureKind}.why` | 'failure.cli_exit.permissionWhy';
  readonly next: `failure.${FailureKind}.next`;
}

/** Kinds whose next step names a detail the failure carries, with the key that names it. */
export type FailureNextWith =
  | { readonly key: 'failure.cli_not_found.nextWith' | 'failure.tool_error.nextWith'; readonly params: { readonly program: string } }
  | { readonly key: 'failure.rate_limit.nextWith'; readonly params: { readonly time: number } }
  | {
      readonly key:
        | 'failure.integration_refused.nextWith'
        | 'failure.merge_conflict.nextWith'
        | 'failure.git_error.nextWith';
      readonly params: { readonly branch: string };
    }
  | { readonly key: 'failure.cli_exit.permissionWith'; readonly params: { readonly tool: string } };

/** What a screen shows of one failure. */
export interface FailureDescription {
  readonly kind: FailureKind;
  readonly keys: FailureCatalogEntry;
  /** The next step naming the failure's own detail, when it has one. */
  readonly nextWith: FailureNextWith | null;
  /** The problem in its own words, when they add to the title (never the app's stock line). */
  readonly said: string | null;
  /** Whether "Details" has anything to show. */
  readonly hasDetails: boolean;
  /** Running it again as it is may succeed. */
  readonly retryable: boolean;
  /** The run and node whose log tells more. */
  readonly log: { readonly runId: string; readonly nodeId: string } | null;
}

/** The app's own summaries for a failure nobody described (`failure_rules::fallback_summary`). */
const STOCK_SUMMARIES: ReadonlySet<string> = new Set([
  "The step's run did not succeed.",
  "The step's run did not succeed",
  "The CLI's plan limit is used up for now.",
  'The work was stopped.',
]);

/** The message keys of `kind`. */
export function failureCatalogEntry(kind: FailureKind): FailureCatalogEntry {
  return {
    short: `failure.${kind}.short`,
    title: `failure.${kind}.title`,
    why: `failure.${kind}.why`,
    next: `failure.${kind}.next`,
  };
}

function nextWith(info: FailureInfo): FailureNextWith | null {
  const hint = info.hint?.trim() ?? '';
  switch (info.kind) {
    case 'cli_not_found':
      return hint === '' ? null : { key: 'failure.cli_not_found.nextWith', params: { program: hint } };
    // The app's own tool bridge, named by where the app looks for it.
    case 'tool_error':
      return hint === '' ? null : { key: 'failure.tool_error.nextWith', params: { program: hint } };
    case 'rate_limit':
      return info.reset_at_utc_ms === undefined || info.reset_at_utc_ms === null
        ? null
        : { key: 'failure.rate_limit.nextWith', params: { time: info.reset_at_utc_ms } };
    case 'integration_refused':
    case 'merge_conflict':
    case 'git_error':
      return hint === '' ? null : { key: `failure.${info.kind}.nextWith`, params: { branch: hint } };
    case 'cli_exit':
    case 'cli_auth':
    case 'provider_unavailable':
    case 'timeout':
    case 'cancelled':
    case 'output_missing':
    case 'output_invalid':
    case 'internal':
      return null;
    default:
      return info.kind satisfies never;
  }
}

/** How a CLI names the tool it was refused: "it was not allowed to use read_file, and …" (the
 * app's own line for a run in the background), or "the \"read_file\" permission" (the CLI's). */
const REFUSED_PERMISSION: readonly RegExp[] = [
  /not allowed to use (.+?)(?:,? and |;|\.(?:\s|$)|\n|$)/i,
  /the ["“'`]([^"”'`\n]{1,80})["”'`] permission/i,
];
const TOOL_NAME_MAX_CHARS = 80;

/** The tool (or tools) a CLI stopped on because a run in the background could not ask to allow
 * it, from the failure's own words; `null` when it names none. Pure. */
export function refusedPermission(info: FailureInfo): string | null {
  const said = [info.summary, info.detail ?? '', ...(info.log_tail ?? [])];
  for (const pattern of REFUSED_PERMISSION) {
    for (const text of said) {
      const tool = pattern.exec(text)?.[1]?.trim().replace(/^["“'`]|["”'`]$/g, '') ?? '';
      if (tool !== '' && tool.length <= TOOL_NAME_MAX_CHARS) return tool;
    }
  }
  return null;
}

/** What a screen shows of `info`. */
export function describeFailure(info: FailureInfo): FailureDescription {
  const summary = info.summary.trim();
  const said = summary === '' || STOCK_SUMMARIES.has(summary) ? null : summary;
  const runId = info.run_id ?? null;
  const nodeId = info.node_id ?? null;
  const log = runId !== null && nodeId !== null ? { runId, nodeId } : null;
  const entry = failureCatalogEntry(info.kind);
  // Retrying as it is meets the same refusal: the next step names the permission to allow.
  const refused = info.kind === 'cli_exit' ? refusedPermission(info) : null;
  return {
    kind: info.kind,
    keys: refused === null ? entry : { ...entry, why: 'failure.cli_exit.permissionWhy' },
    nextWith: refused === null ? nextWith(info) : { key: 'failure.cli_exit.permissionWith', params: { tool: refused } },
    said,
    hasDetails:
      (info.detail ?? '') !== '' ||
      (info.log_tail?.length ?? 0) > 0 ||
      (info.exit_code ?? null) !== null ||
      said !== null,
    retryable: info.retryable,
    log,
  };
}

/** The raw words of `info` as one text to copy: summary, detail, exit status and log tail. */
export function failureDetailsText(info: FailureInfo): string {
  const parts: string[] = [`kind: ${info.kind}`, info.summary];
  const detail = info.detail ?? null;
  if (detail !== null && detail !== info.summary) parts.push(detail);
  const exitCode = info.exit_code ?? null;
  if (exitCode !== null) parts.push(`exit status: ${String(exitCode)}`);
  const named: readonly (readonly [string, string | null])[] = [
    ['agent', info.agent_name ?? null],
    ['run', info.run_id ?? null],
    ['node', info.node_id ?? null],
  ];
  for (const [label, value] of named) {
    if (value !== null) parts.push(`${label}: ${value}`);
  }
  const tail = info.log_tail ?? [];
  if (tail.length > 0) parts.push('', ...tail);
  return parts.join('\n');
}

/** How one agent of a failed step reads. */
export type AgentFailureState =
  /** Its own run failed: it carries the failure. */
  | 'failed'
  /** It never ran: an earlier problem stopped the step first. */
  | 'not_run'
  /** It ran; the step failed after it, for another reason. */
  | 'ran'
  /** Its step did not fail, or it is not marked failed. */
  | 'none';

/** How `agent` of `turn` reads when the turn failed (`none` otherwise). The engine puts an agent
 * of a failed step that never started back to `Pending`; an older session marked it failed, and
 * then one with no failure of its own that spent nothing never ran either. One that spent
 * something ran, and the step failed after it. */
export function agentFailureState(turn: SessionTurn, agent: TurnAgentExecution): AgentFailureState {
  if ((agent.failure ?? null) !== null && agent.status === 'Failed') return 'failed';
  if (turn.status === 'Failed' && agent.status === 'Pending') return 'not_run';
  if (turn.status !== 'Failed' || agent.status !== 'Failed') return 'none';
  const spent = agent.tokens.input_tokens + agent.tokens.output_tokens + agent.cached_tokens;
  return spent === 0 ? 'not_run' : 'ran';
}

/** The session's first failed turn in step order, with why it failed. */
export function sessionFailure(
  session: Pick<Session, 'turns'>,
): { readonly turn: SessionTurn; readonly failure: FailureInfo } | null {
  const failed = session.turns
    .filter((t) => t.status === 'Failed')
    .toSorted((a, b) => a.round - b.round || a.order_index - b.order_index);
  for (const turn of failed) {
    const failure = turn.failure ?? null;
    if (failure !== null) return { turn, failure };
  }
  return null;
}
