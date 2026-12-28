import { useEffect, useMemo, useRef, useState } from 'react';
import type { ChangeEvent, FormEvent, ReactElement } from 'react';
import { getOutputContractKind, type DefinitionUpdate, type EntityVersionDetail, type LibraryItemId, type LibraryScannedItem, type LogLineEntry, type PluginRegistry, type RecentlyDeletedItem, type RunId, type RunStatus, type StartTrialRunRequest, type TrialRunView } from '@prometheon/contracts';
import type {
  AgentCategory,
  AgentConfigFileDocument,
  AgentId,
  AgentProfile,
  CreateAgentProfileRequest,
  EffortId,
  HarnessCommandReport,
  HarnessId,
  HarnessOverview,
  InvocationPreview,
  InvocationPreviewRequest,
  ProjectId,
  RunHarnessCommandRequest,
  UpdateAgentProfileRequest,
} from '@prometheon/contracts';
import {
  Spec002ApiError,
  createLibraryApiClient,
  createWorkerApiClient,
  exportAgentProfileJson,
  extractConcurrencyConflict,
  mapApiErrorsToFields,
  newAgentFallback,
  parseAndValidateAgentConfigJson,
  useAgentRosterStore,
  useAppSettingsStore,
  useCatalogStore,
  useDisclaimerStore,
  useLibraryStore,
  useNavigationStore,
  usePluginsStore,
  versionedAgentAvatarUrl,
} from '@prometheon/domain';
import {
  createAgentCardsApiClient,
  createCustomAgentsApiClient,
  createRetentionApiClient,
  createSpec002ApiClient,
  createSpec003ApiClient,
  createTrialsApiClient,
  createVersionsApiClient,
  useAgentCardsStore,
  useProjectStore,
  type AgentCardsApiClient,
  type BuilderApiClient,
  type CustomAgentsApiClient,
  type HarnessConfigApiClient,
  type LibraryApiClient,
  type RetentionApiClient,
  type Spec002ApiClient,
  type Spec003ApiClient,
  type TrialsApiClient,
  type UpdateAgentRequestOptions,
  type VersionsApiClient,
  type WorkerApiClient,
} from '@prometheon/domain';
import { TrialRunPanel } from '@prometheon/inspectors';
import { BuilderModalSheet } from '../builder';
import { resolveApiBaseUrl } from '../origin';
import { DeleteImpactDialog } from '../settings/DeleteImpactDialog';
import { RenameField } from '../settings/RenameField';
import { projectPictureHost } from '../pictureHost';
import { RemovedModelWarnings } from '../settings/ModelsCatalogSettings';
import { createDefaultPluginRegistry } from '../registry';
import { getOfflineBundledAgents } from '../offlineDefinitions';
import {
  AgentCard,
  CustomAgentActionsProvider,
  InsideAgentEditor,
  TestAgentDialog,
  getAgentCategoryMeta,
} from '@prometheon/nodes';
import type { AgentNamedItem } from '@prometheon/nodes';
import {
  ActionMenu,
  AttachmentHostContext,
  Badge,
  Button,
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  DropdownMenuItem,
  DropdownMenuSeparator,
  ErrorBanner,
  FolderPickerModal,
  Icon,
  Input,
  PageContainer,
  part,
  PageHeader,
  SectionHeading,
  agentAvatarSrc,
  useI18n,
} from '@prometheon/ui';
import type { MessageKey } from '@prometheon/ui';
import { newAgentFallbackNoteIn } from '../settings/defaultCliWords';
import { AgentPluginsSection } from '../plugins/AgentPluginsSection';
import { deriveActivePluginGrants } from './ProjectAgentsOverridesView';
import { extractSubmissionError } from './shared';
import { CompactLibraryPanel } from '../library/CompactLibraryPanel';
import { RecentlyDeletedDrawer } from '../versions/RecentlyDeletedDrawer';
import { VersionRecoveryOverlay, type ConflictState, type UndoActionState } from '../versions/UndoBanner';
import { VersionHistoryDrawer } from '../versions/VersionHistoryDrawer';
import { ProviderVersionNotices } from './ProviderVersionNotices';
import { FlowConfirmModal } from '../flows/FlowConfirmModal';
import { definitionUpdateLabel, useDefinitionUpdates } from '../flows/useDefinitionUpdates';

export type AgentScopeFilter = 'all' | 'global' | 'project';
export type AgentViewMode = 'cards' | 'list';
export type AgentCategoryFilter = 'All' | AgentCategory;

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
}

interface ActiveTrialState { readonly runId: RunId; readonly agent: AgentProfile; readonly initialStatus: RunStatus; readonly view: TrialRunView | null; readonly logs: readonly LogLineEntry[]; readonly errorMessage: string | null }

type EditorState =
  | { readonly mode: 'create'; readonly draftAgent?: AgentProfile | undefined }
  | { readonly mode: 'edit'; readonly agent: AgentProfile };

interface ProviderStripEntry {
  readonly id: HarnessId;
  readonly displayName: string;
  readonly installed: boolean;
  readonly version: string | null;
  readonly versionNotice: string | null;
}

const SCOPE_FILTER_OPTIONS: readonly {
  readonly id: AgentScopeFilter;
  readonly label: MessageKey;
}[] = [
  { id: 'all', label: 'agentsPage.all' },
  { id: 'global', label: 'agentsPage.scope.global' },
  { id: 'project', label: 'agentsPage.scope.project' },
];

const CATEGORY_DISPLAY_ORDER: readonly AgentCategory[] = [
  'Cli',
  'Dev',
  'Artist',
  'Product',
  'Qa',
  'Research',
  'Writer',
  'None',
];

const CORE_FILTER_CATEGORIES: readonly AgentCategory[] = [
  'Cli',
  'Dev',
  'Artist',
  'Product',
  'Qa',
];

function buildProviderStripEntries(
  harnesses: readonly HarnessOverview[],
): readonly ProviderStripEntry[] {
  return harnesses.map((entry) => ({
    id: entry.descriptor.harness_id,
    displayName:
      entry.descriptor.display_name.trim().length > 0
        ? entry.descriptor.display_name
        : entry.descriptor.harness_id,
    installed: entry.detection.installed,
    version:
      entry.detection.version !== undefined &&
      entry.detection.version !== null &&
      entry.detection.version.trim().length > 0
        ? entry.detection.version.trim()
        : null,
    versionNotice: nonEmptyOrNull(entry.detection.checked_version_notice),
  }));
}

function nonEmptyOrNull(text: string | null | undefined): string | null {
  const trimmed = text?.trim() ?? '';
  return trimmed.length > 0 ? trimmed : null;
}

/** `cli 2.1.0` -> `2.1.0`: the pill already names the CLI. */
function formatProviderVersion(version: string): string {
  const parts = version.trim().split(/\s+/);
  const last = parts[parts.length - 1];
  return parts.length > 1 && last !== undefined && /\d/.test(last)
    ? last
    : version;
}

function collectRosterErrorMessages(err: unknown): readonly string[] {
  if (err instanceof Spec002ApiError) {
    const messages: string[] = [];
    const trimmedDetail = err.detail.trim();
    if (trimmedDetail.length > 0) {
      messages.push(trimmedDetail);
    }
    for (const fieldErr of err.fields) {
      const msg = fieldErr.message.trim();
      if (msg.length > 0 && !messages.includes(msg)) {
        messages.push(msg);
      }
    }
    return messages.length > 0
      ? messages
      : [`Request failed with HTTP ${String(err.status)}.`];
  }
  const extracted = extractSubmissionError(err);
  const messages: string[] = [extracted.errorMessage];
  for (const fieldMsg of Object.values(extracted.fieldErrors)) {
    const trimmed = fieldMsg.trim();
    if (trimmed.length > 0 && !messages.includes(trimmed)) {
      messages.push(trimmed);
    }
  }
  return messages;
}

function extractFormErrors(err: unknown): Record<string, string> {
  if (err instanceof Spec002ApiError) {
    const mapped = mapApiErrorsToFields(err.fields);
    if (Object.keys(mapped).length > 0) {
      return mapped;
    }
    return {
      _form:
        err.detail.trim().length > 0
          ? err.detail.trim()
          : `Request failed with HTTP ${String(err.status)}.`,
    };
  }
  const extracted = extractSubmissionError(err);
  if (Object.keys(extracted.fieldErrors).length > 0) {
    return extracted.fieldErrors;
  }
  return { _form: extracted.errorMessage };
}

function filterAgentsByScope(
  agents: readonly AgentProfile[],
  projectId: ProjectId | null,
  scopeFilter: AgentScopeFilter,
): readonly AgentProfile[] {
  if (projectId === null) {
    return agents.filter(
      (agent) => agent.project_id === undefined || agent.project_id === null,
    );
  }

  const inWorkspaceScope = agents.filter((agent) => {
    const owner = agent.project_id ?? null;
    return owner === null || owner === projectId;
  });

  switch (scopeFilter) {
    case 'all':
      return inWorkspaceScope;
    case 'global':
      return inWorkspaceScope.filter(
        (agent) => agent.project_id === undefined || agent.project_id === null,
      );
    case 'project':
      return inWorkspaceScope.filter((agent) => agent.project_id === projectId);
    default:
      return scopeFilter satisfies never;
  }
}

