import type { ReactElement } from 'react';
import type { AgentProfile, SessionId, SessionViewTab } from '@prometheon/contracts';
import type { RunningNowStrip } from '@prometheon/domain';
import { Segments, StatusIndicator, part, useI18n, useListHotkeys } from '@prometheon/ui';
import type { MessageKey } from '@prometheon/ui';
import type { RunningLine } from './runningLine';
import { AgentAvatarStack, RunningLineText, formatElapsed, turnSegmentState } from './runningNowPrimitives';

export interface SessionsTableProps {
  readonly strips: readonly RunningNowStrip[];
  readonly agents: readonly AgentProfile[];
  /** What each session's agents do now, by session id; a row without one keeps the line's room. */
  readonly lines?: ReadonlyMap<SessionId, RunningLine> | undefined;
  readonly onOpenSession: (sessionId: SessionId, tab?: SessionViewTab) => void;
}

/**
 * The table is laid out fixed: these widths hold whatever the cells say, and the session column
 * takes the rest, so a long title or a changing line never moves a column.
 */
const HEAD_COLUMNS: readonly { readonly key: MessageKey; readonly className: string }[] = [
  { key: 'workspacePages.col.session', className: 'px-3 py-2 text-xs font-medium text-muted-foreground' },
  { key: 'workspacePages.col.project', className: 'hidden w-28 px-3 py-2 text-xs font-medium text-muted-foreground sm:table-cell' },
  { key: 'flowGraph.timeline.agents', className: 'hidden w-72 px-3 py-2 text-xs font-medium text-muted-foreground md:table-cell' },
  { key: 'workspacePages.col.turns', className: 'w-28 px-3 py-2 text-xs font-medium text-muted-foreground' },
  { key: 'home.strip.time', className: 'w-24 px-3 py-2 text-right text-xs font-medium text-muted-foreground' },
];

/** Running sessions rendered as a dense table (`home.sessions: table`). */
export function SessionsTable(props: SessionsTableProps): ReactElement {
  const { strips, agents, lines, onOpenSession } = props;
  const { t } = useI18n();
  const { active: numbered, hotkeyFor } = useListHotkeys({
    count: strips.length,
    onSelect: (index): void => {
      const strip = strips[index];
      if (strip !== undefined) onOpenSession(strip.session.id);
    },
  });

  return (
    <div className="overflow-x-auto">
      <table
        {...part('table')}
        data-testid="home-running-table"
        aria-label={t('home.running')}
        className="w-full table-fixed border-collapse rounded-lg border border-border bg-card text-left text-mid text-card-foreground shadow-card"
      >
        <thead>
          <tr {...part('table-row')} className="border-b border-border">
            {HEAD_COLUMNS.map((col) => (
              <th key={col.key} scope="col" {...part('table-cell', { variant: 'head' })} className={col.className}>
                {t(col.key)}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {strips.map((strip, index) => {
            const { session } = strip;
            const percent = Math.round(strip.progressRatio * 100);
            const completedTurns = strip.turnDots.filter((dot) => dot.status === 'Done' || dot.status === 'Skipped').length;
            const hotkey = hotkeyFor(index);
            const lineId = `running-line-${session.id}`;

            return (
              <tr
                key={session.id}
                data-testid={`home-running-${session.id}`}
                {...part('table-row', { state: { current: session.status === 'Running' } })}
                className="border-b border-border last:border-b-0 transition-colors hover:bg-muted/50"
              >
                <td {...part('table-cell', { variant: 'body' })} className="px-3 py-2">
                  <div className="flex min-w-0 items-center gap-2">
                    {numbered && hotkey !== null ? (
                      <kbd
                        {...part('kbd')}
                        data-testid={`home-running-hotkey-${session.id}`}
                        className="shrink-0 rounded-xs border border-border bg-muted px-1 font-mono text-3xs tabular-nums text-muted-foreground"
                      >
                        {String(hotkey)}
                      </kbd>
                    ) : null}
                    <StatusIndicator shape={session.status === 'Running' ? 'running' : 'waiting'} className="shrink-0" />
                    <button
                      type="button"
                      {...part('button', { variant: 'link' })}
                      title={session.title}
                      aria-describedby={lineId}
                      onClick={(): void => { onOpenSession(session.id); }}
                      className="min-w-0 flex-1 cursor-pointer truncate rounded-sm text-left font-medium text-foreground transition-colors hover:text-primary focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
                    >
                      {session.title}
                    </button>
                  </div>
                </td>
                <td {...part('table-cell', { variant: 'body' })} className="hidden truncate px-3 py-2 text-xs text-muted-foreground sm:table-cell">
                  <span title={session.project_name}>{session.project_name}</span>
                </td>
                {/* The agents and what they do, the line cut to the column. */}
                <td {...part('table-cell', { variant: 'body' })} className="hidden px-3 py-2 md:table-cell">
                  <div className="flex min-w-0 items-center gap-2">
                    <AgentAvatarStack agentIds={strip.workingAgentIds} agents={agents} testId={`home-running-agents-${session.id}`} />
                    <RunningLineText id={lineId} line={lines?.get(session.id)} testId={`home-running-line-${session.id}`} className="flex-1" />
                  </div>
                </td>
                <td {...part('table-cell', { variant: 'body' })} className="px-3 py-2">
                  <Segments
                    as="span"
                    total={strip.turnDots.length}
                    completed={completedTurns}
                    cells={strip.turnDots.map((dot) => turnSegmentState(dot.status))}
                    valueNow={percent}
                    valueMax={100}
                    progressPercent={percent}
                    ariaLabel={t('home.running.percent', { percent })}
                    testId={`home-running-progress-${session.id}`}
                    className="h-1.5 w-20"
                    trackClassName="bg-muted"
                    fillClassName="bg-status-running"
                  />
                </td>
                <td {...part('table-cell', { variant: 'body' })} className="whitespace-nowrap px-3 py-2 text-right text-xs tabular-nums text-muted-foreground">
                  <span data-testid={`home-running-elapsed-${session.id}`} title={t('home.running.since')}>
                    {strip.elapsedMs === null ? null : formatElapsed(strip.elapsedMs)}
                  </span>
                </td>
              </tr>
            );
          })}
        </tbody>
      </table>
    </div>
  );
}
