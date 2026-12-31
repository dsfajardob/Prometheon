import type { ReactElement } from 'react';
import type {
  AgentProfile, SessionId, SessionStatus, SessionViewTab, ThemePartStatus, ThemeSlotValues,
} from '@prometheon/contracts';
import type { RunningNowStrip } from '@prometheon/domain';
import { Segments, StatusIndicator, part, useI18n } from '@prometheon/ui';
import type { RunningLine } from './runningLine';
import { AgentAvatarStack, RunningLineText, formatElapsed, turnSegmentState } from './runningNowPrimitives';

export interface SessionTilesProps {
  readonly strips: readonly RunningNowStrip[];
  readonly agents: readonly AgentProfile[];
  readonly columns: ThemeSlotValues['tiles.columns'];
  /** What each session's agents do now, by session id; a tile without one keeps the line's room. */
  readonly lines?: ReadonlyMap<SessionId, RunningLine> | undefined;
  readonly onOpenSession: (sessionId: SessionId, tab?: SessionViewTab) => void;
}

function tileGridClass(columns: ThemeSlotValues['tiles.columns']): string {
  switch (columns) {
    case 2: return 'grid grid-cols-1 gap-3 sm:grid-cols-2';
    case 3: return 'grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-3';
    case 4: return 'grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-4';
    default: return columns satisfies never;
  }
}

function sessionTileStatus(status: SessionStatus): ThemePartStatus<'session-tile'> {
  switch (status) {
    case 'Running':
    case 'Pausing':
    case 'BetweenRounds': return 'running';
    case 'NeedsYou':
    case 'BlockedNeedsYou':
    case 'StoppedAtLimit': return 'blocked';
    case 'Failed': return 'failed';
    case 'Completed': return 'done';
    case 'Paused':
    case 'Stopped':
    case 'Cancelled': return 'idle';
    default: return status satisfies never;
  }
}

/** Running sessions rendered as a 2-, 3-, or 4-column grid of `session-tile` cards (`home.sessions: tiles`). */
export function SessionTiles(props: SessionTilesProps): ReactElement {
  const { strips, agents, columns, lines, onOpenSession } = props;
  const { t } = useI18n();

  return (
    <ul data-testid="home-running-tiles" data-columns={String(columns)} className={tileGridClass(columns)}>
      {strips.map((strip, index) => {
        const { session } = strip;
        const percent = Math.round(strip.progressRatio * 100);
        const completedTurns = strip.turnDots.filter((dot) => dot.status === 'Done' || dot.status === 'Skipped').length;
        const attention = session.status === 'NeedsYou' || session.status === 'BlockedNeedsYou';
        const line = lines?.get(session.id);
        const lineId = `running-line-${session.id}`;

        return (
          <li
            key={session.id}
            data-testid={`home-running-${session.id}`}
            {...part('session-tile', {
              status: sessionTileStatus(session.status),
              state: { first: index === 0, last: index === strips.length - 1, attention },
            })}
            className="relative flex flex-col justify-between gap-3 rounded-lg border border-border bg-card p-3.5 text-card-foreground shadow-card transition-colors hover:border-border-strong"
          >
            <div className="flex items-start gap-2">
              <StatusIndicator shape={session.status === 'Running' ? 'running' : 'waiting'} className="mt-1 shrink-0" />
              <div className="min-w-0 flex-1">
                <button
                  type="button"
                  {...part('session-tile-title')}
                  // The button covers the tile, its line too: its hover text carries the line's.
                  title={line === undefined ? session.title : `${session.title}\n${line.title}`}
                  aria-describedby={lineId}
                  onClick={(): void => { onOpenSession(session.id); }}
                  className="block w-full min-w-0 cursor-pointer truncate rounded-sm text-left text-mid font-medium text-card-foreground transition-colors hover:text-primary focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50 after:absolute after:inset-0"
                >
                  {session.title}
                </button>
                <RunningLineText id={lineId} line={line} testId={`home-running-line-${session.id}`} className="mt-0.5" />
              </div>
              <span data-testid={`home-running-elapsed-${session.id}`} title={t('home.running.since')} className="shrink-0 text-xs tabular-nums text-muted-foreground">
                {strip.elapsedMs === null ? null : formatElapsed(strip.elapsedMs)}
              </span>
            </div>

            <div className="flex items-center justify-between gap-2">
              <span title={session.project_name} className="min-w-0 truncate text-xs text-muted-foreground">
                {session.project_name}
              </span>
              <AgentAvatarStack agentIds={strip.workingAgentIds} agents={agents} testId={`home-running-agents-${session.id}`} />
            </div>

            <Segments
              as="div"
              total={strip.turnDots.length}
              completed={completedTurns}
              cells={strip.turnDots.map((dot) => turnSegmentState(dot.status))}
              valueNow={percent}
              valueMax={100}
              progressPercent={percent}
              ariaLabel={t('home.running.percent', { percent })}
              testId={`home-running-progress-${session.id}`}
              className="h-1.5 w-full"
              trackClassName="bg-muted"
              fillClassName="bg-status-running"
            />
          </li>
        );
      })}
    </ul>
  );
}
