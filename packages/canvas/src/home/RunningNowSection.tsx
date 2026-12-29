import { useMemo } from 'react';
import type { ReactElement } from 'react';
import type { AgentProfile, ProjectId, Session, SessionId, SessionViewTab, TurnStatus } from '@prometheon/contracts';
import { computeRunningNowStrips } from '@prometheon/domain';
import { Annotation, SectionHeading, Segments, StatusIndicator, part, useI18n, useThemeSlot } from '@prometheon/ui';
import type { StatusShape } from '@prometheon/ui';
import { useMinuteNow } from './NeedsYouSection';
import { isTopSession } from './SessionsInside';
import { SessionsTable } from './SessionsTable';
import { SessionTiles } from './SessionTiles';
import { AgentAvatarStack, formatElapsed, turnSegmentState } from './runningNowPrimitives';
import { useWithProjectAgents } from './useProjectAgents';
import type { ProjectAgentsClient } from './useProjectAgents';

export { AgentAvatarStack, formatElapsed, turnSegmentState } from './runningNowPrimitives';
export type { AgentAvatarStackProps } from './runningNowPrimitives';

function turnShape(status: TurnStatus): StatusShape {
  switch (status) {
    case 'Done': return 'done';
    case 'Running': return 'running';
    case 'WaitingForYou': return 'waiting';
    case 'Failed': return 'failed';
    case 'Skipped': return 'skipped';
    case 'Pending': return 'idle';
    default: return status satisfies never;
  }
}

export interface RunningNowSectionProps {
  readonly sessions: readonly Session[];
  readonly agents: readonly AgentProfile[];
  /** Reads the agents of the running sessions' projects, so their pictures show too. */
  readonly agentsClient?: ProjectAgentsClient | undefined;
  readonly onOpenSession: (sessionId: SessionId, tab?: SessionViewTab) => void;
}

/** "Running now": one plain row per session whose work goes on; left out when none does. */
export function RunningNowSection(props: RunningNowSectionProps): ReactElement | null {
  const { sessions, onOpenSession } = props;
  const now = useMinuteNow();
  const strips = useMemo(() => computeRunningNowStrips(sessions.filter(isTopSession), now), [sessions, now]);
  const projectIds = useMemo(
    () => [...new Set(strips.flatMap((s): ProjectId[] => (s.session.project_id === undefined || s.session.project_id === null ? [] : [s.session.project_id])))],
    [strips],
  );
  const agents = useWithProjectAgents(props.agents, projectIds, props.agentsClient);
  const { t } = useI18n();
  const homeLayout = useThemeSlot('home.layout');
  const presentation = useThemeSlot('home.sessions');
  const tileColumns = useThemeSlot('tiles.columns');
  if (strips.length === 0) return null;
  const liveNote = homeLayout === 'hero' ? null : (
    <Annotation
      anchor="home.live"
      count={strips.length}
      arrow="left"
      repeatsVisibleText
      testId="annotation-running-live"
    />
  );
  if (presentation === 'tiles' || presentation === 'table') {
    return (
      <section data-testid="home-section-running-now" data-sessions-presentation={presentation} aria-label={t('home.running')} className="space-y-1">
        <div className="flex flex-wrap items-center gap-2">
          <SectionHeading title={t('home.running')} count={strips.length} />
          {liveNote}
        </div>
        {presentation === 'tiles' ? (
          <SessionTiles strips={strips} agents={agents} columns={tileColumns} onOpenSession={onOpenSession} />
        ) : (
          <SessionsTable strips={strips} agents={agents} onOpenSession={onOpenSession} />
        )}
      </section>
    );
  }
  return (
    <section data-testid="home-section-running-now" data-sessions-presentation={presentation} aria-label={t('home.running')} className="space-y-1">
      <div className="flex flex-wrap items-center gap-2">
        <SectionHeading title={t('home.running')} count={strips.length} />
        {liveNote}
      </div>
      <ul>
        {strips.map((strip) => {
          const { session } = strip;
          const percent = Math.round(strip.progressRatio * 100);
          return (
            <li key={session.id} data-testid={`home-running-${session.id}`} className="flex items-center gap-3 rounded-md px-2 py-1.5 text-mid">
              <StatusIndicator shape={session.status === 'Running' ? 'running' : 'waiting'} />
              <button
                {...part('link')}
                type="button"
                title={session.title}
                onClick={(): void => { onOpenSession(session.id); }}
                className="min-w-0 flex-1 cursor-pointer truncate rounded-sm text-left font-medium text-foreground transition-colors hover:text-primary focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
              >
                {session.title}
              </button>
              <span className="hidden shrink-0 items-center gap-1 sm:flex" role="group" aria-label={t('home.running.turns', { title: session.title })}>
                {strip.turnDots.map((dot) => (
                  // The row's own dot is the one that pulses: the turn dots stay still.
                  <StatusIndicator key={dot.turnId} shape={turnShape(dot.status)} className="animate-none!" testId={`home-running-dot-${session.id}-${dot.turnId}`} />
                ))}
              </span>
              <AgentAvatarStack agentIds={strip.workingAgentIds} agents={agents} testId={`home-running-agents-${session.id}`} />
              <Segments
                as="span"
                total={strip.turnDots.length}
                completed={strip.turnDots.filter((dot) => dot.status === 'Done' || dot.status === 'Skipped').length}
                cells={strip.turnDots.map((dot) => turnSegmentState(dot.status))}
                valueNow={percent}
                valueMax={100}
                progressPercent={percent}
                ariaLabel={t('home.running.percent', { percent })}
                testId={`home-running-progress-${session.id}`}
                className="h-1 w-16 shrink-0"
                trackClassName="bg-muted"
                fillClassName="bg-status-running"
              />
              <span data-testid={`home-running-elapsed-${session.id}`} title={t('home.running.since')} className="w-14 shrink-0 text-right text-xs tabular-nums text-muted-foreground">
                {strip.elapsedMs === null ? null : formatElapsed(strip.elapsedMs)}
              </span>
            </li>
          );
        })}
      </ul>
    </section>
  );
}
