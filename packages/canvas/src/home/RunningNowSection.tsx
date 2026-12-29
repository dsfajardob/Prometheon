import { useMemo } from 'react';
import type { ReactElement } from 'react';
import type { AgentId, AgentProfile, ProjectId, Session, SessionId, SessionViewTab, TurnStatus } from '@prometheon/contracts';
import { computeRunningNowStrips, useAgentRosterStore } from '@prometheon/domain';
import { Annotation, IdenticonAvatar, SectionHeading, Segments, StatusIndicator, agentAvatarSrc, part, useAgentAvatarUrls, useI18n, useThemeSlot } from '@prometheon/ui';
import type { SegmentState, StatusShape } from '@prometheon/ui';
import { daemonAgentAvatarUrls } from '../agentAvatarUrls';
import { useMinuteNow } from './NeedsYouSection';
import { isTopSession } from './SessionsInside';
import { SessionsTable } from './SessionsTable';
import { SessionTiles } from './SessionTiles';
import { useWithProjectAgents } from './useProjectAgents';
import type { ProjectAgentsClient } from './useProjectAgents';

export interface AgentAvatarStackProps {
  readonly agentIds: readonly AgentId[];
  /** The profiles to read names and pictures from; the roster when left out. */
  readonly agents?: readonly AgentProfile[] | undefined;
  readonly size?: number | undefined;
  readonly max?: number | undefined;
  readonly testId?: string | undefined;
}

/** Small overlapping avatars of the agents named, at most `max`, then "+N". Nothing without agents. */
export function AgentAvatarStack(props: AgentAvatarStackProps): ReactElement | null {
  const { agentIds, size = 16, max = 4, testId } = props;
  const roster = useAgentRosterStore((state) => state.agents);
  const agents = props.agents ?? roster;
  const given = useAgentAvatarUrls();
  const urls = useMemo(() => given ?? daemonAgentAvatarUrls(), [given]);
  if (agentIds.length === 0) return null;
  const shown = agentIds.slice(0, max);
  const extra = agentIds.length - shown.length;
  return (
    <span data-testid={testId} className="inline-flex shrink-0 items-center -space-x-1">
      {shown.map((id) => {
        const agent = agents.find((a) => a.id === id);
        return (
          <IdenticonAvatar
            key={id}
            seed={id}
            name={agent?.name ?? id}
            avatarUrl={agentAvatarSrc(agent, urls)}
            size={size}
            className="rounded-full ring-1 ring-background"
            testId={testId === undefined ? undefined : `${testId}-${id}`}
          />
        );
      })}
      {extra > 0 ? <span className="pl-1.5 text-2xs tabular-nums text-muted-foreground">{`+${String(extra)}`}</span> : null}
    </span>
  );
}

/** Elapsed time to the minute, as the minute clock reads it: "12 min", "1 h 5 min", "3 d 2 h". */
export function formatElapsed(ms: number): string {
  const minutes = Math.floor(ms / 60_000);
  if (minutes < 1) return '< 1 min';
  if (minutes < 60) return `${String(minutes)} min`;
  const hours = Math.floor(minutes / 60);
  return hours < 24 ? `${String(hours)} h ${String(minutes % 60)} min` : `${String(Math.floor(hours / 24))} d ${String(hours % 24)} h`;
}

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

/** Maps a turn status into the segment state used by the turn progress meter. */
export function turnSegmentState(status: TurnStatus): SegmentState {
  switch (status) {
    case 'Done':
    case 'Skipped':
      return 'ran';
    case 'Running':
    case 'WaitingForYou':
      return 'current';
    case 'Failed':
    case 'Pending':
      return 'pending';
    default:
      return status satisfies never;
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
