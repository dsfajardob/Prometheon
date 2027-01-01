import { Fragment, useContext, useEffect, useMemo, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  ActivityLevel,
  AdapterErrorClass,
  FlowAgentBindingDef,
  InsideChangedEvent,
  RunOverrideAudit,
  Session,
  SessionEvent,
  SessionId,
  SessionTimelineResponse,
  SessionViewProps,
  SubRunState,
  TimelineMark,
  TimelineSpanKind,
  TurnAgentExecution,
} from '@prometheon/contracts';
import {
  COORDINATOR_NODE_ID, buildSubRunTree, insideNotices, isActiveSubRunState, selectSessionQuestions, subRunStatus, useQuestionStore, useRunTelemetryStore, useSessionStore,
} from '@prometheon/domain';
import type { InsideReadState, SubRunTreeNode } from '@prometheon/domain';
import { Badge, Button, Icon, getLocale, part, translate, useI18n } from '@prometheon/ui';
import type { BadgeTone, MessageKey, MessageParams } from '@prometheon/ui';
import {
  formatClockTime,
  formatDateTimeStamp,
  formatDurationCompact,
  formatInsideNotice,
  formatSubRunMode,
  formatSubRunStatus,
  formatSubRunTitle,
  timeAxisTicks,
} from './sessionFormatters';
import { OverrideBadges } from './OverrideBadges';
import { SessionInvocationContext } from './sessionInvocationContext';
import { newestFirst, timelineTone, tonePresentation } from './timelineTone';
import type { TimelineTone } from './timelineTone';
import { ToneGlyph } from './ToneGlyph';
import { limitWords } from './cardTimelineModel';
import { useKeepReadingPlace } from './useKeepReadingPlace';
import { FlowStepLanes } from './NestedFlowSteps';

export { OverrideBadges } from './OverrideBadges';
import { PersonAnswers, personAnswered } from './PersonAnswers';

/** One bar of the timeline, from the server's lanes or, before they are read, the stored spans. */
interface DisplaySpan {
  readonly id: string;
  readonly agent_name: string;
  readonly kind: TimelineSpanKind;
  readonly label: string;
  readonly start_utc_ms: number;
  readonly end_utc_ms: number;
  readonly turn_id?: string | null | undefined;
  readonly card_code?: string | null | undefined;
  readonly invocation_id?: string | null | undefined;
  readonly override_audit?: RunOverrideAudit | null | undefined;
  /** How a finished run went (the server's lanes only). */
  readonly succeeded?: boolean | null | undefined;
  readonly error_class?: AdapterErrorClass | null | undefined;
}

/** A bar's tone: a run that failed is red and one that was stopped yellow, else by its kind. */
const spanToneOf = (span: DisplaySpan): TimelineTone => timelineTone({ kind: 'span', span: span.kind, succeeded: span.succeeded, errorClass: span.error_class });

/** Waiting for a person is hatched: no agent works while it lasts. */
const GATE_HATCH = 'bg-[image:repeating-linear-gradient(135deg,var(--border-strong)_0_2px,transparent_2px_6px)]';
/** The height of one lane row, the arrows' unit. */
const LANE_ROW_PX = 41;

/** What a mark says: a limit in words when the daemon named what held the CLI back. */
function markWords(mark: TimelineMark): string {
  return mark.kind === 'Limit' ? limitWords(mark.label) ?? mark.label : mark.label;
}

function markClass(mark: TimelineMark): string {
  // A delivery that did not land is orange, a limit yellow (`timelineTone`); the rest keep their colour.
  const toned = tonePresentation(timelineTone({ kind: 'mark', mark })).mark;
  if (toned !== null) return toned;
  switch (mark.kind) {
    case 'Delivery': return 'bg-status-success';
    case 'Limit': return 'bg-status-warning';
    case 'Round':
    case 'Asset': return 'bg-border-strong';
    default: return mark.kind satisfies never;
  }
}

const ZOOM_LEVELS: readonly number[] = [0.5, 1, 2, 4];
const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

/** A lane as people read it: the session's orchestrator works under an engine id, not a flow node. */
const laneName = (name: string): string => (name === COORDINATOR_NODE_ID ? tr('glossary.orchestrator.label') : name);

/** The bars to draw: the server's lanes when read (stored overrides kept), else the session's spans. */
function displaySpans(session: Session, server: SessionTimelineResponse | null): readonly DisplaySpan[] {
  if (server === null) return session.timeline.map((s) => (s.agent_name === COORDINATOR_NODE_ID ? { ...s, agent_name: laneName(s.agent_name) } : s));
  const stored = new Map(session.timeline.map((s) => [`${s.agent_name}|${s.kind}|${String(s.start_utc_ms)}`, s]));
  return server.lanes.flatMap((lane) => lane.spans.map((span, i) => ({
    ...span,
    id: `${lane.name}:${String(i)}`,
    agent_name: laneName(lane.name),
    override_audit: stored.get(`${lane.name}|${span.kind}|${String(span.start_utc_ms)}`)?.override_audit ?? null,
  })));
}

export interface TimelineActivityEntry {
  readonly id: string;
  readonly text: string;
  readonly timestamp_utc_ms: number;
  readonly turnTitle: string | null;
  readonly isProcessCleanup: boolean;
  /** A picture asked for or handed in, or a node's kept files: a quiet row. */
  readonly isAsset?: boolean | undefined;
  /** How the line reads, as its writer said; absent: read from its words. */
  readonly level?: ActivityLevel | null | undefined;
}

export function formatOrphanProcessTerminatedActivity(
  event: Extract<SessionEvent, { readonly type: 'orphan_process_terminated' }>,
): string {
  const proc =
    event.pgid !== null && event.pgid !== undefined
      ? `${event.executable} (pid ${String(event.pid)}, pgid ${String(event.pgid)})`
      : `${event.executable} (pid ${String(event.pid)})`;
  return `Process cleanup: terminated leftover ${proc} — ${event.reason}`;
}

