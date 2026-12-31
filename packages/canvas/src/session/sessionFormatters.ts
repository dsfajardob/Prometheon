import type {
  AgentAttribution,
  AgentDecisionRecord,
  AssetCatalogRecord,
  AssetInProject,
  AssetKind,
  AssetMeasures,
  CardKind,
  AssetSource,
  AssetWay,
  BoardColumn,
  BreakReason,
  HarnessOverview,
  FlowRepeat,
  LiveWorkerState,
  RepeatMode,
  RouteTarget,
  Session,
  SessionCard,
  SessionStatus,
  SessionTurn,
  ProcessKind,
  SubAgentTokenAccounting,
  SubRunMode,
  SubRunState,
  SummaryAgentUsage,
  SummaryFallback,
  TurnOutputSpec,
  TurnStatus,
  UserQuestion,
} from '@prometheon/contracts';
import { resolveRepeat } from '@prometheon/contracts';
import { getModelsForProvider, sessionStandParts } from '@prometheon/domain';
import type { DeliveryNotice, InsideNotice, RefusalText, SubRunDoing, SubRunRead, SubRunStarter, SubRunStatus } from '@prometheon/domain';
import { subRunName } from '@prometheon/domain';
import { formatDate as formatLocaleDate, formatNumber, getLocale, translate } from '@prometheon/ui';
import type { BadgeTone, MessageKey, MessageParams } from '@prometheon/ui';

/** A message in the language in force; for text built outside a component. */
const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

/** An owner route as a picker shows it: the agent, and the tag that leads there. */
export function ownerLabel(route: RouteTarget): string {
  return route.tag != null ? `${route.agent_name} (${route.tag})` : route.agent_name;
}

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
    const millions = count / 1_000_000, digits = millions >= 10 ? 0 : 1;
    return `${formatNumber(millions, getLocale(), { minimumFractionDigits: digits, maximumFractionDigits: digits })}M`;
  }
  if (count >= 1_000) {
    const thousands = count / 1_000;
    return `${formatNumber(thousands, getLocale(), { maximumFractionDigits: thousands >= 100 ? 0 : 1 })}k`;
  }
  return String(Math.round(count));
}

export function formatTokensInteger(count: number): string {
  if (!Number.isFinite(count) || count <= 0) {
    return '0';
  }
  return formatNumber(Math.round(count), getLocale());
}

export function formatUsd(amount: number): string {
  const digits = Number.isFinite(amount) && amount > 0 && amount < 0.01 ? 4 : 2;
  const value = Number.isFinite(amount) && amount > 0 ? amount : 0;
  return formatNumber(value, getLocale(), { style: 'currency', currency: 'USD', minimumFractionDigits: digits, maximumFractionDigits: digits });
}

export function formatByteSize(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) {
    return '0 B';
  }
  if (bytes < 1_024) {
    return `${String(Math.round(bytes))} B`;
  }
  const oneDigit = { minimumFractionDigits: 1, maximumFractionDigits: 1 };
  if (bytes < 1_024 * 1_024) {
    return `${formatNumber(bytes / 1_024, getLocale(), oneDigit)} KB`;
  }
  return `${formatNumber(bytes / (1_024 * 1_024), getLocale(), oneDigit)} MB`;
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

// Every time a person reads is in their own time zone, with the month and the day half in their language.
function formatTime(utcMs: number, withSeconds: boolean): string {
  const options: Intl.DateTimeFormatOptions = { hour: '2-digit', minute: '2-digit', ...(withSeconds ? { second: '2-digit' } : {}), hourCycle: dateTimeFormat.hourCycle === 'h24' ? 'h23' : 'h12' };
  return new Intl.DateTimeFormat(getLocale(), options).format(utcMs).replace(/[\u00a0\u202f]/gu, ' ');
}

/** A date and time, in local time; `—` when there is none. */
export function formatDateTimeStamp(utcMs: number | null | undefined): string {
  if (utcMs === null || utcMs === undefined || !Number.isFinite(utcMs)) {
    return '—';
  }
  return tr('session.stamp', { date: formatLocaleDate(utcMs, getLocale(), { dateStyle: dateTimeFormat.dateStyle }), time: formatTime(utcMs, false) });
}

