import { useEffect, useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import { describeFailure, isCardWorkStep, stepAfterCadence, stepSegment, stepWaitsForMe } from '@prometheon/contracts';
import type { AgentId, FailureInfo, FlowTurnDef, GateKind, Session, SessionTurn, TurnId, TurnLineEntry, TurnLineResponse, YoloConfig } from '@prometheon/contracts';
import { isAutoGate, isYoloOn, sessionYoloSwitches, useSessionStore, withYoloFlips } from '@prometheon/domain';
import type { Spec003ApiClient } from '@prometheon/domain';
import { Badge, Button, Icon, Tooltip, TooltipContent, TooltipTrigger, failureNextText, getLocale, part, translate, useI18n } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import { formatDurationCompact, formatTokensCompact, sessionRepeat } from './sessionFormatters';
import { AgentAvatarStack } from '../home/RunningNowSection';

export interface SessionTurnLineProps {
  readonly session: Session;
  readonly selectedTurnId: TurnId | null;
  readonly onSelectTurn: (turnId: TurnId) => void;
  /** Opens the turn whose gate waits, where its decision is made; selecting it is the fallback. */
  readonly onOpenGate?: ((turnId: TurnId) => void) | undefined;
  /** Where the server's turn line is read; the session store's client when left out. */
  readonly client?: Pick<Spec003ApiClient, 'getTurnLine'> | null | undefined;
}

/** The step of the launched flow that a turn runs, if it came from one. */
export function launchedStep(session: Session, turn: SessionTurn): FlowTurnDef | undefined {
  return session.launch_snapshot?.flow.turns.find((t) => t.id === turn.step_id);
}

/** When a step runs against the card rounds: once before them, in them, after each one or once at the end. */
export type StepPlace = 'before' | 'main' | 'each_round' | 'session_end';

/** Where a step runs; no step, no mark or a card step means with the rounds (`mixedFlowRules.ts`). */
export function stepPlace(step: FlowTurnDef | undefined): StepPlace {
  if (step === undefined || isCardWorkStep(step)) return 'main';
  const segment = stepSegment(step);
  return segment === 'after' ? (stepAfterCadence(step) ?? 'each_round') : segment;
}

/** The gate a turn waits for: its launched step's, else "wait for me" when the turn asks for it. */
export function turnGateKind(session: Session, turn: SessionTurn): GateKind | null {
  const step = launchedStep(session, turn);
  if (step !== undefined && stepWaitsForMe(step)) return 'pre_turn_wait_for_me';
  return step?.gate?.kind ?? (turn.human_gate ? 'pre_turn_wait_for_me' : null);
}

/** The session's YOLO switches as the person sees them: kept ones plus flips still on their way. */
export function useLiveYolo(session: Session): YoloConfig {
  const flips = useSessionStore((s) => s.yoloFlips[session.id]);
  return useMemo(() => withYoloFlips(sessionYoloSwitches(session), flips ?? []), [session, flips]);
}

/**
 * The server's turn line of `session` (progress, facts, open gates, the live turn), read again
 * whenever a turn changes state; `null` until it is in or when no client can read it.
 */
export function useTurnLine(session: Session, client?: Pick<Spec003ApiClient, 'getTurnLine'> | null): TurnLineResponse | null {
  const storeClient = useSessionStore((state) => state.client);
  const load = (client !== undefined ? client : storeClient)?.getTurnLine;
  const [answer, setAnswer] = useState<{ readonly sessionId: string; readonly revision: string; readonly line: TurnLineResponse } | null>(null);
  const changes = session.turns.map((t) => `${t.id}:${t.status}`).join(',');
  const revision = `${session.status}\0${session.active_turn_id ?? ''}\0${String(session.current_round)}\0${changes}`;
  useEffect(() => {
    if (load === undefined) return undefined;
    let live = true;
    void load(session.id).then(
      (line) => { if (live) setAnswer({ sessionId: session.id, revision, line }); },
      () => { /* The line falls back to the session's own figures. */ },
    );
    return (): void => { live = false; };
  }, [load, session.id, revision]);
  return answer?.sessionId === session.id ? answer.line : null;
}

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

/** The words of a gate's primary action, by what the gate decides. */
function gateActionLabel(kind: GateKind | null): string {
  return kind === null ? tr('flows.open') : tr(`turnLine.gate.${kind}`);
}

/** A gate between two turns and the turn it belongs to: `prev`'s after it, else `next`'s before it. */
interface GateAt {
  readonly kind: GateKind;
  readonly turn: SessionTurn;
}

/** The gate between two turns: the one `prev` waits for after it, else the one `next` waits for before it. */
function gateBetween(session: Session, prev: SessionTurn | undefined, next: SessionTurn): GateAt | null {
  const prevGate = prev === undefined ? null : (session.launch_snapshot?.flow.turns.find((t) => t.id === prev.step_id)?.gate?.kind ?? null);
  if (prev !== undefined && prevGate !== null && prevGate !== 'pre_turn_wait_for_me') return { kind: prevGate, turn: prev };
  return turnGateKind(session, next) === 'pre_turn_wait_for_me' ? { kind: 'pre_turn_wait_for_me', turn: next } : null;
}

/**
 * Where the session is at a gate: it waits there now (the turn the gate belongs to has one open),
 * it went past it (the turn after it has begun), or it has not reached it yet.
 */
type GateState = 'waiting' | 'passed' | 'ahead';

function gateState(waiting: boolean, started: boolean): GateState {
  if (waiting) return 'waiting';
  return started ? 'passed' : 'ahead';
}

function GateConnector(props: { readonly kind: GateKind | null; readonly auto: boolean; readonly started: boolean; readonly state: GateState; readonly testId: string }): ReactElement {
  const { kind, auto, started, state, testId } = props;
  const line = started ? 'h-px bg-border' : 'h-0 border-t border-dashed border-border';
  if (kind === null) return <span data-testid={`${testId}-line`} data-started={started ? 'true' : 'false'} className={`w-4 shrink-0 ${line}`} />;
  // Only the gate the session waits at now says so; one it went past reads as passed; one ahead is
  // a plain outline, or YOLO's when YOLO will decide it.
  const yolo = auto && state === 'ahead';
  const title = tr(state === 'waiting' ? 'turnLine.waitingHere' : state === 'passed' ? 'turnLine.gatePassed' : yolo ? 'turnLine.yoloDecides' : 'turnLine.gateAhead');
  const diamond = state === 'waiting' ? 'size-2.5 fill-status-warning text-status-warning'
    : state === 'passed' ? 'size-2.5 fill-status-success text-status-success'
      : yolo ? 'size-2.5 fill-status-warning/25 text-status-warning' : 'size-2.5 text-muted-foreground';
  return (
    <span data-testid={testId} data-gate-kind={kind} data-gate-state={state} data-auto={auto ? 'true' : 'false'} data-started={started ? 'true' : 'false'} data-waiting={state === 'waiting' ? 'true' : 'false'} title={title} className="flex shrink-0 items-center gap-1 px-1">
      <span className={`w-3 ${line}`} />
      <Icon name="diamond" aria-hidden="true" className={diamond} />
      {yolo ? <span className="text-3xs font-medium text-status-warning">{tr('turnLine.auto')}</span> : <span className="sr-only">{title}</span>}
      <span className={`w-3 ${line}`} />
    </span>
  );
}

function deriveTurnCircleBadge(turn: SessionTurn, index: number): string {
  if (turn.status === 'Skipped') return '–';
  const trimmed = turn.title.trim();
  const roundMatch = /^(R\d+)\b/i.exec(trimmed);
  if (roundMatch !== null && roundMatch[1] !== undefined) {
    return roundMatch[1].toUpperCase();
  }
  const numMatch = /^(\d+)\b/.exec(trimmed);
  if (numMatch !== null && numMatch[1] !== undefined) {
    return numMatch[1];
  }
  return String(index + 1);
}

function deriveTurnDisplayName(turn: SessionTurn): string {
  const trimmed = turn.title.trim();
  const withoutNum = trimmed.replace(/^\d+\s+/, '').trim();
  if (withoutNum.length > 0 && withoutNum !== trimmed) {
    return withoutNum;
  }
  const withoutRound = trimmed.replace(/^R\d+\s+/i, '').trim();
  if (withoutRound.length > 0 && withoutRound !== trimmed) {
    return withoutRound;
  }
  return trimmed;
}

/** The circle's look by the app's status lights: grey, pulsing running, amber, red, solid done, hollow skipped. */
function turnStatusPart(status: SessionTurn['status']): 'idle' | 'running' | 'blocked' | 'done' | 'failed' {
  switch (status) {
    case 'Done': return 'done';
    case 'Running': return 'running';
    case 'WaitingForYou': return 'blocked';
    case 'Failed': return 'failed';
    case 'Pending':
    case 'Skipped': return 'idle';
    default: return status satisfies never;
  }
}

// The status is the ring (a signal, 3:1 in every theme) and the number stays in the page's own
// ink on a faint tint of it: no theme promises a readable ink on a solid status fill.
function getCircleClasses(turn: SessionTurn): string {
  switch (turn.status) {
    case 'Done':
      return 'border-2 border-status-success bg-status-success/14 text-foreground';
    case 'Running':
      return 'border-2 border-status-running bg-status-running/14 text-foreground animate-pulse';
    case 'WaitingForYou':
      return 'border-2 border-status-warning bg-status-warning/14 text-foreground';
    case 'Failed':
      return 'border-2 border-status-error bg-status-error/14 text-foreground';
    case 'Pending':
      return 'bg-secondary text-muted-foreground';
    case 'Skipped':
      return 'border border-dashed border-muted-foreground bg-transparent text-muted-foreground';
    default: {
      const unreachable: never = turn.status;
      return unreachable;
    }
  }
}

function getTurnSubtitle(turn: SessionTurn, session: Session, entry: TurnLineEntry | undefined): string {
  const totalTokens = turn.tokens.input_tokens + turn.tokens.output_tokens;
  const figures = [
    ...(turn.duration_ms > 0 ? [formatDurationCompact(turn.duration_ms)] : []),
    ...(turn.duration_ms > 0 && totalTokens > 0 ? [`${formatTokensCompact(totalTokens)} tokens`] : []),
  ];
  if (entry !== undefined && entry.facts.length > 0) return [...figures, ...entry.facts].join(' · ');
  if (figures.length > 0) return figures.join(' · ');
  if (turn.outputs.length > 0) {
    return `${String(turn.outputs.length)} output${turn.outputs.length === 1 ? '' : 's'}`;
  }
  switch (turn.output_spec.requirement) {
    case 'None':
      return 'no output';
    case 'Optional':
      return 'optional output';
    case 'Required':
      return session.status === 'Completed' && turn.status === 'Pending'
        ? 'pending'
        : (turn.output_spec.expected_kind ?? 'output');
    default: {
      const unreachable: never = turn.output_spec.requirement;
      return unreachable;
    }
  }
}

/** A ring around a running turn's circle: how much of the turn is done. */
function ProgressRing(props: { readonly done: number; readonly total: number; readonly testId: string }): ReactElement {
  const r = 15;
  const length = 2 * Math.PI * r;
  const share = props.total > 0 ? Math.min(1, props.done / props.total) : 0;
  return (
    <svg data-testid={props.testId} data-progress={`${String(props.done)}/${String(props.total)}`} aria-label={`${String(props.done)} of ${String(props.total)} done`} viewBox="0 0 34 34" className="absolute inset-0 size-8 -rotate-90">
      <circle cx="17" cy="17" r={r} fill="none" strokeWidth="2" className="stroke-border" />
      <circle cx="17" cy="17" r={r} fill="none" strokeWidth="2" strokeLinecap="round" strokeDasharray={`${String(length * share)} ${String(length)}`} className="stroke-status-running" />
    </svg>
  );
}

interface TurnGroup {
  /** The round of the card line this group is; only such a group folds once a newer round runs. */
  readonly roundGroup: number | null;
  readonly label: string | null;
  readonly entries: readonly { readonly turn: SessionTurn; readonly index: number }[];
}

const PLACE_ORDER: readonly StepPlace[] = ['before', 'main', 'each_round', 'session_end'];

/** The group heading of each place; the rounds are headed by the session's round. */
function placeLabel(place: StepPlace, round: number): string {
  switch (place) {
    case 'before':
      return tr('turnLine.before');
    case 'main':
      return tr('session.round', { round });
    case 'each_round':
      return tr('flowGraph.timeline.afterEachRound');
    case 'session_end':
      return tr('turnLine.atEnd');
    default:
      return place satisfies never;
  }
}

/**
 * The turns of a flow with steps marked before or after the card rounds, one group per place, in
 * the order they run; `null` when the launched flow marks no step.
 */
function groupTurnsByPlace(session: Session): readonly TurnGroup[] | null {
  const steps = session.launch_snapshot?.flow.turns ?? [];
  if (!steps.some((step) => stepPlace(step) !== 'main')) return null;
  const round = Math.max(1, session.current_round);
  return PLACE_ORDER.flatMap((place) => {
    const entries = session.turns.flatMap((turn, index) => (stepPlace(launchedStep(session, turn)) === place ? [{ turn, index }] : []));
    return entries.length > 0 ? [{ roundGroup: null, label: placeLabel(place, round), entries }] : [];
  });
}

/**
 * The turns in display groups. A session that repeats runs its steps again each round, with the
 * same turns: they are one group under `repeatingRound`, the session's round.
 */
function groupTurnsForDisplay(turns: readonly SessionTurn[], repeatingRound: number | null): readonly TurnGroup[] {
  if (repeatingRound !== null) {
    return turns.length > 0 ? [{ roundGroup: repeatingRound, label: tr('session.round', { round: repeatingRound }), entries: turns.map((turn, index) => ({ turn, index })) }] : [];
  }
  const maxRound = turns.reduce((acc, t) => Math.max(acc, t.round), 0);
  const roundCounts = new Map<number, number>();
  for (const t of turns) {
    if (t.round > 0) {
      roundCounts.set(t.round, (roundCounts.get(t.round) ?? 0) + 1);
    }
  }

  const groups: { roundGroup: number | null; entries: TurnGroup['entries'] }[] = [];
  for (let i = 0; i < turns.length; i += 1) {
    const turn = turns[i];
    if (turn === undefined) {
      continue;
    }
    const isMultiInRound =
      turn.round > 0 &&
      ((roundCounts.get(turn.round) ?? 0) > 1 ||
        (maxRound > 1 && turn.round === maxRound));
    const targetRoundGroup = isMultiInRound ? turn.round : null;
    const prev = groups[groups.length - 1];
    if (
      prev !== undefined &&
      prev.roundGroup !== null &&
      prev.roundGroup === targetRoundGroup
    ) {
      groups[groups.length - 1] = {
        roundGroup: prev.roundGroup,
        entries: [...prev.entries, { turn, index: i }],
      };
    } else {
      groups.push({
        roundGroup: targetRoundGroup,
        entries: [{ turn, index: i }],
      });
    }
  }
  return groups.map((group) => ({ ...group, label: group.roundGroup === null ? null : tr('session.round', { round: group.roundGroup }) }));
}

/** The agents of a turn whose run goes on now, each once. */
function runningAgentIds(turn: SessionTurn): readonly AgentId[] {
  const ids: AgentId[] = [];
  for (const agent of turn.agents) {
    const id = agent.agent_id;
    if (agent.status === 'Running' && id !== null && id !== undefined && !ids.includes(id)) ids.push(id);
  }
  return ids;
}

export function SessionTurnLine(props: SessionTurnLineProps): ReactElement {
  const { session, selectedTurnId, onSelectTurn, onOpenGate } = props;
  const { t: say, locale } = useI18n();
  const repeating = sessionRepeat(session) !== null;
  const groups = groupTurnsByPlace(session) ?? groupTurnsForDisplay(session.turns, repeating ? Math.max(1, session.current_round) : null);
  const newestRound = groups.reduce((acc, g) => Math.max(acc, g.roundGroup ?? 0), 0);
  const [expandedRounds, setExpandedRounds] = useState<ReadonlySet<number>>(new Set());
  const line = useTurnLine(session, props.client);
  const entries = useMemo(() => new Map((line?.turns ?? []).map((e) => [e.turn_id, e])), [line]);
  const yolo = useLiveYolo(session);
  const liveTurnId = line?.live_turn_id ?? session.active_turn_id ?? null;
  const waitingEntry = line?.turns.find((e) => e.gate_waiting);
  const waitingTurn = session.turns.find((t) => t.id === waitingEntry?.turn_id);
  const connector = (prev: SessionTurn | undefined, next: SessionTurn): ReactElement => {
    const gate = gateBetween(session, prev, next);
    const kind = gate?.kind ?? null;
    // A gate waits when its own turn has one open: the turn on its other side may wait at another.
    const waiting = gate !== null && entries.get(gate.turn.id)?.gate_waiting === true;
    const started = next.status !== 'Pending' && next.status !== 'Skipped';
    return <GateConnector kind={kind} auto={isAutoGate(kind, yolo)} started={started} state={gateState(waiting, started)} testId={`turn-line-gate-${next.id}`} />;
  };
  const toggleRound = (round: number): void => {
    setExpandedRounds((open) => {
      const next = new Set(open);
      if (next.has(round)) next.delete(round);
      else next.add(round);
      return next;
    });
  };
  // Keep the turn line, and every view under it, live while the session is open.
  useEffect(
    () => useSessionStore.getState().watchSession(session.id),
    [session.id],
  );

  const renderTurnNode = (turn: SessionTurn, index: number): ReactElement => {
    const isSelected = turn.id === selectedTurnId;
    const entry = entries.get(turn.id);
    const progress = entry?.progress;
    // A running turn's circle shows who works in it now.
    const workingAgentIds = turn.status === 'Running' ? runningAgentIds(turn) : [];
    // A failed step says why in a few words; the whole reason shows on hover and on focus.
    const failure: FailureInfo | null = turn.status === 'Failed' ? (turn.failure ?? null) : null;
    const described = failure === null ? null : describeFailure(failure);
    const facts = getTurnSubtitle(turn, session, entry);

    const node = (
      <button
        key={turn.id}
        type="button"
        {...part('turn-node', {
          status: turnStatusPart(turn.status),
          state: { selected: isSelected, current: turn.id === liveTurnId, ran: turn.status === 'Done' || turn.status === 'Failed' },
        })}
        data-testid={`turn-line-node-${turn.id}`}
        aria-pressed={isSelected}
        onClick={() => {
          onSelectTurn(turn.id);
        }}
        className={
          isSelected
            ? 'group flex min-w-[92px] max-w-[136px] flex-col items-center rounded-lg bg-primary/14 px-3 py-1.5 text-center transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50'
            : 'group flex min-w-[92px] max-w-[136px] flex-col items-center rounded-lg px-3 py-1.5 text-center transition-colors hover:bg-accent/60 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50'
        }
      >
        <span className="relative flex size-8 items-center justify-center">
          {turn.status === 'Running' && progress !== undefined && progress.total > 0 ? (
            <ProgressRing done={progress.done} total={progress.total} testId={`turn-line-progress-${turn.id}`} />
          ) : null}
          <span
            className={`flex size-6 items-center justify-center rounded-full text-2xs font-semibold tracking-tight tabular-nums ${getCircleClasses(turn)}`}
          >
            {workingAgentIds.length > 0 ? (
              <AgentAvatarStack agentIds={workingAgentIds} size={workingAgentIds.length > 1 ? 12 : 18} max={2} testId={`turn-line-agents-${turn.id}`} />
            ) : deriveTurnCircleBadge(turn, index)}
          </span>
        </span>
        <span className="mt-1 line-clamp-1 text-xs font-medium text-foreground">
          {deriveTurnDisplayName(turn)}
        </span>
        {described !== null ? (
          <span data-testid={`turn-line-reason-${turn.id}`} className="mt-0.5 line-clamp-2 text-3xs leading-tight text-status-error">
            {say(described.keys.short)}
          </span>
        ) : (
          // The figures (time, tokens, cards) show on hover and focus; a screen reader hears them with the name.
          <span data-testid={`turn-line-facts-${turn.id}`} className="sr-only">{facts}</span>
        )}
      </button>
    );
    if (described === null) {
      return (
        <Tooltip key={turn.id}>
          <TooltipTrigger>{node}</TooltipTrigger>
          <TooltipContent side="bottom" className="max-w-xs">
            <span data-testid={`turn-line-facts-tip-${turn.id}`} className="tabular-nums">{facts}</span>
          </TooltipContent>
        </Tooltip>
      );
    }
    return (
      <Tooltip key={turn.id}>
        <TooltipTrigger>{node}</TooltipTrigger>
        <TooltipContent side="bottom" className="max-w-xs">
          <span data-testid={`turn-line-reason-tip-${turn.id}`} className="flex flex-col gap-1 text-left">
            <span className="font-medium">{say(described.keys.title)}</span>
            {described.said !== null ? <span className="line-clamp-3 text-muted-foreground">{described.said}</span> : null}
            <span>{failureNextText(described, say, locale)}</span>
          </span>
        </TooltipContent>
      </Tooltip>
    );
  };

  return (
    <div
      {...part('turn-line')}
      data-testid="session-turn-line"
      className="flex shrink-0 items-center overflow-x-auto px-4 py-1.5"
    >
      <div className="flex flex-1 items-center gap-1.5">
        {groups.map((group, groupIndex) => {
          const first = group.entries[0];
          const prevTurn = groups[groupIndex - 1]?.entries.at(-1)?.turn;
          const lead = groupIndex > 0 && first !== undefined ? connector(prevTurn, first.turn) : null;

          if (group.label !== null) {
            const round = group.roundGroup;
            const older = round !== null && !repeating && round < newestRound;
            if (round !== null && older && !expandedRounds.has(round)) {
              const holdsSelection = group.entries.some((e) => e.turn.id === selectedTurnId);
              return (
                <div key={`grp-${String(groupIndex)}`} className="flex shrink-0 items-center">
                  {lead}
                  <button type="button" {...part('turn-node', { state: { selected: holdsSelection } })} data-testid={`turn-line-round-${String(round)}`} aria-expanded="false" aria-pressed={holdsSelection}
                    onClick={() => { toggleRound(round); }}
                    className="flex flex-col items-center rounded-lg px-3 py-1.5 text-center transition-colors hover:bg-accent/60 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50">
                    <span {...part('badge', { variant: 'secondary', tone: 'neutral' })} className="flex size-6 items-center justify-center rounded-full bg-secondary text-2xs font-semibold tabular-nums text-muted-foreground">{`R${String(round)}`}</span>
                    <span className="mt-1.5 text-xs font-medium tabular-nums text-foreground">{tr('session.round', { round })}</span>
                    <span className="mt-0.5 text-3xs tabular-nums text-muted-foreground">{`${String(group.entries.length)} turns`}</span>
                  </button>
                </div>
              );
            }
            return (
              <div
                key={`grp-${String(groupIndex)}`}
                className="flex shrink-0 items-center"
              >
                {lead}
                <div role="group" aria-label={group.label} className="flex items-center gap-1">
                  {round !== null && older ? (
                    <button type="button" {...part('button', { variant: 'ghost', size: 'xs' })} data-testid={`turn-line-round-${String(round)}`} aria-expanded="true" onClick={() => { toggleRound(round); }}
                      className="mr-1 shrink-0 rounded-sm px-1 text-2xs font-medium tabular-nums text-muted-foreground transition-colors hover:text-foreground">
                      {group.label}
                    </button>
                  ) : (
                    <span className="mr-1 shrink-0 text-2xs font-medium tabular-nums text-muted-foreground">
                      {group.label}
                    </span>
                  )}
                  {group.entries.map((entry, innerIdx) => (
                    <div key={entry.turn.id} className="flex items-center gap-1">
                      {innerIdx > 0 ? connector(group.entries[innerIdx - 1]?.turn, entry.turn) : null}
                      {renderTurnNode(entry.turn, entry.index)}
                    </div>
                  ))}
                </div>
              </div>
            );
          }

          if (first === undefined) {
            return null;
          }
          return (
            <div
              key={first.turn.id}
              className="flex shrink-0 items-center"
            >
              {lead}
              {renderTurnNode(first.turn, first.index)}
            </div>
          );
        })}
      </div>
      {liveTurnId !== null && selectedTurnId !== null && selectedTurnId !== liveTurnId ? (
        <Button variant="ghost" size="sm" testId="turn-line-back-to-live" className="ml-2 shrink-0" onClick={() => { onSelectTurn(liveTurnId); }}>
          {tr('turnLine.backToLive')}
        </Button>
      ) : null}
      {isYoloOn(yolo) ? (
        <Badge tone="warning" variant="outline" testId="turn-line-yolo-badge" title={tr('turnLine.yoloBadge')} className="ml-2 shrink-0 gap-1">
          <Icon name="zap" className="size-3" aria-hidden="true" />
          YOLO
        </Badge>
      ) : null}
      {waitingTurn !== undefined ? (
        <Button variant="secondary" size="sm" testId="turn-line-gate-action" className="ml-2 shrink-0" onClick={() => { (onOpenGate ?? onSelectTurn)(waitingTurn.id); }}>
          {gateActionLabel(turnGateKind(session, waitingTurn))}
        </Button>
      ) : null}
    </div>
  );
}