/** The session's activity, newest first (the order of every timeline list). */
export function collectTimelineActivityEntries(session: Session, marks: readonly TimelineMark[] = []): readonly TimelineActivityEntry[] {
  const entries: TimelineActivityEntry[] = [];
  marks.forEach((mark, i) => {
    if (mark.kind !== 'Asset') return;
    entries.push({ id: `asset_${String(i)}`, text: mark.label, timestamp_utc_ms: mark.at_utc_ms, turnTitle: null, isProcessCleanup: false, isAsset: true });
  });
  for (const turn of session.turns) {
    for (const item of turn.activity) {
      entries.push({
        id: item.id,
        text: item.text,
        timestamp_utc_ms: item.timestamp_utc_ms,
        turnTitle: turn.title,
        level: item.level,
        isProcessCleanup:
          item.id.startsWith('act_orphan_') || item.text.startsWith('Process cleanup:'),
      });
    }
  }
  entries.sort((a, b) => b.timestamp_utc_ms - a.timestamp_utc_ms || b.id.localeCompare(a.id));
  return entries;
}

const LEGEND_KINDS: readonly TimelineSpanKind[] = [
  'Work', 'QuestionAnswer', 'Retry', 'FallbackModel', 'Stuck', 'CodeNode', 'GateWait', 'InstructionUpdated', 'QueueWait',
];
/** The shortest stretch of time the axis shows, so a session that just started still has one. */
const AXIS_MIN_SPAN_MS = 10_000;
/** The narrowest a bar is drawn, so a run of a few hundred milliseconds stays in sight. */
const SPAN_MIN_WIDTH_PX = 6;
/** The share of the lane a bar needs before its tone glyph fits in it. */
const GLYPH_MIN_WIDTH_PCT = 2.5;

/**
 * The names a turn's agent may have as a lane: the daemon names a lane after its flow node's
 * label, and after the agent only when the node has none.
 */
function laneNamesOf(exec: TurnAgentExecution, stepId: string | null, flowAgents: readonly FlowAgentBindingDef[]): readonly string[] {
  const labels = exec.agent_id == null ? [] : flowAgents
    .filter((a) => a.agent_id === exec.agent_id && (stepId === null || a.turn_id == null || a.turn_id === stepId))
    .map((a) => a.label.trim())
    .filter((label) => label !== '');
  return [...labels, exec.agent_name];
}

function AutoApprovedBadge(props: { readonly testId: string }): ReactElement {
  return (
    <Badge tone="warning" variant="outline" testId={props.testId} title={tr('timeline.yoloApproved')} className="gap-1">
      <Icon name="zap" className="size-2.5" aria-hidden="true" />
      {tr('board.autoApproved')}
    </Badge>
  );
}

function getSpanPresentation(kind: TimelineSpanKind): {
  readonly label: string;
  readonly tone: BadgeTone;
  readonly swatchClass: string;
  readonly barClass: string;
} {
  switch (kind) {
    case 'Work':
      return { label: tr('usage.col.work'), tone: 'success', swatchClass: 'bg-status-success/80', barClass: 'bg-status-success/75 hover:bg-status-success/90' };
    case 'QuestionAnswer':
      return { label: tr('timeline.kind.answer'), tone: 'info', swatchClass: 'bg-status-running/75', barClass: 'bg-status-running/70 hover:bg-status-running/90' };
    case 'Retry':
      return { label: tr('timeline.kind.retry'), tone: 'warning', swatchClass: 'bg-status-warning/75', barClass: 'bg-status-warning/70 hover:bg-status-warning/90' };
    case 'FallbackModel':
      // An alert, as a new try is: yellow, drawn hollow so the two stay apart on a lane.
      return { label: tr('timeline.kind.fallback'), tone: 'warning', swatchClass: 'bg-status-warning/30 ring-1 ring-inset ring-status-warning', barClass: 'bg-status-warning/30 ring-1 ring-inset ring-status-warning hover:bg-status-warning/50' };
    case 'Stuck':
      return { label: tr('timeline.kind.stuck'), tone: 'danger', swatchClass: 'bg-status-error/80', barClass: 'bg-status-error/75 hover:bg-status-error/95' };
    case 'CodeNode':
      return { label: tr('timeline.kind.codeNode'), tone: 'neutral', swatchClass: 'bg-status-idle/75', barClass: 'bg-status-idle/75 hover:bg-status-idle/90' };
    case 'GateWait':
      return { label: tr('timeline.kind.gateWait'), tone: 'neutral', swatchClass: `bg-muted ${GATE_HATCH}`, barClass: `bg-muted ${GATE_HATCH} ring-1 ring-inset ring-border-strong hover:bg-accent` };
    case 'InstructionUpdated':
      return { label: tr('timeline.kind.instruction'), tone: 'accent', swatchClass: 'bg-status-accent/80', barClass: 'bg-status-accent/80 hover:bg-status-accent' };
    case 'QueueWait':
      // A hollow bar: waiting for a place is not working time.
      return { label: tr('timeline.kind.queue'), tone: 'neutral', swatchClass: 'bg-status-idle/20 ring-1 ring-inset ring-status-idle', barClass: 'bg-status-idle/15 ring-1 ring-inset ring-status-idle hover:bg-status-idle/30' };
    default:
      return kind satisfies never;
  }
}

/** The least time between two reads of the timeline while the session keeps changing. */
const TIMELINE_REREAD_GAP_MS = 1_000;

/**
 * The server's timeline of a session, read again whenever `version` changes. The session is
 * saved often, so the reads are coalesced: one at a time, at most one more waiting behind it,
 * and no more than one a second.
 */