/** A clock time, in local time; without seconds for the ticks of a time axis. */
export function formatClockTime(utcMs: number, withSeconds = true): string {
  return formatTime(utcMs, withSeconds);
}

/** One labelled tick of a time axis. */
export interface TimeAxisTick {
  readonly atMs: number;
  readonly label: string;
}

const SECOND_MS = 1_000;
const MINUTE_MS = 60 * SECOND_MS;
const HOUR_MS = 60 * MINUTE_MS;
const DAY_MS = 24 * HOUR_MS;
/** The spacings a time axis may use, smallest first. */
const AXIS_STEPS_MS: readonly number[] = [
  SECOND_MS, 2 * SECOND_MS, 5 * SECOND_MS, 10 * SECOND_MS, 15 * SECOND_MS, 30 * SECOND_MS,
  MINUTE_MS, 2 * MINUTE_MS, 5 * MINUTE_MS, 10 * MINUTE_MS, 15 * MINUTE_MS, 30 * MINUTE_MS,
  HOUR_MS, 2 * HOUR_MS, 3 * HOUR_MS, 6 * HOUR_MS, 12 * HOUR_MS, DAY_MS, 2 * DAY_MS, 7 * DAY_MS,
];

/**
 * The ticks of a time axis from `startMs` to `endMs`: at round local times (every 5 s, every
 * 10 min, every 6 h…), at most `maxTicks`, and no two with the same label. Seconds show only
 * when the ticks are under a minute apart, the day only when they fall on more than one day.
 */
