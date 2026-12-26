import type {
  AgentAttribution,
  AgentDecisionRecord,
  AssetInProject,
  AssetKind,
  AssetMeasures,
  AssetSource,
  AssetWay,
  BoardColumn,
  HarnessOverview,
  FlowRepeat,
  RepeatMode,
  RouteTarget,
  Session,
  SessionCard,
  SessionStatus,
  SessionTurn,
  SummaryAgentUsage,
  SummaryFallback,
  TurnOutputSpec,
  TurnStatus,
  UserQuestion,
} from '@prometheon/contracts';
import { resolveRepeat } from '@prometheon/contracts';
import { getModelsForProvider } from '@prometheon/domain';

const SUMMARY_STRINGS = {
  decidedForYou: 'Decided for you',
  agentDecisions: 'Agent decisions & assumptions',
  orchestrator: 'Orchestrator',
  defaultTaken: 'Default taken',
  defaultModel: 'default model',
  leftToAgent: 'Left to the agent',
} as const;

/** An owner route as a picker shows it: the agent, and the tag that leads there. */
export function ownerLabel(route: RouteTarget): string {
  return route.tag != null ? `${route.agent_name} (${route.tag})` : route.agent_name;
}

const MONTH_SHORT_NAMES: readonly string[] = [
  'Jan',
  'Feb',
  'Mar',
  'Apr',
  'May',
  'Jun',
  'Jul',
  'Aug',
  'Sep',
  'Oct',
  'Nov',
  'Dec',
];

export function formatDurationCompact(ms: number): string {
  if (!Number.isFinite(ms) || ms <= 0) {
    return '0 s';
  }
  if (ms < 1_000) {
    return `${String(Math.round(ms))} ms`;
  }
  const totalSeconds = Math.round(ms / 1_000);
  const minutes = Math.floor(totalSeconds / 60);
  const seconds = totalSeconds % 60;
  if (minutes === 0) {
    return `${String(seconds)} s`;
  }
  return `${String(minutes)} min ${String(seconds)} s`;
}

/**
 * A running time as a clock (`0:40`, `1:03`, `1:02:03`), the one form of the card, the turn row,
 * the node and the inspector: a count that ticks keeps its words and, in `tabular-nums`, its width.
 */
export function formatLiveElapsed(ms: number): string {
  const total = Math.max(0, Math.floor(ms / 1_000));
  const hours = Math.floor(total / 3_600), minutes = Math.floor((total % 3_600) / 60);
  const seconds = String(total % 60).padStart(2, '0');
  return hours > 0 ? `${String(hours)}:${String(minutes).padStart(2, '0')}:${seconds}` : `${String(minutes)}:${seconds}`;
}

const LAST_ACTION_VALUE_CHARS = 60;
const cutValue = (text: string): string => (text.length > LAST_ACTION_VALUE_CHARS ? `${text.slice(0, LAST_ACTION_VALUE_CHARS - 1)}…` : text);

function firstString(value: unknown): string | null {
  if (typeof value === 'string') return value.length > 0 ? value : null;
  if (value === null || typeof value !== 'object') return null;
  for (const inner of Object.values(value)) {
    const found = firstString(inner);
    if (found !== null) return found;
  }
  return null;
}

/**
 * The last action in words, never raw JSON: a tool's name and, when its input is a JSON object,
 * the first string in it, cut (`Read docs/brief.md`); a JSON input without one gives the name alone.
 * A search reads with its pattern first (`Grep "todo" in src`). A line that is not JSON is kept as it is.
 */