function useServerTimeline(
  load: ((sessionId: SessionId) => Promise<SessionTimelineResponse>) | undefined,
  sessionId: SessionId,
  version: number,
): SessionTimelineResponse | null {
  const [server, setServer] = useState<{ readonly sessionId: SessionId; readonly timeline: SessionTimelineResponse } | null>(null);
  const ask = useRef<((targetSessionId: SessionId, targetVersion: number) => void) | null>(null);
  useEffect(() => {
    if (load === undefined) return undefined;
    let live = true;
    let inFlight = false;
    let waiting = false;
    let lastReadAt = Number.NEGATIVE_INFINITY;
    let lastRequestedVersion: number | null = null;
    let timer: ReturnType<typeof setTimeout> | null = null;
    const read = (): void => {
      inFlight = true;
      lastReadAt = Date.now();
      void load(sessionId)
        .then(
          (timeline) => { if (live) setServer({ sessionId, timeline }); },
          () => { /* The stored spans stay on screen. */ },
        )
        .finally(() => {
          inFlight = false;
          if (live && waiting) {
            waiting = false;
            request();
          }
        });
    };
    const request = (): void => {
      if (inFlight) {
        waiting = true;
        return;
      }
      if (timer !== null) return;
      const wait = lastReadAt + TIMELINE_REREAD_GAP_MS - Date.now();
      if (wait <= 0) {
        read();
        return;
      }
      timer = setTimeout(() => {
        timer = null;
        request();
      }, wait);
    };
    const requestFor = (targetSessionId: SessionId, targetVersion: number): void => {
      if (targetSessionId !== sessionId || lastRequestedVersion === targetVersion) return;
      lastRequestedVersion = targetVersion;
      request();
    };
    ask.current = requestFor;
    return (): void => {
      live = false;
      if (ask.current === requestFor) ask.current = null;
      if (timer !== null) clearTimeout(timer);
    };
  }, [load, sessionId]);
  useEffect(() => {
    if (load === undefined) return;
    ask.current?.(sessionId, version);
  }, [load, sessionId, version]);
  return server?.sessionId === sessionId ? server.timeline : null;
}

/** Levels of sub-agents a run's bar unfolds into; deeper ones are counted on the last level. */
const SUB_LANE_LEVELS = 2;

/** One lane under an unfolded run's bar: a sub-agent, or one sentence about them. */
type SubLaneRow =
  | { readonly kind: 'note'; readonly key: string; readonly invocationId: string; readonly text: string }
  | { readonly kind: 'sub'; readonly key: string; readonly node: SubRunTreeNode; readonly level: number; readonly runEndMs: number };

/** The lanes of one unfolded run: each sub-agent two levels deep, or why there are none. */
function subLaneRows(
  invocationId: string,
  read: InsideReadState | undefined,
  live: InsideChangedEvent | undefined,
  runEndMs: number,
): readonly SubLaneRow[] {
  const note = (text: string): SubLaneRow => ({ kind: 'note', key: `${invocationId}:${text}`, invocationId, text });
  if (read === undefined || read.status === 'loading') return [note(tr('timeline.subReading'))];
  if (read.status === 'failed') return [note(tr('timeline.subFailed'))];
  const tree = buildSubRunTree(read.inside.sub_runs ?? [], live?.working ?? [], SUB_LANE_LEVELS);
  const notices = insideNotices(read.inside).map(formatInsideNotice);
  const rows = (notices.length === 0 && tree.length === 0 ? [tr('timeline.subNone')] : notices).map(note);
  const add = (node: SubRunTreeNode, level: number): void => {
    rows.push({ kind: 'sub', key: node.subRun.id, node, level, runEndMs });
    for (const child of node.children) add(child, level + 1);
  };
  for (const node of tree) add(node, 1);
  return rows;
}

/** A sub-agent's bar by where it stands: stopped with its run or with no reported end it is hollow, never a failure's colour. */
function subBarClass(state: SubRunState | null, atWork: boolean): string {
  if (atWork) return 'bg-status-running/70';
  switch (state) {
    case null:
    case 'stopped_with_run':
    case 'end_not_reported':
      return 'bg-status-idle/15 ring-1 ring-inset ring-status-idle';
    case 'starting':
    case 'working':
      return 'bg-status-running/70';
    case 'done':
      return 'bg-status-success/60';
    case 'failed':
      return 'bg-status-error/70';
    default:
      return state satisfies never;
  }
}

