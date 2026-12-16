import { useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  AgentProfile,
  FlowGraph,
  Project,
  Session,
  SessionId,
  SessionStatus,
  SessionViewTab,
} from '@prometheon/contracts';
import { describeSessionStand, useNavigationStore } from '@prometheon/domain';
import type { Spec003ApiClient } from '@prometheon/domain';
import {
  Badge,
  Button,
  Empty,
  EmptyDescription,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
  PageContainer,
  SectionHeading,
} from '@prometheon/ui';
import type { BadgeTone } from '@prometheon/ui';
import { ArrowRight, MessageSquare, Play } from 'lucide-react';
import { NewSessionModal } from '../session/NewSessionModal';
import { formatUtcTimestamp } from './shared';

export interface ProjectSessionsTabProps {
  readonly project: Project;
  readonly sessions: readonly Session[];
  readonly agents?: readonly AgentProfile[] | undefined;
  readonly flows?: readonly FlowGraph[] | undefined;
  readonly spec003Client?: Spec003ApiClient | undefined;
  readonly onOpenSession?:
    | ((sessionId: SessionId, tab?: SessionViewTab) => void)
    | undefined;
  readonly onStartSession?: (() => void) | undefined;
  readonly onSessionCreated?: ((session: Session) => void) | undefined;
}

function getSessionStatusTone(status: SessionStatus): BadgeTone {
  switch (status) {
    case 'Completed':
      return 'success';
    case 'NeedsYou':
      return 'warning';
    case 'Failed':
      return 'danger';
    case 'Running':
      return 'info';
    case 'Paused':
      return 'neutral';
    default:
      return status satisfies never;
  }
}

function getSessionStatusLabel(status: SessionStatus): string {
  switch (status) {
    case 'NeedsYou':
      return 'Needs you';
    case 'Completed':
    case 'Failed':
    case 'Running':
    case 'Paused':
      return status;
    default:
      return status satisfies never;
  }
}

export function ProjectSessionsTab(
  props: ProjectSessionsTabProps,
): ReactElement {
  const {
    project,
    sessions,
    agents = [],
    flows,
    spec003Client,
    onOpenSession,
    onStartSession,
    onSessionCreated,
  } = props;

  const [isNewModalOpen, setIsNewModalOpen] = useState<boolean>(false);

  const projectSessions = useMemo<readonly Session[]>(
    () =>
      sessions
        .filter((session) => session.project_id === project.id)
        .sort((a, b) => {
          if (b.updated_at_utc_ms !== a.updated_at_utc_ms) {
            return b.updated_at_utc_ms - a.updated_at_utc_ms;
          }
          return b.created_at_utc_ms - a.created_at_utc_ms;
        }),
    [sessions, project.id],
  );

  function handleOpenSession(
    sessionId: SessionId,
    tab?: SessionViewTab,
  ): void {
    if (onOpenSession !== undefined) {
      onOpenSession(sessionId, tab);
      return;
    }
    useNavigationStore.getState().openSession(sessionId, tab);
  }

  function handleStartSession(): void {
    if (onStartSession !== undefined) {
      onStartSession();
      return;
    }
    setIsNewModalOpen(true);
  }

  return (
    <section
      data-testid="project-sessions-tab"
      className="prometheon-sidebar-scroll flex-1 overflow-y-auto text-foreground"
    >
      <PageContainer width="wide" className="gap-5 [&>*]:max-w-5xl">
        <SectionHeading
          title="Sessions"
          count={projectSessions.length}
          actions={
            <Button
              type="button"
              variant="primary"
              size="sm"
              testId="project-sessions-start-button"
              onClick={handleStartSession}
            >
              <Play className="h-3.5 w-3.5" aria-hidden="true" />
              <span>Start session</span>
            </Button>
          }
        />

        {projectSessions.length === 0 ? (
          <Empty
            data-testid="project-sessions-empty"
            className="border border-border bg-card shadow-card"
          >
            <EmptyHeader>
              <EmptyMedia variant="icon">
                <MessageSquare className="size-4" aria-hidden="true" />
              </EmptyMedia>
              <EmptyTitle>No sessions in {project.name}</EmptyTitle>
              <EmptyDescription>
                Start a session to run multi-turn work inside this workspace
                using its configured defaults.
              </EmptyDescription>
            </EmptyHeader>
          </Empty>
        ) : (
          <ul
            data-testid="project-sessions-list"
            className="divide-y divide-border rounded-lg border border-border bg-card shadow-card"
          >
            {projectSessions.map((session) => {
              const standSummary = describeSessionStand(session);
              const doneTurns = session.turns.filter(
                (turn) => turn.status === 'Done' || turn.status === 'Skipped',
              ).length;
              return (
                <li
                  key={session.id}
                  data-testid={`project-session-row-${session.id}`}
                  className="flex flex-wrap items-center justify-between gap-3 px-4 py-3"
                >
                  <div className="flex min-w-0 flex-1 flex-col gap-1">
                    <div className="flex min-w-0 flex-wrap items-center gap-2">
                      <button
                        type="button"
                        data-testid={`project-session-open-${session.id}`}
                        onClick={(): void => {
                          handleOpenSession(session.id);
                        }}
                        className="min-w-0 cursor-pointer truncate rounded-sm text-left text-[13px] font-medium text-card-foreground transition-colors hover:text-primary focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
                      >
                        {session.title}
                      </button>
                      <Badge
                        tone={getSessionStatusTone(session.status)}
                        testId={`project-session-status-${session.id}`}
                      >
                        {getSessionStatusLabel(session.status)}
                      </Badge>
                      {session.yolo_enabled ? (
                        <Badge tone="warning">YOLO</Badge>
                      ) : null}
                    </div>
                    <div className="flex flex-wrap items-center gap-x-2.5 gap-y-0.5 text-[11px] tabular-nums text-muted-foreground">
                      <span>{standSummary}</span>
                      <span aria-hidden="true">·</span>
                      <span>
                        {`${String(doneTurns)}/${String(session.turns.length)} turns`}
                      </span>
                      <span aria-hidden="true">·</span>
                      <span>{`Round ${String(session.current_round)}`}</span>
                      <span aria-hidden="true">·</span>
                      <span
                        data-testid={`project-session-updated-${session.id}`}
                      >
                        {`Updated ${formatUtcTimestamp(session.updated_at_utc_ms)}`}
                      </span>
                    </div>
                  </div>

                  <Button
                    type="button"
                    variant="ghost"
                    size="sm"
                    testId={`project-session-open-button-${session.id}`}
                    onClick={(): void => {
                      handleOpenSession(session.id);
                    }}
                  >
                    <span>Open</span>
                    <ArrowRight aria-hidden="true" />
                  </Button>
                </li>
              );
            })}
          </ul>
        )}
      </PageContainer>

      {onStartSession === undefined ? (
        <NewSessionModal
          isOpen={isNewModalOpen}
          projects={[project]}
          defaultProjectId={project.id}
          agents={agents}
          flows={flows}
          spec003Client={spec003Client}
          onClose={(): void => {
            setIsNewModalOpen(false);
          }}
          onCreated={(created): void => {
            setIsNewModalOpen(false);
            if (onSessionCreated !== undefined) {
              onSessionCreated(created);
              return;
            }
            handleOpenSession(created.id, 'graph');
          }}
        />
      ) : null}
    </section>
  );
}
