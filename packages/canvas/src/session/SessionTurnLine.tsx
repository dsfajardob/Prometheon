import type { ReactElement } from 'react';
import type { Session, SessionTurn, TurnId } from '@prometheon/contracts';
import { Diamond, Plus } from 'lucide-react';
import { formatDurationCompact, formatTokensCompact } from './sessionFormatters';

export interface SessionTurnLineProps {
  readonly session: Session;
  readonly selectedTurnId: TurnId | null;
  readonly onSelectTurn: (turnId: TurnId) => void;
  readonly onOpenAddTurn: () => void;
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
      return 'border-status-success bg-status-success text-primary-foreground';
    case 'Failed':
      return 'border-status-error bg-status-error text-primary-foreground';
    case 'Pending':
    case 'Skipped':
      return 'border-border-strong bg-secondary text-muted-foreground';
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
  readonly roundGroup: number | null;
  readonly entries: readonly { readonly turn: SessionTurn; readonly index: number }[];
}

function groupTurnsForDisplay(turns: readonly SessionTurn[]): readonly TurnGroup[] {
  const maxRound = turns.reduce((acc, t) => Math.max(acc, t.round), 0);
  const roundCounts = new Map<number, number>();
  for (const t of turns) {
    if (t.round > 0) {
      roundCounts.set(t.round, (roundCounts.get(t.round) ?? 0) + 1);
    }
  }

  const groups: TurnGroup[] = [];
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
  return groups;
}

export function SessionTurnLine(props: SessionTurnLineProps): ReactElement {
  const { session, selectedTurnId, onSelectTurn, onOpenAddTurn } = props;
  const groups = groupTurnsForDisplay(session.turns);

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
        onClick={() => {
          onSelectTurn(turn.id);
        }}
        className={
          isSelected
            ? 'group flex min-w-[96px] max-w-[136px] flex-col items-center rounded-lg border border-primary/50 bg-accent px-3 py-2 text-center shadow-2xs transition-colors'
            : 'group flex min-w-[92px] max-w-[136px] flex-col items-center rounded-lg border border-transparent px-3 py-2 text-center transition-colors hover:border-border hover:bg-accent/60'
        }
      >
        <span
          className={`flex h-7 w-7 items-center justify-center rounded-full border text-[11px] font-semibold tracking-tight tabular-nums ${getCircleClasses(turn)}`}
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
      className="flex shrink-0 items-center gap-2 overflow-x-auto border-b border-border bg-background px-4 py-2.5"
    >
      {session.yolo_enabled ? (
        <span className="shrink-0 rounded border border-status-warning/40 bg-status-warning/12 px-2 py-0.5 text-[10px] font-semibold tracking-wider text-status-warning">
          YOLO
        </span>
      ) : null}

      <div className="flex flex-1 items-center gap-1.5">
        {groups.map((group, groupIndex) => {
          const connector =
            groupIndex > 0 ? (
              <div
                key={`conn-grp-${String(groupIndex)}`}
                className="flex shrink-0 items-center gap-1 px-1 text-muted-foreground"
              >
                <span className="h-px w-4 bg-border" />
                <Diamond className="h-2.5 w-2.5 text-muted-foreground" />
                <span className="text-[10px] text-muted-foreground">auto</span>
                <span className="h-px w-4 bg-border" />
              </div>
            ) : null;

          if (group.roundGroup !== null) {
            return (
              <div
                key={`grp-${String(groupIndex)}`}
                className="flex shrink-0 items-center"
              >
                {connector}
                <div className="relative flex items-center gap-2 rounded-xl border border-dashed border-border-strong bg-muted/60 px-2.5 pb-1.5 pt-3.5">
                  <span className="absolute -top-2 left-3 bg-background px-1.5 text-[9px] font-semibold uppercase tracking-widest tabular-nums text-muted-foreground">
                    ROUND {String(group.roundGroup)}
                  </span>
                  {group.entries.map((entry, innerIdx) => (
                    <div key={entry.turn.id} className="flex items-center gap-1">
                      {innerIdx > 0 ? (
                        <span className="h-px w-4 border-t border-dashed border-border-strong" />
                      ) : null}
                      {renderTurnNode(entry.turn, entry.index)}
                    </div>
                  ))}
                </div>
              </div>
            );
          }

          const single = group.entries[0];
          if (single === undefined) {
            return null;
          }
          return (
            <div
              key={single.turn.id}
              className="flex shrink-0 items-center"
            >
              {connector}
              {renderTurnNode(single.turn, single.index)}
            </div>
          );
        })}

        <button
          type="button"
          data-testid="turn-line-add"
          onClick={onOpenAddTurn}
          title="Add personalized turn"
          className="ml-2 flex h-7 w-7 shrink-0 items-center justify-center rounded-full border border-dashed border-border-strong bg-card text-muted-foreground transition-colors hover:border-primary hover:text-foreground"
        >
          <Plus className="h-3.5 w-3.5" />
        </button>
      </div>
    </div>
  );
}