function SubAgentLane(props: { readonly row: SubLaneRow; readonly minMs: number; readonly totalRangeMs: number }): ReactElement {
  const { row, minMs, totalRangeMs } = props;
  if (row.kind === 'note') {
    return (
      <div data-testid={`timeline-sub-note-${row.invocationId}`} className="grid grid-cols-12 items-center border-t border-border px-1 py-2">
        <p className="col-span-10 col-start-3 h-6 truncate text-2xs leading-6 text-muted-foreground">{row.text}</p>
      </div>
    );
  }
  const { node, level, runEndMs } = row;
  const subRun = node.subRun;
  const ended = subRun.ended_at_utc_ms ?? null;
  const words = formatSubRunStatus(subRunStatus(subRun, node.live));
  const atWork = node.live !== null || (subRun.state !== null && isActiveSubRunState(subRun.state));
  const pct = (ms: number): number => ((ms - minMs) / totalRangeMs) * 100;
  const leftPct = Math.max(0, Math.min(98, pct(subRun.started_at_utc_ms)));
  const widthPct = Math.max(1.5, Math.min(100 - leftPct, pct(ended ?? runEndMs) - pct(subRun.started_at_utc_ms)));
  const endPct = leftPct + widthPct;
  const title = formatSubRunTitle(subRun);
  const mode = subRun.mode === 'background' ? formatSubRunMode(subRun.mode) : null;
  const meta = [
    words.state,
    words.doing,
    `${formatClockTime(subRun.started_at_utc_ms)}–${ended === null ? '…' : formatClockTime(ended)}`,
    node.hiddenBelow > 0 ? translate(getLocale(), 'usage.moreInside', { n: node.hiddenBelow }) : null,
  ].filter((item): item is string => item !== null).join(' · ');
  // The words sit after the bar, else before it, else on it.
  const metaPlace = endPct <= 70 ? { left: `${endPct.toFixed(2)}%` } : leftPct >= 30 ? { right: `${(100 - leftPct).toFixed(2)}%` } : { left: `${leftPct.toFixed(2)}%` };
  return (
    <div data-testid={`timeline-sub-${subRun.id}`} data-level={level} className="grid grid-cols-12 items-center border-t border-border px-1 py-2">
      <div className={`col-span-2 flex min-w-0 items-baseline gap-1.5 pr-2 text-xs text-secondary-foreground ${level > 1 ? 'pl-6' : 'pl-3'}`}>
        <span className="truncate">{title}</span>
        {mode !== null ? <span data-testid={`timeline-sub-mode-${subRun.id}`} className="shrink-0 text-2xs text-muted-foreground">{mode}</span> : null}
      </div>
      <div {...part('well')} className="relative col-span-10 h-6 rounded-sm bg-muted/30">
        <span
          role="img"
          data-testid={`timeline-sub-bar-${subRun.id}`}
          aria-label={`${title} · ${meta}`}
          title={`${title}: ${meta}`}
          style={{ left: `${leftPct.toFixed(2)}%`, width: `${widthPct.toFixed(2)}%` }}
          className={`absolute top-1 h-4 rounded-sm ${subBarClass(subRun.state, atWork)}`}
        />
        <span
          data-testid={`timeline-sub-meta-${subRun.id}`}
          style={metaPlace}
          className={`absolute top-1 h-4 whitespace-nowrap px-1 text-3xs leading-4 tabular-nums ${endPct > 70 && leftPct < 30 ? 'text-foreground' : 'text-muted-foreground'}`}
        >
          {meta}
        </span>
      </div>
    </div>
  );
}

/** An unfolded run's sub-agents are watched while its lanes show: one read, then the session's events keep it current. */
function InsideWatch(props: { readonly sessionId: SessionId; readonly invocationId: string }): null {
  const { sessionId, invocationId } = props;
  useEffect(() => useRunTelemetryStore.getState().watchInvocationInside(sessionId, invocationId), [sessionId, invocationId]);
  return null;
}

