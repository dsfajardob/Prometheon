import { Fragment, useEffect, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  FlowConfigFile, Session, SessionId, SessionPipelineNodeSummary, SessionPipelineResponse, SessionTimelineResponse, StepId, TimelineSpanKind,
} from '@prometheon/contracts';
import { computeReplaySnapshot, useSessionStore } from '@prometheon/domain';
import type { ReplayTurnState, ReplayTurnStatus } from '@prometheon/domain';
import { Icon, getLocale, part, translate } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import { ToneGlyph } from './ToneGlyph';
import { formatClockTime, formatDurationCompact, formatSessionStatusDotClass } from './sessionFormatters';
import { GLYPH_MIN_WIDTH_PCT, spanLook } from './timelineTone';
import { PIPELINE_READ_GAP_MS, throttledReads, useLiveNestedPipeline } from './useLiveNestedPipeline';
import type { Reads } from './useLiveNestedPipeline';

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

// The flow steps of a session, open in its Timeline and its Replay: each step's sessions inside,
// from the tree's one `/pipeline` read, drawn with their own spans and turns on the same clock.

/** One flow step and the sessions it started under one parent, oldest first. */
export interface FlowStepRuns {
  readonly nodeId: string;
  readonly label: string;
  readonly runs: readonly SessionPipelineNodeSummary[];
}

/** The flow steps of `flow` (of step `stepId` only, when given) and what each started under `parentId`. */
export function flowStepRuns(
  flow: FlowConfigFile | undefined,
  parentId: SessionId,
  pipeline: SessionPipelineResponse | null,
  stepId?: StepId | null,
): readonly FlowStepRuns[] {
  return (flow?.subflow_nodes ?? [])
    .filter((s) => s.enabled !== false && (stepId === undefined || (stepId !== null && s.turn_id === stepId)))
    .map((s) => ({
      nodeId: s.node_id,
      label: s.label.trim().length > 0 ? s.label.trim() : s.node_id,
      runs: (pipeline?.nodes ?? []).filter((n) => n.session.parent_session_id === parentId && n.session.parent_node_id === s.node_id),
    }));
}

/** The flow a session inside runs, as its top session froze it. */
function frozenFlowOf(pipeline: SessionPipelineResponse | null, run: SessionPipelineNodeSummary): FlowConfigFile | undefined {
  return pipeline?.tree_flows.find((f) => f.flow_id === run.session.flow_id && (f.pinned_version ?? null) === (run.pinned_version ?? null))?.flow;
}

const runName = (run: SessionPipelineNodeSummary): string => (run.card_code != null ? tr('assetDetail.card', { card: run.card_code }) : run.session.title);
const INDENT: readonly string[] = ['', 'pl-3', 'pl-6', 'pl-9'];
const indentOf = (depth: number): string => INDENT[Math.min(depth, INDENT.length - 1)] ?? '';
const LANE_ROW = 'grid grid-cols-12 items-center border-t border-border px-1 py-2';
const TRACK = 'relative col-span-10 h-6 rounded-sm bg-muted/50';
const DISCLOSURE =
  'flex min-w-0 cursor-pointer items-center gap-1 rounded-sm text-left transition-colors disabled:cursor-default focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50';

// ---------------------------------------------------------------- Timeline

interface Look {
  readonly minMs: number;
  readonly totalRangeMs: number;
  /** How a span of each kind is drawn, as the session's own lanes draw it. */
  readonly present: (kind: TimelineSpanKind) => { readonly label: string; readonly barClass: string };
}

export interface FlowStepLanesProps extends Look {
  readonly session: Session;
}

function barBox(look: Look, startMs: number, endMs: number): { readonly left: number; readonly width: number } {
  const pct = (ms: number): number => Math.max(0, Math.min(100, ((ms - look.minMs) / look.totalRangeMs) * 100));
  const left = Math.min(98, pct(startMs));
  return { left, width: Math.max(1.5, Math.min(100 - left, pct(endMs) - left)) };
}

function barStyle(look: Look, startMs: number, endMs: number): { readonly left: string; readonly width: string } {
  const { left, width } = barBox(look, startMs, endMs);
  return { left: `${left.toFixed(2)}%`, width: `${width.toFixed(2)}%` };
}

/** One lane per flow step of the session, each unfolding into its sessions' agent and gate spans. */
export function FlowStepLanes(props: FlowStepLanesProps): ReactElement | null {
  const pipeline = useLiveNestedPipeline(props.session);
  const flow = props.session.launch_snapshot?.flow;
  if ((flow?.subflow_nodes ?? []).length === 0) return null;
  return <LaneGroup flow={flow} parentId={props.session.id} pipeline={pipeline} depth={0} look={props} />;
}