export function timeAxisTicks(startMs: number, endMs: number, maxTicks = 7): readonly TimeAxisTick[] {
  if (!Number.isFinite(startMs) || !Number.isFinite(endMs) || endMs <= startMs || maxTicks < 1) return [];
  const range = endMs - startMs;
  const step = AXIS_STEPS_MS.find((s) => Math.floor(range / s) + 1 <= maxTicks)
    ?? Math.ceil(range / Math.max(1, maxTicks - 1) / DAY_MS) * DAY_MS;
  // Round in local time: `getTimezoneOffset` is how far local time is behind UTC.
  const offsetMs = new Date(startMs).getTimezoneOffset() * MINUTE_MS;
  const ticks: number[] = [];
  for (let at = Math.ceil((startMs - offsetMs) / step) * step + offsetMs; at <= endMs; at += step) ticks.push(at);
  const dates = ticks.map((at) => new Date(at));
  const years = new Set(dates.map((d) => d.getFullYear())).size;
  const days = new Set(dates.map((d) => d.toDateString())).size;
  const pad = (n: number): string => String(n).padStart(2, '0');
  const dayLabel = (d: Date): string => {
    if (years > 1) return formatLocaleDate(d.getTime(), getLocale(), { dateStyle: dateTimeFormat.dateStyle });
    if (dateTimeFormat.dateStyle === 'iso') return `${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
    const month = new Intl.DateTimeFormat(getLocale(), { month: 'short' }).format(d).replace(/\.$/u, '');
    return dateTimeFormat.dateStyle === 'day_month_year' ? `${String(d.getDate())} ${month}` : `${month} ${String(d.getDate())}`;
  };
  return dates.map((d) => {
    const atMs = d.getTime();
    if (step >= DAY_MS) return { atMs, label: dayLabel(d) };
    const time = formatTime(atMs, step < MINUTE_MS);
    return { atMs, label: days > 1 ? `${dayLabel(d)} ${time}` : time };
  });
}

export function formatTurnOutputExpectation(spec: TurnOutputSpec): string {
  switch (spec.requirement) {
    case 'None':
      return tr('session.output.none');
    case 'Optional': {
      const kindSuffix =
        spec.expected_kind !== null && spec.expected_kind !== undefined
          ? ` (${spec.expected_kind})`
          : '';
      const desc = spec.description.trim();
      return desc.length > 0
        ? tr('session.output.optional', { kind: kindSuffix, description: desc })
        : tr('session.output.optionalOpen', { kind: kindSuffix });
    }
    case 'Required': {
      const kindPrefix =
        spec.expected_kind !== null && spec.expected_kind !== undefined
          ? `${spec.expected_kind}: `
          : '';
      const desc = spec.description.trim();
      return desc.length > 0
        ? `${kindPrefix}${desc}`
        : tr('session.output.required', { kind: kindPrefix.length > 0 ? ` (${spec.expected_kind ?? ''})` : '' });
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
      return tr('status.pending');
    case 'Running':
      return tr('status.running');
    case 'WaitingForYou':
      return tr('session.waitingForYou');
    case 'Done':
      return tr('session.done');
    case 'Skipped':
      return tr('status.skipped');
    case 'Failed':
      return tr('status.failed');
    default: {
      const unreachable: never = status;
      return unreachable;
    }
  }
}

const SESSION_STATUS_KEYS: Readonly<Record<SessionStatus, MessageKey>> = {
  BetweenRounds: 'workspacePages.sessionStatus.BetweenRounds', BlockedNeedsYou: 'workspacePages.sessionStatus.BlockedNeedsYou', Cancelled: 'status.cancelled',
  Completed: 'workspacePages.sessionStatus.Completed', Failed: 'status.failed', NeedsYou: 'workspacePages.sessionStatus.NeedsYou', Paused: 'workspacePages.sessionStatus.Paused',
  Pausing: 'workspacePages.sessionStatus.Pausing', Running: 'status.running', Stopped: 'workspacePages.sessionStatus.Stopped', StoppedAtLimit: 'workspacePages.sessionStatus.StoppedAtLimit',
};

/** A session's status in words, in the language in force. */
export function formatSessionStatusLabel(status: SessionStatus): string {
  return tr(SESSION_STATUS_KEYS[status]);
}

/** What an agent at work does now, in the language in force ("Thinking", "Using Bash", …). */
export function formatLiveStateLabel(state: LiveWorkerState): string {
  return state.kind === 'tool_call' ? tr('live.state.tool_call', { tool: state.tool_name }) : tr(`live.state.${state.kind}`);
}

/**
 * Whether a running agent's own state says nothing more than its helpers' work would (#44): it
 * starts, thinks or calls a tool, or it said nothing yet. Stuck, waiting and writing say more.
 */
export function isQuietLiveState(state: LiveWorkerState | null): boolean {
  return state === null || state.kind === 'starting' || state.kind === 'thinking' || state.kind === 'tool_call';
}

/**
 * A running agent's state in words, the one rule of the Graph row and the Inspect drawer: while its
 * sub-agents work and its own state is quiet, "Working with 2 helpers"; else its state, `null` unknown.
 */
export function formatLiveStateWords(state: LiveWorkerState | null, helpersRunning: number): string | null {
  if (helpersRunning > 0 && isQuietLiveState(state)) return tr(helpersRunning === 1 ? 'subagents.workingWith.one' : 'subagents.workingWith.other', { n: helpersRunning });
  return state === null ? null : formatLiveStateLabel(state);
}

/** Maps a session status to its semantic badge tone. */
export function getSessionStatusTone(status: SessionStatus): BadgeTone {
  switch (status) {
    case 'Completed':
      return 'success';
    case 'NeedsYou':
    case 'BlockedNeedsYou':
      return 'warning';
    case 'Failed':
      return 'danger';
    case 'Running':
      return 'info';
    case 'Paused':
    case 'Pausing':
    case 'BetweenRounds':
    case 'Stopped':
    case 'Cancelled':
      return 'neutral';
    case 'StoppedAtLimit':
      return 'warning';
    default:
      return status satisfies never;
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
      lead = tr('session.stoppedBecause', { reason: stop.reason });
      break;
    case 'user':
    case 'gate':
      lead = stop.reason;
      break;
    default:
      lead = cause satisfies never;
  }
  const step = stop.turn_id == null ? undefined : session.turns.find((t) => t.id === stop.turn_id)?.title;
  return [lead, tr('session.round', { round: stop.round }), ...(step === undefined ? [] : [step])].join(' · ');
}

/** Where a session stands ("Round 2 · 3 of 5 cards done"), in the language in force. */
export function formatSessionStand(session: Session): string {
  return sessionStandParts(session).map((p) =>
    // The status in words, never the engine's value ("Needs you", not "NeedsYou").
    p.code === 'status' ? formatSessionStatusLabel(session.status)
      : p.code === 'completedTurns' ? tr(p.params['count'] === 1 ? 'session.stand.completedTurns.one' : 'session.stand.completedTurns.other', p.params)
        : tr(`session.stand.${p.code}`, p.params),
  ).join(' · ');
}

/** Why a loop stopped, in words; a CLI's own quota message is shown as it wrote it. */
export function formatBreakReasonText(reason: BreakReason): string {
  if (typeof reason === 'string') return tr(`session.break.${reason}`);
  if ('DataConditionMet' in reason) return tr('session.break.dataCondition', { n: reason.DataConditionMet.predicate_index });
  const status = reason.QuotaTriggered.status;
  if (status === 'Healthy') return tr('session.break.quotaHealthy');
  return 'Warning' in status ? tr('session.break.quotaWarning', { message: status.Warning.message }) : tr('session.break.quotaExhausted', { provider: status.Exhausted.provider });
}

/**
 * "First version after N minutes", from the stored first-version date minus the session's
 * start; null until the first version reached a target branch.
 */
export function formatFirstVersionMilestone(session: Session): string | null {
  const at = session.first_version_at_utc_ms;
  if (at === null || at === undefined) return null;
  const minutes = Math.max(1, Math.round((at - session.created_at_utc_ms) / 60_000));
  return tr(minutes === 1 ? 'session.firstVersion.one' : 'session.firstVersion.other', { count: minutes });
}

/** One plain sentence for each reason the daemon refuses to delete a card (409 codes). */
export function formatCardDeleteRefusal(code: string | undefined, detail: string): string {
  switch (code) {
    case 'card_running':
      return tr('session.cardDelete.running');
    case 'card_has_commits':
      return tr('session.cardDelete.commits');
    case 'uncommitted_changes_would_be_lost':
      return tr('session.cardDelete.uncommitted');
    case 'card_branch_moved':
      return tr('session.cardDelete.branchMoved');
    case 'worktree_missing_but_registered':
      return tr('session.cardDelete.worktreeMissing');
    case undefined:
    default:
      return detail.trim().length > 0 ? detail : tr('session.cardDelete.failed');
  }
}

export function formatBoardColumnLabel(column: BoardColumn): string {
  switch (column) {
    case 'Backlog':
      return tr('board.column.backlog');
    case 'InProgress':
      return tr('board.column.inProgress');
    case 'ToTest':
      return tr('board.column.toTest');
    case 'HumanReview':
      return tr('board.column.humanReview');
    case 'Done':
      return tr('session.done');
    case 'Blocked':
      return tr('board.column.blocked');
    default: {
      const unreachable: never = column;
      return unreachable;
    }
  }
}

const ASSET_KIND_KEYS: Readonly<Record<AssetKind, MessageKey>> = {
  Text: 'assets.kind.text', Code: 'assets.kind.code', Image: 'assets.kind.image', Video: 'assets.kind.video', Model3d: 'assets.kind.model3d', Log: 'assets.kind.log',
  Binary: 'assets.kind.binary', Audio: 'assets.kind.audio', Font: 'assets.kind.font', Scene: 'assets.kind.scene', Data: 'assets.kind.data',
};

export function formatAssetKindLabel(kind: AssetKind): string {
  return tr(ASSET_KIND_KEYS[kind]);
}

/**
 * What a kept file is, in one plain word: its kind, or for a file the app cannot read (Binary)
 * the type its name says ("Aseprite file", "PSD file"; "File" without an extension).
 */
export function formatAssetTypeWord(kind: AssetKind, filename: string): string {
  if (kind !== 'Binary') return formatAssetKindLabel(kind);
  const dot = filename.lastIndexOf('.');
  const ext = dot > 0 ? filename.slice(dot + 1) : '';
  if (ext.length === 0 || !/^[a-z0-9]+$/i.test(ext)) return tr('assets.kind.file');
  const type = ext.length <= 4 ? ext.toUpperCase() : `${ext.charAt(0).toUpperCase()}${ext.slice(1).toLowerCase()}`;
  return tr('assets.kind.fileOfType', { type });
}

/** A kept file's path cut for a one-line title: its first folder, the folders between and its name. */
export function assetPathParts(path: string): { readonly head: string; readonly middle: string; readonly name: string } {
  const parts = path.split(/[\\/]/).filter((p) => p.length > 0);
  const name = parts.pop() ?? path;
  return { head: parts[0] ?? '', middle: parts.slice(1).join('/'), name };
}

/** Small pictures (pixel art, icons) are drawn with hard pixels; larger ones are smoothed. */
export function isSmallPicture(measures: AssetMeasures | null | undefined): boolean {
  const { width_px: width, height_px: height } = measures ?? {};
  return typeof width === 'number' && typeof height === 'number' && width > 0 && height > 0 && Math.max(width, height) <= 256;
}

/** What the app read from a kept file: "1024 × 512", "0:12", "12 files"; null when nothing is known. */
export function formatAssetMeasures(measures: AssetMeasures | null | undefined): string | null {
  const parts: string[] = [];
  const { width_px: width, height_px: height, duration_ms: ms, file_count: files } = measures ?? {};
  if (typeof width === 'number' && typeof height === 'number') parts.push(`${String(width)} × ${String(height)}`);
  if (typeof ms === 'number' && ms > 0) parts.push(formatLiveElapsed(Math.max(1_000, ms)));
  if (typeof files === 'number') parts.push(tr(files === 1 ? 'assets.files.one' : 'assets.files.other', { n: files }));
  return parts.length > 0 ? parts.join(' · ') : null;
}

/** A way of making a file, in the words the asset detail uses. */
export function formatAssetWay(way: AssetWay): string {
  switch (way) {
    case 'template':
      return tr('newSession.template');
    case 'picture':
      return tr('assets.way.picture');
    case 'by_hand':
      return tr('assets.way.byHand');
    case 'code':
      return tr('assets.kind.code');
    case 'tool':
      return tr('assets.way.tool');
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
      return tr('assets.changedSince');
    case 'not_there':
      return tr('assets.notInFolder');
    case 'same':
    case 'not_checked':
      return null;
    default: {
      const unreachable: never = state;
      return unreachable;
    }
  }
}

/** A sub-agent's state in words; `null` when it is not known. */
export function formatSubRunState(state: SubRunState | null): string | null {
  return state === null ? null : tr(`insideRun.state.${state}`);
}

export function formatSubRunMode(mode: SubRunMode | null): string | null {
  return mode === null ? null : tr(`insideRun.mode.${mode}`);
}

/** Where a sub-agent stands, in words: its state, and while at work what it does. */
export function formatSubRunStatus(status: SubRunStatus): { readonly state: string | null; readonly doing: string | null } {
  return { state: formatSubRunState(status.state), doing: formatSubRunDoing(status.doing) };
}

/** "thinking" or "calling <tool>"; `null`: nothing more than "Working". */
export function formatSubRunDoing(doing: SubRunDoing | null): string | null {
  return doing === null ? null : doing.kind === 'thinking' ? tr('insideRun.thinking') : tr('insideRun.calling', { tool: doing.tool });
}

/** Its name, else its kind as the CLI names it, else "Sub-agent". */
export function formatSubRunTitle(subRun: SubRunRead): string {
  return subRunName(subRun) ?? tr('insideRun.untitled');
}

/** "Started by <name>": the run's agent or the sub-agent above it; `null`: its starter is not in the list. */
export function formatSubRunStartedBy(starter: SubRunStarter | null, agentName: string): string | null {
  if (starter === null) return null;
  return tr('insideRun.startedBy', { name: starter.kind === 'agent' ? agentName : formatSubRunTitle(starter.subRun) });
}

/** "started 3 sub-agents"; `null` when it started none. */
export function formatStartedSubAgents(count: number): string | null {
  return count > 0 ? tr(count === 1 ? 'insideRun.startedSub.one' : 'insideRun.startedSub.other', { n: count }) : null;
}

/** A watched process's kind in words; `null` when it is not known. */
export function formatProcessKind(kind: ProcessKind | null): string | null {
  return kind === null ? null : tr(`insideRun.process.${kind}`);
}

/** "Left running" for a process alive when its run ended; `null` otherwise. */
export function formatLeftRunning(leftRunning: boolean): string | null {
  return leftRunning ? tr('insideRun.leftRunning') : null;
}

/** "12 more not listed" under the processes; `null` when every one is listed. */
export function formatMoreProcesses(more: number): string | null {
  return more > 0 ? tr('insideRun.moreProcesses', { n: more }) : null;
}

/** The words beside the run's own tokens, by how they stand to its sub-agents. */
export function formatSubAgentTokens(accounting: SubAgentTokenAccounting): string {
  return tr(`insideRun.tokens.${accounting}`);
}

export function formatInsideNotice(notice: InsideNotice): string {
  return notice.code === 'started_while_off' ? tr('insideRun.startedWhileOff', { n: notice.count }) : tr(notice.code === 'not_recorded' ? 'insideRun.notRecorded' : 'insideRun.cliSilent');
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
    return tr('summary.leftToAgent');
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
      : tr('summary.defaultModel');
  return `${attribution.agent_name} · ${attribution.harness_display_name} · ${modelLabel}`;
}

export function formatDecidedByLabel(
  question: UserQuestion,
  harnesses: readonly HarnessOverview[] = [],
): string {
  if (question.answered_by === 'orchestrator') {
    return question.attribution != null
      ? formatAgentAttribution(question.attribution, harnesses)
      : tr('glossary.orchestrator.label');
  }
  return tr('summary.defaultTaken');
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
    `> ${tr('summary.madeByApp')}`,
    '',
    tr('summary.fromTo', { from: formatDateTimeStamp(session.created_at_utc_ms), to: formatDateTimeStamp(session.updated_at_utc_ms) }),
    '',
  ];

  if (unfinishedCards.length > 0) {
    lines.push(`## ${tr('summary.unfinishedCards')}`, '');
    for (const card of unfinishedCards) {
      lines.push(`- **${card.code}** ${card.title} (${formatBoardColumnLabel(card.column)})`);
    }
    lines.push('');
  }

  lines.push(`## ${tr('summary.whatWasAsked')}`, '', session.brief, '');

  lines.push(`## ${tr('summary.whatWasBuilt')}`, '');
  for (const card of doneCards) {
    lines.push(`- ${card.code} ${card.title} · ${tr('session.done')}`);
  }
  for (const turn of doneTurns) {
    if (turn.outputs.length > 0) {
      for (const output of turn.outputs) {
        lines.push(`- ${turn.title}: ${output.label} — ${output.summary}`);
      }
    } else {
      lines.push(`- ${turn.title}: ${tr('summary.completedNoOutput')}`);
    }
  }
  if (doneCards.length === 0 && doneTurns.length === 0) {
    lines.push(`- ${tr('summary.nothingCompleted')}`);
  }

  if (decidedQuestions.length > 0) {
    lines.push('', `## ${tr('summary.decidedForYou')}`, '');
    for (const question of decidedQuestions) {
      const answer = formatQuestionAnswerText(question);
      const attribution = formatDecidedByLabel(question, harnesses);
      const reason = question.answer_reason?.trim() ?? '';
      const tail = reason.length > 0 ? ` — ${reason}` : '';
      lines.push(`- **${question.prompt_text}** → ${answer} (${attribution})${tail}`);
    }
  }

  if (decisions.length > 0) {
    lines.push('', `## ${tr('summary.agentDecisions')}`, '');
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
    tr('summary.project', { name: session.project_name }),
    tr('summary.fromTo', { from: formatDateTimeStamp(session.created_at_utc_ms), to: formatDateTimeStamp(session.updated_at_utc_ms) }),
    '',
    `${tr('summary.whatWasAsked')}:`,
    session.brief,
    '',
    `${tr('summary.whatWasBuilt')}:`,
    ...doneCards.map((card) => `* ${card.code} ${card.title} (${tr('session.done')})`),
    ...doneTurns.map((turn) =>
      turn.outputs.length > 0
        ? `* ${turn.title}: ${turn.outputs.map((o) => o.label).join(', ')}`
        : `* ${turn.title}: ${tr('summary.completedNoOutput')}`,
    ),
  ];

  if (decidedQuestions.length > 0) {
    lines.push('', `${tr('summary.decidedForYou')}:`);
    for (const question of decidedQuestions) {
      const answer = formatQuestionAnswerText(question);
      const attribution = formatDecidedByLabel(question, harnesses);
      const reason = question.answer_reason?.trim() ?? '';
      const tail = reason.length > 0 ? ` — ${reason}` : '';
      lines.push(`* ${question.prompt_text} -> ${answer} (${attribution})${tail}`);
    }
  }

  if (decisions.length > 0) {
    lines.push('', `${tr('summary.agentDecisions')}:`);
    for (const decision of decisions) {
      const rationale = decision.rationale?.trim() ?? '';
      lines.push(rationale.length > 0 ? `* ${decision.summary} — ${rationale}` : `* ${decision.summary}`);
    }
  }

  return lines.join('\n');
}

