import { Suspense, lazy, useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  AgentProfile,
  BrowseDirectoryResponse,
  CheckDirectoryResponse,
  CreateProjectRequest,
  FlowGraph,
  FlowId,
  FlowSummary,
  PictureRequest,
  Project,
  ProjectId,
  Session,
  SessionId,
  SessionViewTab,
} from '@prometheon/contracts';
import {
  createPictureRequestApiClient,
  differingFolders,
  useAttentionStore,
  usePictureRequestStore,
} from '@prometheon/domain';
import type {
  AttentionResolutionDecision,
  AttentionRow,
  BuilderApiClient,
  GitDeliveryApiClient,
  HarnessConfigApiClient,
  InstantiateTemplateResponse,
  PictureRequestApiClient,
  PlatformApiClient,
  Spec002ApiClient,
} from '@prometheon/domain';
import {
  ActionMenu,
  Button,
  DropdownMenuItem,
  ErrorBanner,
  Icon,
  PageContainer,
  PageHeader,
  useI18n,
  useThemeSlot,
} from '@prometheon/ui';
import type { CreateFolderOptions } from '@prometheon/ui';
const LazyPictureRequestDialog = lazy(() =>
  import('../session/PictureRequestDialog').then((mod) => ({ default: mod.PictureRequestDialog })),
);
import type { ActivityCalendarClient } from './ActivityCalendarSection';
import { resolveApiBaseUrl } from '../origin';
import type { FlowsStartWith } from '../flows/FlowsOverviewPage';
import { RunningNowSection } from './RunningNowSection';
import { CommitIdentityChip } from './CommitIdentityChip';
import { NeedsYouSection } from './NeedsYouSection';
import { BrowserOnlyNotificationsNotice } from '../platform/PlatformServicesPanel';
import { WhatHappenedSection } from './WhatHappenedSection';
import { BuilderStarter } from './BuilderStarter';
import { ContinueSection } from './ContinueSection';
import { FlowsSection } from './FlowsSection';
import { HomeHero } from './HomeHero';
import { Last30DaysSection } from './Last30DaysSection';
import { AddProjectModalHost, useProjectEditor } from './NewProjectForm';
import { ProjectsSection } from './ProjectsSection';
import { useHomeOverview } from './useHomeOverview';

export { HomeStrip } from './HomeStrip';

export interface HomeOverviewPageProps {
  /** The daemon client of the 30-day strip; without one (tests) the strip is computed here. */
  readonly dashboardClient?: Pick<Spec002ApiClient, 'getHomeStrip'> | undefined;
  /** Reads a project's agents, for the pictures of Running now's project agents. */
  readonly agentsClient?: Pick<Spec002ApiClient, 'listAgents'> | undefined;
  /** Opens the compare page; without it Home offers no comparison. */
  readonly onOpenCompare?: (() => void) | undefined;
  /** The daemon client of the activity calendar; without one no calendar is shown. */
  readonly activityClient?: ActivityCalendarClient | undefined;
  readonly sessions: readonly Session[];
  readonly agents: readonly AgentProfile[];
  readonly projects: readonly Project[];
  readonly activeProjectId?: ProjectId | null | undefined;
  readonly loadingProjects?: boolean | undefined;
  readonly projectErrorMessage?: string | null | undefined;
  readonly projectFieldErrors?: Readonly<Record<string, string>> | undefined;
  readonly onOpenNewSession?: (() => void) | undefined;
  readonly onOpenSession: (
    sessionId: SessionId,
    tab?: SessionViewTab,
  ) => void;
  readonly onResolveAttention?:
    | ((
        item: AttentionRow,
        decision: AttentionResolutionDecision,
      ) => void | Promise<void>)
    | undefined;
  readonly onOpenProject: (projectId: ProjectId) => void | Promise<void>;
  /** Shell-level explorer trigger for opening/creating a project; standalone Home falls back to its local host. */
  readonly onAddProject?: (() => void) | undefined;
  readonly onCreateProject: (
    req: CreateProjectRequest,
  ) => Promise<Project | null | void>;
  readonly onDeleteProject: (
    projectId: ProjectId,
  ) => Promise<boolean | void> | void;
  readonly onClearProjectErrors?: (() => void) | undefined;
  readonly onBrowseDirectory?:
    | ((
        path?: string,
        includeHidden?: boolean,
      ) => Promise<BrowseDirectoryResponse>)
    | undefined;
  readonly onCheckDirectory?:
    | ((path: string) => Promise<CheckDirectoryResponse>)
    | undefined;
  readonly onCreateDirectory?:
    | ((
        parentPath: string,
        name: string,
        options?: CreateFolderOptions,
      ) => Promise<BrowseDirectoryResponse>)
    | undefined;
  readonly templates?: readonly FlowGraph[] | undefined;
  /** The flows the daemon lists, with their run counts; none listed without it. */
  readonly flows?: readonly FlowSummary[] | undefined;
  readonly onOpenFlow?: ((flowId: FlowId) => void) | undefined;
  /** Opens Flows, with its New flow or Import JSON dialog; without it Home offers neither. */
  readonly onOpenFlows?: ((startWith: FlowsStartWith) => void) | undefined;
  readonly harnessClient?: HarnessConfigApiClient | undefined;
  /** Reads the offers of newer shipped templates; without it none are read. */
  readonly definitionUpdatesClient?: HarnessConfigApiClient | undefined;
  readonly builderClient?: BuilderApiClient | undefined;
  /** Reads the commit identity; without one nothing is read and no chip shows. */
  readonly identityClient?: GitDeliveryApiClient | undefined;
  /** Reads and fulfils the pictures agents asked for; without it one is made for the daemon's address. */
  readonly pictureClient?: PictureRequestApiClient | undefined;
  /** Reads what this computer provides; without it no browser-only notification notice shows. */
  readonly platformClient?: Pick<PlatformApiClient, 'getCapabilities'> | undefined;
  readonly onOpenBuilder?: (() => void) | undefined;
  readonly onUseTemplate?:
    | ((template: FlowGraph) => void | Promise<void>)
    | undefined;
  readonly onTemplateInstantiated?:
    | ((result: InstantiateTemplateResponse) => void | Promise<void>)
    | undefined;
}