function escapeRegExp(raw: string): string {
  return raw.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

function harnessMatchesDescription(
  description: string,
  harness: HarnessOverview,
): boolean {
  const candidates = new Set<string>([
    harness.descriptor.harness_id.trim(),
    harness.descriptor.binary_name.trim(),
    harness.descriptor.display_name.trim(),
  ]);

  for (const candidate of candidates) {
    if (candidate.length === 0) {
      continue;
    }
    if (new RegExp(`(?<!\\w)${escapeRegExp(candidate)}(?!\\w)`, 'i').test(description)) {
      return true;
    }
  }
  return false;
}

export function resolveProviderFromDescription(
  description: string,
  harnesses: readonly HarnessOverview[],
): HarnessId {
  for (const harness of harnesses) {
    if (
      harness.detection.installed &&
      harnessMatchesDescription(description, harness)
    ) {
      return harness.descriptor.harness_id;
    }
  }

  const firstInstalled = harnesses.find((entry) => entry.detection.installed);
  return (
    firstInstalled?.descriptor.harness_id ??
    harnesses[0]?.descriptor.harness_id ??
    ''
  );
}

function upsertAgentProfileInList(
  list: readonly AgentProfile[],
  profile: AgentProfile,
): readonly AgentProfile[] {
  const exists = list.some((item) => item.id === profile.id);
  return exists
    ? list.map((item) => (item.id === profile.id ? profile : item))
    : [...list, profile];
}

function upsertAgentInRosterStore(profile: AgentProfile): void {
  useAgentRosterStore.setState((state) => ({
    agents: [...upsertAgentProfileInList(state.agents, profile)],
    errorMessage: null,
    fieldErrors: {},
  }));
}

function collectStoreAgentErrors(): readonly string[] {
  const storeState = useAgentRosterStore.getState();
  const messages: string[] = [];
  if (
    storeState.errorMessage !== null &&
    storeState.errorMessage.trim().length > 0
  ) {
    messages.push(storeState.errorMessage.trim());
  }
  for (const fieldMsg of Object.values(storeState.fieldErrors)) {
    const trimmed = fieldMsg.trim();
    if (trimmed.length > 0 && !messages.includes(trimmed)) {
      messages.push(trimmed);
    }
  }
  return messages;
}

async function readUploadedJsonFile(file: File): Promise<string> {
  if (typeof file.text === 'function') {
    return await file.text();
  }
  return await new Promise<string>((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = (): void => {
      resolve(typeof reader.result === 'string' ? reader.result : '');
    };
    reader.onerror = (): void => {
      reject(new Error('Failed to read the selected JSON file.'));
    };
    reader.readAsText(file);
  });
}

function triggerJsonFileDownload(fileName: string, jsonContent: string): void {
  if (
    typeof document === 'undefined' ||
    typeof Blob === 'undefined' ||
    typeof URL === 'undefined' ||
    typeof URL.createObjectURL !== 'function'
  ) {
    return;
  }
  const blob = new Blob([jsonContent], { type: 'application/json' });
  const objectUrl = URL.createObjectURL(blob);
  const anchor = document.createElement('a');
  anchor.href = objectUrl;
  anchor.download = fileName;
  anchor.style.display = 'none';
  document.body.appendChild(anchor);
  try {
    anchor.click();
  } finally {
    anchor.remove();
    if (typeof URL.revokeObjectURL === 'function') {
      URL.revokeObjectURL(objectUrl);
    }
  }
}

export function AgentsTab(props: AgentsTabProps): ReactElement {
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
    workerClient, projectRootPath, trialsClient, spec002Client, spec003Client, versionsClient, libraryClient, agentCardsClient, customAgentsClient, builderClient, onAgentRestored, registry, retentionClient,
    hideLibraryPanel = false,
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
  const activeGrants = useMemo(() => deriveActivePluginGrants(installedPlugins), [installedPlugins]);
  const defaultWorkspaceRoot = projectRootPath ?? (projectId !== null ? storeProjects.find((p) => p.id === projectId)?.root_path : undefined) ?? null;
  const workspaceOptions = useMemo(() => storeProjects.filter((p) => p.archived_at_utc_ms == null || p.id === projectId).map((p) => ({ path: p.root_path, label: `${p.name} (${p.root_path})` })), [storeProjects, projectId]);
  const resolveAvatarUrl = (id: AgentId, updatedAtUtcMs: number): string =>
    versionedAgentAvatarUrl(resolvedWorkerClient, id, updatedAtUtcMs);

  const [scopeFilter, setScopeFilter] = useState<AgentScopeFilter>('all');
  const [categoryFilter, setCategoryFilter] =
    useState<AgentCategoryFilter>('All');
  const [viewMode, setViewMode] = useState<AgentViewMode>('cards');
  const showArchived = useNavigationStore((s) => s.archivedShownIn.includes('agents'));
  const [editorState, setEditorState] = useState<EditorState | null>(null);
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
  const [installAgent, setInstallAgent] = useState<AgentProfile | null>(null);
  const [isInstallPending, setIsInstallPending] = useState<boolean>(false);
  const definitionUpdates = useDefinitionUpdates(harnessClient, {
    versionsClient: resolvedVersionsClient,
    onChanged: async (_kind, id): Promise<void> => { syncLoadedAgent(await resolvedSpec002Client.getAgent(id), true); },
  });
  const agentOffer = (id: AgentId): DefinitionUpdate | undefined => definitionUpdates.updates?.agents.find((u) => u.id === id);
  const installOffer = installAgent !== null ? agentOffer(installAgent.id) : undefined;
  const [importJsonText, setImportJsonText] = useState<string>('');
  const [importFileName, setImportFileName] = useState<string | null>(null);
  const [importErrors, setImportErrors] = useState<readonly string[]>([]);
  const [isImporting, setIsImporting] = useState<boolean>(false);
  const [isCustomPyModalOpen, setIsCustomPyModalOpen] = useState<boolean>(false);
  const [customPyPath, setCustomPyPath] = useState<string>('');
  const [customPyError, setCustomPyError] = useState<string | null>(null);
  const [importingCustomPy, setImportingCustomPy] = useState<boolean>(false);
  const [isCustomPyFolderOpen, setIsCustomPyFolderOpen] = useState<boolean>(false);
  const [lastAgentsProp, setLastAgentsProp] =
    useState<readonly AgentProfile[]>(agents);
  const [sessionImportedAgents, setSessionImportedAgents] = useState<
    readonly AgentProfile[]
  >([]);
  const [exportedAgentId, setExportedAgentId] = useState<AgentId | null>(null);
  const exportResetTimerRef = useRef<ReturnType<typeof setTimeout> | null>(
    null,
  );
  const [refreshingHarnesses, setRefreshingHarnesses] =
    useState<boolean>(false);
  const [submittingForm, setSubmittingForm] = useState<boolean>(false);
  const [rosterErrors, setRosterErrors] = useState<readonly string[]>([]);
  const [localFormErrors, setLocalFormErrors] = useState<
    Record<string, string>
  >({});
  const [loadedConfigState, setLoadedConfigState] = useState<{
    readonly agentId: AgentId;
    readonly doc: AgentConfigFileDocument;
  } | null>(null);
  const [loadedHarnessesState, setLoadedHarnessesState] = useState<{
    readonly client: HarnessConfigApiClient;
    readonly harnesses: readonly HarnessOverview[];
  } | null>(null);
  const [testingAgent, setTestingAgent] = useState<AgentProfile | null>(null);
  const [testingSubmitting, setTestingSubmitting] = useState<boolean>(false);
  const [testingError, setTestingError] = useState<string | null>(null);
  const [testingFieldErrors, setTestingFieldErrors] = useState<Record<string, string>>({});
  const [activeTrial, setActiveTrial] = useState<ActiveTrialState | null>(null);
  const activeTrialRunId = activeTrial?.runId ?? null;

  useEffect(() => {
    if (activeTrialRunId === null) return undefined;
    let cancelled = false;
    let reqSeq = 0;
    let loadedHash: string | null = null;
    const refreshTrialView = (): void => {
      const seq = ++reqSeq;
      void resolvedTrialsClient.getTrialRun(activeTrialRunId).then((view) => {
        if (cancelled || seq !== reqSeq) return;
        setActiveTrial((prev) => (prev?.runId === activeTrialRunId ? { ...prev, view, errorMessage: null } : prev));
        const node = view.run.nodes.find((n) => n.node_id === 'trial_agent') ?? view.run.nodes.find((n) => n.node_id !== 'start' && n.node_id !== 'end');
        const hash = node?.log_asset?.hash ?? null;
        if (hash !== null && hash !== loadedHash && resolvedTrialsClient.fetchAssetText !== undefined) {
          loadedHash = hash;
          void resolvedTrialsClient.fetchAssetText(hash).then((raw) => {
            if (cancelled || raw.length === 0) return;
            const ts = view.run.summary.finished_at_ms ?? view.run.summary.started_at_ms;
            const lines: LogLineEntry[] = raw.split('\n').filter((l, i, a) => i < a.length - 1 || l.length > 0).map((text) => ({ stream: 'Stdout', text, timestampUnixMs: ts }));
            setActiveTrial((prev) => (prev !== null && prev.runId === activeTrialRunId && prev.logs.length === 0 ? { ...prev, logs: lines } : prev));
          }).catch((): void => undefined);
        }
      }).catch((err: unknown): void => {
        if (cancelled || seq !== reqSeq) return;
        const { errorMessage: msg } = extractSubmissionError(err);
        setActiveTrial((prev) => (prev?.runId === activeTrialRunId ? { ...prev, errorMessage: msg } : prev));
      });
    };
    refreshTrialView();
    const unsub = resolvedTrialsClient.subscribeTrialEvents?.(activeTrialRunId, {
      onEvent: (ev): void => {
        if (cancelled) return;
        if ('NodeLogChunk' in ev && ev.NodeLogChunk !== undefined) {
          const c = ev.NodeLogChunk;
          setActiveTrial((prev) => (prev?.runId === activeTrialRunId ? { ...prev, logs: [...prev.logs, { stream: c.stream, text: c.text, timestampUnixMs: c.timestamp_unix_ms }] } : prev));
          return;
        }
        refreshTrialView();
      },
    });
    return (): void => { cancelled = true; unsub?.(); };
  }, [activeTrialRunId, resolvedTrialsClient]);

  function handleOpenTestAgent(agent: AgentProfile): void {
    setTestingError(null); setTestingFieldErrors({}); setTestingAgent(agent);
  }
  async function handleStartTrial(req: StartTrialRunRequest): Promise<void> {
    if (testingAgent === null || testingSubmitting) return;
    const agent = testingAgent;
    setTestingSubmitting(true); setTestingError(null); setTestingFieldErrors({});
    try {
      const started = await resolvedTrialsClient.startAgentTrial(agent.id, req);
      setTestingAgent(null);
      setActiveTrial({ runId: started.run_id, agent, initialStatus: started.status, view: null, logs: [], errorMessage: null });
    } catch (err: unknown) {
      if (useDisclaimerStore.getState().promptIfRequired(err)) {
        // Close the trial form so one Escape in the dialog never closes two layers; the person
        // opens the trial again after accepting.
        setTestingAgent(null);
        return;
      }
      const extracted = extractSubmissionError(err);
      setTestingError(extracted.errorMessage); setTestingFieldErrors(extracted.fieldErrors);
    } finally { setTestingSubmitting(false); }
  }

  if (lastAgentsProp !== agents) {
    setLastAgentsProp(agents);
    if (sessionImportedAgents.length > 0 && agents.length > 0) {
      const propIds = new Set<AgentId>(agents.map((agent) => agent.id));
      const remaining = sessionImportedAgents.filter(
        (item) => !propIds.has(item.id),
      );
      if (remaining.length !== sessionImportedAgents.length) {
        setSessionImportedAgents(remaining);
      }
    }
  }

  useEffect(() => {
    const hasAppClients =
      spec002Client !== undefined || harnessClient !== undefined;
    if (agentCardsClient === undefined && !hasAppClients) {
      return undefined;
    }
    void loadAgentCards(resolvedAgentCardsClient, projectId ?? undefined);
    return undefined;
  }, [
    agentCardsClient,
    harnessClient,
    loadAgentCards,
    projectId,
    resolvedAgentCardsClient,
    spec002Client,
  ]);

  useEffect(() => {
    return (): void => {
      if (exportResetTimerRef.current !== null) {
        clearTimeout(exportResetTimerRef.current);
      }
    };
  }, []);

  useEffect(() => {
    if (!isImportModalOpen) {
      return undefined;
    }
    const handleKeyDown = (event: KeyboardEvent): void => {
      if (event.key === 'Escape' && !isImporting) {
        event.preventDefault();
        setIsImportModalOpen(false);
        setImportErrors([]);
      }
    };
    window.addEventListener('keydown', handleKeyDown);
    return (): void => {
      window.removeEventListener('keydown', handleKeyDown);
    };
  }, [isImportModalOpen, isImporting]);

  const resolvedRegistry = useMemo<PluginRegistry>(() => registry ?? createDefaultPluginRegistry(), [registry]);

  // The roster holds archived agents too; the list below hides them unless Show archived is on.
  const effectiveAgents = useMemo<readonly AgentProfile[]>(() => {
    if (sessionImportedAgents.length === 0) {
      return agents;
    }
    const byId = new Map<AgentId, AgentProfile>();
    for (const agent of agents) {
      byId.set(agent.id, agent);
    }
    for (const imported of sessionImportedAgents) {
      if (!byId.has(imported.id)) {
        byId.set(imported.id, imported);
      }
    }
    return [...byId.values()];
  }, [agents, sessionImportedAgents]);

  const templateAgents = useMemo<readonly AgentProfile[]>(() => {
    const offlineAgents = getOfflineBundledAgents(harnessClient);
    if (offlineAgents.length === 0) {
      return effectiveAgents;
    }
    const byId = new Map<AgentId, AgentProfile>();
    for (const def of offlineAgents) {
      byId.set(def.id, def);
    }
    for (const agent of effectiveAgents) {
      byId.set(agent.id, agent);
    }
    return [...byId.values()];
  }, [effectiveAgents, harnessClient]);

  useEffect(() => {
    if (harnessesProp !== undefined || harnessClient === undefined) {
      return undefined;
    }
    let cancelled = false;
    void harnessClient
      .listHarnesses()
      .then((overviews) => {
        if (!cancelled) {
          setLoadedHarnessesState({ client: harnessClient, harnesses: overviews });
        }
      })
      .catch((err: unknown): void => {
        if (!cancelled) {
          setLoadedHarnessesState({ client: harnessClient, harnesses: [] });
          setRosterErrors(collectRosterErrorMessages(err));
        }
      });
    return (): void => {
      cancelled = true;
    };
  }, [harnessesProp, harnessClient]);

  const loadedHarnesses =
    harnessClient !== undefined &&
    loadedHarnessesState !== null &&
    loadedHarnessesState.client === harnessClient
      ? loadedHarnessesState.harnesses
      : null;

  const resolvedHarnesses = useMemo<readonly HarnessOverview[]>(
    () => harnessesProp ?? loadedHarnesses ?? [],
    [harnessesProp, loadedHarnesses],
  );

  const editingAgentId: AgentId | null =
    editorState !== null && editorState.mode === 'edit'
      ? editorState.agent.id
      : null;

  useEffect(() => {
    if (editingAgentId === null || harnessClient === undefined) {
      return undefined;
    }
    let cancelled = false;
    void harnessClient
      .getAgentConfigFile(editingAgentId)
      .then((doc) => {
        if (!cancelled) {
          setLoadedConfigState({ agentId: editingAgentId, doc });
        }
      })
      .catch((): void => {
        // Offline fallback uses buildPreviewAgentConfigJson in AgentProfileForm.
      });
    return (): void => {
      cancelled = true;
    };
  }, [editingAgentId, harnessClient]);

  const resolvedConfigDocument: AgentConfigFileDocument | null = useMemo(() => {
    if (editorState === null || editorState.mode !== 'edit') {
      return null;
    }
    if (
      loadedConfigState !== null &&
      loadedConfigState.agentId === editorState.agent.id
    ) {
      return loadedConfigState.doc;
    }
    return null;
  }, [editorState, loadedConfigState]);

  const handleExecuteHarnessCommand = useMemo<
    | ((
        harnessId: HarnessId,
        req: RunHarnessCommandRequest,
      ) => Promise<HarnessCommandReport>)
    | undefined
  >(() => {
    if (harnessClient === undefined) {
      return undefined;
    }
    return (
      harnessId: HarnessId,
      req: RunHarnessCommandRequest,
    ): Promise<HarnessCommandReport> =>
      harnessClient.runHarnessCommand(harnessId, req);
  }, [harnessClient]);

  const handlePreviewHarnessInvocation = useMemo<
    | ((
        harnessId: HarnessId,
        req: InvocationPreviewRequest,
      ) => Promise<InvocationPreview>)
    | undefined
  >(() => {
    const preview = harnessClient?.previewHarnessInvocation;
    if (preview === undefined) {
      return undefined;
    }
    return (
      harnessId: HarnessId,
      req: InvocationPreviewRequest,
    ): Promise<InvocationPreview> => preview(harnessId, req);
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
    const hasAppClients =
      spec002Client !== undefined || harnessClient !== undefined;
    if (
      libraryClient === undefined &&
      (!hasAppClients || useLibraryStore.getState().items.length > 0)
    ) {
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
          if (!cancelled) {
            useLibraryStore.setState({ items });
          }
        })
        .catch((): void => {
          // Offline or unmocked fetch environments fail silently without disturbing roster.
        });
    }
    return (): void => {
      cancelled = true;
    };
  }, [
    harnessClient,
    isProjectContext,
    libraryClient,
    projectId,
    refreshLibrary,
    resolvedLibraryClient,
    spec002Client,
  ]);

  const enabledLibraryItems = useMemo<readonly LibraryScannedItem[]>(
    () => libraryItems.filter((item) => item.enabled),
    [libraryItems],
  );

  const enabledLibraryItemsById = useMemo<ReadonlyMap<LibraryItemId, LibraryScannedItem>>(
    () => new Map(enabledLibraryItems.map((item) => [item.id, item])),
    [enabledLibraryItems],
  );

  const pickedLibraryItem = useMemo<LibraryScannedItem | null>(
    () =>
      pickedLibraryItemId === null
        ? null
        : (enabledLibraryItemsById.get(pickedLibraryItemId) ?? null),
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
            (item.kind === 'Plugin' &&
              (item.plugin_manifest?.capabilities.includes('skill') ?? false)),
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
            (item.kind === 'Plugin' &&
              (item.plugin_manifest?.capabilities.includes('mcp_tools') ?? false)),
        )
        .map((item) => ({ id: item.id, name: item.name })),
    [enabledLibraryItems],
  );
  const effectiveScopeFilter: AgentScopeFilter = isProjectContext
    ? scopeFilter
    : 'global';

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
      return effectiveAgents.filter(
        (agent) => agent.project_id === undefined || agent.project_id === null,
      );
    }
    return effectiveAgents.filter((agent) => {
      const owner = agent.project_id ?? null;
      return owner === null || owner === projectId;
    });
  }, [effectiveAgents, isProjectContext, projectId]);

  const globalCount = useMemo<number>(
    () =>
      workspaceAgents.filter(
        (agent) => agent.project_id === undefined || agent.project_id === null,
      ).length,
    [workspaceAgents],
  );

  const projectOnlyCount = useMemo<number>(
    () =>
      isProjectContext
        ? workspaceAgents.filter((agent) => agent.project_id === projectId)
            .length
        : 0,
    [workspaceAgents, isProjectContext, projectId],
  );

  const scopedAndArchiveFilteredAgents = useMemo<readonly AgentProfile[]>(
    () =>
      filterAgentsByScope(
        effectiveAgents,
        isProjectContext ? projectId : null,
        effectiveScopeFilter,
      ).filter((agent) => showArchived || !(agent.ui_meta?.archived ?? false)),
    [
      effectiveAgents,
      isProjectContext,
      projectId,
      effectiveScopeFilter,
      showArchived,
    ],
  );

  const categoryCounts = useMemo<Readonly<Record<AgentCategory, number>>>(() => {
    const counts: Record<AgentCategory, number> = {
      None: 0,
      Cli: 0,
      Dev: 0,
      Artist: 0,
      Product: 0,
      Qa: 0,
      Research: 0,
      Writer: 0,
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
      if (categoryCounts[cat] > 0) {
        extras.push(cat);
      }
    }
    return [...CORE_FILTER_CATEGORIES, ...extras];
  }, [categoryCounts]);

  const visibleAgents = useMemo<readonly AgentProfile[]>(() => {
    if (categoryFilter === 'All') {
      return scopedAndArchiveFilteredAgents;
    }
    return scopedAndArchiveFilteredAgents.filter(
      (agent) => (agent.ui_meta?.category ?? 'None') === categoryFilter,
    );
  }, [scopedAndArchiveFilteredAgents, categoryFilter]);

  const groupedAgentSections = useMemo<
    readonly {
      readonly category: AgentCategory;
      readonly agents: readonly AgentProfile[];
    }[]
  >(() => {
    const groups: {
      readonly category: AgentCategory;
      readonly agents: readonly AgentProfile[];
    }[] = [];
    for (const category of CATEGORY_DISPLAY_ORDER) {
      const matching = visibleAgents.filter(
        (agent) => (agent.ui_meta?.category ?? 'None') === category,
      );
      if (matching.length > 0) {
        groups.push({ category, agents: matching });
      }
    }
    return groups;
  }, [visibleAgents]);

  const rosterBannerMessages = useMemo<readonly string[]>(() => {
    if (rosterErrors.length > 0) {
      return rosterErrors;
    }
    if (editorState !== null) {
      return [];
    }
    const messages: string[] = [];
    if (
      errorMessage !== undefined &&
      errorMessage !== null &&
      errorMessage.trim().length > 0
    ) {
      messages.push(errorMessage.trim());
    }
    if (fieldErrors !== undefined) {
      for (const msg of Object.values(fieldErrors)) {
        const trimmed = msg.trim();
        if (trimmed.length > 0 && !messages.includes(trimmed)) {
          messages.push(trimmed);
        }
      }
    }
    return messages;
  }, [rosterErrors, editorState, errorMessage, fieldErrors]);

  const editorServerErrors = useMemo<Readonly<Record<string, string>>>(() => {
    const merged: Record<string, string> = {
      ...(fieldErrors ?? {}),
      ...localFormErrors,
    };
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
    setEditorState(
      draftAgent !== undefined ? { mode: 'create', draftAgent } : { mode: 'create' },
    );
  }

  function handleOpenEditEditor(agent: AgentProfile): void {
    setLocalFormErrors({});
    setRosterErrors([]);
    if (exportResetTimerRef.current !== null) {
      clearTimeout(exportResetTimerRef.current);
      exportResetTimerRef.current = null;
    }
    setExportedAgentId(null);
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
    if (exportResetTimerRef.current !== null) {
      clearTimeout(exportResetTimerRef.current);
      exportResetTimerRef.current = null;
    }
    setExportedAgentId(null);
    onClearErrors?.();
  }

  async function handleImportCustomPySubmit(event: FormEvent<HTMLFormElement>): Promise<void> {
    event.preventDefault();
    const trimmed = customPyPath.trim();
    if (trimmed.length === 0 || importingCustomPy) return;
    setImportingCustomPy(true);
    setCustomPyError(null);
    try {
      const imported = await resolvedCustomAgentsClient.importCustomAgent({
        source_path: trimmed,
        project_id: isProjectContext ? projectId : null,
      });
      upsertAgentInRosterStore(imported);
      setSessionImportedAgents((prev) => upsertAgentProfileInList(prev, imported));
      setIsCustomPyModalOpen(false);
      setCustomPyPath('');
    } catch (err: unknown) {
      setCustomPyError(extractSubmissionError(err).errorMessage);
    } finally {
      setImportingCustomPy(false);
    }
  }

  function handleOpenImportModal(): void {
    setImportJsonText('');
    setImportFileName(null);
    setImportErrors([]);
    setIsImportModalOpen(true);
  }

  function handleCloseImportModal(): void {
    if (isImporting) {
      return;
    }
    setIsImportModalOpen(false);
    setImportErrors([]);
  }

  async function handleImportFileChange(
    event: ChangeEvent<HTMLInputElement>,
  ): Promise<void> {
    const file = event.currentTarget.files?.[0];
    event.currentTarget.value = '';
    if (file === undefined) {
      return;
    }
    try {
      const contents = await readUploadedJsonFile(file);
      setImportJsonText(contents);
      setImportFileName(file.name);
      setImportErrors([]);
    } catch (err: unknown) {
      setImportErrors(collectRosterErrorMessages(err));
    }
  }

  async function handleImportSubmit(
    event: FormEvent<HTMLFormElement>,
  ): Promise<void> {
    event.preventDefault();
    const parsed = parseAndValidateAgentConfigJson(importJsonText);
    if (!parsed.ok) {
      setImportErrors(parsed.errors);
      return;
    }

    setImportErrors([]);
    setIsImporting(true);
    try {
      let resolvedProfile: AgentProfile;
      if (harnessClient?.importAgentConfig !== undefined) {
        resolvedProfile = await harnessClient.importAgentConfig(parsed.config);
        upsertAgentInRosterStore(resolvedProfile);
      } else {
        const createPayload: CreateAgentProfileRequest = {
          project_id: null,
          name: parsed.profile.name,
          role: parsed.profile.role,
          avatar_cas_hash: parsed.profile.avatar_cas_hash ?? null,
          runtime: parsed.profile.runtime,
          output_contract: parsed.profile.output_contract,
          budgets: parsed.profile.budgets,
          ui_meta: parsed.profile.ui_meta ?? null,
        };
        const created = await onCreateAgent(createPayload);
        if (created !== undefined && created !== null) {
          resolvedProfile = created;
          upsertAgentInRosterStore(resolvedProfile);
        } else if (created === null) {
          const storeErrors = collectStoreAgentErrors();
          if (storeErrors.length > 0) {
            setImportErrors(storeErrors);
            return;
          }
          resolvedProfile = parsed.profile;
          upsertAgentInRosterStore(resolvedProfile);
        } else {
          resolvedProfile = parsed.profile;
          upsertAgentInRosterStore(resolvedProfile);
        }
      }

      setSessionImportedAgents((prev) =>
        upsertAgentProfileInList(prev, resolvedProfile),
      );
      const importedCategory: AgentCategory =
        resolvedProfile.ui_meta?.category ?? 'None';
      if (categoryFilter !== 'All' && categoryFilter !== importedCategory) {
        setCategoryFilter('All');
      }
      if (
        isProjectContext &&
        effectiveScopeFilter === 'project' &&
        (resolvedProfile.project_id ?? null) === null
      ) {
        setScopeFilter('all');
      }
      setRosterErrors([]);
      onClearErrors?.();
      setIsImportModalOpen(false);
      setImportJsonText('');
      setImportFileName(null);
    } catch (err: unknown) {
      setImportErrors(collectRosterErrorMessages(err));
    } finally {
      setIsImporting(false);
    }
  }

  const exportableAgentJson = useMemo<string | null>(() => {
    if (
      editorState === null ||
      editorState.mode !== 'edit' ||
      editorState.agent.runtime.runtime_kind !== 'cli_harness'
    ) {
      return null;
    }
    const providerId = editorState.agent.runtime.provider;
    const matchedHarness = resolvedHarnesses.find(
      (item) => item.descriptor.harness_id === providerId,
    );
    return exportAgentProfileJson(
      editorState.agent,
      matchedHarness?.descriptor.harness_class ?? null,
    );
  }, [editorState, resolvedHarnesses]);

  function handleExportAgentJson(): void {
    if (
      editorState === null ||
      editorState.mode !== 'edit' ||
      exportableAgentJson === null
    ) {
      return;
    }
    triggerJsonFileDownload(
      `${editorState.agent.id}.json`,
      exportableAgentJson,
    );
    setExportedAgentId(editorState.agent.id);
    if (exportResetTimerRef.current !== null) {
      clearTimeout(exportResetTimerRef.current);
    }
    exportResetTimerRef.current = setTimeout(() => {
      setExportedAgentId(null);
      exportResetTimerRef.current = null;
    }, 1800);
  }

  async function runRefreshProviders(): Promise<void> {
    setRosterErrors([]);
    onClearErrors?.();
    setRefreshingHarnesses(true);
    try {
      if (onRefreshHarnesses !== undefined) {
        const refreshed = await onRefreshHarnesses();
        if (refreshed !== undefined && harnessClient !== undefined) {
          setLoadedHarnessesState({
            client: harnessClient,
            harnesses: refreshed,
          });
        }
      } else if (harnessClient !== undefined) {
        const refreshed = await harnessClient.refreshHarnesses();
        setLoadedHarnessesState({
          client: harnessClient,
          harnesses: refreshed,
        });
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
        setSessionImportedAgents((prev) =>
          prev.filter((item) => item.id !== agent.id),
        );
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

  const syncLoadedAgent = (loaded: AgentProfile, updateEditor: boolean): void => {
    const rev = resolvedSpec002Client.getAgentRevision?.(loaded.id) ?? null;
    if (rev !== null) useAgentRosterStore.getState().setAgentRevision(loaded.id, rev);
    upsertAgentInRosterStore(loaded);
    if (sessionImportedAgents.some((i) => i.id === loaded.id)) setSessionImportedAgents((p) => upsertAgentProfileInList(p, loaded));
    if (updateEditor) setEditorState((p) => (p !== null && p.mode === 'edit' && p.agent.id === loaded.id ? { mode: 'edit', agent: loaded } : p));
  };
  const applySavedAgentUpdate = (updated: AgentProfile, prevRev: number | null, closeEditor: boolean): void => {
    syncLoadedAgent(updated, false);
    if (closeEditor) setEditorState(null);
    if (prevRev !== null && prevRev >= 1) setUndoState({ kind: 'save', id: updated.id, name: updated.name, prevRevision: prevRev });
  };
  const readAgentRevision = (agentId: AgentId): number | null =>
    useAgentRosterStore.getState().agentRevisions[agentId] ?? resolvedSpec002Client.getAgentRevision?.(agentId) ?? null;
  const toUpdatePayload = (p: CreateAgentProfileRequest | UpdateAgentProfileRequest): UpdateAgentProfileRequest => ({
    name: p.name, role: p.role, avatar_cas_hash: p.avatar_cas_hash ?? null, runtime: p.runtime, output_contract: p.output_contract, budgets: p.budgets, ui_meta: p.ui_meta ?? null,
  });

  async function handleQuickModelChange(
    agent: AgentProfile,
    nextModel: string,
    nextEffort: EffortId | null,
  ): Promise<void> {
    if (agent.runtime.runtime_kind !== 'cli_harness') {
      return;
    }
    setRosterErrors([]);
    onClearErrors?.();
    const updatePayload: UpdateAgentProfileRequest = {
      name: agent.name,
      role: agent.role,
      avatar_cas_hash: agent.avatar_cas_hash ?? null,
      runtime: {
        ...agent.runtime,
        model: nextModel,
        effort: nextEffort,
      },
      output_contract: agent.output_contract,
      budgets: agent.budgets,
      ui_meta: agent.ui_meta ?? null,
    };
    const prevRev = readAgentRevision(agent.id);
    try {
      const updated = prevRev !== null ? await onUpdateAgent(agent.id, updatePayload, { ifMatchRevision: prevRev }) : await onUpdateAgent(agent.id, updatePayload);
      if (updated !== undefined && updated !== null) applySavedAgentUpdate(updated, prevRev, false);
    } catch (err: unknown) {
      const conflict = extractConcurrencyConflict(err);
      if (conflict !== null) { setPendingConflict({ id: agent.id, name: agent.name, payload: { req: updatePayload, closeEditor: false }, conflict }); return; }
      setRosterErrors(collectRosterErrorMessages(err));
    }
  }

  async function updateAgentLibraryItems(
    agent: AgentProfile,
    nextIds: readonly LibraryItemId[],
  ): Promise<void> {
    if (agent.runtime.runtime_kind !== 'cli_harness') {
      return;
    }
    setRosterErrors([]);
    onClearErrors?.();
    const updatePayload: UpdateAgentProfileRequest = {
      name: agent.name,
      role: agent.role,
      avatar_cas_hash: agent.avatar_cas_hash ?? null,
      runtime: {
        ...agent.runtime,
        tools: {
          ...agent.runtime.tools,
          library_item_ids: [...nextIds],
        },
      },
      output_contract: agent.output_contract,
      budgets: agent.budgets,
      ui_meta: agent.ui_meta ?? null,
    };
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

  function handleAttachLibraryItem(
    agent: AgentProfile,
    itemId: LibraryItemId,
  ): void {
    if (agent.runtime.runtime_kind !== 'cli_harness') {
      return;
    }
    if (agent.runtime.tools.library_item_ids.includes(itemId)) {
      return;
    }
    void updateAgentLibraryItems(agent, [
      ...agent.runtime.tools.library_item_ids,
      itemId,
    ]);
  }

  function handleDetachLibraryItem(
    agent: AgentProfile,
    itemId: LibraryItemId,
  ): void {
    if (agent.runtime.runtime_kind !== 'cli_harness') {
      return;
    }
    const nextIds = agent.runtime.tools.library_item_ids.filter(
      (id) => id !== itemId,
    );
    if (nextIds.length === agent.runtime.tools.library_item_ids.length) {
      return;
    }
    void updateAgentLibraryItems(agent, nextIds);
  }

  async function handleAttachAllLibraryItem(
    itemId: LibraryItemId,
  ): Promise<void> {
    for (const agent of visibleAgents) {
      if (
        agent.runtime.runtime_kind === 'cli_harness' &&
        !agent.runtime.tools.library_item_ids.includes(itemId)
      ) {
        await updateAgentLibraryItems(agent, [
          ...agent.runtime.tools.library_item_ids,
          itemId,
        ]);
      }
    }
  }

  async function handleFormSubmit(
    payload: CreateAgentProfileRequest | UpdateAgentProfileRequest,
  ): Promise<void> {
    if (editorState === null) {
      return;
    }
    setLocalFormErrors({});
    onClearErrors?.();
    setSubmittingForm(true);

    try {
      if (editorState.mode === 'edit') {
        const updatePayload: UpdateAgentProfileRequest = {
          name: payload.name,
          role: payload.role,
          avatar_cas_hash: payload.avatar_cas_hash ?? null,
          runtime: payload.runtime,
          output_contract: payload.output_contract,
          budgets: payload.budgets,
          ui_meta: payload.ui_meta ?? null,
        };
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
        const createPayload: CreateAgentProfileRequest = {
          project_id: targetProjectId,
          name: payload.name,
          role: payload.role,
          avatar_cas_hash: payload.avatar_cas_hash ?? null,
          runtime: payload.runtime,
          output_contract: payload.output_contract,
          budgets: payload.budgets,
          ui_meta: payload.ui_meta ?? null,
        };
        const created = await onCreateAgent(createPayload);
        if (created !== null) {
          setEditorState(null);
        }
      }
    } catch (err: unknown) {
      const conflict = editorState.mode === 'edit' ? extractConcurrencyConflict(err) : null;
      if (conflict !== null && editorState.mode === 'edit') { setPendingConflict({ id: editorState.agent.id, name: payload.name, payload: { req: toUpdatePayload(payload), closeEditor: true }, conflict }); return; }
      setLocalFormErrors(extractFormErrors(err));
    } finally {
      setSubmittingForm(false);
    }
  }

  function getScopeCount(scope: AgentScopeFilter): number {
    switch (scope) {
      case 'all':
        return workspaceAgents.length;
      case 'global':
        return globalCount;
      case 'project':
        return projectOnlyCount;
      default:
        return scope satisfies never;
    }
  }

  const handleOpenLibraryClick = (): void => {
    if (onOpenLibrary !== undefined) {
      onOpenLibrary();
      return;
    }
    useNavigationStore.getState().setActivePage('library');
  };

  const isRefreshing =
    loadingHarnesses ||
    refreshingHarnesses ||
    (harnessesProp === undefined &&
      harnessClient !== undefined &&
      loadedHarnesses === null);

  const handleAgentRestored = async (
    detail: EntityVersionDetail,
  ): Promise<void> => {
    if (versionsAgent === null) {
      return;
    }
    const targetId = versionsAgent.id;
    try {
      const reloaded = await resolvedSpec002Client.getAgent(targetId);
      upsertAgentInRosterStore(reloaded);
      setSessionImportedAgents((prev) =>
        prev.some((item) => item.id === reloaded.id)
          ? upsertAgentProfileInList(prev, reloaded)
          : prev,
      );
      setEditorState((prev) =>
        prev !== null && prev.mode === 'edit' && prev.agent.id === reloaded.id
          ? { mode: 'edit', agent: reloaded }
          : prev,
      );
      setVersionsAgent(reloaded);
    } catch {
      // Best-effort refresh when offline or using mocked versionsClient only.
    }
    await onAgentRestored?.(targetId, detail);
  };

  const recentlyDeletedDrawerElement: ReactElement | null = isRecentlyDeletedOpen ? (
    <div className="h-full shrink-0 max-xl:absolute max-xl:inset-y-0 max-xl:right-0 max-xl:z-30">
      <RecentlyDeletedDrawer apiBaseUrl={apiBaseUrl} versionsClient={resolvedVersionsClient} onClose={(): void => { setIsRecentlyDeletedOpen(false); }} onRestored={(item: RecentlyDeletedItem, restored): void => { if (item.kind === 'agent' && 'runtime' in restored) syncLoadedAgent(restored, false); }} />
    </div>
  ) : null;

  const recoveryOverlayElement: ReactElement = (
    <VersionRecoveryOverlay
      entityKindLabel="agent" conflictState={pendingConflict} onUpdateConflict={setPendingConflict}
      onKeepMine={async (s): Promise<void> => { const u = await onUpdateAgent(s.id, s.payload.req, { ifMatchRevision: s.conflict.current_revision }); if (u !== undefined && u !== null) { setPendingConflict(null); applySavedAgentUpdate(u, s.conflict.current_revision, s.payload.closeEditor); } }}
      onTakeTheirs={async (s): Promise<void> => { syncLoadedAgent(await resolvedSpec002Client.getAgent(s.id), true); setPendingConflict(null); }}
      undoState={undoState} onClearUndo={(): void => { setUndoState(null); }}
      onUndo={async (s): Promise<void> => {
        if (s.kind === 'save') { await resolvedVersionsClient.restoreVersion('agent', s.id, s.prevRevision); try { syncLoadedAgent(await resolvedSpec002Client.getAgent(s.id), true); } catch { /* offline */ } }
        else { const r = await resolvedVersionsClient.restoreDeletedItem('agent', s.id); if ('runtime' in r) syncLoadedAgent(r, false); }
      }}
      onUndoError={(err): void => { setRosterErrors(collectRosterErrorMessages(err)); }}
    />
  );

  // One confirmation for an offered update, from the agent's card and from its own page.
  const installConfirmElement: ReactElement = (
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
  );

  const deleteDialogElement: ReactElement = (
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
  );
  const versionsDrawerElement: ReactElement | null =
    versionsAgent !== null ? (
      <div className="h-full shrink-0 max-xl:absolute max-xl:inset-y-0 max-xl:right-0 max-xl:z-30">
        <VersionHistoryDrawer
          kind="agent"
          entityId={versionsAgent.id}
          entityName={versionsAgent.name}
          apiBaseUrl={apiBaseUrl}
          versionsClient={resolvedVersionsClient}
          onClose={(): void => {
            setVersionsAgent(null);
          }}
          onRestored={handleAgentRestored}
        />
      </div>
    ) : null;

  const trialDrawerElement: ReactElement | null = activeTrial !== null ? (
    <div className="h-full shrink-0 max-xl:absolute max-xl:inset-y-0 max-xl:right-0 max-xl:z-30">
      <TrialRunPanel
        runId={activeTrial.runId} initialStatus={activeTrial.initialStatus} agentName={activeTrial.agent.name}
        outputKind={getOutputContractKind(activeTrial.agent.output_contract)} trial={activeTrial.view} logs={activeTrial.logs}
        errorMessage={activeTrial.errorMessage} apiBaseUrl={apiBaseUrl} registry={registry} onClose={(): void => { setActiveTrial(null); }}
      />
    </div>
  ) : null;

  const testAgentDialogElement: ReactElement = (
    <TestAgentDialog
      open={testingAgent !== null} agent={testingAgent} defaultWorkspaceRoot={defaultWorkspaceRoot} workspaceOptions={workspaceOptions}
      submitting={testingSubmitting} errorMessage={testingError} fieldErrors={testingFieldErrors} onSubmit={handleStartTrial}
      onClose={(): void => { if (!testingSubmitting) setTestingAgent(null); }}
      onBrowseDirectory={(path, includeHidden) => resolvedSpec003Client.browseDirectory(path, includeHidden)}
      onCheckDirectory={(path) => resolvedSpec003Client.checkDirectory(path)}
      onCreateDirectory={(parentPath, name) => resolvedSpec003Client.createDirectory({ parent_path: parentPath, name })}
    />
  );

  const builderModalElement: ReactElement = (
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
  );

  if (editorState !== null) {
    const editorPageOffer = editorState.mode === 'edit' ? agentOffer(editorState.agent.id) : undefined;
    return (
      <section
        data-testid="agents-tab"
        data-scope={isProjectContext ? 'project' : 'global'}
        className="relative flex min-h-0 flex-1 overflow-hidden text-foreground"
      >
        <div
          data-testid="agent-profile-drawer"
          className="prometheon-sidebar-scroll min-h-0 min-w-0 flex-1 overflow-y-auto"
        >
          <div className="mx-auto flex w-full max-w-3xl flex-wrap items-center justify-between gap-3 px-6 pt-6">
            <nav
              aria-label={t('agentDialogs.breadcrumb')}
              className="flex min-w-0 items-center gap-1.5 text-xs text-muted-foreground"
            >
              <button
                {...part('link')}
                type="button"
                onClick={handleCloseEditor}
                className="inline-flex cursor-pointer items-center gap-1.5 rounded-sm transition-colors hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
              >
                <Icon name="arrow-left" className="h-3.5 w-3.5" aria-hidden="true" />
                <span>{t('agentDialogs.back')}</span>
              </button>
              <span aria-hidden="true">/</span>
              <span className="truncate">
                {editorState.mode === 'edit'
                  ? t('agentDialogs.editTitle', { name: editorState.agent.name })
                  : t('agentDialogs.newTitle')}
              </span>
            </nav>
            <div className="flex items-center gap-2">
              {editorPageOffer !== undefined && editorState.mode === 'edit' ? (
                <>
                  <Badge variant="secondary" className="h-5 shrink-0" title={definitionUpdateLabel(editorPageOffer)} testId={`agent-page-update-badge-${editorState.agent.id}`}>
                    <span aria-hidden="true">{t('agentDialogs.update')}</span><span className="sr-only tabular-nums">{definitionUpdateLabel(editorPageOffer)}</span>
                  </Badge>
                  <Button type="button" variant="ghost" size="sm" testId="agent-page-install-update" onClick={(): void => { setInstallAgent(editorState.agent); }}>
                    <Icon name="download" className="h-3.5 w-3.5" aria-hidden="true" />
                    <span>{t('agentDialogs.installUpdate')}</span>
                  </Button>
                </>
              ) : null}
              {exportableAgentJson !== null && editorState.mode === 'edit' ? (
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  onClick={handleExportAgentJson}
                  testId="agent-export-json-button"
                >
                  {exportedAgentId === editorState.agent.id ? (
                    <Icon name="check"
                      className="h-3.5 w-3.5 text-status-success"
                      aria-hidden="true"
                    />
                  ) : (
                    <Icon name="download" className="h-3.5 w-3.5" aria-hidden="true" />
                  )}
                  <span>
                    {t(exportedAgentId === editorState.agent.id ? 'agentDialogs.exported' : 'agentDialogs.export')}
                  </span>
                </Button>
              ) : null}
            </div>
          </div>

          <AttachmentHostContext value={pictureHost}>
          <CustomAgentActionsProvider
            value={{
              onLoadCustomCode: (agentId) =>
                resolvedCustomAgentsClient.getCustomAgentCode(
                  agentId,
                  isProjectContext ? projectId : undefined,
                ),
              onEnableCustomAgent: async (agentId, req) => {
                const updated = await resolvedCustomAgentsClient.enableCustomAgent(
                  agentId,
                  req,
                  isProjectContext ? projectId : undefined,
                );
                syncLoadedAgent(updated, true);
                return updated;
              },
              onPrepareCustomAgent: async (agentId) => {
                try {
                  return await resolvedCustomAgentsClient.prepareCustomAgent(
                    agentId,
                    isProjectContext ? projectId : undefined,
                  );
                } catch (err: unknown) {
                  // The disclaimer dialog is the one answer to a refusal, as for a trial.
                  if (useDisclaimerStore.getState().promptIfRequired(err)) return null;
                  throw err;
                }
              },
              helperDownloadUrl: resolvedCustomAgentsClient.getFactoryAgentHelperUrl(),
              onCustomAgentUpdated: (updated): void => {
                syncLoadedAgent(updated, true);
              },
            }}
          >
            <InsideAgentEditor
            agent={
              editorState.mode === 'edit'
                ? editorState.agent
                : (editorState.draftAgent ?? null)
            }
            projectId={isProjectContext ? projectId : null}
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
            showBrainWriteGrant={activeGrants.brainWrite}
            showKnowledgeGrant={activeGrants.knowledgeEnabled}
            pluginSection={editorState.mode === 'edit' && isProjectContext && projectId !== null
              ? <AgentPluginsSection projectId={projectId} agentId={editorState.agent.id} />
              : undefined}
            resolveAvatarUrl={resolveAvatarUrl}
            onUploadAvatar={(id, file) => useAgentRosterStore.getState().uploadAgentAvatar(resolvedWorkerClient, id, file)}
            onDeleteAvatar={(id) => useAgentRosterStore.getState().deleteAgentAvatar(resolvedWorkerClient, id)}
            onExecuteHarnessCommand={handleExecuteHarnessCommand}
            onPreviewHarnessInvocation={handlePreviewHarnessInvocation}
            onSubmit={handleFormSubmit}
            onCancel={handleCloseEditor}
            onTestAgent={
              editorState.mode === 'edit' ? handleOpenTestAgent : undefined
            }
            onOpenBuilder={(): void => {
              setBuilderSheetState({
                open: true,
                ...(editorState.mode === 'edit' ? { agentId: editorState.agent.id, title: editorState.agent.name } : {}),
              });
            }}
            onOpenVersions={
              editorState.mode === 'edit'
                ? (selected): void => {
                    setActiveTrial(null);
                    setVersionsAgent(selected);
                  }
                : undefined
            }
            onDelete={
              editorState.mode === 'edit'
                ? (selected): void => {
                    setDeletingAgent(selected);
                  }
                : undefined
            }
            />
          </CustomAgentActionsProvider>
          </AttachmentHostContext>
        </div>
        {versionsDrawerElement}
        {deleteDialogElement}
        {trialDrawerElement}
        {testAgentDialogElement}
        {recoveryOverlayElement}
        {builderModalElement}
        {installConfirmElement}
      </section>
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
        onClick={(): void => {
          setViewMode('list');
        }}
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
        onClick={(): void => {
          setViewMode('cards');
        }}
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
          onSelect={handleOpenImportModal}
        >
          <span>{t('agentsPage.importJson')}</span>
          <Icon name="upload" aria-hidden="true" />
        </DropdownMenuItem>
        <DropdownMenuItem
          testId="agents-recently-deleted-button"
          onSelect={(): void => {
            setVersionsAgent(null);
            setActiveTrial(null);
            setIsRecentlyDeletedOpen(true);
          }}
        >
          <span>{t('agentsPage.recentlyDeleted')}</span>
          <Icon name="trash-2" aria-hidden="true" />
        </DropdownMenuItem>
        <DropdownMenuSeparator />
        <DropdownMenuItem
          testId="agents-show-archived"
          onSelect={(): void => {
            useNavigationStore.getState().toggleArchivedShown('agents');
          }}
        >
          <span>{t('shell.sidebar.showArchived')}</span>
          {showArchived ? (
            <Icon name="check" className="text-primary" aria-hidden="true" />
          ) : null}
        </DropdownMenuItem>
      </ActionMenu>
      <Button
        variant="secondary"
        size="sm"
        testId="agents-import-custom-py-btn"
        onClick={(): void => {
          setCustomPyPath('');
          setCustomPyError(null);
          setIsCustomPyModalOpen(true);
        }}
      >
        <Icon name="file-code-2" className="h-3.5 w-3.5" aria-hidden="true" />
        <span>{t('agentsPage.importPython')}</span>
      </Button>
      <Button
        variant="secondary"
        size="sm"
        testId="new-agent-by-chat-button"
        onClick={(): void => {
          setBuilderSheetState({ open: true });
        }}
      >
        <Icon name="sparkles" className="h-3.5 w-3.5" aria-hidden="true" />
        <span>{t('agentsPage.newByChat')}</span>
      </Button>
      <Button
        variant="primary"
        size="sm"
        onClick={(): void => {
          handleOpenCreateEditor();
        }}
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
      <div className="prometheon-sidebar-scroll min-w-0 flex-1 overflow-y-auto">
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
                          onClick={(): void => {
                            setScopeFilter(option.id);
                          }}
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

            {/* Detected host CLIs: one quiet status line */}
            <div
              data-testid="detected-providers-strip"
              className="flex flex-wrap items-center gap-x-2 gap-y-1.5 text-xs text-muted-foreground"
            >
              <span className="inline-flex items-center gap-1.5 tabular-nums">
                <Icon name="terminal" className="h-3.5 w-3.5" aria-hidden="true" />
                <span>
                  {t('agentsPage.hostClis', { installed: installedCount, total: providerStrip.length })}
                </span>
              </span>
              {providerStrip.map((entry) => {
                const versionText = entry.installed && entry.version !== null ? formatProviderVersion(entry.version) : null;
                const inner = (
                  <>
                    <span aria-hidden="true" className={`size-1.5 shrink-0 rounded-full ${entry.installed ? 'bg-status-success' : 'bg-status-idle'}`} />
                    <span {...(onOpenHarness !== undefined ? { className: 'underline-offset-4 group-hover:underline' } : {})}>{entry.displayName}</span>
                    {versionText !== null ? (
                      <span className="font-mono text-xs text-muted-foreground">{versionText}</span>
                    ) : !entry.installed ? <span>{t('agentsPage.notInstalled')}</span> : null}
                  </>
                );
                const base = `inline-flex items-center gap-1.5 rounded-sm px-1.5 py-0.5 text-xs ${entry.installed ? 'text-foreground' : 'text-muted-foreground'}`;
                return onOpenHarness !== undefined ? (
                  <button
                    key={entry.id}
                    {...part('chip')}
                    type="button"
                    data-testid={`provider-pill-${entry.id}`}
                    aria-label={entry.installed ? (versionText !== null ? t('agentsPage.openHarnessVersion', { name: entry.displayName, version: versionText }) : t('agentsPage.openHarness', { name: entry.displayName })) : t('agentsPage.openHarnessMissing', { name: entry.displayName })}
                    title={t('agentsPage.open', { name: entry.displayName })}
                    onClick={(): void => { onOpenHarness(entry.id); }}
                    className={`group cursor-pointer transition-colors hover:bg-accent hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50 ${base}`}
                  >{inner}</button>
                ) : (
                  <span
                    key={entry.id}
                    data-testid={`provider-pill-${entry.id}`}
                    title={entry.installed ? (entry.version !== null ? t('agentsPage.installedVersion', { name: entry.displayName, version: entry.version }) : t('agentsPage.installed', { name: entry.displayName })) : t('agentsPage.notInstalledName', { name: entry.displayName })}
                    className={base}
                  >{inner}</span>
                );
              })}
              <Button
                variant="ghost"
                size="icon-sm"
                disabled={isRefreshing}
                onClick={(): void => {
                  void runRefreshProviders();
                }}
                ariaLabel={t(isRefreshing ? 'agentsPage.refreshing' : 'agentsPage.refresh')}
                title={t('agentsPage.refreshHint')}
                testId="refresh-clis-button"
              >
                <Icon name="refresh-cw"
                  className={
                    isRefreshing ? 'h-3.5 w-3.5 animate-spin' : 'h-3.5 w-3.5'
                  }
                  aria-hidden="true"
                />
              </Button>
            </div>
            <ProviderVersionNotices entries={providerStrip} />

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
                onClick={(): void => {
                  setCategoryFilter('All');
                }}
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
                    onClick={(): void => {
                      setCategoryFilter(cat);
                    }}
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
              <p
                data-testid="agents-loading"
                className="py-6 text-mid text-muted-foreground"
              >
                {t('agentsPage.loading')}
              </p>
            ) : visibleAgents.length === 0 ? (
              <div
                data-testid="agents-empty-state"
                className="flex flex-wrap items-center gap-3 py-6"
              >
                <p className="text-mid text-muted-foreground">
                  {t('agentsPage.empty')}
                </p>
                <Button
                  variant="secondary"
                  size="sm"
                  onClick={(): void => {
                    handleOpenCreateEditor();
                  }}
                  testId="empty-new-agent-button"
                >
                  <span>{t('agentsPage.newAgent')}</span>
                </Button>
                {onLoadStarterAgents !== undefined ? (
                  <Button
                    variant="ghost"
                    size="sm"
                    onClick={(): void => {
                      void onLoadStarterAgents();
                    }}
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
                        title={
                          group.category === 'None'
                            ? t('agentsPage.uncategorized')
                            : meta.label
                        }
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
                          const isProjectScoped =
                            agent.project_id !== undefined &&
                            agent.project_id !== null;
                          const attachedLibraryItems: readonly LibraryScannedItem[] =
                            agent.runtime.runtime_kind === 'cli_harness'
                              ? agent.runtime.tools.library_item_ids
                                  .map((itemId) => enabledLibraryItemsById.get(itemId))
                                  .filter(
                                    (item): item is LibraryScannedItem =>
                                      item !== undefined,
                                  )
                              : [];
                          if (renamingAgentId === agent.id) {
                            return (
                              <RenameField key={agent.id} value={agent.name} label={t('agents.nameLabel')} testId={`agent-rename-input-${agent.id}`} onSave={(name) => renameAgent(agent, name)} onDone={(): void => { setRenamingAgentId(null); }} />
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
                              scopeLabel={
                                isProjectContext
                                  ? isProjectScoped
                                    ? 'Project'
                                    : 'Global'
                                  : undefined
                              }
                              attachedLibraryItems={attachedLibraryItems}
                              pickedLibraryItem={pickedLibraryItem}
                              onAttachLibraryItem={handleAttachLibraryItem}
                              onDetachLibraryItem={handleDetachLibraryItem}
                              onSelect={handleOpenEditEditor}
                              onEdit={handleOpenEditEditor}
                              onTest={handleOpenTestAgent}
                              onDuplicate={(selected): void => {
                                void runDuplicateAgent(selected);
                              }}
                              onDelete={setDeletingAgent}
                              onRename={(selected): void => { setRenamingAgentId(selected.id); }}
                              onArchive={(selected, archived): void => { void archiveAgent(selected, archived); }}
                              updateOffer={agentOffer(agent.id)}
                              onInstallUpdate={setInstallAgent}
                              onQuickModelChange={(
                                selected,
                                nextModel,
                                nextEffort,
                              ): void => {
                                void handleQuickModelChange(
                                  selected,
                                  nextModel,
                                  nextEffort,
                                );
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

      {versionsDrawerElement}
      {deleteDialogElement}
      {recentlyDeletedDrawerElement}
      {trialDrawerElement}
      {testAgentDialogElement}
      {recoveryOverlayElement}
      {builderModalElement}
      {installConfirmElement}

      {/* Import Declarative Agent JSON Modal */}
      {isImportModalOpen ? (
        <div
          className="fixed inset-0 z-50 flex items-center justify-center bg-scrim p-4 backdrop-blur-xs"
          onClick={(event): void => {
            if (event.target === event.currentTarget) {
              handleCloseImportModal();
            }
          }}
        >
          <div
            {...part('dialog', { state: 'open' })}
            role="dialog"
            aria-modal="true"
            aria-labelledby="agent-import-modal-title"
            data-testid="agent-import-json-modal"
            className="w-full max-w-2xl rounded-xl border border-border bg-popover p-5 text-popover-foreground shadow-pop"
          >
            <div className="mb-2 flex items-center justify-between gap-2">
              <div className="flex items-center gap-2">
                <h3
                  id="agent-import-modal-title"
                  className="text-sm font-semibold text-popover-foreground"
                >
                  {t('agentDialogs.import.title')}
                </h3>
              </div>
              <button
                {...part('button', { variant: 'ghost', size: 'icon-sm' })}
                type="button"
                aria-label={t('agentDialogs.import.close')}
                data-testid="agent-import-close"
                disabled={isImporting}
                onClick={handleCloseImportModal}
                className="rounded-md p-1 text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground disabled:opacity-50"
              >
                <Icon name="x" className="h-4 w-4" aria-hidden="true" />
              </button>
            </div>

            <p className="mb-4 text-xs leading-relaxed text-muted-foreground">
              {t('agentDialogs.import.description')}
            </p>

            <form
              onSubmit={(event): void => {
                void handleImportSubmit(event);
              }}
              className="space-y-3"
            >
              <div className="flex flex-wrap items-center gap-3">
                <label
                  htmlFor="agent-import-file-input"
                  className="inline-flex cursor-pointer items-center gap-2 text-xs font-medium text-foreground hover:text-primary"
                >
                  <Icon name="upload"
                    className="h-3.5 w-3.5 text-muted-foreground"
                    aria-hidden="true"
                  />
                  <span>{t('agentDialogs.import.choose')}</span>
                </label>
                <input
                  {...part('field')}
                  id="agent-import-file-input"
                  data-testid="agent-import-file-input"
                  type="file"
                  accept=".json,application/json"
                  disabled={isImporting}
                  onChange={(event): void => {
                    void handleImportFileChange(event);
                  }}
                  className="max-w-xs text-xs text-muted-foreground file:mr-2.5 file:cursor-pointer file:rounded-md file:border-0 file:bg-secondary file:px-2.5 file:py-1 file:text-xs file:font-medium file:text-secondary-foreground hover:file:bg-accent"
                />
                {importFileName !== null ? (
                  <span
                    title={importFileName}
                    className="truncate font-mono text-2xs text-muted-foreground"
                  >
                    {importFileName}
                  </span>
                ) : null}
              </div>

              <div className="space-y-1.5">
                <label
                  htmlFor="agent-import-json-textarea"
                  className="block text-xs font-medium text-foreground"
                >
                  {t('agentDialogs.import.label')}
                </label>
                <textarea
                  {...part('field')}
                  id="agent-import-json-textarea"
                  name="agent-import-json"
                  data-testid="agent-import-json-textarea"
                  rows={10}
                  disabled={isImporting}
                  value={importJsonText}
                  onChange={(event): void => {
                    setImportJsonText(event.currentTarget.value);
                    if (importErrors.length > 0) {
                      setImportErrors([]);
                    }
                  }}
                  placeholder={
                    '{\n  "schema_version": 1,\n  "agent_id": "agt_custom",\n  "name": "Custom Agent",\n  "provider": "<harness_id>"\n}'
                  }
                  className="w-full rounded-md border border-input bg-field p-3 font-mono text-xs leading-relaxed text-foreground placeholder:text-muted-foreground transition-colors hover:border-border-strong focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25"
                />
              </div>

              <ErrorBanner
                title={t('agentDialogs.import.invalid')}
                messages={importErrors}
                onDismiss={(): void => {
                  setImportErrors([]);
                }}
                testId="agent-import-error-banner"
              />

              <div className="flex items-center justify-end gap-2 pt-2">
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  disabled={isImporting}
                  onClick={handleCloseImportModal}
                  testId="agent-import-cancel"
                >
                  {t('ui.common.cancel')}
                </Button>
                <Button
                  type="submit"
                  variant="primary"
                  size="sm"
                  disabled={isImporting}
                  testId="agent-import-submit"
                >
                  {t(isImporting ? 'agentDialogs.importing' : 'agentDialogs.import.submit')}
                </Button>
              </div>
            </form>
          </div>
        </div>
      ) : null}

      {isCustomPyModalOpen ? (
        <Dialog open onOpenChange={(open): void => { if (!open && !importingCustomPy) setIsCustomPyModalOpen(false); }}>
          <DialogContent testId="agent-import-custom-py-modal" className="max-w-lg">
            <DialogHeader>
              <DialogTitle>{t('agentsPage.importPython')}</DialogTitle>
              <DialogDescription>
                {t('agentDialogs.py.description')}
              </DialogDescription>
            </DialogHeader>
            <form onSubmit={(e): void => { void handleImportCustomPySubmit(e); }} className="space-y-3 px-5 py-4">
              <div className="flex items-center gap-2">
                <Input
                  testId="agents-import-custom-py-input"
                  ariaLabel={t('agentDialogs.py.pathLabel')}
                  placeholder="/path/to/my_agent.py"
                  disabled={importingCustomPy}
                  value={customPyPath}
                  onChange={(e): void => {
                    setCustomPyPath(e.currentTarget.value);
                    if (customPyError !== null) setCustomPyError(null);
                  }}
                />
                <Button type="button" variant="secondary" size="md" disabled={importingCustomPy} onClick={(): void => { setIsCustomPyFolderOpen(true); }}>
                  {t('agentDialogs.py.browse')}
                </Button>
              </div>
              {customPyError !== null ? <ErrorBanner messages={[customPyError]} /> : null}
              <DialogFooter>
                <Button type="button" variant="ghost" size="sm" disabled={importingCustomPy} onClick={(): void => { setIsCustomPyModalOpen(false); }}>{t('ui.common.cancel')}</Button>
                <Button type="submit" variant="primary" size="sm" disabled={importingCustomPy || customPyPath.trim().length === 0} testId="agents-import-custom-py-submit">
                  {t(importingCustomPy ? 'agentDialogs.importing' : 'agentDialogs.py.submit')}
                </Button>
              </DialogFooter>
            </form>
          </DialogContent>
          <FolderPickerModal
            isOpen={isCustomPyFolderOpen}
            title={t('agentDialogs.py.pickFolder')}
            initialPath={defaultWorkspaceRoot ?? undefined}
            onBrowse={(path, includeHidden) => resolvedSpec003Client.browseDirectory(path, includeHidden)}
            onSelect={(selectedPath): void => {
              setCustomPyPath(`${selectedPath.replace(/\/+$/, '')}/agent.py`);
              setIsCustomPyFolderOpen(false);
            }}
            onClose={(): void => { setIsCustomPyFolderOpen(false); }}
          />
        </Dialog>
      ) : null}
    </section>
  );
}