export function TimelineView(props: SessionViewProps): ReactElement {
  const { session, onSelectTurn, onOpenView } = props;
  const { t } = useI18n();
  const [zoomIndex, setZoomIndex] = useState<number>(1);
  const [selectedSpan, setSelectedSpan] = useState<DisplaySpan | null>(
    null,
  );
  const [hoveredSpanId, setHoveredSpanId] = useState<string | null>(null);
  const invocations = useContext(SessionInvocationContext);
  const loadTimeline = useSessionStore((s) => s.client)?.getSessionTimeline;
  const serverTimeline = useServerTimeline(loadTimeline, session.id, session.updated_at_utc_ms);
  const spans = useMemo(() => displaySpans(session, serverTimeline), [session, serverTimeline]);
  const legendKinds = useMemo(() => {
    const present = new Set(spans.map((span) => span.kind));
    return LEGEND_KINDS.filter((kind) => present.has(kind));
  }, [spans]);
  const openSpan = (span: DisplaySpan): void => {
    setSelectedSpan(span);
    if (span.invocation_id != null && invocations !== null) invocations.onInspectInvocation(span.invocation_id);
  };

  const zoomFactor = ZOOM_LEVELS[zoomIndex] ?? 1;

  const { minMs, maxMs, agentNames, ticks } = useMemo(() => {
    let min = session.created_at_utc_ms;
    let max = Math.max(session.created_at_utc_ms + AXIS_MIN_SPAN_MS, session.updated_at_utc_ms);

    const seen = new Set<string>();
    const order: string[] = [];
    const registerAgent = (name: string): void => {
      if (!seen.has(name)) {
        seen.add(name);
        order.push(name);
      }
    };

    const firstVersionAt = session.first_version_at_utc_ms;
    if (firstVersionAt !== null && firstVersionAt !== undefined) {
      min = Math.min(min, firstVersionAt);
      max = Math.max(max, firstVersionAt);
    }
    for (const span of spans) {
      min = Math.min(min, span.start_utc_ms);
      max = Math.max(max, span.end_utc_ms);
      registerAgent(span.agent_name);
    }
    for (const mark of serverTimeline?.marks ?? []) {
      min = Math.min(min, mark.at_utc_ms);
      max = Math.max(max, mark.at_utc_ms);
    }
    // An agent that has not worked yet gets its empty line, under the name its bars would carry.
    const flowAgents = session.launch_snapshot?.flow.agents ?? [];
    for (const turn of session.turns) {
      for (const exec of turn.agents) {
        const names = laneNamesOf(exec, turn.step_id ?? null, flowAgents);
        if (!names.some((name) => seen.has(name))) registerAgent(names[0] ?? exec.agent_name);
      }
    }

    const total = Math.max(AXIS_MIN_SPAN_MS, max - min);
    return {
      minMs: min,
      maxMs: min + total,
      agentNames: order,
      ticks: timeAxisTicks(min, min + total),
    };
  }, [session, spans, serverTimeline]);

  const totalRangeMs = Math.max(1, maxMs - minMs);
  // The milestone sits at the stored first-version date (a backfilled event carries a later stamp).
  const firstVersionAt = session.first_version_at_utc_ms ?? null;
  const firstVersionPct = firstVersionAt === null ? 0 : Math.max(0, Math.min(100, ((firstVersionAt - minMs) / totalRangeMs) * 100));
  // The gate wait of a card YOLO approved is where the decision happened: only it carries the mark.
  const autoApprovedCodes = useMemo(
    () => new Set(session.cards.filter((c) => c.auto_approved === true).map((c) => c.code)),
    [session.cards],
  );
  const isAutoApproved = (span: DisplaySpan): boolean =>
    span.kind === 'GateWait' && span.card_code !== null && span.card_code !== undefined && autoApprovedCodes.has(span.card_code);
  const activityEntries = useMemo(
    () => collectTimelineActivityEntries(session, serverTimeline?.marks),
    [session, serverTimeline],
  );
  const sessionQuestions = useQuestionStore(selectSessionQuestions(session.id));
  // Newest on top: a reader further down the activity or the table keeps their place as lines come.
  const activityRef = useKeepReadingPlace(`${String(activityEntries.length)}|${activityEntries[0]?.id ?? ''}`);
  const tableRef = useKeepReadingPlace(`${String(spans.length)}|${String(Math.max(0, ...spans.map((span) => span.start_utc_ms)))}`);

  // A run that recorded sub-agents (or has some at work) unfolds into one lane per sub-agent.
  const records = useMemo(() => new Map((invocations?.invocations ?? []).map((r) => [r.id, r])), [invocations]);
  const insideReads = useRunTelemetryStore((s) => s.insideByInvocationId);
  const liveInside = useRunTelemetryStore((s) => s.liveInsideByInvocationId);
  const [unfolded, setUnfolded] = useState<ReadonlySet<string>>(() => new Set());
  const subAgentCount = (invocationId: string): number =>
    records.get(invocationId)?.sub_agent_count ?? liveInside[invocationId]?.active_subagents ?? 0;
  const toggleUnfold = (invocationId: string): void => {
    setUnfolded((prev) => {
      const next = new Set(prev);
      if (!next.delete(invocationId)) next.add(invocationId);
      return next;
    });
  };
  const subRowsByAgent = useMemo(() => {
    const byAgent = new Map<string, readonly SubLaneRow[]>();
    for (const name of agentNames) {
      const runEnds = new Map<string, number>();
      for (const span of spans) {
        const id = span.invocation_id;
        if (span.agent_name === name && id != null && unfolded.has(id)) runEnds.set(id, Math.max(runEnds.get(id) ?? 0, span.end_utc_ms));
      }
      byAgent.set(name, [...runEnds].flatMap(([id, end]) => subLaneRows(id, insideReads[id], liveInside[id], end)));
    }
    return byAgent;
  }, [agentNames, spans, unfolded, insideReads, liveInside]);
  // An agent's row among all rows, its sub-agents' lanes counted: the arrows' unit.
  const rowIndex = (name: string): number => {
    let row = 0;
    for (const other of agentNames) {
      if (other === name) return row;
      row += 1 + (subRowsByAgent.get(other)?.length ?? 0);
    }
    return -1;
  };

  return (
    <div
      data-testid="session-view-timeline"
      className="mx-auto max-w-6xl space-y-5 px-6 pt-4 pb-12 text-foreground"
    >
      {/* Legend (only when the bars are of more than one kind) + Zoom */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        {legendKinds.length > 1 ? (
          <div
            data-testid="timeline-legend"
            className="flex flex-wrap items-center gap-x-4 gap-y-1.5 text-2xs text-muted-foreground"
            title={t('timeline.legendHint')}
          >
            {legendKinds.map((kind) => {
              const pres = getSpanPresentation(kind);
              return (
                <div key={kind} data-testid={`timeline-legend-${kind}`} className="flex items-center gap-1.5">
                  <span className={`inline-block size-2 rounded-full ${pres.swatchClass}`} />
                  <span>{pres.label}</span>
                </div>
              );
            })}
          </div>
        ) : null}

        <div className="ml-auto flex items-center gap-0.5">
          <Button
            variant="ghost"
            size="icon-sm"
            ariaLabel={t('graph.zoomOut')}
            onClick={() => {
              setZoomIndex((idx) => Math.max(0, idx - 1));
            }}
            disabled={zoomIndex <= 0}
          >
            <Icon name="zoom-out" />
          </Button>
          <span className="min-w-9 text-center text-xs tabular-nums text-muted-foreground">
            {String(zoomFactor)}x
          </span>
          <Button
            variant="ghost"
            size="icon-sm"
            ariaLabel={t('graph.zoomIn')}
            onClick={() => {
              setZoomIndex((idx) => Math.min(ZOOM_LEVELS.length - 1, idx + 1));
            }}
            disabled={zoomIndex >= ZOOM_LEVELS.length - 1}
          >
            <Icon name="zoom-in" />
          </Button>
        </div>
      </div>

      {/* Swimlanes */}
      <div className="overflow-x-auto">
        <div
          style={{ minWidth: `${String(Math.round(920 * zoomFactor))}px` }}
        >
          {/* Time axis */}
          <div className="grid grid-cols-12 px-1 py-2 text-2xs text-muted-foreground">
            <div className="col-span-2 font-medium text-muted-foreground">
              {t('inspector.kind.Agent')}
            </div>
            <div className="relative col-span-10 h-4 tabular-nums">
              {ticks.map((tick) => {
                const pct = ((tick.atMs - minMs) / totalRangeMs) * 100;
                // A label is centred on its moment, kept inside the axis at both ends.
                const place = pct < 6 ? '' : pct > 94 ? '-translate-x-full' : '-translate-x-1/2';
                return (
                  <span
                    key={tick.atMs}
                    data-testid="timeline-tick"
                    style={{ left: `${pct.toFixed(2)}%` }}
                    className={`absolute top-0 whitespace-nowrap ${place}`}
                  >
                    {tick.label}
                  </span>
                );
              })}
            </div>
          </div>

          {firstVersionAt !== null ? (
            <div className="grid grid-cols-12 px-1 pb-1.5 text-2xs">
              <div className="col-span-2" />
              <div className="relative col-span-10 h-4">
                <span
                  data-testid="timeline-first-version"
                  title={t('timeline.firstVersionHint')}
                  style={firstVersionPct > 60 ? { right: `${(100 - firstVersionPct).toFixed(2)}%` } : { left: `${firstVersionPct.toFixed(2)}%` }}
                  className="absolute top-0 inline-flex items-center gap-1 whitespace-nowrap font-medium tabular-nums text-status-success"
                >
                  <Icon name="flag" aria-hidden="true" className="size-3" />
                  {t('timeline.firstVersion')} · {formatDateTimeStamp(firstVersionAt)}
                </span>
              </div>
            </div>
          ) : null}

          {agentNames.length === 0 && (session.launch_snapshot?.flow.subflow_nodes ?? []).length === 0 ? (
            <p className="border-t border-border px-1 py-4 text-mid text-muted-foreground">
              {t('timeline.empty')}
            </p>
          ) : (
            <div className="relative">
            {agentNames.map((agentName) => {
              const agentSpans = spans.filter(
                (span) => span.agent_name === agentName,
              );
              // One unfold control per run, after its last bar.
              const lastSpanOfRun = new Map<string, DisplaySpan>();
              for (const span of agentSpans) if (span.invocation_id != null) lastSpanOfRun.set(span.invocation_id, span);
              return (
                <Fragment key={agentName}>
                <div
                  className="grid grid-cols-12 items-center border-t border-border px-1 py-2"
                >
                  <div className="col-span-2 truncate pr-2 text-xs font-medium text-foreground">
                    {agentName}
                  </div>
                  <div {...part('well')} className="relative col-span-10 h-6 rounded-sm bg-muted/50">
                    {agentSpans.map((span) => {
                      const leftPct = Math.max(
                        0,
                        Math.min(
                          98,
                          ((span.start_utc_ms - minMs) / totalRangeMs) * 100,
                        ),
                      );
                      // True to its length, never narrower than SPAN_MIN_WIDTH_PX (the style's minWidth).
                      const widthPct = Math.max(
                        0,
                        Math.min(
                          100 - leftPct,
                          ((span.end_utc_ms - span.start_utc_ms) / totalRangeMs) *
                            100,
                        ),
                      );
                      const isSelected = selectedSpan?.id === span.id;
                      const pres = getSpanPresentation(span.kind);
                      const auto = isAutoApproved(span);
                      const outcome = span.succeeded === false ? spanToneOf(span) : 'normal';
                      const outcomeLook = tonePresentation(outcome);
                      const outcomeLabel = outcomeLook.label;
                      // A run that failed or was stopped is filled in its tone, never the colour of work done.
                      const barFill = outcomeLook.mark === null ? pres.barClass : `${outcomeLook.mark} hover:opacity-90`;
                      return (
                        <button
                          key={span.id}
                          type="button"
                          {...part('timeline-item', { state: { selected: isSelected } })}
                          data-testid={`timeline-span-${span.id}`}
                          data-span-kind={span.kind}
                          data-tone={outcome === 'normal' ? undefined : outcome}
                          data-auto-approved={auto ? 'true' : undefined}
                          aria-label={`${span.agent_name} · ${pres.label}${outcomeLabel === null ? '' : ` · ${t(outcomeLabel)}`} · ${span.label}${auto ? ` · ${t('board.autoApproved')}` : ''}`}
                          title={`${span.agent_name}: ${span.label} (${formatDurationCompact(span.end_utc_ms - span.start_utc_ms)})`}
                          onClick={() => {
                            openSpan(span);
                          }}
                          onMouseEnter={() => { setHoveredSpanId(span.id); }}
                          onMouseLeave={() => { setHoveredSpanId(null); }}
                          onFocus={() => { setHoveredSpanId(span.id); }}
                          onBlur={() => { setHoveredSpanId(null); }}
                          style={{
                            left: `${leftPct.toFixed(2)}%`,
                            width: `${widthPct.toFixed(2)}%`,
                            minWidth: `${String(SPAN_MIN_WIDTH_PX)}px`,
                          }}
                          className={`absolute top-1 flex h-4 items-center justify-end overflow-hidden rounded-sm pr-0.5 transition-[left,width,box-shadow,background-color,opacity] ${barFill} ${isSelected ? 'ring-2 ring-ring' : ''}`}
                        >
                          {/* The glyph only where it fits; the fill and the label say it on a thin bar. */}
                          {widthPct >= GLYPH_MIN_WIDTH_PCT ? <ToneGlyph tone={outcome} onFill className="size-2.5" /> : null}
                          {auto ? <Icon name="zap" aria-hidden="true" className="size-2.5 shrink-0 text-foreground" /> : null}
                        </button>
                      );
                    })}
                    {[...lastSpanOfRun].map(([invocationId, span]) => {
                      const count = subAgentCount(invocationId);
                      if (count <= 0) return null;
                      const open = unfolded.has(invocationId);
                      const endPct = Math.max(0, Math.min(100, ((span.end_utc_ms - minMs) / totalRangeMs) * 100));
                      return (
                        <button
                          key={`sub-${span.id}`}
                          type="button"
                          {...part('button', { variant: 'ghost', size: 'xs', state: { open } })}
                          data-testid={`timeline-sub-open-${span.id}`}
                          aria-expanded={open}
                          aria-label={t(`timeline.sub${open ? 'Hide' : 'Show'}.${count === 1 ? 'one' : 'other'}`, { n: count, name: `${span.agent_name} · ${span.label}` })}
                          onClick={() => { toggleUnfold(invocationId); }}
                          style={endPct > 95 ? { right: `${(100 - endPct).toFixed(2)}%` } : { left: `${endPct.toFixed(2)}%` }}
                          className="absolute top-1 z-10 inline-flex h-4 cursor-pointer items-center gap-0.5 rounded-sm px-0.5 text-3xs tabular-nums text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
                        >
                          {String(count)}
                          <Icon name="chevron-down" aria-hidden="true" className={`size-2.5 transition-transform ${open ? 'rotate-180' : ''}`} />
                        </button>
                      );
                    })}
                    {agentSpans.filter((span) => span.id === hoveredSpanId).map((span) => (
                      <div
                        key={`tip-${span.id}`}
                        {...part('tooltip')}
                        role="tooltip"
                        data-testid="timeline-tooltip"
                        style={{ left: `${Math.max(0, Math.min(80, ((span.start_utc_ms - minMs) / totalRangeMs) * 100)).toFixed(2)}%` }}
                        className="pointer-events-none absolute bottom-full z-20 mb-1 w-max max-w-64 rounded-md bg-popover px-2 py-1 text-2xs text-popover-foreground shadow-pop"
                      >
                        <span className="block font-medium">{`${span.agent_name} · ${getSpanPresentation(span.kind).label}`}</span>
                        <span className="block">{span.label}</span>
                        <span className="block tabular-nums text-muted-foreground">
                          {`${formatClockTime(span.start_utc_ms)} · ${formatDurationCompact(span.end_utc_ms - span.start_utc_ms)}`}
                          {span.invocation_id != null ? ` · ${t('timeline.clickToOpen')}` : ''}
                        </span>
                      </div>
                    ))}
                  </div>
                </div>
                {(subRowsByAgent.get(agentName) ?? []).map((row) => (
                  <SubAgentLane key={row.key} row={row} minMs={minMs} totalRangeMs={totalRangeMs} />
                ))}
                </Fragment>
              );
            })}
            {[...unfolded].map((id) => <InsideWatch key={id} sessionId={session.id} invocationId={id} />)}
            {/* Questions between lanes and the moments work was delivered, over the bars. */}
            <div className="pointer-events-none absolute inset-y-0 right-1 left-[calc(0.25rem+(100%-0.5rem)*2/12)]">
              {(serverTimeline?.marks ?? []).map((mark, i) => mark.kind === 'Asset' ? null : (
                <span
                  key={`mark-${String(i)}`}
                  role="img"
                  data-testid={`timeline-mark-${mark.kind.toLowerCase()}-${String(i)}`}
                  aria-label={markWords(mark)}
                  title={`${markWords(mark)} · ${formatClockTime(mark.at_utc_ms, false)}`}
                  style={{ left: `${Math.max(0, Math.min(100, ((mark.at_utc_ms - minMs) / totalRangeMs) * 100)).toFixed(2)}%` }}
                  className={`pointer-events-auto absolute inset-y-0 ${mark.kind === 'Delivery' ? 'w-0.5' : 'w-px opacity-70'} ${markClass(mark)}`}
                />
              ))}
              {(serverTimeline?.arrows ?? []).map((arrow) => {
                const fromLane = laneName(arrow.from_lane);
                const toLane = laneName(arrow.to_lane);
                const from = rowIndex(fromLane);
                const to = rowIndex(toLane);
                if (from < 0 || to < 0 || from === to) return null;
                const top = Math.min(from, to) * LANE_ROW_PX + LANE_ROW_PX / 2;
                const height = Math.abs(to - from) * LANE_ROW_PX;
                const answered = arrow.answered_at_utc_ms != null;
                return (
                  <span
                    key={arrow.thread_id}
                    role="img"
                    data-testid={`timeline-arrow-${arrow.thread_id}`}
                    data-direction={to > from ? 'down' : 'up'}
                    data-answered={answered ? 'true' : 'false'}
                    aria-label={t('timeline.asked', { from: fromLane, to: toLane, preview: arrow.preview })}
                    title={t('timeline.asked', { from: fromLane, to: toLane, preview: arrow.preview })}
                    style={{ left: `${Math.max(0, Math.min(100, ((arrow.asked_at_utc_ms - minMs) / totalRangeMs) * 100)).toFixed(2)}%`, top: `${String(top)}px`, height: `${String(height)}px` }}
                    className={`pointer-events-auto absolute w-0 border-l ${answered ? 'border-status-accent' : 'border-dashed border-status-accent'}`}
                  >
                    <span aria-hidden="true" className={`absolute -left-1 size-2 rotate-45 border-status-accent ${to > from ? 'bottom-0 border-r border-b' : 'top-0 border-t border-l'}`} />
                  </span>
                );
              })}
            </div>
            </div>
          )}
          {/* Each flow step on its own lane, unfolding into the sessions it started. */}
          <FlowStepLanes session={session} minMs={minMs} totalRangeMs={totalRangeMs} present={getSpanPresentation} />
        </div>
      </div>

      {/* Selected span inspector */}
      {selectedSpan !== null ? (
        <div {...part('well')} className="flex items-center justify-between gap-4 rounded-md bg-muted/50 px-4 py-3 text-xs">
          <div>
            <div className="font-medium text-foreground">
              {selectedSpan.agent_name} &middot; {selectedSpan.label}
            </div>
            <div className="mt-1 flex flex-wrap items-center gap-2 text-2xs tabular-nums text-muted-foreground">
              <Badge tone={getSpanPresentation(selectedSpan.kind).tone} testId="timeline-selected-kind-badge">
                {getSpanPresentation(selectedSpan.kind).label}
              </Badge>
              <span>{t('turn.meta.duration')}: {formatDurationCompact(selectedSpan.end_utc_ms - selectedSpan.start_utc_ms)}</span>
              {selectedSpan.card_code !== null && selectedSpan.card_code !== undefined ? ` · ${t('glossary.card.label')} ${selectedSpan.card_code}` : ''}
              {isAutoApproved(selectedSpan) ? <AutoApprovedBadge testId="timeline-selected-auto-approved" /> : null}
              <OverrideBadges overrides={selectedSpan.override_audit?.overrides ?? []} testId="timeline-selected-override" />
            </div>
          </div>
          {selectedSpan.turn_id !== null &&
          selectedSpan.turn_id !== undefined ? (
            <Button
              variant="secondary"
              size="sm"
              onClick={() => {
                if (
                  selectedSpan.turn_id !== null &&
                  selectedSpan.turn_id !== undefined
                ) {
                  onSelectTurn(selectedSpan.turn_id);
                  onOpenView('turn');
                }
              }}
            >
              {t('timeline.openTurn')}
            </Button>
          ) : null}
        </div>
      ) : null}

      {activityEntries.length > 0 ? (
        <section {...part('card')} data-testid="timeline-activity-section" className="rounded-lg border border-border bg-card px-4 py-3 shadow-card">
          <div className="mb-2 flex items-center justify-between gap-2">
            <h3 className="text-xs font-medium text-foreground">{t('turn.activity')}</h3>
            <span className="text-2xs tabular-nums text-muted-foreground">{String(activityEntries.length)}</span>
          </div>
          <ul ref={activityRef} className="divide-y divide-border text-xs">
            {activityEntries.map((entry) => {
              const tone = entry.isAsset === true ? 'normal' : entry.isProcessCleanup ? 'warning' : timelineTone({ kind: 'activity', text: entry.text, level: entry.level });
              const look = tonePresentation(tone);
              return (
                <li
                  key={entry.id}
                  data-testid={`timeline-activity-${entry.id}`}
                  data-activity-kind={entry.isProcessCleanup ? 'process_cleanup' : entry.isAsset === true ? 'asset' : 'turn_activity'}
                  data-tone={tone}
                  className="flex flex-wrap items-center justify-between gap-2 py-2 first:pt-0 last:pb-0"
                >
                  <div className="flex min-w-0 flex-wrap items-center gap-2">
                    {look.icon !== null && look.label !== null ? <Icon name={look.icon} aria-label={t(look.label)} className={`size-3.5 shrink-0 ${look.glyph ?? ''}`} /> : null}
                    {entry.isProcessCleanup ? (
                      <Badge tone="warning" variant="outline" testId={`timeline-activity-cleanup-badge-${entry.id}`}>{t('timeline.processCleanup')}</Badge>
                    ) : entry.turnTitle !== null ? (
                      <Badge tone="neutral" variant="outline" testId={`timeline-activity-turn-badge-${entry.id}`}>{entry.turnTitle}</Badge>
                    ) : null}
                    <span className={look.text ?? (entry.isAsset === true ? 'text-muted-foreground' : 'text-foreground')}>{entry.text}</span>
                  </div>
                  <span className="shrink-0 text-2xs tabular-nums text-muted-foreground">{formatDateTimeStamp(entry.timestamp_utc_ms)}</span>
                </li>
              );
            })}
          </ul>
        </section>
      ) : null}

      {personAnswered(sessionQuestions).length > 0 ? (
        <section className="space-y-2">
          <h3 className="text-xs font-medium text-foreground">{t('timeline.yourAnswers')}</h3>
          <PersonAnswers questions={sessionQuestions} testId="timeline-person-answers" />
        </section>
      ) : null}

      {/* Collapsible table */}
      <details className="text-xs">
        <summary {...part('button', { variant: 'ghost', size: 'xs' })} className="cursor-pointer select-none text-xs font-medium text-muted-foreground transition-colors hover:text-foreground">
          {t('timeline.asTable')}
        </summary>
        <div className="mt-3 overflow-x-auto">
          <table data-testid="timeline-table" className="w-full border-collapse text-left text-2xs">
            <caption className="sr-only">{t('timeline.caption')}</caption>
            <thead>
              <tr className="text-muted-foreground">
                <th scope="col" className="py-2 pr-3 font-medium">{t('inspector.kind.Agent')}</th>
                <th scope="col" className="py-2 pr-3 font-medium">{t('inspector.kindLabel')}</th>
                <th scope="col" className="py-2 pr-3 font-medium">{t('inspector.label')}</th>
                <th scope="col" className="py-2 pr-3 font-medium">{t('glossary.card.label')}</th>
                <th scope="col" className="py-2 pr-3 font-medium">{t('flowGraph.timeline.start')}</th>
                <th scope="col" className="py-2 text-right font-medium">{t('turn.meta.duration')}</th>
              </tr>
            </thead>
            <tbody ref={tableRef} className="text-secondary-foreground">
              {newestFirst(spans, (span) => span.start_utc_ms).map((span) => (
                <tr key={span.id} data-tone={spanToneOf(span)} className="border-t border-border">
                  <th scope="row" className="py-1.5 pr-3 font-medium text-foreground">
                    {span.agent_name}
                  </th>
                  <td className="py-1.5 pr-3">
                    <span className="inline-flex items-center gap-1.5">
                      <Badge tone={getSpanPresentation(span.kind).tone} testId={`timeline-table-kind-${span.id}`}>
                        {getSpanPresentation(span.kind).label}
                      </Badge>
                      <ToneGlyph tone={spanToneOf(span)} className="size-3" />
                    </span>
                  </td>
                  <td className="py-1.5 pr-3">
                    <span className="inline-flex flex-wrap items-center gap-1.5">
                      {span.label}
                      <OverrideBadges overrides={span.override_audit?.overrides ?? []} testId={`timeline-table-override-${span.id}`} />
                    </span>
                  </td>
                  <td className="py-1.5 pr-3 font-mono text-muted-foreground">
                    <span className="inline-flex items-center gap-1.5">
                      {span.card_code ?? '—'}
                      {isAutoApproved(span) ? <AutoApprovedBadge testId={`timeline-table-auto-approved-${span.id}`} /> : null}
                    </span>
                  </td>
                  <td className="py-1.5 pr-3 tabular-nums text-muted-foreground">
                    {formatClockTime(span.start_utc_ms)}
                  </td>
                  <td className="py-1.5 text-right tabular-nums">
                    {formatDurationCompact(span.end_utc_ms - span.start_utc_ms)}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </details>
    </div>
  );
}

export default TimelineView;