/** Home: what needs you, what runs, what to continue, the last 30 days, projects, flows and what happened. */
export function HomeOverviewPage(props: HomeOverviewPageProps): ReactElement {
  const { t } = useI18n();
  const {
    dashboardClient,
    agentsClient,
    activityClient,
    onOpenCompare,
    sessions,
    agents,
    projects,
    activeProjectId = null,
    loadingProjects = false,
    projectErrorMessage,
    projectFieldErrors,
    onOpenNewSession,
    onOpenSession,
    onResolveAttention,
    onOpenProject,
    onAddProject,
    onCreateProject,
    onDeleteProject,
    onClearProjectErrors,
    onBrowseDirectory,
    onCheckDirectory,
    onCreateDirectory,
    templates,
    flows = [],
    onOpenFlow,
    onOpenFlows,
    harnessClient,
    definitionUpdatesClient,
    builderClient,
    identityClient,
    pictureClient: pictureClientProp,
    platformClient,
    onOpenBuilder,
    onUseTemplate,
    onTemplateInstantiated,
  } = props;

  const pictureClient = useMemo<PictureRequestApiClient>(() => pictureClientProp ?? createPictureRequestApiClient(resolveApiBaseUrl()), [pictureClientProp]);
  const [wantedPicture, setWantedPicture] = useState<{ readonly rowId: string; readonly request: PictureRequest } | null>(null);
  // A wanted picture's row opens the dialog of its request, read fresh; one already handed in leaves the list.
  const handInPicture = async (item: AttentionRow): Promise<void> => {
    await usePictureRequestStore.getState().load(pictureClient, item.session_id);
    const read = usePictureRequestStore.getState().bySession[item.session_id];
    if (read?.status === 'error') throw new Error(read.error ?? 'Could not read the picture requests.');
    // The daemon names the row after its request: `att_pic_<request id>`.
    const request = read?.requests.find((r) => `att_pic_${r.id}` === item.id);
    if (request === undefined || request.state.state !== 'pending') {
      useAttentionStore.getState().dropItem(item.id);
      return;
    }
    setWantedPicture({ rowId: item.id, request });
  };

  const home = useHomeOverview({ sessions, agents, projects, flows, templates, identityClient, definitionUpdatesClient });
  const projectEditor = useProjectEditor({
    projects,
    projectErrorMessage,
    projectFieldErrors,
    onOpenProject,
    onCreateProject,
    onDeleteProject,
    onClearProjectErrors,
    onBrowseDirectory,
    onCheckDirectory,
    onCreateDirectory,
  });
  const homeLayout = useThemeSlot('home.layout');

  return (
    <div
      data-testid="home-overview-page"
      data-home-layout={homeLayout}
      className="prometheon-sidebar-scroll min-h-0 flex-1 overflow-y-auto text-foreground"
    >
      <PageContainer>
        <PageHeader
          title={t('shell.page.home')}
          actions={
            <>
              {onOpenCompare !== undefined ? (
                <ActionMenu ariaLabel={t('home.menu')} testId="home-menu">
                  <DropdownMenuItem testId="home-open-compare" onSelect={(): void => { onOpenCompare(); }}>
                    {t('shell.page.compare')}
                  </DropdownMenuItem>
                </ActionMenu>
              ) : null}
              <CommitIdentityChip
                global={home.identity.global}
                anyFolderDiffers={Object.values(home.identity.byProject).some((o) => differingFolders(o, 1).shown.length > 0)}
                checking={home.identity.checking}
                onCheckAgain={home.identity.checkAgain}
              />
              <Button
                variant="primary"
                size="md"
                onClick={(): void => {
                  onOpenNewSession?.();
                }}
                testId="home-new-session-button"
              >
                <Icon name="plus" aria-hidden="true" />
                <span>{t('palette.newSession')}</span>
              </Button>
            </>
          }
        />

        {homeLayout === 'hero' ? <HomeHero sessions={sessions} /> : null}

        {projectEditor.errorMessage !== null && !projectEditor.visible ? (
          <ErrorBanner
            title={t('home.projectError')}
            messages={[projectEditor.errorMessage]}
            onDismiss={projectEditor.dismissError}
            testId="project-home-error-banner"
          />
        ) : null}

        <BuilderStarter activeProjectId={activeProjectId} builderClient={builderClient} onOpenBuilder={onOpenBuilder} onOpenNewSession={onOpenNewSession} />

        {platformClient !== undefined ? <BrowserOnlyNotificationsNotice client={platformClient} /> : null}
        {/* 1. Needs you, then what happened */}
        <NeedsYouSection
          sessions={sessions}
          projects={projects}
          onOpenSession={onOpenSession}
          onOpenProject={onOpenProject}
          onResolveAttention={onResolveAttention}
          onHandInPicture={handInPicture}
        />
        {wantedPicture !== null ? (
          <Suspense fallback={null}>
            <LazyPictureRequestDialog
              request={wantedPicture.request}
              client={pictureClient}
              assetUrl={(hash) => `${resolveApiBaseUrl().replace(/\/+$/, '')}/api/assets/${encodeURIComponent(hash)}`}
              onFulfilled={(done) => {
                usePictureRequestStore.getState().receive(done);
                useAttentionStore.getState().dropItem(wantedPicture.rowId);
                setWantedPicture(null);
              }}
              onClose={() => { setWantedPicture(null); }}
            />
          </Suspense>
        ) : null}
        <RunningNowSection sessions={sessions} agents={agents} agentsClient={agentsClient} onOpenSession={onOpenSession} />

        {/* 2. Continue: left out when there is nothing to continue and nothing went wrong */}
        <ContinueSection
          sessions={home.continueSessions}
          sessionsInside={home.sessionsInside}
          errorMessage={home.sessionErrorMessage}
          history={home.history}
          onShowHistory={home.showHistory}
          onShowMoreHistory={home.showMoreHistory}
          onOpenSession={onOpenSession}
        />

        {/* 3. The last 30 days */}
        <Last30DaysSection
          overview={home.overview}
          recentTotals={home.recentTotals}
          dashboardClient={dashboardClient}
          activityClient={activityClient}
          changedAt={sessions.length}
          onOpenSession={onOpenSession}
        />

        {/* 4. Projects */}
        <ProjectsSection
          projects={home.projects}
          sessions={sessions}
          activeProjectId={activeProjectId}
          loading={loadingProjects}
          identityByProject={home.identity.byProject}
          onAddProject={onAddProject ?? projectEditor.openExplorer}
          deletingProjectId={projectEditor.deletingProjectId}
          onOpenProject={onOpenProject}
          onDeleteProject={projectEditor.deleteProject}
        />

        {/* 5. Flows and templates */}
        <FlowsSection
          flows={home.flows}
          templates={home.starterTemplates}
          definitionUpdates={home.definitionUpdates}
          harnessClient={harnessClient}
          onOpenFlow={onOpenFlow}
          onOpenFlows={onOpenFlows}
          onUseTemplate={onUseTemplate}
          onTemplateInstantiated={onTemplateInstantiated}
        />

        {/* 6. What happened */}
        <WhatHappenedSection onOpenSession={onOpenSession} />
      </PageContainer>

      {onAddProject === undefined ? (
        <AddProjectModalHost
          editor={projectEditor}
          onBrowseDirectory={onBrowseDirectory}
          onCheckDirectory={onCheckDirectory}
          onCreateDirectory={onCreateDirectory}
        />
      ) : null}
    </div>
  );
}