interface LaneGroupProps {
  readonly flow: FlowConfigFile | undefined;
  readonly parentId: SessionId;
  readonly pipeline: SessionPipelineResponse | null;
  readonly depth: number;
  readonly look: Look;
}

function LaneGroup(props: LaneGroupProps): ReactElement {
  const { pipeline, depth, look } = props;
  const [open, setOpen] = useState<ReadonlySet<string>>(() => new Set());
  const toggle = (nodeId: string): void => {
    setOpen((prev) => {
      const next = new Set(prev);
      if (!next.delete(nodeId)) next.add(nodeId);
      return next;
    });
  };
  const rightEdge = look.minMs + look.totalRangeMs;
  return (
    <>
      {flowStepRuns(props.flow, props.parentId, pipeline).map((step) => {
        const unfolded = open.has(step.nodeId) && step.runs.length > 0;
        return (
          <Fragment key={step.nodeId}>
            <div data-testid={`timeline-flow-lane-${props.parentId}-${step.nodeId}`} className={LANE_ROW}>
              <button
                {...part('row')}
                type="button"
                aria-expanded={unfolded}
                disabled={step.runs.length === 0}
                title={step.runs.length === 0 ? tr('nestedSteps.notStartedOf', { step: step.label }) : tr(unfolded ? 'nestedSteps.fold' : 'nestedSteps.unfold', { step: step.label })}
                onClick={() => { toggle(step.nodeId); }}
                className={`col-span-2 pr-2 text-xs font-medium text-foreground ${DISCLOSURE} ${indentOf(depth)}`}
              >
                <Icon name="chevron-right" aria-hidden="true" className={`size-3 shrink-0 text-muted-foreground transition-transform ${unfolded ? 'rotate-90' : ''}`} />
                <span className="truncate">{step.label}</span>
              </button>
              <div className={TRACK}>
                {step.runs.length === 0 ? <span className="absolute inset-y-0 left-2 flex items-center text-2xs text-muted-foreground">{tr('nestedSteps.notStarted')}</span> : null}
                {step.runs.map((run) => {
                  const end = run.ended_at_utc_ms ?? rightEdge;
                  const words = `${runName(run)} · ${run.summary}`;
                  return (
                    <span
                      key={run.session.session_id}
                      role="img"
                      data-testid={`timeline-flow-run-${run.session.session_id}`}
                      data-status={run.session.status}
                      aria-label={words}
                      title={`${words} (${formatDurationCompact(end - run.started_at_utc_ms)})`}
                      style={barStyle(look, run.started_at_utc_ms, end)}
                      className={`absolute top-1 h-4 rounded-sm opacity-70 ring-1 ring-inset ring-border-strong ${formatSessionStatusDotClass(run.session.status)}`}
                    />
                  );
                })}
              </div>
            </div>
            {unfolded
              ? step.runs.map((run) => (
                <ChildLanes key={run.session.session_id} run={run} named={step.runs.length > 1} pipeline={pipeline} depth={depth + 1} look={look} />
              ))
              : null}
          </Fragment>
        );
      })}
    </>
  );
}

/**
 * The timeline of a session inside, read again with each read of its tree (a session inside that
 * runs keeps adding bars): one read at a time, one more waiting at most, a second apart.
 */
function useChildTimeline(sessionId: SessionId, tree: SessionPipelineResponse | null): SessionTimelineResponse | null {
  const load = useSessionStore((s) => s.client)?.getSessionTimeline;
  const [timeline, setTimeline] = useState<SessionTimelineResponse | null>(null);
  const reads = useRef<{
    readonly handle: Reads;
    readonly requestFor: (targetSessionId: SessionId, snapshot: SessionPipelineResponse | null) => void;
  } | null>(null);
  useEffect(() => {
    if (load === undefined) return undefined;
    const handle = throttledReads(async () => {
      const answer = await load(sessionId);
      if (reads.current?.handle === handle) setTimeline(answer);
    }, PIPELINE_READ_GAP_MS);
    let lastSnapshot: SessionPipelineResponse | null | undefined = undefined;
    const entry = {
      handle,
      requestFor: (targetSessionId: SessionId, snapshot: SessionPipelineResponse | null): void => {
        if (targetSessionId !== sessionId || lastSnapshot === snapshot) return;
        lastSnapshot = snapshot;
        handle.request();
      },
    };
    reads.current = entry;
    return (): void => {
      handle.stop();
      if (reads.current === entry) reads.current = null;
    };
  }, [load, sessionId]);
  useEffect(() => {
    if (load === undefined) return;
    reads.current?.requestFor(sessionId, tree);
  }, [load, sessionId, tree]);
  return timeline;
}

