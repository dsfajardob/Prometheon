import { useEffect, useMemo } from 'react';
import type { ReactElement } from 'react';
import { isCardWorkStep, stepAfterCadence, stepSegment, stepWaitsForMe } from '@prometheon/contracts';
import type { FlowTurnDef, GateKind, Session, SessionTurn, TurnId, YoloConfig } from '@prometheon/contracts';
import { isAutoGate, isYoloOn, sessionYoloSwitches, useSessionStore, withYoloFlips } from '@prometheon/domain';
import { Badge } from '@prometheon/ui';
import { Diamond, Zap } from 'lucide-react';
import { formatDurationCompact, formatTokensCompact, sessionRepeat } from './sessionFormatters';

export interface SessionTurnLineProps {
  readonly session: Session;
  readonly selectedTurnId: TurnId | null;
  readonly onSelectTurn: (turnId: TurnId) => void;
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

/** The gate between two turns: the one `prev` waits for after it, else the one `next` waits for before it. */
function gateBetween(session: Session, prev: SessionTurn | undefined, next: SessionTurn): GateKind | null {
  const prevGate = prev === undefined ? null : (session.launch_snapshot?.flow.turns.find((t) => t.id === prev.step_id)?.gate?.kind ?? null);
  const after = prevGate !== 'pre_turn_wait_for_me' ? prevGate : null;
  const before = turnGateKind(session, next);
  if (after !== null) return after;
  return before === 'pre_turn_wait_for_me' ? before : null;
}

function GateConnector(props: { readonly kind: GateKind | null; readonly auto: boolean; readonly testId: string }): ReactElement {
  const { kind, auto, testId } = props;
  if (kind === null) return <span className="h-px w-4 shrink-0 bg-border" />;
  const title = auto ? 'YOLO decides this stop by itself' : 'Waits for you';
  return (
    <span data-testid={testId} data-gate-kind={kind} data-auto={auto ? 'true' : 'false'} title={title} className="flex shrink-0 items-center gap-1 px-1">
      <span className="h-px w-3 bg-border" />
      <Diamond aria-hidden="true" className={auto ? 'size-2.5 fill-status-warning/25 text-status-warning' : 'size-2.5 text-muted-foreground'} />
      {auto ? <span className="text-[10px] font-medium text-status-warning">auto</span> : <span className="sr-only">{title}</span>}
      <span className="h-px w-3 bg-border" />
    </span>
  );
}

function deriveTurnCircleBadge(turn: SessionTurn, index: number): string {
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

function getCircleClasses(turn: SessionTurn): string {
  switch (turn.status) {
    case 'Done':
    case 'Running':
    case 'WaitingForYou':
      return 'bg-status-success text-primary-solid-foreground';
    case 'Failed':
      return 'bg-status-error text-primary-solid-foreground';
    case 'Pending':
    case 'Skipped':
      return 'bg-secondary text-muted-foreground';
    default: {
      const unreachable: never = turn.status;
      return unreachable;
    }
  }
}

function getTurnSubtitle(turn: SessionTurn, session: Session): string {
  const totalTokens = turn.tokens.input_tokens + turn.tokens.output_tokens;
  if (turn.duration_ms > 0 && totalTokens > 0) {
    return `${formatDurationCompact(turn.duration_ms)} · ${formatTokensCompact(totalTokens)} tokens`;
  }
  if (turn.duration_ms > 0) {
    return formatDurationCompact(turn.duration_ms);
  }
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

interface TurnGroup {
  readonly label: string | null;
  readonly entries: readonly { readonly turn: SessionTurn; readonly index: number }[];
}

const PLACE_ORDER: readonly StepPlace[] = ['before', 'main', 'each_round', 'session_end'];

/** The group heading of each place; the rounds are headed by the session's round. */
function placeLabel(place: StepPlace, round: number): string {
  switch (place) {
    case 'before':
      return 'Before';
    case 'main':
      return `Round ${String(round)}`;
    case 'each_round':
      return 'After each round';
    case 'session_end':
      return 'At end';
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
    return entries.length > 0 ? [{ label: placeLabel(place, round), entries }] : [];
  });
}

/**
 * The turns in display groups. A session that repeats runs its steps again each round, with the
 * same turns: they are one group under `repeatingRound`, the session's round.
 */
function groupTurnsForDisplay(turns: readonly SessionTurn[], repeatingRound: number | null): readonly TurnGroup[] {
  if (repeatingRound !== null) {
    return turns.length > 0 ? [{ label: `Round ${String(repeatingRound)}`, entries: turns.map((turn, index) => ({ turn, index })) }] : [];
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
  return groups.map((group) => ({ label: group.roundGroup === null ? null : `Round ${String(group.roundGroup)}`, entries: group.entries }));
}

export function SessionTurnLine(props: SessionTurnLineProps): ReactElement {
  const { session, selectedTurnId, onSelectTurn } = props;
  const groups = groupTurnsByPlace(session) ?? groupTurnsForDisplay(session.turns, sessionRepeat(session) !== null ? Math.max(1, session.current_round) : null);
  const yolo = useLiveYolo(session);
  const connector = (prev: SessionTurn | undefined, next: SessionTurn): ReactElement => {
    const kind = gateBetween(session, prev, next);
    return <GateConnector kind={kind} auto={isAutoGate(kind, yolo)} testId={`turn-line-gate-${next.id}`} />;
  };
  // Keep the turn line, and every view under it, live while the session is open.
  useEffect(
    () => useSessionStore.getState().watchSession(session.id),
    [session.id],
  );

  const renderTurnNode = (turn: SessionTurn, index: number): ReactElement => {
    const isSelected = turn.id === selectedTurnId;
    const badge = deriveTurnCircleBadge(turn, index);
    const displayName = deriveTurnDisplayName(turn);
    const subtitle = getTurnSubtitle(turn, session);

    return (
      <button
        key={turn.id}
        type="button"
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
        <span
          className={`flex size-6 items-center justify-center rounded-full text-[11px] font-semibold tracking-tight tabular-nums ${getCircleClasses(turn)}`}
        >
          {badge}
        </span>
        <span className="mt-1.5 line-clamp-1 text-xs font-medium text-foreground">
          {displayName}
        </span>
        <span className="mt-0.5 line-clamp-2 text-[10px] leading-tight tabular-nums text-muted-foreground">
          {subtitle}
        </span>
      </button>
    );
  };

  return (
    <div
      data-testid="session-turn-line"
      className="flex shrink-0 items-center overflow-x-auto px-4 py-1.5"
    >
      <div className="flex flex-1 items-center gap-1.5">
        {groups.map((group, groupIndex) => {
          const first = group.entries[0];
          const prevTurn = groups[groupIndex - 1]?.entries.at(-1)?.turn;
          const lead = groupIndex > 0 && first !== undefined ? connector(prevTurn, first.turn) : null;

          if (group.label !== null) {
            return (
              <div
                key={`grp-${String(groupIndex)}`}
                className="flex shrink-0 items-center"
              >
                {lead}
                <div role="group" aria-label={group.label} className="flex items-center gap-1">
                  <span className="mr-1 shrink-0 text-[11px] font-medium tabular-nums text-muted-foreground">
                    {group.label}
                  </span>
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
      {isYoloOn(yolo) ? (
        <Badge tone="warning" variant="outline" testId="turn-line-yolo-badge" title="YOLO decides the stops marked auto" className="ml-2 shrink-0 gap-1">
          <Zap className="size-3" aria-hidden="true" />
          YOLO
        </Badge>
      ) : null}
    </div>
  );
}
