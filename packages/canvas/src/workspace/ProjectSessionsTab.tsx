import { useEffect, useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  AgentProfile,
  FlowGraph,
  Project,
  ProjectSpecSummary,
  Session,
  SessionId,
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
  Icon,
  PageContainer,
  SectionHeading,
  getLocale,
  part,
  translate,
  useI18n,
} from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import { SessionDuration } from '../components/SessionDuration';
import { SessionFailureLine } from '../session/SessionFailureBanner';
import { SessionsInsideCount, insideIndent, isTopSession, useOpenTrees, useSessionsInside, withRowsInside } from '../home/SessionsInside';
import { NewSessionModal } from '../session/NewSessionModal';
import { describeSessionRounds } from '../session/describeSessionRounds';
import { formatSessionStand, formatSessionStatusLabel, getSessionStatusTone } from '../session/sessionFormatters';
import { formatUtcTimestamp } from './shared';
import { STATE_GROUP_WORDS, filterByStateGroup, stateChips } from './sessionStateFilter';
import type { SessionStateGroup } from './sessionStateFilter';

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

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

export { describeSessionRounds } from '../session/describeSessionRounds';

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
  useI18n();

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

  // State chips only on a list long enough to need them; the choice lives in this view only, so a
  // reload shows every session again. A chosen state that no session holds any more shows all.
  const chips = useMemo(() => stateChips(projectSessions), [projectSessions]);
  const [chosenState, setChosenState] = useState<SessionStateGroup | null>(null);
  const shownState = chosenState !== null && chips.includes(chosenState) ? chosenState : null;
  const shownSessions = useMemo(() => filterByStateGroup(projectSessions, shownState), [projectSessions, shownState]);

  const groups = useMemo(() => {
    if (!groupBySpec) return [{ key: '__all__', testId: 'project-sessions-list', label: '', items: shownSessions }];
    const bySpec = new Map<string, Session[]>();
    const unlinked: Session[] = [];
    for (const s of shownSessions) {
      if (s.spec_id != null && s.spec_id.length > 0) {
        const list = bySpec.get(s.spec_id) ?? [];
        list.push(s);
        bySpec.set(s.spec_id, list);
      } else unlinked.push(s);
    }
    const res = Array.from(bySpec.entries()).map(([specId, items]) => ({ key: specId, testId: `project-sessions-group-${specId}`, label: specById.get(specId)?.title ?? specId, items }));
    if (unlinked.length > 0) res.push({ key: '__unlinked__', testId: 'project-sessions-group-unlinked', label: tr('projectSessions.unlinked'), items: unlinked });
    return res;
  }, [groupBySpec, shownSessions, specById]);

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
            <button type="button" {...part('link')} data-testid={`project-session-open-${session.id}`} onClick={() => handleOpenSession(session.id)} className="min-w-0 cursor-pointer truncate rounded-sm text-left text-mid font-medium text-card-foreground transition-colors hover:text-primary focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50">{session.title}</button>
            <Badge tone={getSessionStatusTone(session.status)} testId={`project-session-status-${session.id}`}>{formatSessionStatusLabel(session.status)}</Badge>
            {session.yolo_enabled ? <Badge tone="warning">YOLO</Badge> : null}
            {session.archived_at_utc_ms != null ? <span data-testid={`project-session-archived-${session.id}`} className="text-2xs text-muted-foreground">{translate(getLocale(), 'session.archivedBadge')}</span> : null}
            {session.spec_id != null ? (
              <span {...part('chip')} data-testid={`project-session-spec-badge-${session.id}`} className="inline-flex items-center gap-1 rounded-sm bg-secondary px-1.5 py-0.5 text-2xs font-medium text-secondary-foreground">
                <Icon name="file-text" className="size-3 text-muted-foreground" aria-hidden="true" />
                <span className="truncate">{linkedSpec?.title ?? session.spec_id}</span>
                {session.spec_version != null ? <span className="tabular-nums text-muted-foreground">{`v${String(session.spec_version)}`}</span> : null}
              </span>
            ) : null}
            <SessionsInsideCount inside={sessionsInside.get(session.id)} open={openTrees.has(session.id)} onToggle={() => { toggleTree(session.id); }} testId={`project-session-inside-${session.id}`} />
          </div>
          <div className="flex flex-wrap items-center gap-x-2.5 gap-y-0.5 text-2xs tabular-nums text-muted-foreground">
            <span data-testid={`project-session-stand-${session.id}`}>{rounds ?? formatSessionStand(session)}</span>
            <span aria-hidden="true">·</span>
            <span>{tr('projectSessions.turns', { done: doneTurns, total: session.turns.length })}</span>
            <span aria-hidden="true">·</span>
            <SessionDuration session={session} testId={`project-session-duration-${session.id}`} />
            <span aria-hidden="true">·</span>
            {rounds === null ? (
              <>
                <span data-testid={`project-session-round-${session.id}`}>{tr('session.round', { round: session.current_round })}</span>
                <span aria-hidden="true">·</span>
              </>
            ) : null}
            <span data-testid={`project-session-updated-${session.id}`}>{tr('projectSessions.updated', { time: formatUtcTimestamp(session.updated_at_utc_ms) })}</span>
          </div>
          <SessionFailureLine session={session} testId={`project-session-failure-${session.id}`} />
        </div>
        <Button type="button" variant="ghost" size="sm" testId={`project-session-open-button-${session.id}`} onClick={() => handleOpenSession(session.id)}><span>{tr('flows.open')}</span><Icon name="arrow-right" aria-hidden="true" /></Button>
      </li>
    );
  }

  return (
    <section data-testid="project-sessions-tab" className="prometheon-sidebar-scroll min-h-0 flex-1 overflow-y-auto text-foreground">
      <PageContainer width="wide" className="gap-5 [&>*]:max-w-5xl">
        <SectionHeading
          title={tr('project.tab.sessions')}
          count={shownSessions.length}
          className={chips.length > 0 ? 'flex-wrap' : undefined}
          actions={
            <div className="flex items-center gap-2">
              {chips.length > 0 ? (
                <div role="group" aria-label={tr('projectSessions.filterByState')} data-testid="project-sessions-state-chips" className="flex items-center gap-1">
                  {chips.map((group) => {
                    const pressed = group === shownState;
                    return (
                      <button
                        key={group}
                        {...part('chip', { state: { pressed, selected: pressed } })}
                        type="button"
                        data-testid={`project-sessions-state-${group}`}
                        aria-pressed={pressed}
                        onClick={(): void => { setChosenState(pressed ? null : group); }}
                        className={`inline-flex h-6 cursor-pointer items-center rounded-pill px-2.5 text-xs font-medium transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50 ${pressed ? 'bg-primary/14 text-foreground' : 'bg-muted/60 text-muted-foreground hover:bg-accent hover:text-accent-foreground'}`}
                      >
                        {formatSessionStatusLabel(STATE_GROUP_WORDS[group])}
                      </button>
                    );
                  })}
                </div>
              ) : null}
              {spec003Client !== undefined ? (
                <label className="inline-flex cursor-pointer items-center gap-1.5 text-xs text-muted-foreground">
                  <input {...part('checkbox')} type="checkbox" className="size-3.5 accent-primary" data-testid="project-sessions-show-archived" checked={showArchived} onChange={(): void => { useNavigationStore.getState().toggleArchivedShown('sessions'); }} />
                  {translate(getLocale(), 'shell.sidebar.showArchived')}
                </label>
              ) : null}
              <Button type="button" variant={groupBySpec ? 'secondary' : 'ghost'} size="sm" testId="project-sessions-group-by-spec-toggle" ariaPressed={groupBySpec} onClick={() => setGroupBySpec((p) => !p)}>
                <Icon name="layers" className="h-3.5 w-3.5" aria-hidden="true" /><span>{tr('projectSessions.groupBySpec')}</span>
              </Button>
              <Button type="button" variant="primary" size="sm" testId="project-sessions-start-button" onClick={handleStartSession}>
                <Icon name="play" className="h-3.5 w-3.5" aria-hidden="true" /><span>{tr('newSession.start')}</span>
              </Button>
            </div>
          }
        />

        {projectSessions.length === 0 ? (
          <Empty data-testid="project-sessions-empty" artSlot="empty.sessions" className="border border-border bg-card shadow-card">
            <EmptyHeader>
              <EmptyMedia variant="icon"><Icon name="message-square" className="size-4" aria-hidden="true" /></EmptyMedia>
              <EmptyTitle>{tr('projectSessions.emptyTitle', { project: project.name })}</EmptyTitle>
              <EmptyDescription>{tr('projectSessions.emptyBody')}</EmptyDescription>
            </EmptyHeader>
          </Empty>
        ) : (
          <div data-testid={groupBySpec ? 'project-sessions-grouped' : undefined} className={groupBySpec ? 'space-y-4' : undefined}>
            {groups.map((group) => (
              <div key={group.key} data-testid={groupBySpec ? group.testId : undefined} className={groupBySpec ? 'space-y-1.5' : undefined}>
                {groupBySpec ? (
                  <div className="flex items-center gap-2 px-1 text-xs font-semibold text-foreground">
                    <span>{group.label}</span>
                    <span {...part('badge', { variant: 'secondary' })} className="rounded-sm bg-secondary px-1.5 py-0.5 text-2xs font-medium tabular-nums text-secondary-foreground">{group.items.length}</span>
                  </div>
                ) : null}
                <ul {...part('card')} data-testid={!groupBySpec ? 'project-sessions-list' : undefined} className="divide-y divide-border rounded-lg border border-border bg-card shadow-card">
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
