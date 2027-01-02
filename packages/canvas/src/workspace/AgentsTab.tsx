import { useEffect, useMemo, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import {
  activePluginSwitches,
  getOutputContractKind,
} from '@prometheon/contracts';
import type {
  AgentCategory,
  AgentConfigFileDocument,
  AgentId,
  AgentProfile,
  CreateAgentProfileRequest,
  DefinitionUpdate,
  EffortId,
  EntityVersionDetail,
  HarnessCommandReport,
  HarnessId,
  HarnessOverview,
  InvocationPreview,
  InvocationPreviewRequest,
  LibraryItemId,
  LibraryScannedItem,
  PluginRegistry,
  ProjectId,
  RecentlyDeletedItem,
  RunHarnessCommandRequest,
  UpdateAgentProfileRequest,
} from '@prometheon/contracts';
import {
  createAgentCardsApiClient,
  createCustomAgentsApiClient,
  createLibraryApiClient,
  createRetentionApiClient,
  createSpec002ApiClient,
  createSpec003ApiClient,
  createTrialsApiClient,
  createVersionsApiClient,
  createWorkerApiClient,
  extractConcurrencyConflict,
  localChatModels,
  newAgentFallback,
  useAgentCardsStore,
  useAgentRosterStore,
  useAppSettingsStore,
  useCatalogStore,
  useLibraryStore,
  useLocalModelsStore,
  useNavigationStore,
  usePluginsStore,
  useProjectStore,
  versionedAgentAvatarUrl,
} from '@prometheon/domain';
import type {
  AgentCardsApiClient,
  BuilderApiClient,
  CustomAgentsApiClient,
  HarnessConfigApiClient,
  LibraryApiClient,
  RetentionApiClient,
  Spec002ApiClient,
  Spec003ApiClient,
  TrialsApiClient,
  UpdateAgentRequestOptions,
  VersionsApiClient,
  WorkerApiClient,
} from '@prometheon/domain';
import { TrialRunPanel } from '@prometheon/inspectors';
import {
  AgentCard,
  LocalChatModelsProvider,
  TestAgentDialog,
  getAgentCategoryMeta,
} from '@prometheon/nodes';
import type { AgentNamedItem } from '@prometheon/nodes';
import {
  ActionMenu,
  Button,
  DropdownMenuItem,
  DropdownMenuSeparator,
  ErrorBanner,
  Icon,
  PageContainer,
  PageHeader,
  SectionHeading,
  agentAvatarSrc,
  part,
  useI18n,
} from '@prometheon/ui';
import { BuilderModalSheet } from '../builder';
import { FlowConfirmModal } from '../flows/FlowConfirmModal';
import { useDefinitionUpdates } from '../flows/useDefinitionUpdates';
import { CompactLibraryPanel } from '../library/CompactLibraryPanel';
import { useOfflineBundledAgents } from '../offlineDefinitions';
import { resolveApiBaseUrl } from '../origin';
import { projectPictureHost } from '../pictureHost';
import { createShellPluginRegistry } from '../shellRegistry';
import { DeleteImpactDialog } from '../settings/DeleteImpactDialog';
import { RemovedModelWarnings } from '../settings/ModelsCatalogSettings';
import { RenameField } from '../settings/RenameField';
import { newAgentFallbackNoteIn } from '../settings/defaultCliWords';
import { RecentlyDeletedDrawer } from '../versions/RecentlyDeletedDrawer';
import { VersionRecoveryOverlay, type ConflictState, type UndoActionState } from '../versions/UndoBanner';
import { VersionHistoryDrawer } from '../versions/VersionHistoryDrawer';
import { AgentEditorPage } from './agentsTab/AgentEditorPage';
import { AgentImportCustomPyDialog } from './agentsTab/AgentImportCustomPyDialog';
import { AgentImportJsonModal } from './agentsTab/AgentImportJsonModal';
import { ProviderStatusStrip } from './agentsTab/ProviderStatusStrip';
import {
  CATEGORY_DISPLAY_ORDER,
  CORE_FILTER_CATEGORIES,
  SCOPE_FILTER_OPTIONS,
  buildProviderStripEntries,
  collectRosterErrorMessages,
  collectStoreAgentErrors,
  extractFormErrors,
  filterAgentsByScope,
  toUpdatePayload,
  upsertAgentInRosterStore,
  upsertAgentProfileInList,
} from './agentsTab/agentsTabHelpers';
import type {
  AgentCategoryFilter,
  AgentScopeFilter,
  AgentViewMode,
  EditorState,
  ProviderStripEntry,
} from './agentsTab/agentsTabHelpers';
import { useAgentTrialRun } from './agentsTab/useAgentTrialRun';

export { resolveProviderFromDescription } from './agentsTab/agentsTabHelpers';
export type {
  AgentCategoryFilter,
  AgentScopeFilter,
  AgentViewMode,
} from './agentsTab/agentsTabHelpers';

export interface AgentsTabProps {
  readonly projectId: ProjectId | null;
  readonly projectName?: string | undefined;
  readonly agents: readonly AgentProfile[];
  readonly harnesses?: readonly HarnessOverview[] | undefined;
  readonly loadingHarnesses?: boolean | undefined;
  readonly loadingAgents?: boolean | undefined;
  readonly errorMessage?: string | null | undefined;
  readonly fieldErrors?: Readonly<Record<string, string>> | undefined;
  readonly onRefreshHarnesses?:
    | (() => Promise<readonly HarnessOverview[] | undefined> | Promise<void> | void)
    | undefined;
  readonly onCreateAgent: (
    req: CreateAgentProfileRequest,
  ) => Promise<AgentProfile | null | void> | void;
  readonly onUpdateAgent: (
    id: AgentId,
    req: UpdateAgentProfileRequest,
    options?: UpdateAgentRequestOptions,
  ) => Promise<AgentProfile | null | void> | void;
  readonly onDuplicateAgent: (
    agent: AgentProfile,
  ) => Promise<AgentProfile | null | void> | void;
  readonly onDeleteAgent: (id: AgentId) => Promise<boolean | void> | void;
  readonly onClearErrors?: (() => void) | undefined;
  readonly onOpenLibrary?: (() => void) | undefined;
  readonly onLoadStarterAgents?: (() => void | Promise<void>) | undefined;
  readonly onOpenHarness?: ((harnessId: HarnessId) => void) | undefined;
  readonly harnessClient?: HarnessConfigApiClient | undefined;
  readonly workerClient?: WorkerApiClient | undefined;
  readonly projectRootPath?: string | null | undefined;
  readonly trialsClient?: TrialsApiClient | undefined;
  readonly spec002Client?: Spec002ApiClient | undefined;
  readonly spec003Client?: Spec003ApiClient | undefined;
  readonly versionsClient?: VersionsApiClient | undefined;
  readonly libraryClient?: LibraryApiClient | undefined;
  readonly agentCardsClient?: AgentCardsApiClient | undefined;
  readonly customAgentsClient?: CustomAgentsApiClient | undefined;
  readonly builderClient?: BuilderApiClient | undefined;
  /** Archive, archived agents and the delete preview; by default the daemon's. */
  readonly retentionClient?: RetentionApiClient | undefined;
  readonly onAgentRestored?:
    | ((agentId: AgentId, detail: EntityVersionDetail) => void | Promise<void>)
    | undefined;
  readonly registry?: PluginRegistry | undefined;
  readonly hideLibraryPanel?: boolean | undefined;
  /** Monotonic one-shot trigger from shell quick-create to immediately open the create-agent editor. */
  readonly createAgentRequestSeq?: number | undefined;
}

export function AgentsTab(props: AgentsTabProps): ReactElement {
  const probe = useLocalModelsStore((s) => s.probe);
  return (
    <LocalChatModelsProvider models={localChatModels(probe)}>
      <AgentsTabInner {...props} />
    </LocalChatModelsProvider>
  );
}

function AgentsTabInner(props: AgentsTabProps): ReactElement {
  const { locale, t } = useI18n();
  const {
    projectId,
    agents,
    harnesses: harnessesProp,
    loadingHarnesses = false,
    loadingAgents = false,
    errorMessage,
    fieldErrors,
    onRefreshHarnesses,
    onCreateAgent,
    onUpdateAgent,
    onDuplicateAgent,
    onDeleteAgent,
    onClearErrors,
    onOpenLibrary,
    onLoadStarterAgents,
    onOpenHarness,
    harnessClient,
    workerClient,
    projectRootPath,
    trialsClient,
    spec002Client,
    spec003Client,
    versionsClient,
    libraryClient,
    agentCardsClient,
    customAgentsClient,
    builderClient,
    onAgentRestored,
    registry,
    retentionClient,
    hideLibraryPanel = false,
    createAgentRequestSeq,
  } = props;

  const savedCatalog = useCatalogStore((state) => state.saved);
  const apiBaseUrl = resolveApiBaseUrl();
  const resolvedWorkerClient = useMemo<WorkerApiClient>(() => workerClient ?? createWorkerApiClient(apiBaseUrl), [apiBaseUrl, workerClient]);
  const resolvedTrialsClient = useMemo<TrialsApiClient>(() => trialsClient ?? createTrialsApiClient(apiBaseUrl), [apiBaseUrl, trialsClient]);
  const resolvedSpec002Client = useMemo<Spec002ApiClient>(() => spec002Client ?? createSpec002ApiClient(apiBaseUrl), [apiBaseUrl, spec002Client]);
  const resolvedSpec003Client = useMemo<Spec003ApiClient>(() => spec003Client ?? createSpec003ApiClient(apiBaseUrl), [apiBaseUrl, spec003Client]);
  const resolvedVersionsClient = useMemo<VersionsApiClient>(() => versionsClient ?? createVersionsApiClient(apiBaseUrl), [apiBaseUrl, versionsClient]);
  const resolvedLibraryClient = useMemo<LibraryApiClient>(() => libraryClient ?? createLibraryApiClient({ baseUrl: apiBaseUrl }), [apiBaseUrl, libraryClient]);
  const resolvedAgentCardsClient = useMemo<AgentCardsApiClient>(() => agentCardsClient ?? createAgentCardsApiClient({ baseUrl: apiBaseUrl }), [agentCardsClient, apiBaseUrl]);
  const resolvedCustomAgentsClient = useMemo<CustomAgentsApiClient>(() => customAgentsClient ?? createCustomAgentsApiClient({ baseUrl: apiBaseUrl }), [apiBaseUrl, customAgentsClient]);
  const retention = useMemo<RetentionApiClient>(() => retentionClient ?? createRetentionApiClient(apiBaseUrl), [apiBaseUrl, retentionClient]);

  const [renamingAgentId, setRenamingAgentId] = useState<AgentId | null>(null);
  const [deletingAgent, setDeletingAgent] = useState<AgentProfile | null>(null);
  const cardsByAgentId = useAgentCardsStore((s) => s.cardsByAgentId);
  const loadAgentCards = useAgentCardsStore((s) => s.loadAgentCards);
  const libraryItems = useLibraryStore((s) => s.items);
  const pickedLibraryItemId = useLibraryStore((s) => s.pickedItemId);
  const refreshLibrary = useLibraryStore((s) => s.refreshLibrary);
  const setPickedLibraryItemId = useLibraryStore((s) => s.setPickedItemId);
  const storeProjects = useProjectStore((s) => s.projects);
  const installedPlugins = usePluginsStore((s) => s.installed);
  const activeSwitches = useMemo(() => activePluginSwitches(installedPlugins), [installedPlugins]);
  const defaultWorkspaceRoot = projectRootPath ?? (projectId !== null ? storeProjects.find((p) => p.id === projectId)?.root_path : undefined) ?? null;
  const workspaceOptions = useMemo(() => storeProjects.filter((p) => p.archived_at_utc_ms == null || p.id === projectId).map((p) => ({ path: p.root_path, label: `${p.name} (${p.root_path})` })), [storeProjects, projectId]);
  const resolveAvatarUrl = (id: AgentId, updatedAtUtcMs: number): string =>
    versionedAgentAvatarUrl(resolvedWorkerClient, id, updatedAtUtcMs);

  const [scopeFilter, setScopeFilter] = useState<AgentScopeFilter>('all');
  const [categoryFilter, setCategoryFilter] = useState<AgentCategoryFilter>('All');
  const [viewMode, setViewMode] = useState<AgentViewMode>('cards');
  const showArchived = useNavigationStore((s) => s.archivedShownIn.includes('agents'));
  const [editorState, setEditorState] = useState<EditorState | null>(null);
  const lastHandledCreateSeqRef = useRef<number>(0);
  const [versionsAgent, setVersionsAgent] = useState<AgentProfile | null>(null);
  const [isRecentlyDeletedOpen, setIsRecentlyDeletedOpen] = useState<boolean>(false);
  const [pendingConflict, setPendingConflict] = useState<ConflictState<{ readonly req: UpdateAgentProfileRequest; readonly closeEditor: boolean }> | null>(null);
  const [undoState, setUndoState] = useState<UndoActionState | null>(null);
  const [builderSheetState, setBuilderSheetState] = useState<{
    readonly open: boolean;
    readonly agentId?: AgentId | undefined;
    readonly title?: string | undefined;
  }>({ open: false });
  const [isImportModalOpen, setIsImportModalOpen] = useState<boolean>(false);
  const [isCustomPyModalOpen, setIsCustomPyModalOpen] = useState<boolean>(false);
  const [installAgent, setInstallAgent] = useState<AgentProfile | null>(null);
  const [isInstallPending, setIsInstallPending] = useState<boolean>(false);
  const [lastAgentsProp, setLastAgentsProp] = useState<readonly AgentProfile[]>(agents);
  const [sessionImportedAgents, setSessionImportedAgents] = useState<readonly AgentProfile[]>([]);
  const [refreshingHarnesses, setRefreshingHarnesses] = useState<boolean>(false);
  const [submittingForm, setSubmittingForm] = useState<boolean>(false);
  const [rosterErrors, setRosterErrors] = useState<readonly string[]>([]);
  const [localFormErrors, setLocalFormErrors] = useState<Record<string, string>>({});

  useEffect(() => {
    if (
      createAgentRequestSeq !== undefined &&
      createAgentRequestSeq > 0 &&
      createAgentRequestSeq !== lastHandledCreateSeqRef.current
    ) {
      lastHandledCreateSeqRef.current = createAgentRequestSeq;
      setLocalFormErrors({});
      setRosterErrors([]);
      onClearErrors?.();
      setEditorState({ mode: 'create' });
    }
  }, [createAgentRequestSeq, onClearErrors]);
  const [loadedConfigState, setLoadedConfigState] = useState<{
    readonly agentId: AgentId;
    readonly doc: AgentConfigFileDocument;
  } | null>(null);
  const [loadedHarnessesState, setLoadedHarnessesState] = useState<{
    readonly client: HarnessConfigApiClient;
    readonly harnesses: readonly HarnessOverview[];
  } | null>(null);

  const trialRun = useAgentTrialRun(resolvedTrialsClient);

  const syncLoadedAgent = (loaded: AgentProfile, updateEditor: boolean): void => {
    const rev = resolvedSpec002Client.getAgentRevision?.(loaded.id) ?? null;
    if (rev !== null) useAgentRosterStore.getState().setAgentRevision(loaded.id, rev);
    upsertAgentInRosterStore(loaded);
    if (sessionImportedAgents.some((i) => i.id === loaded.id)) setSessionImportedAgents((p) => upsertAgentProfileInList(p, loaded));
    if (updateEditor) setEditorState((p) => (p !== null && p.mode === 'edit' && p.agent.id === loaded.id ? { mode: 'edit', agent: loaded } : p));
  };

  const definitionUpdates = useDefinitionUpdates(harnessClient, {
    versionsClient: resolvedVersionsClient,
    onChanged: async (_kind, id): Promise<void> => { syncLoadedAgent(await resolvedSpec002Client.getAgent(id), true); },
  });
  const agentOffer = (id: AgentId): DefinitionUpdate | undefined => definitionUpdates.updates?.agents.find((u) => u.id === id);
  const installOffer = installAgent !== null ? agentOffer(installAgent.id) : undefined;

  if (lastAgentsProp !== agents) {
    setLastAgentsProp(agents);
    if (sessionImportedAgents.length > 0 && agents.length > 0) {
      const propIds = new Set<AgentId>(agents.map((agent) => agent.id));
      const remaining = sessionImportedAgents.filter((item) => !propIds.has(item.id));
      if (remaining.length !== sessionImportedAgents.length) {
        setSessionImportedAgents(remaining);
      }
    }
  }

  useEffect(() => {
    const hasAppClients = spec002Client !== undefined || harnessClient !== undefined;
    if (agentCardsClient === undefined && !hasAppClients) {
      return undefined;
    }
    void loadAgentCards(resolvedAgentCardsClient, projectId ?? undefined);
    return undefined;
  }, [agentCardsClient, harnessClient, loadAgentCards, projectId, resolvedAgentCardsClient, spec002Client]);

  const resolvedRegistry = useMemo<PluginRegistry>(() => registry ?? createShellPluginRegistry(), [registry]);

  // The roster holds archived agents too; the list below hides them unless Show archived is on.
  const effectiveAgents = useMemo<readonly AgentProfile[]>(() => {
    if (sessionImportedAgents.length === 0) {
      return agents;
    }
    const byId = new Map<AgentId, AgentProfile>();
    for (const agent of agents) byId.set(agent.id, agent);
    for (const imported of sessionImportedAgents) {
      if (!byId.has(imported.id)) byId.set(imported.id, imported);
    }
    return [...byId.values()];
  }, [agents, sessionImportedAgents]);

  const offlineAgents = useOfflineBundledAgents(harnessClient);

  const templateAgents = useMemo<readonly AgentProfile[]>(() => {
    if (offlineAgents.length === 0) return effectiveAgents;
    const byId = new Map<AgentId, AgentProfile>();
    for (const def of offlineAgents) byId.set(def.id, def);
    for (const agent of effectiveAgents) byId.set(agent.id, agent);
    return [...byId.values()];
  }, [effectiveAgents, offlineAgents]);

  useEffect(() => {
    if (harnessesProp !== undefined || harnessClient === undefined) return undefined;
    let cancelled = false;
    void harnessClient
      .listHarnesses()
      .then((overviews) => {
        if (!cancelled) setLoadedHarnessesState({ client: harnessClient, harnesses: overviews });
      })
      .catch((err: unknown): void => {
        if (!cancelled) {
          setLoadedHarnessesState({ client: harnessClient, harnesses: [] });
          setRosterErrors(collectRosterErrorMessages(err));
        }
      });
    return (): void => { cancelled = true; };
  }, [harnessesProp, harnessClient]);

  const loadedHarnesses =
    harnessClient !== undefined && loadedHarnessesState !== null && loadedHarnessesState.client === harnessClient
      ? loadedHarnessesState.harnesses
      : null;

  const resolvedHarnesses = useMemo<readonly HarnessOverview[]>(
    () => harnessesProp ?? loadedHarnesses ?? [],
    [harnessesProp, loadedHarnesses],
  );

  const editingAgentId: AgentId | null =
    editorState !== null && editorState.mode === 'edit' ? editorState.agent.id : null;

  useEffect(() => {
    if (editingAgentId === null || harnessClient === undefined) return undefined;
    let cancelled = false;
    void harnessClient
      .getAgentConfigFile(editingAgentId)
      .then((doc) => {
        if (!cancelled) setLoadedConfigState({ agentId: editingAgentId, doc });
      })
      .catch((): void => {
        // Offline fallback uses buildPreviewAgentConfigJson in AgentProfileForm.
      });
    return (): void => { cancelled = true; };
  }, [editingAgentId, harnessClient]);

  const resolvedConfigDocument: AgentConfigFileDocument | null = useMemo(() => {
    if (editorState === null || editorState.mode !== 'edit') return null;
    if (loadedConfigState !== null && loadedConfigState.agentId === editorState.agent.id) {
      return loadedConfigState.doc;
    }
    return null;
  }, [editorState, loadedConfigState]);

  const handleExecuteHarnessCommand = useMemo<
    ((harnessId: HarnessId, req: RunHarnessCommandRequest) => Promise<HarnessCommandReport>) | undefined
  >(() => (harnessClient === undefined ? undefined : (harnessId, req) => harnessClient.runHarnessCommand(harnessId, req)), [harnessClient]);

  const handlePreviewHarnessInvocation = useMemo<
    ((harnessId: HarnessId, req: InvocationPreviewRequest) => Promise<InvocationPreview>) | undefined
  >(() => {
    const preview = harnessClient?.previewHarnessInvocation;
    return preview === undefined ? undefined : (harnessId, req) => preview(harnessId, req);
  }, [harnessClient]);

  const isProjectContext = projectId !== null && projectId.trim().length > 0;
  // A project agent's picture goes to the project's CAS (avatar_cas_hash).
  const pictureHost = useMemo(() => (isProjectContext ? projectPictureHost(projectId) : null), [isProjectContext, projectId]);
  // A new agent starts from the default CLI in force: the project's when created in a project, else the user's.
  const userDefaultCli = useAppSettingsStore((s) => s.effective?.default_cli.effective ?? null);
  const projectDefaultCli = useAppSettingsStore((s) => (isProjectContext ? s.projectEffective[projectId]?.default_cli.effective : undefined));
  const newAgentDefaultCli = projectDefaultCli ?? userDefaultCli;
  // D-065: the form says so when it starts from another CLI than the chosen default.
  const defaultCliResolution = useAppSettingsStore((s) => (isProjectContext ? s.projectEffective[projectId]?.default_cli : undefined) ?? s.effective?.default_cli ?? null);
  const newAgentCliNote = useMemo<string | undefined>(
    () => newAgentFallbackNoteIn(newAgentFallback(defaultCliResolution, resolvedHarnesses), locale) ?? undefined,
    [defaultCliResolution, resolvedHarnesses, locale],
  );
  const hasSettingsClient = workerClient !== undefined || harnessClient !== undefined;
  useEffect((): void => {
    if (!isProjectContext || !hasSettingsClient) return;
    void useAppSettingsStore.getState().loadForProject(resolvedWorkerClient, projectId).catch((): void => undefined);
  }, [hasSettingsClient, isProjectContext, projectId, resolvedWorkerClient]);

  useEffect(() => {
    const hasAppClients = spec002Client !== undefined || harnessClient !== undefined;
    if (libraryClient === undefined && (!hasAppClients || useLibraryStore.getState().items.length > 0)) {
      return undefined;
    }
    let cancelled = false;
    const targetProjectId = isProjectContext ? projectId : undefined;
    if (libraryClient !== undefined) {
      void refreshLibrary(resolvedLibraryClient, targetProjectId);
    } else {
      void resolvedLibraryClient
        .listItems(targetProjectId)
        .then((items) => {
          if (!cancelled) useLibraryStore.setState({ items });
        })
        .catch((): void => {
          // Offline or unmocked fetch environments fail silently without disturbing roster.
        });
    }
    return (): void => { cancelled = true; };
  }, [harnessClient, isProjectContext, libraryClient, projectId, refreshLibrary, resolvedLibraryClient, spec002Client]);

  const enabledLibraryItems = useMemo<readonly LibraryScannedItem[]>(
    () => libraryItems.filter((item) => item.enabled),
    [libraryItems],
  );

  const enabledLibraryItemsById = useMemo<ReadonlyMap<LibraryItemId, LibraryScannedItem>>(
    () => new Map(enabledLibraryItems.map((item) => [item.id, item])),
    [enabledLibraryItems],
  );

  const pickedLibraryItem = useMemo<LibraryScannedItem | null>(
    () => (pickedLibraryItemId === null ? null : (enabledLibraryItemsById.get(pickedLibraryItemId) ?? null)),
    [enabledLibraryItemsById, pickedLibraryItemId],
  );

  const librarySkillNamedItems = useMemo<readonly AgentNamedItem[]>(
    () =>
      enabledLibraryItems
        .filter(
          (item) =>
            item.kind === 'Skill' ||
            item.kind === 'Command' ||
            item.kind === 'Rule' ||
            (item.kind === 'Plugin' && (item.plugin_manifest?.capabilities.includes('skill') ?? false)),
        )
        .map((item) => ({ id: item.id, name: item.name })),
    [enabledLibraryItems],
  );

  const mcpServerNamedItems = useMemo<readonly AgentNamedItem[]>(
    () =>
      enabledLibraryItems
        .filter(
          (item) =>
            item.kind === 'McpServer' ||
            (item.kind === 'Plugin' && (item.plugin_manifest?.capabilities.includes('mcp_tools') ?? false)),
        )
        .map((item) => ({ id: item.id, name: item.name })),
    [enabledLibraryItems],
  );
  const effectiveScopeFilter: AgentScopeFilter = isProjectContext ? scopeFilter : 'global';

  const providerStrip = useMemo<readonly ProviderStripEntry[]>(
    () => buildProviderStripEntries(resolvedHarnesses),
    [resolvedHarnesses],
  );
  const installedCount = useMemo<number>(
    () => providerStrip.filter((entry) => entry.installed).length,
    [providerStrip],
  );

  const workspaceAgents = useMemo<readonly AgentProfile[]>(() => {
    if (!isProjectContext) {
      return effectiveAgents.filter((agent) => agent.project_id === undefined || agent.project_id === null);
    }
    return effectiveAgents.filter((agent) => {
      const owner = agent.project_id ?? null;
      return owner === null || owner === projectId;
    });
  }, [effectiveAgents, isProjectContext, projectId]);

  const globalCount = useMemo<number>(
    () => workspaceAgents.filter((agent) => agent.project_id === undefined || agent.project_id === null).length,
    [workspaceAgents],
  );
  const projectOnlyCount = useMemo<number>(
    () => (isProjectContext ? workspaceAgents.filter((agent) => agent.project_id === projectId).length : 0),
    [workspaceAgents, isProjectContext, projectId],
  );

  const scopedAndArchiveFilteredAgents = useMemo<readonly AgentProfile[]>(
    () =>
      filterAgentsByScope(effectiveAgents, isProjectContext ? projectId : null, effectiveScopeFilter)
        .filter((agent) => showArchived || !(agent.ui_meta?.archived ?? false)),
    [effectiveAgents, isProjectContext, projectId, effectiveScopeFilter, showArchived],
  );

  const categoryCounts = useMemo<Readonly<Record<AgentCategory, number>>>(() => {
    const counts: Record<AgentCategory, number> = {
      None: 0, Cli: 0, Dev: 0, Artist: 0, Product: 0, Qa: 0, Research: 0, Writer: 0,
    };
    for (const agent of scopedAndArchiveFilteredAgents) {
      const cat: AgentCategory = agent.ui_meta?.category ?? 'None';
      counts[cat] += 1;
    }
    return counts;
  }, [scopedAndArchiveFilteredAgents]);

  const visibleFilterCategories = useMemo<readonly AgentCategory[]>(() => {
    const extras: AgentCategory[] = [];
    for (const cat of ['Research', 'Writer', 'None'] as const) {
      if (categoryCounts[cat] > 0) extras.push(cat);
    }
    return [...CORE_FILTER_CATEGORIES, ...extras];
  }, [categoryCounts]);

  const visibleAgents = useMemo<readonly AgentProfile[]>(() => {
    if (categoryFilter === 'All') return scopedAndArchiveFilteredAgents;
    return scopedAndArchiveFilteredAgents.filter((agent) => (agent.ui_meta?.category ?? 'None') === categoryFilter);
  }, [scopedAndArchiveFilteredAgents, categoryFilter]);

  const groupedAgentSections = useMemo<
    readonly { readonly category: AgentCategory; readonly agents: readonly AgentProfile[] }[]
  >(() => {
    const groups: { readonly category: AgentCategory; readonly agents: readonly AgentProfile[] }[] = [];
    for (const category of CATEGORY_DISPLAY_ORDER) {
      const matching = visibleAgents.filter((agent) => (agent.ui_meta?.category ?? 'None') === category);
      if (matching.length > 0) groups.push({ category, agents: matching });
    }
    return groups;
  }, [visibleAgents]);

  const rosterBannerMessages = useMemo<readonly string[]>(() => {
    if (rosterErrors.length > 0) return rosterErrors;
    if (editorState !== null) return [];
    const messages: string[] = [];
    if (errorMessage !== undefined && errorMessage !== null && errorMessage.trim().length > 0) {
      messages.push(errorMessage.trim());
    }
    if (fieldErrors !== undefined) {
      for (const msg of Object.values(fieldErrors)) {
        const trimmed = msg.trim();
        if (trimmed.length > 0 && !messages.includes(trimmed)) messages.push(trimmed);
      }
    }
    return messages;
  }, [rosterErrors, editorState, errorMessage, fieldErrors]);

  const editorServerErrors = useMemo<Readonly<Record<string, string>>>(() => {
    const merged: Record<string, string> = { ...(fieldErrors ?? {}), ...localFormErrors };
    if (
      editorState !== null &&
      Object.keys(merged).length === 0 &&
      errorMessage !== undefined &&
      errorMessage !== null &&
      errorMessage.trim().length > 0
    ) {
      merged['_form'] = errorMessage.trim();
    }
    return merged;
  }, [fieldErrors, localFormErrors, editorState, errorMessage]);

  function handleDismissRosterError(): void {
    setRosterErrors([]);
    onClearErrors?.();
  }

  function handleOpenCreateEditor(draftAgent?: AgentProfile): void {
    setLocalFormErrors({});
    setRosterErrors([]);
    onClearErrors?.();
    setEditorState(draftAgent !== undefined ? { mode: 'create', draftAgent } : { mode: 'create' });
  }

  function handleOpenEditEditor(agent: AgentProfile): void {
    setLocalFormErrors({});
    setRosterErrors([]);
    onClearErrors?.();
    setIsRecentlyDeletedOpen(false);
    setEditorState({ mode: 'edit', agent });
    if (spec002Client !== undefined) {
      void spec002Client.getAgent(agent.id).then((fresh) => {
        const rev = spec002Client.getAgentRevision?.(fresh.id) ?? null;
        if (rev !== null) useAgentRosterStore.getState().setAgentRevision(fresh.id, rev);
        if (fresh.updated_at_utc_ms > agent.updated_at_utc_ms) syncLoadedAgent(fresh, true);
      }).catch((): void => {});
    }
  }

  function handleCloseEditor(): void {
    setEditorState(null);
    setVersionsAgent(null);
    setLocalFormErrors({});
    onClearErrors?.();
  }

  function handleAgentImportedJson(resolvedProfile: AgentProfile): void {
    setSessionImportedAgents((prev) => upsertAgentProfileInList(prev, resolvedProfile));
    const importedCategory: AgentCategory = resolvedProfile.ui_meta?.category ?? 'None';
    if (categoryFilter !== 'All' && categoryFilter !== importedCategory) setCategoryFilter('All');
    if (isProjectContext && effectiveScopeFilter === 'project' && (resolvedProfile.project_id ?? null) === null) {
      setScopeFilter('all');
    }
    setRosterErrors([]);
    onClearErrors?.();
    setIsImportModalOpen(false);
  }

  async function runRefreshProviders(): Promise<void> {
    setRosterErrors([]);
    onClearErrors?.();
    setRefreshingHarnesses(true);
    try {
      if (onRefreshHarnesses !== undefined) {
        const refreshed = await onRefreshHarnesses();
        if (refreshed !== undefined && harnessClient !== undefined) {
          setLoadedHarnessesState({ client: harnessClient, harnesses: refreshed });
        }
      } else if (harnessClient !== undefined) {
        const refreshed = await harnessClient.refreshHarnesses();
        setLoadedHarnessesState({ client: harnessClient, harnesses: refreshed });
      }
    } catch (err: unknown) {
      setRosterErrors(collectRosterErrorMessages(err));
    } finally {
      setRefreshingHarnesses(false);
    }
  }

  async function runDuplicateAgent(agent: AgentProfile): Promise<void> {
    setRosterErrors([]);
    onClearErrors?.();
    try {
      await onDuplicateAgent(agent);
    } catch (err: unknown) {
      setRosterErrors(collectRosterErrorMessages(err));
    }
  }

  async function runDeleteAgent(agent: AgentProfile): Promise<boolean> {
    setRosterErrors([]);
    onClearErrors?.();
    try {
      const deleted = await onDeleteAgent(agent.id);
      if (deleted !== false) {
        setSessionImportedAgents((prev) => prev.filter((item) => item.id !== agent.id));
        if ((agent.project_id ?? null) === null) {
          setUndoState({ kind: 'delete', id: agent.id, name: agent.name });
        }
      }
      return deleted !== false;
    } catch (err: unknown) {
      setRosterErrors(collectRosterErrorMessages(err));
      return false;
    }
  }

  async function archiveAgent(agent: AgentProfile, archived: boolean): Promise<void> {
    setRosterErrors([]);
    try {
      await retention.setArchived('agent', agent.id, archived);
      syncLoadedAgent(await resolvedSpec002Client.getAgent(agent.id), false);
    } catch (err: unknown) {
      setRosterErrors(collectRosterErrorMessages(err));
    }
  }

  const readAgentRevision = (agentId: AgentId): number | null =>
    useAgentRosterStore.getState().agentRevisions[agentId] ?? resolvedSpec002Client.getAgentRevision?.(agentId) ?? null;

  const applySavedAgentUpdate = (updated: AgentProfile, prevRev: number | null, closeEditor: boolean): void => {
    syncLoadedAgent(updated, false);
    if (closeEditor) setEditorState(null);
    if (prevRev !== null && prevRev >= 1) setUndoState({ kind: 'save', id: updated.id, name: updated.name, prevRevision: prevRev });
  };

  /** Renames in place; the daemon's refusal (a taken name) is answered under the field. */
  async function renameAgent(agent: AgentProfile, name: string): Promise<string | null> {
    const req: UpdateAgentProfileRequest = { ...toUpdatePayload(agent), name };
    const prevRev = readAgentRevision(agent.id);
    try {
      const updated = prevRev !== null ? await onUpdateAgent(agent.id, req, { ifMatchRevision: prevRev }) : await onUpdateAgent(agent.id, req);
      if (updated !== undefined && updated !== null) { applySavedAgentUpdate(updated, prevRev, false); return null; }
      return collectStoreAgentErrors()[0] ?? null;
    } catch (err: unknown) {
      return extractFormErrors(err)['name'] ?? collectRosterErrorMessages(err)[0] ?? t('agents.renameFailed');
    }
  }

  async function runInlineAgentUpdate(
    agent: AgentProfile,
    updatePayload: UpdateAgentProfileRequest,
  ): Promise<void> {
    setRosterErrors([]);
    onClearErrors?.();
    const prevRev = readAgentRevision(agent.id);
    try {
      const updated =
        prevRev !== null
          ? await onUpdateAgent(agent.id, updatePayload, { ifMatchRevision: prevRev })
          : await onUpdateAgent(agent.id, updatePayload);
      if (updated !== undefined && updated !== null) {
        applySavedAgentUpdate(updated, prevRev, false);
      }
    } catch (err: unknown) {
      const conflict = extractConcurrencyConflict(err);
      if (conflict !== null) {
        setPendingConflict({
          id: agent.id,
          name: agent.name,
          payload: { req: updatePayload, closeEditor: false },
          conflict,
        });
        return;
      }
      setRosterErrors(collectRosterErrorMessages(err));
    }
  }

  async function handleQuickModelChange(
    agent: AgentProfile,
    nextModel: string,
    nextEffort: EffortId | null,
  ): Promise<void> {
    if (agent.runtime.runtime_kind !== 'cli_harness') return;
    await runInlineAgentUpdate(agent, {
      ...toUpdatePayload(agent),
      runtime: { ...agent.runtime, model: nextModel, effort: nextEffort },
    });
  }

  async function updateAgentLibraryItems(
    agent: AgentProfile,
    nextIds: readonly LibraryItemId[],
  ): Promise<void> {
    if (agent.runtime.runtime_kind !== 'cli_harness') return;
    await runInlineAgentUpdate(agent, {
      ...toUpdatePayload(agent),
      runtime: {
        ...agent.runtime,
        tools: { ...agent.runtime.tools, library_item_ids: [...nextIds] },
      },
    });
  }

  function handleAttachLibraryItem(agent: AgentProfile, itemId: LibraryItemId): void {
    if (agent.runtime.runtime_kind !== 'cli_harness' || agent.runtime.tools.library_item_ids.includes(itemId)) return;
    void updateAgentLibraryItems(agent, [...agent.runtime.tools.library_item_ids, itemId]);
  }

  function handleDetachLibraryItem(agent: AgentProfile, itemId: LibraryItemId): void {
    if (agent.runtime.runtime_kind !== 'cli_harness') return;
    const nextIds = agent.runtime.tools.library_item_ids.filter((id) => id !== itemId);
    if (nextIds.length === agent.runtime.tools.library_item_ids.length) return;
    void updateAgentLibraryItems(agent, nextIds);
  }

  async function handleAttachAllLibraryItem(itemId: LibraryItemId): Promise<void> {
    for (const agent of visibleAgents) {
      if (agent.runtime.runtime_kind === 'cli_harness' && !agent.runtime.tools.library_item_ids.includes(itemId)) {
        await updateAgentLibraryItems(agent, [...agent.runtime.tools.library_item_ids, itemId]);
      }
    }
  }

  async function handleFormSubmit(
    payload: CreateAgentProfileRequest | UpdateAgentProfileRequest,
  ): Promise<void> {
    if (editorState === null) return;
    setLocalFormErrors({});
    onClearErrors?.();
    setSubmittingForm(true);

    try {
      if (editorState.mode === 'edit') {
        const updatePayload = toUpdatePayload(payload);
        const prevRev = readAgentRevision(editorState.agent.id);
        const updated = prevRev !== null ? await onUpdateAgent(editorState.agent.id, updatePayload, { ifMatchRevision: prevRev }) : await onUpdateAgent(editorState.agent.id, updatePayload);
        if (updated !== undefined && updated !== null) applySavedAgentUpdate(updated, prevRev, true);
      } else {
        const targetProjectId =
          'project_id' in payload
            ? (payload.project_id ?? null)
            : isProjectContext
              ? projectId
              : null;
        const created = await onCreateAgent({ ...toUpdatePayload(payload), project_id: targetProjectId });
        if (created !== null) setEditorState(null);
      }
    } catch (err: unknown) {
      const conflict = editorState.mode === 'edit' ? extractConcurrencyConflict(err) : null;
      if (conflict !== null && editorState.mode === 'edit') {
        setPendingConflict({ id: editorState.agent.id, name: payload.name, payload: { req: toUpdatePayload(payload), closeEditor: true }, conflict });
        return;
      }
      setLocalFormErrors(extractFormErrors(err));
    } finally {
      setSubmittingForm(false);
    }
  }

  function getScopeCount(scope: AgentScopeFilter): number {
    switch (scope) {
      case 'all': return workspaceAgents.length;
      case 'global': return globalCount;
      case 'project': return projectOnlyCount;
      default: return scope satisfies never;
    }
  }

  const handleOpenLibraryClick = (): void => {
    if (onOpenLibrary !== undefined) { onOpenLibrary(); return; }
    useNavigationStore.getState().setActivePage('library');
  };

  const isRefreshing =
    loadingHarnesses ||
    refreshingHarnesses ||
    (harnessesProp === undefined && harnessClient !== undefined && loadedHarnesses === null);

  const handleAgentRestored = async (detail: EntityVersionDetail): Promise<void> => {
    if (versionsAgent === null) return;
    const targetId = versionsAgent.id;
    try {
      const reloaded = await resolvedSpec002Client.getAgent(targetId);
      upsertAgentInRosterStore(reloaded);
      setSessionImportedAgents((prev) =>
        prev.some((item) => item.id === reloaded.id) ? upsertAgentProfileInList(prev, reloaded) : prev,
      );
      setEditorState((prev) =>
        prev !== null && prev.mode === 'edit' && prev.agent.id === reloaded.id ? { mode: 'edit', agent: reloaded } : prev,
      );
      setVersionsAgent(reloaded);
    } catch {
      // Best-effort refresh when offline or using mocked versionsClient only.
    }
    await onAgentRestored?.(targetId, detail);
  };

  const sharedOverlays: ReactElement = (
    <>
      {versionsAgent !== null ? (
        <div className="h-full shrink-0 max-xl:absolute max-xl:inset-y-0 max-xl:right-0 max-xl:z-30">
          <VersionHistoryDrawer
            kind="agent"
            entityId={versionsAgent.id}
            entityName={versionsAgent.name}
            apiBaseUrl={apiBaseUrl}
            versionsClient={resolvedVersionsClient}
            onClose={(): void => { setVersionsAgent(null); }}
            onRestored={handleAgentRestored}
          />
        </div>
      ) : null}
      <DeleteImpactDialog
        target={deletingAgent === null ? null : { kind: 'agent', id: deletingAgent.id, name: deletingAgent.name, permanent: (deletingAgent.project_id ?? null) !== null }}
        client={retention}
        onCancel={(): void => { setDeletingAgent(null); }}
        onConfirm={async (): Promise<void> => {
          if (deletingAgent === null) return;
          const gone = deletingAgent;
          // A refusal (the agent is in use) is told by the roster's error banner.
          const deleted = await runDeleteAgent(gone);
          setDeletingAgent(null);
          if (deleted) setEditorState((prev) => (prev !== null && prev.mode === 'edit' && prev.agent.id === gone.id ? null : prev));
        }}
      />
      {trialRun.activeTrial !== null ? (
        <div className="h-full shrink-0 max-xl:absolute max-xl:inset-y-0 max-xl:right-0 max-xl:z-30">
          <TrialRunPanel
            runId={trialRun.activeTrial.runId}
            initialStatus={trialRun.activeTrial.initialStatus}
            agentName={trialRun.activeTrial.agent.name}
            outputKind={getOutputContractKind(trialRun.activeTrial.agent.output_contract)}
            trial={trialRun.activeTrial.view}
            logs={trialRun.activeTrial.logs}
            errorMessage={trialRun.activeTrial.errorMessage}
            apiBaseUrl={apiBaseUrl}
            registry={registry}
            onClose={trialRun.closeTrialPanel}
          />
        </div>
      ) : null}
      <TestAgentDialog
        open={trialRun.testingAgent !== null}
        agent={trialRun.testingAgent}
        defaultWorkspaceRoot={defaultWorkspaceRoot}
        workspaceOptions={workspaceOptions}
        submitting={trialRun.testingSubmitting}
        errorMessage={trialRun.testingError}
        fieldErrors={trialRun.testingFieldErrors}
        onSubmit={trialRun.startTrial}
        onClose={trialRun.closeTestDialog}
        onBrowseDirectory={(path, includeHidden) => resolvedSpec003Client.browseDirectory(path, includeHidden)}
        onCheckDirectory={(path) => resolvedSpec003Client.checkDirectory(path)}
        onCreateDirectory={(parentPath, name) => resolvedSpec003Client.createDirectory({ parent_path: parentPath, name })}
      />
      <VersionRecoveryOverlay
        entityKindLabel="agent"
        conflictState={pendingConflict}
        onUpdateConflict={setPendingConflict}
        onKeepMine={async (s): Promise<void> => {
          const u = await onUpdateAgent(s.id, s.payload.req, { ifMatchRevision: s.conflict.current_revision });
          if (u !== undefined && u !== null) {
            setPendingConflict(null);
            applySavedAgentUpdate(u, s.conflict.current_revision, s.payload.closeEditor);
          }
        }}
        onTakeTheirs={async (s): Promise<void> => { syncLoadedAgent(await resolvedSpec002Client.getAgent(s.id), true); setPendingConflict(null); }}
        undoState={undoState}
        onClearUndo={(): void => { setUndoState(null); }}
        onUndo={async (s): Promise<void> => {
          if (s.kind === 'save') {
            await resolvedVersionsClient.restoreVersion('agent', s.id, s.prevRevision);
            try { syncLoadedAgent(await resolvedSpec002Client.getAgent(s.id), true); } catch { /* offline */ }
          } else {
            const r = await resolvedVersionsClient.restoreDeletedItem('agent', s.id);
            if ('runtime' in r) syncLoadedAgent(r, false);
          }
        }}
        onUndoError={(err): void => { setRosterErrors(collectRosterErrorMessages(err)); }}
      />
      <BuilderModalSheet
        open={builderSheetState.open}
        onClose={(): void => { setBuilderSheetState({ open: false }); }}
        registry={resolvedRegistry}
        apiBaseUrl={apiBaseUrl}
        builderClient={builderClient}
        versionsClient={resolvedVersionsClient}
        projectId={isProjectContext ? projectId : undefined}
        targetAgentId={builderSheetState.agentId}
        entityTitle={builderSheetState.title}
      />
      {/* One confirmation for an offered update, from the agent's card and from its own page. */}
      <FlowConfirmModal
        isOpen={installAgent !== null && installOffer !== undefined}
        action="install_update"
        targetKind="agent"
        targetName={installAgent?.name ?? ''}
        targetId={installAgent?.id ?? ''}
        installVersion={installOffer?.available_version}
        isPending={isInstallPending}
        onCancel={(): void => { if (!isInstallPending) setInstallAgent(null); }}
        onConfirm={(): void => {
          if (installAgent === null || installOffer === undefined) return;
          setIsInstallPending(true);
          void definitionUpdates.install('agent', installOffer, installAgent.name).finally(() => { setIsInstallPending(false); setInstallAgent(null); });
        }}
      />
    </>
  );

  if (editorState !== null) {
    return (
      <AgentEditorPage
        editorState={editorState}
        isProjectContext={isProjectContext}
        projectId={projectId}
        harnesses={resolvedHarnesses}
        defaultCli={newAgentDefaultCli}
        defaultCliNote={newAgentCliNote}
        existingAgents={effectiveAgents}
        templateAgents={templateAgents}
        serverErrors={editorServerErrors}
        submitting={submittingForm}
        configDocument={resolvedConfigDocument}
        catalog={savedCatalog}
        librarySkills={librarySkillNamedItems}
        mcpServers={mcpServerNamedItems}
        activeSwitches={activeSwitches}
        pictureHost={pictureHost}
        workerClient={resolvedWorkerClient}
        customAgentsClient={resolvedCustomAgentsClient}
        updateOffer={editorState.mode === 'edit' ? agentOffer(editorState.agent.id) : undefined}
        resolveAvatarUrl={resolveAvatarUrl}
        onExecuteHarnessCommand={handleExecuteHarnessCommand}
        onPreviewHarnessInvocation={handlePreviewHarnessInvocation}
        onSyncLoadedAgent={syncLoadedAgent}
        onSubmit={handleFormSubmit}
        onClose={handleCloseEditor}
        onTestAgent={trialRun.openTestAgent}
        onOpenBuilder={(selected): void => {
          setBuilderSheetState({
            open: true,
            ...(selected !== undefined ? { agentId: selected.id, title: selected.name } : {}),
          });
        }}
        onOpenVersions={(selected): void => {
          trialRun.closeTrialPanel();
          setVersionsAgent(selected);
        }}
        onDelete={setDeletingAgent}
        onInstallUpdate={setInstallAgent}
      >
        {sharedOverlays}
      </AgentEditorPage>
    );
  }

  const viewToggle: ReactElement = (
    <div
      {...part('toggle-group')}
      role="group"
      aria-label={t('agentsPage.viewMode')}
      className="inline-flex items-center gap-0.5 rounded-md bg-muted p-0.5"
    >
      <button
        {...part('toggle-item', { state: viewMode === 'list' ? 'pressed' : undefined })}
        type="button"
        data-testid="agents-view-list"
        aria-pressed={viewMode === 'list'}
        aria-label={t('agentsPage.listView')}
        title={t('agentsPage.listView')}
        onClick={(): void => { setViewMode('list'); }}
        className={
          viewMode === 'list'
            ? 'inline-flex h-7 cursor-pointer items-center gap-1.5 rounded-sm bg-card px-2.5 text-xs font-medium text-foreground shadow-card transition-colors'
            : 'inline-flex h-7 cursor-pointer items-center gap-1.5 rounded-sm px-2.5 text-xs text-muted-foreground transition-colors hover:text-foreground'
        }
      >
        <Icon name="list" className="h-3.5 w-3.5" aria-hidden="true" />
        <span>{t('agentsPage.list')}</span>
      </button>
      <button
        {...part('toggle-item', { state: viewMode === 'cards' ? 'pressed' : undefined })}
        type="button"
        data-testid="agents-view-cards"
        aria-pressed={viewMode === 'cards'}
        aria-label={t('agentsPage.cardView')}
        title={t('agentsPage.cardView')}
        onClick={(): void => { setViewMode('cards'); }}
        className={
          viewMode === 'cards'
            ? 'inline-flex h-7 cursor-pointer items-center gap-1.5 rounded-sm bg-card px-2.5 text-xs font-medium text-foreground shadow-card transition-colors'
            : 'inline-flex h-7 cursor-pointer items-center gap-1.5 rounded-sm px-2.5 text-xs text-muted-foreground transition-colors hover:text-foreground'
        }
      >
        <Icon name="layout-grid" className="h-3.5 w-3.5" aria-hidden="true" />
        <span>{t('agentsPage.cards')}</span>
      </button>
    </div>
  );

  const headerActions: ReactElement = (
    <>
      {viewToggle}
      <ActionMenu
        ariaLabel={t('agentsPage.moreActions')}
        testId="agents-more-actions"
        contentTestId="agents-more-actions-menu"
      >
        <DropdownMenuItem
          testId="agents-import-json-button"
          onSelect={(): void => { setIsImportModalOpen(true); }}
        >
          <span>{t('agentsPage.importJson')}</span>
          <Icon name="upload" aria-hidden="true" />
        </DropdownMenuItem>
        <DropdownMenuItem
          testId="agents-recently-deleted-button"
          onSelect={(): void => {
            setVersionsAgent(null);
            trialRun.closeTrialPanel();
            setIsRecentlyDeletedOpen(true);
          }}
        >
          <span>{t('agentsPage.recentlyDeleted')}</span>
          <Icon name="trash-2" aria-hidden="true" />
        </DropdownMenuItem>
        <DropdownMenuSeparator />
        <DropdownMenuItem
          testId="agents-show-archived"
          onSelect={(): void => { useNavigationStore.getState().toggleArchivedShown('agents'); }}
        >
          <span>{t('shell.sidebar.showArchived')}</span>
          {showArchived ? <Icon name="check" className="text-primary" aria-hidden="true" /> : null}
        </DropdownMenuItem>
      </ActionMenu>
      <Button
        variant="secondary"
        size="sm"
        testId="agents-import-custom-py-btn"
        onClick={(): void => { setIsCustomPyModalOpen(true); }}
      >
        <Icon name="file-code-2" className="h-3.5 w-3.5" aria-hidden="true" />
        <span>{t('agentsPage.importPython')}</span>
      </Button>
      <Button
        variant="secondary"
        size="sm"
        testId="new-agent-by-chat-button"
        onClick={(): void => { setBuilderSheetState({ open: true }); }}
      >
        <Icon name="sparkles" className="h-3.5 w-3.5" aria-hidden="true" />
        <span>{t('agentsPage.newByChat')}</span>
      </Button>
      <Button
        variant="primary"
        size="sm"
        onClick={(): void => { handleOpenCreateEditor(); }}
        testId="new-agent-button"
      >
        <span>{t('agentsPage.newAgent')}</span>
      </Button>
    </>
  );

  const countLabel = t(visibleAgents.length === 1 ? 'agentsPage.count.one' : 'agentsPage.count.other', { n: visibleAgents.length });
  const headerMeta: ReactElement = (
    <span className="flex min-w-0 items-center gap-1.5 text-mid text-muted-foreground">
      {!isProjectContext ? (
        <>
          <span className="truncate">{t('agentsPage.globalLibrary')}</span>
          <span aria-hidden="true">·</span>
        </>
      ) : null}
      <span data-testid="agents-count-badge" className="shrink-0 tabular-nums">
        {countLabel}
      </span>
      {showArchived ? (
        <>
          <span aria-hidden="true">·</span>
          <span className="shrink-0">{t('agentsPage.archivedShown')}</span>
        </>
      ) : null}
    </span>
  );

  const chipClass = (selected: boolean): string =>
    selected
      ? 'inline-flex h-7 cursor-pointer items-center gap-1.5 rounded-md bg-primary/14 px-2.5 text-xs font-medium text-foreground transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50'
      : 'inline-flex h-7 cursor-pointer items-center gap-1.5 rounded-md px-2.5 text-xs font-medium text-muted-foreground transition-colors hover:bg-accent hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50';

  return (
    <section
      data-testid="agents-tab"
      data-scope={isProjectContext ? 'project' : 'global'}
      className="relative flex min-h-0 flex-1 overflow-hidden text-foreground"
    >
      <div className="prometheon-sidebar-scroll min-h-0 min-w-0 flex-1 overflow-y-auto">
        <PageContainer width="wide" className="gap-6">
          <div className="flex flex-col gap-4">
            {isProjectContext ? (
              <div className="flex flex-wrap items-center justify-between gap-x-6 gap-y-3">
                <div className="flex min-w-0 flex-wrap items-center gap-3">
                  {/* Scope filter (project context only) */}
                  <div
                    {...part('tabs')}
                    role="tablist"
                    aria-label={t('agentsPage.filterScope')}
                    data-testid="agent-scope-filter-tabs"
                    className="inline-flex items-center gap-0.5 rounded-md bg-muted p-0.5"
                  >
                    {SCOPE_FILTER_OPTIONS.map((option) => {
                      const isSelected = effectiveScopeFilter === option.id;
                      const count = getScopeCount(option.id);
                      return (
                        <button
                          key={option.id}
                          {...part('tab', { state: isSelected ? 'selected' : undefined })}
                          type="button"
                          role="tab"
                          aria-selected={isSelected}
                          data-testid={`agent-scope-tab-${option.id}`}
                          onClick={(): void => { setScopeFilter(option.id); }}
                          className={
                            isSelected
                              ? 'inline-flex h-7 cursor-pointer items-center gap-1.5 rounded-sm bg-card px-2.5 text-xs font-medium text-foreground shadow-card transition-colors'
                              : 'inline-flex h-7 cursor-pointer items-center gap-1.5 rounded-sm px-2.5 text-xs font-medium text-muted-foreground transition-colors hover:text-foreground'
                          }
                        >
                          <span>{t(option.label)}</span>
                          <span className="tabular-nums text-muted-foreground">
                            {String(count)}
                          </span>
                        </button>
                      );
                    })}
                  </div>
                  {headerMeta}
                </div>
                <div className="flex shrink-0 flex-wrap items-center gap-2">
                  {headerActions}
                </div>
              </div>
            ) : (
              <PageHeader title={t('shell.page.agents')} meta={headerMeta} actions={headerActions} />
            )}

            <ProviderStatusStrip
              entries={providerStrip}
              installedCount={installedCount}
              isRefreshing={isRefreshing}
              onOpenHarness={onOpenHarness}
              onRefresh={(): void => { void runRefreshProviders(); }}
            />

            {/* Category filter chips */}
            <div
              role="group"
              aria-label={t('agentsPage.filterCategory')}
              className="flex flex-wrap items-center gap-1"
            >
              <button
                {...part('chip', { state: categoryFilter === 'All' ? 'pressed' : undefined })}
                type="button"
                data-testid="agents-category-filter-All"
                aria-pressed={categoryFilter === 'All'}
                onClick={(): void => { setCategoryFilter('All'); }}
                className={chipClass(categoryFilter === 'All')}
              >
                <span>{t('agentsPage.all')}</span>
                <span className="tabular-nums text-muted-foreground">
                  {String(scopedAndArchiveFilteredAgents.length)}
                </span>
              </button>

              {visibleFilterCategories.map((cat) => {
                const meta = getAgentCategoryMeta(cat);
                const isSelected = categoryFilter === cat;
                return (
                  <button
                    key={cat}
                    {...part('chip', { state: isSelected ? 'pressed' : undefined })}
                    type="button"
                    data-testid={`agents-category-filter-${cat}`}
                    aria-pressed={isSelected}
                    onClick={(): void => { setCategoryFilter(cat); }}
                    className={chipClass(isSelected)}
                  >
                    <span>{cat === 'None' ? t('agentsPage.uncategorized') : meta.label}</span>
                    <span className="tabular-nums text-muted-foreground">
                      {String(categoryCounts[cat])}
                    </span>
                  </button>
                );
              })}
            </div>
          </div>

          <ErrorBanner
            title={t('agentsPage.rosterError')}
            messages={rosterBannerMessages}
            onDismiss={handleDismissRosterError}
            testId="agents-error-banner"
          />
          <RemovedModelWarnings agents={visibleAgents} />

          <div
            className={
              enabledLibraryItems.length > 0
                ? 'grid grid-cols-1 items-start gap-6 xl:grid-cols-[minmax(0,1fr)_19rem]'
                : ''
            }
          >
            <div className="min-w-0">
              {loadingAgents ? (
                <p data-testid="agents-loading" className="py-6 text-mid text-muted-foreground">
                  {t('agentsPage.loading')}
                </p>
              ) : visibleAgents.length === 0 ? (
                <div data-testid="agents-empty-state" className="flex flex-wrap items-center gap-3 py-6">
                  <p className="text-mid text-muted-foreground">{t('agentsPage.empty')}</p>
                  <Button
                    variant="secondary"
                    size="sm"
                    onClick={(): void => { handleOpenCreateEditor(); }}
                    testId="empty-new-agent-button"
                  >
                    <span>{t('agentsPage.newAgent')}</span>
                  </Button>
                  {onLoadStarterAgents !== undefined ? (
                    <Button
                      variant="ghost"
                      size="sm"
                      onClick={(): void => { void onLoadStarterAgents(); }}
                      testId="load-starter-agents-button"
                    >
                      <Icon name="sparkles" className="h-3.5 w-3.5" aria-hidden="true" />
                      <span>{t('agentsPage.loadStarter')}</span>
                    </Button>
                  ) : null}
                </div>
              ) : (
                <div data-testid="agents-roster-grid" className="space-y-8">
                  {groupedAgentSections.map((group) => {
                    const meta = getAgentCategoryMeta(group.category);
                    return (
                      <section
                        key={group.category}
                        data-testid={`agents-group-${group.category}`}
                        className="space-y-3"
                      >
                        <SectionHeading
                          title={group.category === 'None' ? t('agentsPage.uncategorized') : meta.label}
                          count={group.agents.length}
                          countTestId={`agents-group-count-${group.category}`}
                        />

                        <div
                          className={
                            viewMode === 'list'
                              ? 'flex flex-col gap-2'
                              : 'grid grid-cols-1 gap-4 lg:grid-cols-2 2xl:grid-cols-3'
                          }
                        >
                          {group.agents.map((agent) => {
                            const isProjectScoped = agent.project_id !== undefined && agent.project_id !== null;
                            const attachedLibraryItems: readonly LibraryScannedItem[] =
                              agent.runtime.runtime_kind === 'cli_harness'
                                ? agent.runtime.tools.library_item_ids
                                    .map((itemId) => enabledLibraryItemsById.get(itemId))
                                    .filter((item): item is LibraryScannedItem => item !== undefined)
                                : [];
                            if (renamingAgentId === agent.id) {
                              return (
                                <RenameField
                                  key={agent.id}
                                  value={agent.name}
                                  label={t('agents.nameLabel')}
                                  testId={`agent-rename-input-${agent.id}`}
                                  onSave={(name) => renameAgent(agent, name)}
                                  onDone={(): void => { setRenamingAgentId(null); }}
                                />
                              );
                            }
                            return (
                              <AgentCard
                                key={agent.id}
                                agent={agent}
                                harnesses={resolvedHarnesses}
                                performanceCard={cardsByAgentId[agent.id] ?? null}
                                avatarUrl={agentAvatarSrc(agent, { picture: pictureHost?.url ?? null, file: resolveAvatarUrl })}
                                viewMode={viewMode}
                                showCategory={false}
                                scopeLabel={isProjectContext ? (isProjectScoped ? 'Project' : 'Global') : undefined}
                                attachedLibraryItems={attachedLibraryItems}
                                pickedLibraryItem={pickedLibraryItem}
                                onAttachLibraryItem={handleAttachLibraryItem}
                                onDetachLibraryItem={handleDetachLibraryItem}
                                onSelect={handleOpenEditEditor}
                                onEdit={handleOpenEditEditor}
                                onTest={trialRun.openTestAgent}
                                onDuplicate={(selected): void => { void runDuplicateAgent(selected); }}
                                onDelete={setDeletingAgent}
                                onRename={(selected): void => { setRenamingAgentId(selected.id); }}
                                onArchive={(selected, archived): void => { void archiveAgent(selected, archived); }}
                                updateOffer={agentOffer(agent.id)}
                                onInstallUpdate={setInstallAgent}
                                onQuickModelChange={(selected, nextModel, nextEffort): void => {
                                  void handleQuickModelChange(selected, nextModel, nextEffort);
                                }}
                              />
                            );
                          })}
                        </div>
                      </section>
                    );
                  })}
                </div>
              )}
            </div>

            {!hideLibraryPanel && enabledLibraryItems.length > 0 ? (
              <CompactLibraryPanel
                items={enabledLibraryItems}
                pickedItemId={pickedLibraryItemId}
                agentCount={visibleAgents.length}
                onPickItem={setPickedLibraryItemId}
                onAttachAllAgents={handleAttachAllLibraryItem}
                onOpenLibrary={handleOpenLibraryClick}
                className="xl:sticky xl:top-4"
              />
            ) : null}
          </div>

          {!hideLibraryPanel && enabledLibraryItems.length === 0 ? (
            <CompactLibraryPanel
              items={enabledLibraryItems}
              pickedItemId={pickedLibraryItemId}
              agentCount={visibleAgents.length}
              onPickItem={setPickedLibraryItemId}
              onAttachAllAgents={handleAttachAllLibraryItem}
              onOpenLibrary={handleOpenLibraryClick}
            />
          ) : null}
        </PageContainer>
      </div>

      {isRecentlyDeletedOpen ? (
        <div className="h-full shrink-0 max-xl:absolute max-xl:inset-y-0 max-xl:right-0 max-xl:z-30">
          <RecentlyDeletedDrawer
            apiBaseUrl={apiBaseUrl}
            versionsClient={resolvedVersionsClient}
            onClose={(): void => { setIsRecentlyDeletedOpen(false); }}
            onRestored={(item: RecentlyDeletedItem, restored): void => {
              if (item.kind === 'agent' && 'runtime' in restored) syncLoadedAgent(restored, false);
            }}
          />
        </div>
      ) : null}
      {sharedOverlays}

      <AgentImportJsonModal
        open={isImportModalOpen}
        installedPlugins={installedPlugins}
        harnessClient={harnessClient}
        onCreateAgent={onCreateAgent}
        onImported={handleAgentImportedJson}
        onClose={(): void => { setIsImportModalOpen(false); }}
      />

      <AgentImportCustomPyDialog
        open={isCustomPyModalOpen}
        projectId={isProjectContext ? projectId : null}
        defaultWorkspaceRoot={defaultWorkspaceRoot}
        customAgentsClient={resolvedCustomAgentsClient}
        spec003Client={resolvedSpec003Client}
        onImported={(imported): void => {
          setSessionImportedAgents((prev) => upsertAgentProfileInList(prev, imported));
          setIsCustomPyModalOpen(false);
        }}
        onClose={(): void => { setIsCustomPyModalOpen(false); }}
      />
    </section>
  );
}
