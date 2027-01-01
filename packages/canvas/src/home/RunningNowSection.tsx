import { useEffect, useMemo } from 'react';
import type { ReactElement } from 'react';
import type { AgentProfile, ProjectId, Session, SessionId, SessionViewTab, TurnStatus } from '@prometheon/contracts';
import { computeRunningNowStrips, sessionAtWork, useRunningLinesStore, useSessionStore } from '@prometheon/domain';
import type { RunningLinesReader, RunningLinesStream } from '@prometheon/domain';
import { Annotation, SectionHeading, Segments, StatusIndicator, part, useI18n, useThemeSlot } from '@prometheon/ui';
import type { StatusShape } from '@prometheon/ui';
import { useMinuteNow } from './NeedsYouSection';
import { isTopSession } from './SessionsInside';
import { SessionsTable } from './SessionsTable';
import { SessionTiles } from './SessionTiles';
import { runningLine } from './runningLine';
import type { RunningLine } from './runningLine';
import { SessionDuration } from '../components/SessionDuration';
import { AgentAvatarStack, RunningLineText, turnSegmentState } from './runningNowPrimitives';
import { useWithProjectAgents } from './useProjectAgents';
import type { ProjectAgentsClient } from './useProjectAgents';

export { AgentAvatarStack, turnSegmentState } from './runningNowPrimitives';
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
  /** Reads the agents at work for each session's line; the app's session client when left out. */
  readonly linesReader?: RunningLinesReader | undefined;
  /** Says when to read the lines again; the app's event stream when left out. */
  readonly linesStream?: RunningLinesStream | undefined;
}

/**
 * Each running session's line, by session id: what the agents at work in it, or in the sessions
 * inside it, do now. The reader is the app's own (none in a test that gives none): it is read
 * only while a session runs, and never followed per agent.
 */
function useRunningLines(
  props: Pick<RunningNowSectionProps, 'sessions' | 'linesReader' | 'linesStream'>,
  strips: ReturnType<typeof computeRunningNowStrips>,
  agents: readonly AgentProfile[],
  now: number,
): ReadonlyMap<SessionId, RunningLine> {
  const { t } = useI18n();
  const appClient = useSessionStore((state) => state.client);
  const appStream = useSessionStore((state) => state.eventStreamClient);
  const getWatchActive = props.linesReader?.getWatchActive ?? appClient?.getWatchActive;
  const reader = useMemo((): RunningLinesReader | null => (getWatchActive === undefined ? null : { getWatchActive }), [getWatchActive]);
  const stream = props.linesStream ?? appStream;
  const running = strips.length > 0;
  useEffect(() => {
    if (!running || reader === null || stream === null) return undefined;
    return useRunningLinesStore.getState().start(reader, stream);
  }, [running, reader, stream]);
  const bySession = useRunningLinesStore((state) => state.bySession);
  const lastSeen = useRunningLinesStore((state) => state.lastSeen);
  const stale = useRunningLinesStore((state) => state.stale);
  const { sessions } = props;
  return useMemo(() => {
    const inside = new Map<SessionId, SessionId[]>();
    for (const session of sessions) {
      const top = session.child_of?.top_session_id;
      if (top != null) inside.set(top, [...(inside.get(top) ?? []), session.id]);
    }
    return new Map(strips.map((strip): [SessionId, RunningLine] => {
      const id = strip.session.id;
      const atWork = sessionAtWork({ bySession, lastSeen, stale }, [id, ...(inside.get(id) ?? [])]);
      const names = strip.workingAgentIds.map((agentId) => agents.find((agent) => agent.id === agentId)?.name ?? agentId);
      return [id, runningLine(atWork, names, t, now)];
    }));
  }, [sessions, strips, agents, bySession, lastSeen, stale, t, now]);
}

/** "Running now": one plain row per session whose work goes on, with what its agents do; left out when none does. */
export function RunningNowSection(props: RunningNowSectionProps): ReactElement | null {
  const { sessions, onOpenSession } = props;
  // Home's minute moves a quiet agent's line from Starting to Working; each row's duration ticks on
  // the shared clock by itself, so the strips need no time of their own.
  const now = useMinuteNow();
  const strips = useMemo(() => computeRunningNowStrips(sessions.filter(isTopSession), 0), [sessions]);
  const projectIds = useMemo(
    () => [...new Set(strips.flatMap((s): ProjectId[] => (s.session.project_id === undefined || s.session.project_id === null ? [] : [s.session.project_id])))],
    [strips],
  );
  const agents = useWithProjectAgents(props.agents, projectIds, props.agentsClient);
  const lines = useRunningLines(props, strips, agents, now);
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
          <SessionTiles strips={strips} agents={agents} columns={tileColumns} lines={lines} onOpenSession={onOpenSession} />
        ) : (
          <SessionsTable strips={strips} agents={agents} lines={lines} onOpenSession={onOpenSession} />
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
          const lineId = `running-line-${session.id}`;
          return (
            <li key={session.id} data-testid={`home-running-${session.id}`} className="flex items-center gap-3 rounded-md px-2 py-1.5 text-mid">
              <StatusIndicator shape={session.status === 'Running' ? 'running' : 'waiting'} />
              {/* The title takes what it needs up to two fifths of the row; the line takes the rest. */}
              <button
                {...part('link')}
                type="button"
                title={session.title}
                aria-describedby={lineId}
                onClick={(): void => { onOpenSession(session.id); }}
                className="min-w-0 max-w-2/5 shrink-0 cursor-pointer truncate rounded-sm text-left font-medium text-foreground transition-colors hover:text-primary focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
              >
                {session.title}
              </button>
              <RunningLineText id={lineId} line={lines.get(session.id)} testId={`home-running-line-${session.id}`} className="flex-1" />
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
              <SessionDuration session={session} testId={`home-running-elapsed-${session.id}`} className="min-w-14 text-right text-xs text-muted-foreground" />
            </li>
          );
        })}
      </ul>
    </section>
  );
}