function ChildLanes(props: {
  readonly run: SessionPipelineNodeSummary;
  readonly named: boolean;
  readonly pipeline: SessionPipelineResponse | null;
  readonly depth: number;
  readonly look: Look;
}): ReactElement {
  const { run, depth, look } = props;
  const id = run.session.session_id;
  const timeline = useChildTimeline(id, props.pipeline);
  const lanes = (timeline?.lanes ?? []).filter((lane) => lane.spans.length > 0);
  const note = `border-t border-border px-1 py-1.5 text-2xs text-muted-foreground ${indentOf(depth)}`;
  return (
    <>
      {props.named ? <p className={note}>{runName(run)}</p> : null}
      {lanes.length === 0 ? <p className={note}>{timeline === null ? tr('nestedSteps.readingTimeline') : tr('nestedSteps.nothingYet')}</p> : null}
      {lanes.map((lane) => (
        <div key={lane.name} data-testid={`timeline-child-lane-${id}-${lane.name}`} className={LANE_ROW}>
          <div title={`${run.session.title} · ${lane.name}`} className={`col-span-2 truncate pr-2 text-xs text-muted-foreground ${indentOf(depth)}`}>
            {lane.name}
          </div>
          <div className={TRACK}>
            {lane.spans.map((span, i) => {
              const kind = look.present(span.kind);
              // As the session's own lanes: a run that failed or was stopped is filled in its tone.
              const outcome = spanLook(span, kind.barClass);
              const words = [lane.name, kind.label, outcome.label === null ? '' : tr(outcome.label), span.label].filter((said) => said !== '').join(' · ');
              const wide = barBox(look, span.start_utc_ms, span.end_utc_ms).width >= GLYPH_MIN_WIDTH_PCT;
              return (
                <span
                  key={`${String(span.start_utc_ms)}-${String(i)}`}
                  role="img"
                  data-testid={`timeline-child-span-${id}-${lane.name}-${String(i)}`}
                  data-span-kind={span.kind}
                  data-tone={outcome.tone === 'normal' ? undefined : outcome.tone}
                  aria-label={words}
                  title={`${words} (${formatClockTime(span.start_utc_ms, false)} · ${formatDurationCompact(span.end_utc_ms - span.start_utc_ms)})`}
                  style={barStyle(look, span.start_utc_ms, span.end_utc_ms)}
                  className={`absolute top-1 flex h-4 items-center justify-end overflow-hidden rounded-sm pr-0.5 ${outcome.fill}`}
                >
                  {wide ? <ToneGlyph tone={outcome.tone} onFill className="size-2.5" /> : null}
                </span>
              );
            })}
          </div>
        </div>
      ))}
      <LaneGroup flow={frozenFlowOf(props.pipeline, run)} parentId={id} pipeline={props.pipeline} depth={depth} look={look} />
    </>
  );
}

// ---------------------------------------------------------------- Replay

const REPLAY_LIGHT: Readonly<Record<ReplayTurnState, string>> = { done: 'bg-status-success', active: 'bg-status-warning', pending: 'bg-status-idle' };

/** Where a session inside stood at `atMs` of the replay clock, by the times of its tree. */
function runStateAt(run: SessionPipelineNodeSummary, atMs: number): ReplayTurnState {
  if (atMs < run.started_at_utc_ms) return 'pending';
  return run.ended_at_utc_ms != null && atMs >= run.ended_at_utc_ms ? 'done' : 'active';
}

function runLight(run: SessionPipelineNodeSummary, atMs: number): string {
  const state = runStateAt(run, atMs);
  return state === 'done' && run.session.status === 'Failed' ? 'bg-status-error' : REPLAY_LIGHT[state];
}

/** A session's turns at `atMs` of a clock it shares with the session it is inside. */
function turnsAt(session: Session, atMs: number): readonly ReplayTurnStatus[] {
  const whole = computeReplaySnapshot(session, 0);
  if (atMs < whole.sessionStartMs) return session.turns.map((turn): ReplayTurnStatus => ({ turn, state: 'pending' }));
  return computeReplaySnapshot(session, (atMs - whole.sessionStartMs) / Math.max(1, whole.sessionEndMs - whole.sessionStartMs)).turns;
}

/** A session inside, read once while its frame is open: a replay reads, it never watches. */
function useSessionRead(sessionId: SessionId): Session | 'failed' | null {
  const client = useSessionStore((s) => s.client);
  const [session, setSession] = useState<Session | 'failed' | null>(null);
  useEffect(() => {
    if (client === null) return undefined;
    let live = true;
    client.getSession(sessionId).then(
      (read) => { if (live) setSession(read); },
      () => { if (live) setSession('failed'); },
    );
    return (): void => { live = false; };
  }, [client, sessionId]);
  return session;
}

export interface ReplayFlowFramesProps {
  readonly flow: FlowConfigFile | undefined;
  readonly parentId: SessionId;
  /** The flow step of the turn whose frames these are. */
  readonly stepId: StepId | null | undefined;
  /** The replay's clock. */
  readonly atMs: number;
  readonly pipeline: SessionPipelineResponse | null;
}