/** "Dev: meant claude · m1, ran codex · m2 (rate limit)". */
export function formatSummaryFallback(f: SummaryFallback): string {
  return tr('summary.fallback', { agent: f.agent_name, meantHarness: f.meant_harness_id, meantModel: f.meant_model, harness: f.harness_id, model: f.model, reason: f.reason.replaceAll('_', ' ') });
}

/** "Dev: 3 runs, 1.2k tokens, 4m 2s", plus the cost when the CLI reported one. */
/** The word for a card kind other than work; work cards and absent kinds show nothing. */
export function formatCardKindLabel(kind: CardKind | null | undefined): string | null {
  return kind === null || kind === undefined || kind === 'work' ? null : tr(`cardKind.${kind}`);
}

/** What a delivery action did, in words; a refusal's reasons stay the daemon's own. */
export function formatDeliveryNotice(notice: DeliveryNotice): string {
  switch (notice.kind) {
    case 'none_deliverable': return tr('delivery.noneDeliverable');
    case 'delivered': return [
      notice.delivered > 0 ? tr(notice.delivered === 1 ? 'delivery.delivered.one' : 'delivery.delivered.other', { n: notice.delivered }) : '',
      notice.conflicts > 0 ? tr(notice.conflicts === 1 ? 'delivery.conflicted.one' : 'delivery.conflicted.other', { n: notice.conflicts }) : '',
      ...notice.reasons,
    ].filter((p) => p.length > 0).join(' ');
    case 'target_merged': return tr(notice.redelivering ? 'delivery.targetMergedAgain' : 'delivery.targetMerged');
    case 'target_conflict': return tr(notice.files === 1 ? 'delivery.targetConflict.one' : 'delivery.targetConflict.other', { n: notice.files });
    case 'target_had_nothing': return tr('delivery.targetNothing');
    default: return notice satisfies never;
  }
}

/** A refused take-back or Back to Backlog: the known refusal in words, else the daemon's message. */
export function formatRefusal(refusal: RefusalText): string {
  return refusal.code === null ? refusal.said : tr(`refusal.${refusal.code}`);
}

export function formatSummaryAgentUsage(a: SummaryAgentUsage): string {
  const runs = tr(a.runs === 1 ? 'summary.runs.one' : 'summary.runs.other', { count: a.runs });
  const cost = a.reported_cost_usd != null ? `, ${formatUsd(a.reported_cost_usd)}` : '';
  return tr('summary.agentUsage', { agent: a.agent_name, runs, tokens: formatTokensCompact(a.tokens), duration: formatDurationCompact(a.duration_ms), cost });
}

/** Kind, size, measures and, when there are earlier ones, the version: one line in `tabular-nums`. */
export function assetFacts(record: AssetCatalogRecord): string {
  const parts = [
    formatAssetTypeWord(record.file.kind, record.file.filename),
    formatByteSize(record.file.size_bytes),
    formatAssetMeasures(record.measures),
    record.version > 1 ? tr('assetDetail.version', { n: record.version }) : null,
  ];
  return parts.filter((piece): piece is string => piece !== null).join(' · ');
}