export function formatLastAction(action: string): string {
  const space = action.indexOf(' ');
  const name = space < 0 ? action : action.slice(0, space), input = space < 0 ? '' : action.slice(space + 1).trim();
  if (!input.startsWith('{') && !input.startsWith('[')) return action;
  let value: string | null;
  try {
    const parsed: unknown = JSON.parse(input);
    const fields = new Map<string, unknown>(parsed !== null && typeof parsed === 'object' && !Array.isArray(parsed) ? Object.entries(parsed) : []);
    const pattern = fields.get('pattern') ?? fields.get('query'), where = fields.get('path');
    if (typeof pattern === 'string' && pattern.length > 0) return `${name} "${cutValue(pattern)}"${typeof where === 'string' && where.length > 0 ? ` in ${cutValue(where)}` : ''}`;
    value = Array.isArray(parsed) ? null : firstString(parsed);
  } catch {
    // The daemon cuts a long line, so its JSON may end early: the first quoted value is still there.
    value = /^\{\s*"(?:[^"\\]|\\.)*"\s*:\s*"((?:[^"\\]|\\.)+)/.exec(input)?.[1] ?? null;
  }
  return value === null ? name : `${name} ${cutValue(value)}`;
}

export function formatTokensCompact(count: number): string {
  if (!Number.isFinite(count) || count <= 0) {
    return '0';
  }
  if (count >= 1_000_000) {
    const millions = count / 1_000_000;
    return `${millions >= 10 ? millions.toFixed(0) : millions.toFixed(1)}M`;
  }
  if (count >= 1_000) {
    const thousands = count / 1_000;
    return `${thousands >= 100 ? thousands.toFixed(0) : thousands.toFixed(1).replace(/\.0$/, '')}k`;
  }
  return String(Math.round(count));
}

export function formatTokensInteger(count: number): string {
  if (!Number.isFinite(count) || count <= 0) {
    return '0';
  }
  return Math.round(count).toLocaleString('en-US');
}

export function formatUsd(amount: number): string {
  if (!Number.isFinite(amount) || amount <= 0) {
    return '$0.00';
  }
  if (amount > 0 && amount < 0.01) {
    return `$${amount.toFixed(4)}`;
  }
  return `$${amount.toFixed(2)}`;
}

export function formatByteSize(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) {
    return '0 B';
  }
  if (bytes < 1_024) {
    return `${String(Math.round(bytes))} B`;
  }
  if (bytes < 1_024 * 1_024) {
    return `${(bytes / 1_024).toFixed(1)} KB`;
  }
  return `${(bytes / (1_024 * 1_024)).toFixed(1)} MB`;
}

/** How times and dates are written; `system` is resolved by the caller before it gets here. */
export interface DateTimeFormat {
  readonly hourCycle: 'h24' | 'h12';
  readonly dateStyle: 'day_month_year' | 'month_day_year' | 'iso';
}

let dateTimeFormat: DateTimeFormat = { hourCycle: 'h24', dateStyle: 'day_month_year' };

/** Sets the one format every stamp below follows. */
export function setDateTimeFormat(next: DateTimeFormat): void {
  dateTimeFormat = next;
}

interface StampParts {
  readonly year: number;
  readonly month: number;
  readonly day: number;
  readonly hours: number;
  readonly minutes: number;
  readonly seconds: number;
}

// Every time a person reads is in their own time zone: two screens never give two clock times for one moment.
function stampParts(utcMs: number): StampParts {
  const d = new Date(utcMs);
  return { year: d.getFullYear(), month: d.getMonth(), day: d.getDate(), hours: d.getHours(), minutes: d.getMinutes(), seconds: d.getSeconds() };
}

const pad2 = (n: number): string => String(n).padStart(2, '0');

function formatTime(p: StampParts, withSeconds: boolean): string {
  const tail = `${pad2(p.minutes)}${withSeconds ? `:${pad2(p.seconds)}` : ''}`;
  if (dateTimeFormat.hourCycle === 'h24') {
    return `${pad2(p.hours)}:${tail}`;
  }
  const hours12 = p.hours % 12 === 0 ? 12 : p.hours % 12;
  return `${pad2(hours12)}:${tail} ${p.hours >= 12 ? 'PM' : 'AM'}`;
}

function formatDate(p: StampParts): string {
  const month = MONTH_SHORT_NAMES[p.month] ?? 'Jan';
  switch (dateTimeFormat.dateStyle) {
    case 'day_month_year':
      return `${String(p.day)} ${month} ${String(p.year)}`;
    case 'month_day_year':
      return `${month} ${String(p.day)}, ${String(p.year)}`;
    case 'iso':
      return `${String(p.year)}-${pad2(p.month + 1)}-${pad2(p.day)}`;
    default:
      return dateTimeFormat.dateStyle satisfies never;
  }
}

/** A date and time, in local time; `—` when there is none. */
export function formatDateTimeStamp(utcMs: number | null | undefined): string {
  if (utcMs === null || utcMs === undefined || !Number.isFinite(utcMs)) {
    return '—';
  }
  const p = stampParts(utcMs);
  return `${formatDate(p)} at ${formatTime(p, false)}`;
}

/** A clock time, in local time; without seconds for the ticks of a time axis. */
export function formatClockTime(utcMs: number, withSeconds = true): string {
  return formatTime(stampParts(utcMs), withSeconds);
}

export function formatRelativeTime(
  utcMs: number,
  nowMs: number = Date.now(),
): string {
  const diffMs = Math.max(0, nowMs - utcMs);
  const mins = Math.floor(diffMs / 60_000);
  if (mins < 1) {
    return 'just now';
  }
  if (mins < 60) {
    return `${String(mins)}m ago`;
  }
  const hours = Math.floor(mins / 60);
  if (hours < 24) {
    return `${String(hours)}h ago`;
  }
  const days = Math.floor(hours / 24);
  return `${String(days)}d ago`;
}

export function formatTurnOutputExpectation(spec: TurnOutputSpec): string {
  switch (spec.requirement) {
    case 'None':
      return 'No output expected';
    case 'Optional': {
      const kindSuffix =
        spec.expected_kind !== null && spec.expected_kind !== undefined
          ? ` (${spec.expected_kind})`
          : '';
      const desc = spec.description.trim();
      return desc.length > 0
        ? `Optional${kindSuffix} — ${desc}`
        : `Optional${kindSuffix} — depends on what is done`;
    }
    case 'Required': {
      const kindPrefix =
        spec.expected_kind !== null && spec.expected_kind !== undefined
          ? `${spec.expected_kind}: `
          : '';
      const desc = spec.description.trim();
      return desc.length > 0
        ? `${kindPrefix}${desc}`
        : `Required${kindPrefix.length > 0 ? ` (${spec.expected_kind ?? ''})` : ''}`;
    }
    default: {
      const unreachable: never = spec.requirement;
      return unreachable;
    }
  }
}

export function formatTurnStatusLabel(status: TurnStatus): string {
  switch (status) {
    case 'Pending':
      return 'Pending';
    case 'Running':
      return 'Running';
    case 'WaitingForYou':
      return 'Waiting for you';
    case 'Done':
      return 'Done';
    case 'Skipped':
      return 'Skipped';
    case 'Failed':
      return 'Failed';
    default: {
      const unreachable: never = status;
      return unreachable;
    }
  }
}

export function formatSessionStatusDotClass(status: SessionStatus): string {
  switch (status) {
    case 'Completed':
      return 'bg-status-success';
    case 'Running':
      return 'bg-status-running';
    case 'NeedsYou':
    case 'BlockedNeedsYou':
    case 'StoppedAtLimit':
      return 'bg-status-warning';
    case 'Paused':
    case 'Pausing':
    case 'BetweenRounds':
    case 'Stopped':
    case 'Cancelled':
      return 'bg-status-idle';
    case 'Failed':
      return 'bg-status-error';
    default: {
      const unreachable: never = status;
      return unreachable;
    }
  }
}

/** The session ended and does not go on: only then may its unfinished cards be kept or deleted. */
export function isSessionEnded(status: SessionStatus): boolean {
  switch (status) {
    case 'Completed':
    case 'Stopped':
    case 'StoppedAtLimit':
    case 'Cancelled':
    case 'Failed':
      return true;
    case 'Running':
    case 'NeedsYou':
    case 'BlockedNeedsYou':
    case 'Pausing':
    case 'Paused':
    case 'BetweenRounds':
      return false;
    default:
      return status satisfies never;
  }
}

/** How many rounds a repeat runs at most. */
export function repeatRoundCount(mode: RepeatMode): number {
  switch (mode.kind) {
    case 'once':
      return 1;
    case 'rounds':
      return mode.count;
    case 'until_stopped':
      return mode.max_rounds;
    default:
      return mode satisfies never;
  }
}

/** The repeat the session runs (the start's, else its flow's), only when it runs more than one round. */
export function sessionRepeat(session: Session): FlowRepeat | null {
  const snap = session.launch_snapshot;
  const repeat = resolveRepeat(snap?.flow.repeat, snap?.repeat);
  return repeat !== null && repeatRoundCount(repeat.mode) > 1 ? repeat : null;
}

/**
 * Where and why the session stopped: "Stopped: {reason} · Round 3 · {step}"; null when nothing
 * stopped it. The person's and a gate's reasons already say "Stopped". The reason is shown as the
 * daemon sent it (masked and cut there).
 */
export function formatSessionStop(session: Session): string | null {
  const stop = session.stop;
  if (stop == null) return null;
  const { cause } = stop;
  let lead: string;
  switch (cause.cause) {
    case 'rule':
    case 'limit':
      lead = `Stopped: ${stop.reason}`;
      break;
    case 'user':
    case 'gate':
      lead = stop.reason;
      break;
    default:
      lead = cause satisfies never;
  }
  const step = stop.turn_id == null ? undefined : session.turns.find((t) => t.id === stop.turn_id)?.title;
  return [lead, `Round ${String(stop.round)}`, ...(step === undefined ? [] : [step])].join(' · ');
}

/**
 * "First version after N minutes", from the stored first-version date minus the session's
 * start; null until the first version reached a target branch.
 */
export function formatFirstVersionMilestone(session: Session): string | null {
  const at = session.first_version_at_utc_ms;
  if (at === null || at === undefined) return null;
  const minutes = Math.max(1, Math.round((at - session.created_at_utc_ms) / 60_000));
  return `First version after ${String(minutes)} ${minutes === 1 ? 'minute' : 'minutes'}`;
}

/** One plain sentence for each reason the daemon refuses to delete a card (409 codes). */
export function formatCardDeleteRefusal(code: string | undefined, detail: string): string {
  switch (code) {
    case 'card_running':
      return 'The card is still running. Stop it first, then delete it.';
    case 'card_has_commits':
      return 'The card has commits that are not in the session yet.';
    case 'uncommitted_changes_would_be_lost':
      return 'The card has uncommitted changes that would be lost.';
    case 'card_branch_moved':
      return 'The card branch changed since it was read. Reload the session and try again.';
    case 'worktree_missing_but_registered':
      return 'The card folder is gone but Git still lists it. Run "git worktree prune" in the project, then try again.';
    case undefined:
    default:
      return detail.trim().length > 0 ? detail : 'The card could not be deleted.';
  }
}

export function formatBoardColumnLabel(column: BoardColumn): string {
  switch (column) {
    case 'Backlog':
      return 'Backlog';
    case 'InProgress':
      return 'In progress';
    case 'ToTest':
      return 'To test';
    case 'HumanReview':
      return 'Human review';
    case 'Done':
      return 'Done';
    case 'Blocked':
      return 'Blocked';
    default: {
      const unreachable: never = column;
      return unreachable;
    }
  }
}

export function formatAssetKindLabel(kind: AssetKind): string {
  switch (kind) {
    case 'Text':
      return 'Text';
    case 'Code':
      return 'Code';
    case 'Image':
      return 'Image';
    case 'Video':
      return 'Video';
    case 'Model3d':
      return '3D Model';
    case 'Log':
      return 'Log';
    case 'Binary':
      return 'Binary';
    case 'Audio':
      return 'Sound';
    case 'Font':
      return 'Font';
    case 'Scene':
      return 'Scene';
    case 'Data':
      return 'Data';
    default: {
      const unreachable: never = kind;
      return unreachable;
    }
  }
}

/** What the app read from a kept file: "1024 × 512", "0:12", "12 files"; null when nothing is known. */
export function formatAssetMeasures(measures: AssetMeasures | null | undefined): string | null {
  const parts: string[] = [];
  const { width_px: width, height_px: height, duration_ms: ms, file_count: files } = measures ?? {};
  if (typeof width === 'number' && typeof height === 'number') parts.push(`${String(width)} × ${String(height)}`);
  if (typeof ms === 'number' && ms > 0) parts.push(formatLiveElapsed(Math.max(1_000, ms)));
  if (typeof files === 'number') parts.push(files === 1 ? '1 file' : `${String(files)} files`);
  return parts.length > 0 ? parts.join(' · ') : null;
}

/** A way of making a file, in the words the asset detail uses. */
export function formatAssetWay(way: AssetWay): string {
  switch (way) {
    case 'template':
      return 'Template';
    case 'picture':
      return "Its CLI's picture maker";
    case 'by_hand':
      return 'By hand';
    case 'code':
      return 'Code';
    case 'tool':
      return 'A tool from the Library';
    default:
      return way satisfies never;
  }
}

/** How a kept file was made: its way, and what it was made from when that says more. */
export function formatAssetSource(source: AssetSource): { readonly way: string; readonly from: string | null } {
  const way = formatAssetWay(source.from);
  switch (source.from) {
    case 'template':
      return { way, from: source.template_id };
    case 'picture':
      return { way, from: source.prompt };
    case 'by_hand':
    case 'code':
    case 'tool':
      return { way, from: null };
    default: {
      const unreachable: never = source;
      return unreachable;
    }
  }
}

/** Whether the folder still holds what was kept, in words; null when there is nothing to say. */
export function formatAssetInProject(state: AssetInProject): string | null {
  switch (state) {
    case 'changed':
      return 'Changed in the folder since';
    case 'not_there':
      return 'Not in the folder now';
    case 'same':
    case 'not_checked':
      return null;
    default: {
      const unreachable: never = state;
      return unreachable;
    }
  }
}

export interface SessionSummaryExtra {
  readonly questions?: readonly UserQuestion[] | undefined;
  readonly decisions?: readonly AgentDecisionRecord[] | undefined;
  readonly harnesses?: readonly HarnessOverview[] | undefined;
}

export function isDecidedForYouQuestion(question: UserQuestion): boolean {
  return question.answered_by === 'orchestrator' || question.answered_by === 'default_fallback';
}

export function formatQuestionAnswerText(question: UserQuestion): string {
  if (question.answer != null && question.answer.length > 0) {
    return question.answer;
  }
  if (question.answer_mode === 'you_decide') {
    return SUMMARY_STRINGS.leftToAgent;
  }
  return question.default_answer;
}

export function formatAgentAttribution(
  attribution: AgentAttribution,
  harnesses: readonly HarnessOverview[] = [],
): string {
  const modelId = attribution.model_id ?? null;
  const modelLabel =
    modelId !== null && modelId.length > 0
      ? (getModelsForProvider(harnesses, attribution.harness_id).find((m) => m.id === modelId)?.label ?? modelId)
      : SUMMARY_STRINGS.defaultModel;
  return `${attribution.agent_name} · ${attribution.harness_display_name} · ${modelLabel}`;
}

export function formatDecidedByLabel(
  question: UserQuestion,
  harnesses: readonly HarnessOverview[] = [],
): string {
  if (question.answered_by === 'orchestrator') {
    return question.attribution != null
      ? formatAgentAttribution(question.attribution, harnesses)
      : SUMMARY_STRINGS.orchestrator;
  }
  return SUMMARY_STRINGS.defaultTaken;
}

export function buildSessionSummaryMarkdown(
  session: Session,
  extra?: SessionSummaryExtra,
): string {
  const unfinishedCards: readonly SessionCard[] = session.cards.filter(
    (card) => card.column !== 'Done',
  );
  const doneCards: readonly SessionCard[] = session.cards.filter(
    (card) => card.column === 'Done',
  );
  const doneTurns: readonly SessionTurn[] = session.turns.filter(
    (turn) => turn.status === 'Done',
  );
  const decidedQuestions: readonly UserQuestion[] = (extra?.questions ?? []).filter(
    isDecidedForYouQuestion,
  );
  const decisions: readonly AgentDecisionRecord[] = extra?.decisions ?? [];
  const harnesses: readonly HarnessOverview[] = extra?.harnesses ?? [];

  const lines: string[] = [
    `# ${session.title}`,
    '',
    `> Made by the app from what was stored, the same each time. Nothing in it was written by an agent.`,
    '',
    `From ${formatDateTimeStamp(session.created_at_utc_ms)} to ${formatDateTimeStamp(session.updated_at_utc_ms)}`,
    '',
  ];

  if (unfinishedCards.length > 0) {
    lines.push('## What unfinished cards left', '');
    for (const card of unfinishedCards) {
      lines.push(`- **${card.code}** ${card.title} (${card.column})`);
    }
    lines.push('');
  }

  lines.push('## What was asked', '', session.brief, '');

  lines.push('## What was built or returned', '');
  for (const card of doneCards) {
    lines.push(`- ${card.code} ${card.title} · Done`);
  }
  for (const turn of doneTurns) {
    if (turn.outputs.length > 0) {
      for (const output of turn.outputs) {
        lines.push(`- ${turn.title}: ${output.label} — ${output.summary}`);
      }
    } else {
      lines.push(`- ${turn.title}: Completed (no output required)`);
    }
  }
  if (doneCards.length === 0 && doneTurns.length === 0) {
    lines.push('- Nothing completed yet.');
  }

  if (decidedQuestions.length > 0) {
    lines.push('', `## ${SUMMARY_STRINGS.decidedForYou}`, '');
    for (const question of decidedQuestions) {
      const answer = formatQuestionAnswerText(question);
      const attribution = formatDecidedByLabel(question, harnesses);
      const reason = question.answer_reason?.trim() ?? '';
      const tail = reason.length > 0 ? ` — ${reason}` : '';
      lines.push(`- **${question.prompt_text}** → ${answer} (${attribution})${tail}`);
    }
  }

  if (decisions.length > 0) {
    lines.push('', `## ${SUMMARY_STRINGS.agentDecisions}`, '');
    for (const decision of decisions) {
      const rationale = decision.rationale?.trim() ?? '';
      lines.push(rationale.length > 0 ? `- ${decision.summary} — ${rationale}` : `- ${decision.summary}`);
    }
  }

  return lines.join('\n');
}

export function buildSessionSummaryText(
  session: Session,
  extra?: SessionSummaryExtra,
): string {
  const doneCards = session.cards.filter((card) => card.column === 'Done');
  const doneTurns = session.turns.filter((turn) => turn.status === 'Done');
  const decidedQuestions = (extra?.questions ?? []).filter(isDecidedForYouQuestion);
  const decisions = extra?.decisions ?? [];
  const harnesses = extra?.harnesses ?? [];

  const lines: string[] = [
    session.title,
    `Project: ${session.project_name}`,
    `Window: ${formatDateTimeStamp(session.created_at_utc_ms)} -> ${formatDateTimeStamp(session.updated_at_utc_ms)}`,
    '',
    'What was asked:',
    session.brief,
    '',
    'What was built or returned:',
    ...doneCards.map((card) => `* ${card.code} ${card.title} (Done)`),
    ...doneTurns.map((turn) =>
      turn.outputs.length > 0
        ? `* ${turn.title}: ${turn.outputs.map((o) => o.label).join(', ')}`
        : `* ${turn.title}: Completed (no output required)`,
    ),
  ];

  if (decidedQuestions.length > 0) {
    lines.push('', `${SUMMARY_STRINGS.decidedForYou}:`);
    for (const question of decidedQuestions) {
      const answer = formatQuestionAnswerText(question);
      const attribution = formatDecidedByLabel(question, harnesses);
      const reason = question.answer_reason?.trim() ?? '';
      const tail = reason.length > 0 ? ` — ${reason}` : '';
      lines.push(`* ${question.prompt_text} -> ${answer} (${attribution})${tail}`);
    }
  }

  if (decisions.length > 0) {
    lines.push('', `${SUMMARY_STRINGS.agentDecisions}:`);
    for (const decision of decisions) {
      const rationale = decision.rationale?.trim() ?? '';
      lines.push(rationale.length > 0 ? `* ${decision.summary} — ${rationale}` : `* ${decision.summary}`);
    }
  }

  return lines.join('\n');
}

/** "Dev: meant claude · m1, ran codex · m2 (rate limit)". */
export function formatSummaryFallback(f: SummaryFallback): string {
  return `${f.agent_name}: meant ${f.meant_harness_id} · ${f.meant_model}, ran ${f.harness_id} · ${f.model} (${f.reason.replaceAll('_', ' ')})`;
}

/** "Dev: 3 runs, 1.2k tokens, 4m 2s", plus the cost when the CLI reported one. */
export function formatSummaryAgentUsage(a: SummaryAgentUsage): string {
  const runs = `${String(a.runs)} ${a.runs === 1 ? 'run' : 'runs'}`;
  const cost = a.reported_cost_usd != null ? `, ${formatUsd(a.reported_cost_usd)}` : '';
  return `${a.agent_name}: ${runs}, ${formatTokensCompact(a.tokens)} tokens, ${formatDurationCompact(a.duration_ms)}${cost}`;
}