/** The flow steps of one turn, as frames that unfold into their sessions' turns at the replay's moment. */
export function ReplayFlowFrames(props: ReplayFlowFramesProps): ReactElement | null {
  const steps = flowStepRuns(props.flow, props.parentId, props.pipeline, props.stepId ?? null);
  if (steps.length === 0) return null;
  return (
    <div className="mt-2 space-y-1.5">
      {steps.map((step) => (
        <ReplayFrame key={step.nodeId} step={step} parentId={props.parentId} atMs={props.atMs} pipeline={props.pipeline} />
      ))}
    </div>
  );
}

function ReplayFrame(props: {
  readonly step: FlowStepRuns;
  readonly parentId: SessionId;
  readonly atMs: number;
  readonly pipeline: SessionPipelineResponse | null;
}): ReactElement {
  const { step, atMs } = props;
  const [open, setOpen] = useState(false);
  const unfolded = open && step.runs.length > 0;
  const done = step.runs.filter((run) => runStateAt(run, atMs) === 'done').length;
  return (
    <div {...part('loop-frame')} data-testid={`replay-flow-frame-${props.parentId}-${step.nodeId}`} className="rounded-md border border-dashed border-border-strong bg-canvas/60 p-1.5 text-3xs">
      <button
        {...part('row')}
        type="button"
        aria-expanded={unfolded}
        disabled={step.runs.length === 0}
        onClick={() => { setOpen((was) => !was); }}
        className={`w-full text-muted-foreground hover:text-foreground ${DISCLOSURE}`}
      >
        <Icon name="chevron-right" aria-hidden="true" className={`size-3 shrink-0 transition-transform ${unfolded ? 'rotate-90' : ''}`} />
        <span className="truncate font-medium text-foreground">{step.label}</span>
        {step.runs.slice(0, 4).map((run) => (
          <span
            key={run.session.session_id}
            aria-hidden="true"
            data-testid={`replay-flow-light-${run.session.session_id}`}
            data-state={runStateAt(run, atMs)}
            className={`size-1.5 shrink-0 rounded-full ${runLight(run, atMs)}`}
          />
        ))}
        <span className="ml-auto shrink-0 tabular-nums">{step.runs.length === 0 ? tr('nestedSteps.notStartedShort') : `${String(done)}/${String(step.runs.length)}`}</span>
      </button>
      {unfolded
        ? step.runs.map((run) => <ReplayChild key={run.session.session_id} run={run} named={step.runs.length > 1} atMs={atMs} pipeline={props.pipeline} />)
        : null}
    </div>
  );
}

function ReplayChild(props: {
  readonly run: SessionPipelineNodeSummary;
  readonly named: boolean;
  readonly atMs: number;
  readonly pipeline: SessionPipelineResponse | null;
}): ReactElement {
  const { run, atMs } = props;
  const child = useSessionRead(run.session.session_id);
  const flow = frozenFlowOf(props.pipeline, run);
  return (
    <div data-testid={`replay-child-${run.session.session_id}`} className="mt-1.5 space-y-1 border-t border-border pt-1.5">
      {props.named ? <p className="text-muted-foreground">{runName(run)}</p> : null}
      {child === null || child === 'failed' ? (
        <p className="text-muted-foreground">{child === null ? tr('nestedSteps.reading') : tr('nestedSteps.unread')}</p>
      ) : (
        turnsAt(child, atMs).map(({ turn, state }) => (
          <div {...part('card')} key={turn.id} data-testid={`replay-child-turn-${turn.id}`} data-state={state} className={`rounded-sm bg-card px-1.5 py-1 transition-opacity ${state === 'pending' ? 'opacity-55' : ''}`}>
            <div className="flex items-center gap-1.5 text-foreground">
              <span aria-hidden="true" className={`size-1.5 shrink-0 rounded-full ${REPLAY_LIGHT[state]}`} />
              <span className="truncate">{turn.title}</span>
            </div>
            {turn.agents.length > 0 ? (
              <div className="mt-1 flex flex-wrap gap-1">
                {turn.agents.map((exec) => (
                  <span
                    {...part('chip')}
                    key={exec.agent_name}
                    data-testid={`replay-child-agent-${turn.id}-${exec.agent_name}`}
                    data-state={state}
                    className="flex items-center gap-1 rounded-sm bg-secondary px-1 py-0.5 text-secondary-foreground"
                  >
                    <span aria-hidden="true" className={`size-1.5 rounded-full ${REPLAY_LIGHT[state]}`} />
                    {exec.agent_name}
                  </span>
                ))}
              </div>
            ) : null}
            <ReplayFlowFrames flow={flow} parentId={run.session.session_id} stepId={turn.step_id} atMs={atMs} pipeline={props.pipeline} />
          </div>
        ))
      )}
    </div>
  );
}
