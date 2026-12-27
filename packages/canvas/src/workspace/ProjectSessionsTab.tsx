import { useEffect, useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  AgentProfile,
  FlowGraph,
  Project,
  ProjectSpecSummary,
  Session,
  SessionId,
  SessionStatus,
  SessionViewTab,
} from '@prometheon/contracts';
import { useNavigationStore, useProjectStore } from '@prometheon/domain';
import type { EstimateApiClient, GitDeliveryApiClient, Spec003ApiClient } from '@prometheon/domain';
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
  getLocale,
  translate,
} from '@prometheon/ui';
import type { BadgeTone } from '@prometheon/ui';
import { ArrowRight, FileText, Layers, MessageSquare, Play } from 'lucide-react';
import { SessionsInsideCount, insideIndent, isTopSession, useOpenTrees, useSessionsInside, withRowsInside } from '../home/SessionsInside';
import { NewSessionModal } from '../session/NewSessionModal';
import { formatDateTimeStamp, formatSessionStand, formatSessionStop } from '../session/sessionFormatters';
import { formatUtcTimestamp } from './shared';

export interface ProjectSessionsTabProps {
  readonly project: Project;
  readonly sessions: readonly Session[];
  readonly specs?: readonly ProjectSpecSummary[] | undefined;
  readonly agents?: readonly AgentProfile[] | undefined;
  readonly flows?: readonly FlowGraph[] | undefined;
  readonly spec003Client?: Spec003ApiClient | undefined;
  /** Shows which identity each folder merges as in the new-session dialog. */
  readonly identityClient?: GitDeliveryApiClient | undefined;
  /** Reads the pre-run estimate in the new-session dialog. */
  readonly estimateClient?: EstimateApiClient | undefined;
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
    case 'BlockedNeedsYou':
      return 'warning';
    case 'Failed':
      return 'danger';
    case 'Running':
      return 'info';
    case 'Paused':
    case 'Pausing':
    case 'BetweenRounds':
    case 'Stopped':
    case 'Cancelled':
      return 'neutral';
    case 'StoppedAtLimit':
      return 'warning';
    default:
      return status satisfies never;
  }
}

function getSessionStatusLabel(status: SessionStatus): string {
  switch (status) {
    case 'NeedsYou':
      return 'Needs you';
    case 'BlockedNeedsYou':
      return 'Blocked: needs you';
    case 'StoppedAtLimit':
      return 'Stopped at limit';
    case 'BetweenRounds':
      return 'Between rounds';
    case 'Stopped':
    case 'Cancelled':
    case 'Completed':
    case 'Failed':
    case 'Running':
    case 'Paused':
    case 'Pausing':
      return status;
    default:
      return status satisfies never;
  }
}

/**
 * A session list's line for a session that repeats: where and why it stopped, or when its next
 * round starts while it waits between rounds. Null for any other session, whose row stays as it was.
 */
export function describeSessionRounds(session: Session): string | null {
  const stopped = formatSessionStop(session);
  if (stopped !== null) return stopped;
  const nextAt = session.status === 'BetweenRounds' ? session.repeat_state?.next_round_at_utc_ms : null;
  return nextAt == null ? null : translate(getLocale(), 'session.roundStarts', { round: Math.max(1, session.current_round) + 1, at: formatDateTimeStamp(nextAt) });
}

export function ProjectSessionsTab(
  props: ProjectSessionsTabProps,
): ReactElement {
  const {
    project,
    sessions,
    specs: propSpecs,
    agents = [],
    flows,
    spec003Client,
    identityClient,
    estimateClient,
    onOpenSession,
    onStartSession,
    onSessionCreated,
  } = props;

  const storeSpecs = useProjectStore((s) => s.specs);
  const effectiveSpecs = propSpecs ?? storeSpecs;
  const [isNewModalOpen, setIsNewModalOpen] = useState<boolean>(false);
  const [groupBySpec, setGroupBySpec] = useState<boolean>(false);

  // Archived sessions leave the everyday list; Show archived (kept with the sidebar's preferences) reads them.
  const showArchived = useNavigationStore((s) => s.archivedShownIn.includes('sessions'));
  const [archivedSessions, setArchivedSessions] = useState<readonly Session[]>([]);
  useEffect(() => {
    if (!showArchived || spec003Client === undefined) return undefined;
    let live = true;
    spec003Client.listSessions(project.id, { includeArchived: true }).then(
      (all) => { if (live) setArchivedSessions(all.filter((s) => s.archived_at_utc_ms != null)); },
      () => undefined,
    );
    return (): void => { live = false; };
  }, [showArchived, spec003Client, project.id]);
  const listed = useMemo<readonly Session[]>(
    () => (showArchived
      ? [...sessions, ...archivedSessions.filter((a) => !sessions.some((s) => s.id === a.id))]
      : sessions.filter((s) => s.archived_at_utc_ms == null)),
    [showArchived, sessions, archivedSessions],
  );

  const sessionsInside = useSessionsInside(listed);
  const [openTrees, toggleTree] = useOpenTrees();
  const specById = useMemo(() => new Map(effectiveSpecs.map((s) => [s.id, s])), [effectiveSpecs]);

  const projectSessions = useMemo<readonly Session[]>(
    () =>
      listed
        .filter((session) => session.project_id === project.id && isTopSession(session))
        .sort((a, b) => (b.updated_at_utc_ms !== a.updated_at_utc_ms ? b.updated_at_utc_ms - a.updated_at_utc_ms : b.created_at_utc_ms - a.created_at_utc_ms)),
    [listed, project.id],
  );

  const groups = useMemo(() => {
    if (!groupBySpec) return [{ key: '__all__', testId: 'project-sessions-list', label: '', items: projectSessions }];
    const bySpec = new Map<string, Session[]>();
    const unlinked: Session[] = [];
    for (const s of projectSessions) {
      if (s.spec_id != null && s.spec_id.length > 0) {
        const list = bySpec.get(s.spec_id) ?? [];
        list.push(s);
        bySpec.set(s.spec_id, list);
      } else unlinked.push(s);
    }
    const res = Array.from(bySpec.entries()).map(([specId, items]) => ({ key: specId, testId: `project-sessions-group-${specId}`, label: specById.get(specId)?.title ?? specId, items }));
    if (unlinked.length > 0) res.push({ key: '__unlinked__', testId: 'project-sessions-group-unlinked', label: 'Unlinked sessions', items: unlinked });
    return res;
  }, [groupBySpec, projectSessions, specById]);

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

  function renderSessionRow(session: Session): ReactElement {
    const doneTurns = session.turns.filter((t) => t.status === 'Done' || t.status === 'Skipped').length;
    const linkedSpec = session.spec_id != null ? specById.get(session.spec_id) : undefined;
    // The rounds line names its round, so it replaces the stand and the round count.
    const rounds = describeSessionRounds(session);
    return (
      <li key={session.id} data-testid={`project-session-row-${session.id}`} className={`flex flex-wrap items-center justify-between gap-3 py-3 pr-4 ${insideIndent(session)}${isTopSession(session) ? '' : ' bg-muted/50'}`}>
        <div className="flex min-w-0 flex-1 flex-col gap-1">
          <div className="flex min-w-0 flex-wrap items-center gap-2">
            <button type="button" data-testid={`project-session-open-${session.id}`} onClick={() => handleOpenSession(session.id)} className="min-w-0 cursor-pointer truncate rounded-sm text-left text-[13px] font-medium text-card-foreground transition-colors hover:text-primary focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50">{session.title}</button>
            <Badge tone={getSessionStatusTone(session.status)} testId={`project-session-status-${session.id}`}>{getSessionStatusLabel(session.status)}</Badge>
            {session.yolo_enabled ? <Badge tone="warning">YOLO</Badge> : null}
            {session.archived_at_utc_ms != null ? <span data-testid={`project-session-archived-${session.id}`} className="text-[11px] text-muted-foreground">{translate(getLocale(), 'session.archivedBadge')}</span> : null}
            {session.spec_id != null ? (
              <span data-testid={`project-session-spec-badge-${session.id}`} className="inline-flex items-center gap-1 rounded-sm bg-secondary px-1.5 py-0.5 text-[11px] font-medium text-secondary-foreground">
                <FileText className="size-3 text-muted-foreground" aria-hidden="true" />
                <span className="truncate">{linkedSpec?.title ?? session.spec_id}</span>
                {session.spec_version != null ? <span className="tabular-nums text-muted-foreground">{`v${String(session.spec_version)}`}</span> : null}
              </span>
            ) : null}
            <SessionsInsideCount inside={sessionsInside.get(session.id)} open={openTrees.has(session.id)} onToggle={() => { toggleTree(session.id); }} testId={`project-session-inside-${session.id}`} />
          </div>
          <div className="flex flex-wrap items-center gap-x-2.5 gap-y-0.5 text-[11px] tabular-nums text-muted-foreground">
            <span data-testid={`project-session-stand-${session.id}`}>{rounds ?? formatSessionStand(session)}</span>
            <span aria-hidden="true">·</span>
            <span>{`${String(doneTurns)}/${String(session.turns.length)} turns`}</span>
            <span aria-hidden="true">·</span>
            {rounds === null ? (
              <>
                <span data-testid={`project-session-round-${session.id}`}>{`Round ${String(session.current_round)}`}</span>
                <span aria-hidden="true">·</span>
              </>
            ) : null}
            <span data-testid={`project-session-updated-${session.id}`}>{`Updated ${formatUtcTimestamp(session.updated_at_utc_ms)}`}</span>
          </div>
        </div>
        <Button type="button" variant="ghost" size="sm" testId={`project-session-open-button-${session.id}`} onClick={() => handleOpenSession(session.id)}><span>Open</span><ArrowRight aria-hidden="true" /></Button>
      </li>
    );
  }

  return (
    <section data-testid="project-sessions-tab" className="prometheon-sidebar-scroll flex-1 overflow-y-auto text-foreground">
      <PageContainer width="wide" className="gap-5 [&>*]:max-w-5xl">
        <SectionHeading
          title="Sessions"
          count={projectSessions.length}
          actions={
            <div className="flex items-center gap-2">
              {spec003Client !== undefined ? (
                <label className="inline-flex cursor-pointer items-center gap-1.5 text-xs text-muted-foreground">
                  <input type="checkbox" className="size-3.5 accent-primary" data-testid="project-sessions-show-archived" checked={showArchived} onChange={(): void => { useNavigationStore.getState().toggleArchivedShown('sessions'); }} />
                  {translate(getLocale(), 'shell.sidebar.showArchived')}
                </label>
              ) : null}
              <Button type="button" variant={groupBySpec ? 'secondary' : 'ghost'} size="sm" testId="project-sessions-group-by-spec-toggle" ariaPressed={groupBySpec} onClick={() => setGroupBySpec((p) => !p)}>
                <Layers className="h-3.5 w-3.5" aria-hidden="true" /><span>Group by spec</span>
              </Button>
              <Button type="button" variant="primary" size="sm" testId="project-sessions-start-button" onClick={handleStartSession}>
                <Play className="h-3.5 w-3.5" aria-hidden="true" /><span>Start session</span>
              </Button>
            </div>
          }
        />

        {projectSessions.length === 0 ? (
          <Empty data-testid="project-sessions-empty" className="border border-border bg-card shadow-card">
            <EmptyHeader>
              <EmptyMedia variant="icon"><MessageSquare className="size-4" aria-hidden="true" /></EmptyMedia>
              <EmptyTitle>No sessions in {project.name}</EmptyTitle>
              <EmptyDescription>Start a session to run multi-turn work inside this workspace using its configured defaults.</EmptyDescription>
            </EmptyHeader>
          </Empty>
        ) : (
          <div data-testid={groupBySpec ? 'project-sessions-grouped' : undefined} className={groupBySpec ? 'space-y-4' : undefined}>
            {groups.map((group) => (
              <div key={group.key} data-testid={groupBySpec ? group.testId : undefined} className={groupBySpec ? 'space-y-1.5' : undefined}>
                {groupBySpec ? (
                  <div className="flex items-center gap-2 px-1 text-xs font-semibold text-foreground">
                    <span>{group.label}</span>
                    <span className="rounded-sm bg-secondary px-1.5 py-0.5 text-[11px] font-medium tabular-nums text-secondary-foreground">{group.items.length}</span>
                  </div>
                ) : null}
                <ul data-testid={!groupBySpec ? 'project-sessions-list' : undefined} className="divide-y divide-border rounded-lg border border-border bg-card shadow-card">
                  {withRowsInside(group.items, sessionsInside, openTrees).map(renderSessionRow)}
                </ul>
              </div>
            ))}
          </div>
        )}
      </PageContainer>

      {onStartSession === undefined ? (
        <NewSessionModal
          isOpen={isNewModalOpen}
          projects={[project]}
          defaultProjectId={project.id}
          specs={effectiveSpecs}
          agents={agents}
          flows={flows}
          spec003Client={spec003Client}
          identityClient={identityClient}
          estimateClient={estimateClient}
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
