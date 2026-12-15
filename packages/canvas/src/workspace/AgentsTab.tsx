import { useEffect, useMemo, useRef, useState } from 'react';
import type { ChangeEvent, FormEvent, ReactElement } from 'react';
import type {
  AgentCategory,
  AgentConfigFileDocument,
  AgentId,
  AgentProfile,
  CreateAgentProfileRequest,
  DetectedProvider,
  EffortId,
  ExecuteHarnessCommandRequest,
  ExecuteHarnessCommandResponse,
  HarnessClassDescriptor,
  HarnessId,
  OutputContract,
  ProjectId,
  UpdateAgentProfileRequest,
} from '@prometheon/contracts';
import {
  Spec002ApiError,
  buildAgentConfigFileDocument,
  defaultDefinitionRegistry,
  formatUnknownHarnessLabel,
  getHarnessClass,
  listCliHarnessClasses,
  mapApiErrorsToFields,
  useAgentRosterStore,
  useNavigationStore,
} from '@prometheon/domain';
import type { HarnessConfigApiClient } from '@prometheon/domain';
import {
  AgentCard,
  InsideAgentEditor,
  createDefaultAgentUiMetadata,
  getAgentCategoryMeta,
} from '@prometheon/nodes';
import {
  ActionMenu,
  Button,
  DropdownMenuItem,
  DropdownMenuSeparator,
  ErrorBanner,
  PageContainer,
  PageHeader,
  SectionHeading,
} from '@prometheon/ui';
import {
  ArrowLeft,
  Check,
  Download,
  LayoutGrid,
  List,
  RefreshCw,
  Sparkles,
  Terminal,
  Upload,
  X,
} from 'lucide-react';
import { extractSubmissionError } from './shared';

export type AgentScopeFilter = 'all' | 'global' | 'project';
export type AgentViewMode = 'cards' | 'list';
export type AgentCategoryFilter = 'All' | AgentCategory;

export interface AgentsTabProps {
  readonly projectId: ProjectId | null;
  readonly projectName?: string | undefined;
  readonly agents: readonly AgentProfile[];
  readonly providers: readonly DetectedProvider[];
  readonly loadingProviders?: boolean | undefined;
  readonly loadingAgents?: boolean | undefined;
  readonly errorMessage?: string | null | undefined;
  readonly fieldErrors?: Readonly<Record<string, string>> | undefined;
  readonly onRefreshProviders: () =>
    | Promise<readonly DetectedProvider[] | void>
    | void;
  readonly onCreateAgent: (
    req: CreateAgentProfileRequest,
  ) => Promise<AgentProfile | null | void> | void;
  readonly onUpdateAgent: (
    id: AgentId,
    req: UpdateAgentProfileRequest,
  ) => Promise<AgentProfile | null | void> | void;
  readonly onDuplicateAgent: (
    agent: AgentProfile,
  ) => Promise<AgentProfile | null | void> | void;
  readonly onDeleteAgent: (id: AgentId) => Promise<boolean | void> | void;
  readonly onClearErrors?: (() => void) | undefined;
  readonly onOpenLibrary?: (() => void) | undefined;
  readonly onLoadStarterAgents?: (() => void | Promise<void>) | undefined;
  readonly harnessClient?: HarnessConfigApiClient | undefined;
}

type EditorState =
  | { readonly mode: 'create'; readonly draftAgent?: AgentProfile | undefined }
  | { readonly mode: 'edit'; readonly agent: AgentProfile };

interface ProviderStripEntry {
  readonly id: DetectedProvider['id'];
  readonly displayName: string;
  readonly installed: boolean;
  readonly version: string | null;
}

const SCOPE_FILTER_OPTIONS: readonly {
  readonly id: AgentScopeFilter;
  readonly label: string;
}[] = [
  { id: 'all', label: 'All' },
  { id: 'global', label: 'Global library' },
  { id: 'project', label: 'Project only' },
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
  providers: readonly DetectedProvider[],
  descriptors: readonly HarnessClassDescriptor[],
): readonly ProviderStripEntry[] {
  const seen = new Set<string>();
  const entries: ProviderStripEntry[] = [];

  for (const matched of providers) {
    seen.add(matched.id);
    const desc = descriptors.find((item) => item.provider === matched.id);
    entries.push({
      id: matched.id,
      displayName:
        matched.display_name.trim().length > 0
          ? matched.display_name
          : desc !== undefined && desc.display_name.trim().length > 0
            ? desc.display_name
            : matched.id,
      installed: matched.installed,
      version:
        matched.version !== undefined &&
        matched.version !== null &&
        matched.version.trim().length > 0
          ? matched.version.trim()
          : null,
    });
  }

  for (const desc of descriptors) {
    if (!seen.has(desc.provider)) {
      seen.add(desc.provider);
      entries.push({
        id: desc.provider,
        displayName:
          desc.display_name.trim().length > 0
            ? desc.display_name
            : desc.provider,
        installed: false,
        version: null,
      });
    }
  }

  return entries;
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

function providerMatchesDescription(
  description: string,
  provider: DetectedProvider,
): boolean {
  const candidates = new Set<string>([
    provider.id.trim(),
    provider.binary_name.trim(),
    provider.display_name.trim(),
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
  providers: readonly DetectedProvider[],
): HarnessId {
  for (const provider of providers) {
    if (provider.installed && providerMatchesDescription(description, provider)) {
      return provider.id;
    }
  }

  const firstInstalled = providers.find((p) => p.installed);
  return firstInstalled?.id ?? providers[0]?.id ?? '';
}

function cloneOutputContract(contract: OutputContract): OutputContract {
  switch (contract.kind) {
    case 'any':
      return { kind: 'any' };
    case 'text':
      return { kind: 'text', expected_files: [...contract.expected_files] };
    case 'code':
      return { kind: 'code', check_command: contract.check_command ?? null };
    case 'data':
      return { kind: 'data', json_schema: contract.json_schema ?? null };
    case 'verdict':
      return { kind: 'verdict' };
    case 'asset':
      return { kind: 'asset', accepted_mimes: [...contract.accepted_mimes] };
    case 'cards':
      return {
        kind: 'cards',
        placeholder_note: contract.placeholder_note ?? null,
      };
    default:
      return contract satisfies never;
  }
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

function tokenizeSearchText(text: string): ReadonlySet<string> {
  return new Set(
    text
      .toLowerCase()
      .split(/[^a-z0-9]+/)
      .filter((token) => token.length >= 2),
  );
}

function matchAgentDefinitionForDescription(
  description: string,
  definitions: readonly AgentProfile[],
): AgentProfile | undefined {
  const queryTokens = tokenizeSearchText(description);
  if (queryTokens.size === 0) {
    return undefined;
  }

  let bestAgent: AgentProfile | undefined;
  let bestScore = 0;

  for (const candidate of definitions) {
    const candidateTokens = tokenizeSearchText(
      [
        candidate.name,
        candidate.role,
        candidate.ui_meta?.category ?? '',
        candidate.output_contract.kind,
      ].join(' '),
    );
    let score = 0;
    for (const token of queryTokens) {
      if (candidateTokens.has(token)) {
        score += 1;
      }
    }
    if (score > bestScore) {
      bestScore = score;
      bestAgent = candidate;
    }
  }

  return bestAgent;
}

function buildDraftAgentFromDescription(
  description: string,
  providers: readonly DetectedProvider[],
  projectId: ProjectId | null,
  definitionAgents: readonly AgentProfile[],
): AgentProfile {
  const trimmed = description.trim();
  const matched = matchAgentDefinitionForDescription(trimmed, definitionAgents);
  const matchedCli =
    matched !== undefined && matched.runtime.runtime_kind === 'cli_harness'
      ? matched.runtime
      : null;

  const providerId = resolveProviderFromDescription(trimmed, providers);
  const detectedProvider = providers.find((p) => p.id === providerId);
  const defaultModel =
    detectedProvider?.catalog_models[0]?.id ??
    defaultDefinitionRegistry.getHarness(providerId)?.default_model ??
    defaultDefinitionRegistry.getHarness(providerId)?.models[0]?.id ??
    '';

  const now = Date.now();
  const baseUi = createDefaultAgentUiMetadata();

  return {
    id: '__draft__',
    project_id: projectId,
    name:
      trimmed.length > 0 && trimmed.length <= 40
        ? trimmed
        : (matched?.name ?? 'Custom Agent'),
    role: trimmed.length > 0 ? trimmed : (matched?.role ?? 'Custom Agent'),
    avatar_cas_hash: null,
    runtime: {
      runtime_kind: 'cli_harness',
      provider: providerId,
      model: defaultModel,
      effort: null,
      system_prompt: matchedCli?.system_prompt ?? '',
      main_prompt: matchedCli?.main_prompt ?? '',
      tools: {
        read: matchedCli?.tools.read ?? true,
        edit: matchedCli?.tools.edit ?? true,
        shell: matchedCli?.tools.shell ?? false,
        web: matchedCli?.tools.web ?? false,
        library_item_ids: [],
      },
    },
    output_contract:
      matched !== undefined
        ? cloneOutputContract(matched.output_contract)
        : { kind: 'any' },
    budgets: {
      timeout_secs: matched?.budgets.timeout_secs ?? 1800,
      max_turns: matched?.budgets.max_turns ?? 50,
      max_consults: matched?.budgets.max_consults ?? 10,
    },
    ui_meta: {
      ...baseUi,
      category: matched?.ui_meta?.category ?? 'None',
      icon_glyph: matched?.ui_meta?.icon_glyph ?? '*',
      icon_color: matched?.ui_meta?.icon_color ?? 'rose',
    },
    created_at_utc_ms: now,
    updated_at_utc_ms: now,
  };
}

export function AgentsTab(props: AgentsTabProps): ReactElement {
  const {
    projectId,
    agents,
    providers,
    loadingProviders = false,
    loadingAgents = false,
    errorMessage,
    fieldErrors,
    onRefreshProviders,
    onCreateAgent,
    onUpdateAgent,
    onDuplicateAgent,
    onDeleteAgent,
    onClearErrors,
    onOpenLibrary,
    onLoadStarterAgents,
    harnessClient,
  } = props;

  const [scopeFilter, setScopeFilter] = useState<AgentScopeFilter>('all');
  const [categoryFilter, setCategoryFilter] =
    useState<AgentCategoryFilter>('All');
  const [viewMode, setViewMode] = useState<AgentViewMode>('cards');
  const [showArchived, setShowArchived] = useState<boolean>(false);
  const [editorState, setEditorState] = useState<EditorState | null>(null);
  const [isChatModalOpen, setIsChatModalOpen] = useState<boolean>(false);
  const [chatPrompt, setChatPrompt] = useState<string>('');
  const [isImportModalOpen, setIsImportModalOpen] = useState<boolean>(false);
  const [importJsonText, setImportJsonText] = useState<string>('');
  const [importFileName, setImportFileName] = useState<string | null>(null);
  const [importErrors, setImportErrors] = useState<readonly string[]>([]);
  const [isImporting, setIsImporting] = useState<boolean>(false);
  const [lastAgentsProp, setLastAgentsProp] =
    useState<readonly AgentProfile[]>(agents);
  const [sessionImportedAgents, setSessionImportedAgents] = useState<
    readonly AgentProfile[]
  >([]);
  const [exportedAgentId, setExportedAgentId] = useState<AgentId | null>(null);
  const exportResetTimerRef = useRef<ReturnType<typeof setTimeout> | null>(
    null,
  );
  const [refreshingProviders, setRefreshingProviders] =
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
    readonly descriptors: readonly HarnessClassDescriptor[];
  } | null>(null);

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

  useEffect(() => {
    if (!isChatModalOpen) {
      return undefined;
    }
    const handleKeyDown = (event: KeyboardEvent): void => {
      if (event.key === 'Escape') {
        event.preventDefault();
        setIsChatModalOpen(false);
      }
    };
    window.addEventListener('keydown', handleKeyDown);
    return (): void => {
      window.removeEventListener('keydown', handleKeyDown);
    };
  }, [isChatModalOpen]);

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
    const byId = new Map<AgentId, AgentProfile>();
    for (const def of defaultDefinitionRegistry.listAgents()) {
      byId.set(def.id, def);
    }
    for (const agent of effectiveAgents) {
      byId.set(agent.id, agent);
    }
    return [...byId.values()];
  }, [effectiveAgents]);

  const chatPromptSuggestions = useMemo<readonly string[]>(
    () =>
      templateAgents
        .filter((agent) => agent.ui_meta?.category !== 'Cli')
        .slice(0, 4)
        .map((agent) => `${agent.name} — ${agent.role}`),
    [templateAgents],
  );

  const isEditorOpen = editorState !== null;

  useEffect(() => {
    if (!isEditorOpen || harnessClient === undefined) {
      return undefined;
    }
    let cancelled = false;
    void harnessClient
      .listHarnesses()
      .then((descriptors) => {
        if (!cancelled && descriptors.length > 0) {
          setLoadedHarnessesState({ client: harnessClient, descriptors });
        }
      })
      .catch((): void => {
        // Offline fallback uses shipped harness descriptors below.
      });
    return (): void => {
      cancelled = true;
    };
  }, [isEditorOpen, harnessClient]);

  const resolvedHarnessDescriptors = useMemo<readonly HarnessClassDescriptor[]>(
    () =>
      loadedHarnessesState !== null &&
      loadedHarnessesState.client === harnessClient
        ? loadedHarnessesState.descriptors
        : listCliHarnessClasses().map((harness) => harness.toDescriptor()),
    [loadedHarnessesState, harnessClient],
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
        // Offline fallback uses buildAgentConfigFileDocument below.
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
    return buildAgentConfigFileDocument(editorState.agent);
  }, [editorState, loadedConfigState]);

  const handleExecuteHarnessCommand = useMemo<
    | ((
        agentId: AgentId,
        req: ExecuteHarnessCommandRequest,
      ) => Promise<ExecuteHarnessCommandResponse>)
    | undefined
  >(() => {
    if (editorState === null || editorState.mode !== 'edit') {
      return undefined;
    }
    const targetAgent = editorState.agent;
    const provider: HarnessId =
      targetAgent.runtime.runtime_kind === 'cli_harness'
        ? targetAgent.runtime.provider
        : '';
    return async (
      agentId: AgentId,
      req: ExecuteHarnessCommandRequest,
    ): Promise<ExecuteHarnessCommandResponse> => {
      if (harnessClient !== undefined) {
        try {
          return await harnessClient.executeAgentCommand(agentId, req);
        } catch {
          // Fallback to deterministic offline harness execution when daemon is offline.
        }
      }
      const harness = getHarnessClass(provider);
      if (harness === undefined) {
        const unknownLabel = formatUnknownHarnessLabel(provider);
        return {
          agent_id: agentId,
          provider,
          harness_class: unknownLabel,
          command: req.command,
          invoked_cli: req.command,
          live_host_output: false,
          exit_code: 1,
          stdout: `${unknownLabel}.`,
          executed_at_utc_ms: Date.now(),
        };
      }
      return harness.executeOfflineCommand(agentId, req);
    };
  }, [editorState, harnessClient]);

  const isProjectContext = projectId !== null && projectId.trim().length > 0;
  const effectiveScopeFilter: AgentScopeFilter = isProjectContext
    ? scopeFilter
    : 'global';

  const providerStrip = useMemo<readonly ProviderStripEntry[]>(
    () => buildProviderStripEntries(providers, resolvedHarnessDescriptors),
    [providers, resolvedHarnessDescriptors],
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
    setEditorState({ mode: 'edit', agent });
  }

  function handleCloseEditor(): void {
    setEditorState(null);
    setLocalFormErrors({});
    if (exportResetTimerRef.current !== null) {
      clearTimeout(exportResetTimerRef.current);
      exportResetTimerRef.current = null;
    }
    setExportedAgentId(null);
    onClearErrors?.();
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
    const parsed = defaultDefinitionRegistry.registerAgentJson(importJsonText);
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
    return defaultDefinitionRegistry.exportAgentJson(editorState.agent);
  }, [editorState]);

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
    setRefreshingProviders(true);
    try {
      await onRefreshProviders();
    } catch (err: unknown) {
      setRosterErrors(collectRosterErrorMessages(err));
    } finally {
      setRefreshingProviders(false);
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
      }
      return deleted !== false;
    } catch (err: unknown) {
      setRosterErrors(collectRosterErrorMessages(err));
      return false;
    }
  }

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
    try {
      const updated = await onUpdateAgent(agent.id, updatePayload);
      if (
        updated !== undefined &&
        updated !== null &&
        sessionImportedAgents.some((item) => item.id === updated.id)
      ) {
        setSessionImportedAgents((prev) =>
          upsertAgentProfileInList(prev, updated),
        );
      }
    } catch (err: unknown) {
      setRosterErrors(collectRosterErrorMessages(err));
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
        const updated = await onUpdateAgent(editorState.agent.id, updatePayload);
        if (updated !== null) {
          if (
            updated !== undefined &&
            sessionImportedAgents.some((item) => item.id === updated.id)
          ) {
            setSessionImportedAgents((prev) =>
              upsertAgentProfileInList(prev, updated),
            );
          }
          setEditorState(null);
        }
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
      setLocalFormErrors(extractFormErrors(err));
    } finally {
      setSubmittingForm(false);
    }
  }

  function handleChatCreateSubmit(event: FormEvent<HTMLFormElement>): void {
    event.preventDefault();
    if (chatPrompt.trim().length === 0) {
      return;
    }
    const draft = buildDraftAgentFromDescription(
      chatPrompt,
      providers,
      isProjectContext ? projectId : null,
      templateAgents,
    );
    setIsChatModalOpen(false);
    setChatPrompt('');
    handleOpenCreateEditor(draft);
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

  const isRefreshing = loadingProviders || refreshingProviders;

  if (editorState !== null) {
    return (
      <section
        data-testid="agents-tab"
        data-scope={isProjectContext ? 'project' : 'global'}
        className="flex min-h-0 flex-1 flex-col overflow-hidden bg-background text-foreground"
      >
        <div
          data-testid="agent-profile-drawer"
          className="prometheon-sidebar-scroll min-h-0 flex-1 overflow-y-auto bg-background"
        >
          <div className="mx-auto flex w-full max-w-3xl flex-wrap items-center justify-between gap-3 px-6 pt-6">
            <nav
              aria-label="Breadcrumb"
              className="flex min-w-0 items-center gap-1.5 text-xs text-muted-foreground"
            >
              <button
                type="button"
                onClick={handleCloseEditor}
                className="inline-flex cursor-pointer items-center gap-1.5 rounded-sm transition-colors hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
              >
                <ArrowLeft className="h-3.5 w-3.5" aria-hidden="true" />
                <span>Back to Agents</span>
              </button>
              <span aria-hidden="true">/</span>
              <span className="truncate">
                {editorState.mode === 'edit'
                  ? `Edit Agent · ${editorState.agent.name}`
                  : 'New Agent Profile'}
              </span>
            </nav>
            {exportableAgentJson !== null && editorState.mode === 'edit' ? (
              <Button
                type="button"
                variant="ghost"
                size="sm"
                onClick={handleExportAgentJson}
                testId="agent-export-json-button"
              >
                {exportedAgentId === editorState.agent.id ? (
                  <Check
                    className="h-3.5 w-3.5 text-status-success"
                    aria-hidden="true"
                  />
                ) : (
                  <Download className="h-3.5 w-3.5" aria-hidden="true" />
                )}
                <span>
                  {exportedAgentId === editorState.agent.id
                    ? 'Exported'
                    : 'Export .json'}
                </span>
              </Button>
            ) : null}
          </div>

          <InsideAgentEditor
            agent={
              editorState.mode === 'edit'
                ? editorState.agent
                : (editorState.draftAgent ?? null)
            }
            projectId={isProjectContext ? projectId : null}
            providers={providers}
            existingAgents={effectiveAgents}
            templateAgents={templateAgents}
            serverErrors={editorServerErrors}
            submitting={submittingForm}
            configDocument={resolvedConfigDocument}
            harnessDescriptors={resolvedHarnessDescriptors}
            onExecuteHarnessCommand={handleExecuteHarnessCommand}
            onSubmit={handleFormSubmit}
            onCancel={handleCloseEditor}
            onDelete={
              editorState.mode === 'edit'
                ? (selected): void => {
                    void runDeleteAgent(selected).then((deleted) => {
                      if (deleted) {
                        setEditorState(null);
                      }
                    });
                  }
                : undefined
            }
          />
        </div>
      </section>
    );
  }

  const viewToggle: ReactElement = (
    <div
      role="group"
      aria-label="Agent view mode"
      className="inline-flex items-center gap-0.5 rounded-md bg-muted p-0.5"
    >
      <button
        type="button"
        data-testid="agents-view-list"
        aria-pressed={viewMode === 'list'}
        aria-label="List view"
        title="List view"
        onClick={(): void => {
          setViewMode('list');
        }}
        className={
          viewMode === 'list'
            ? 'inline-flex h-7 cursor-pointer items-center gap-1.5 rounded-sm bg-card px-2.5 text-xs font-medium text-foreground shadow-card transition-colors'
            : 'inline-flex h-7 cursor-pointer items-center gap-1.5 rounded-sm px-2.5 text-xs text-muted-foreground transition-colors hover:text-foreground'
        }
      >
        <List className="h-3.5 w-3.5" aria-hidden="true" />
        <span>List</span>
      </button>
      <button
        type="button"
        data-testid="agents-view-cards"
        aria-pressed={viewMode === 'cards'}
        aria-label="Card view"
        title="Card view"
        onClick={(): void => {
          setViewMode('cards');
        }}
        className={
          viewMode === 'cards'
            ? 'inline-flex h-7 cursor-pointer items-center gap-1.5 rounded-sm bg-card px-2.5 text-xs font-medium text-foreground shadow-card transition-colors'
            : 'inline-flex h-7 cursor-pointer items-center gap-1.5 rounded-sm px-2.5 text-xs text-muted-foreground transition-colors hover:text-foreground'
        }
      >
        <LayoutGrid className="h-3.5 w-3.5" aria-hidden="true" />
        <span>Cards</span>
      </button>
    </div>
  );

  const headerActions: ReactElement = (
    <>
      {viewToggle}
      <ActionMenu
        ariaLabel="More agent actions"
        testId="agents-more-actions"
        contentTestId="agents-more-actions-menu"
      >
        <DropdownMenuItem
          testId="agents-import-json-button"
          onSelect={handleOpenImportModal}
        >
          <span>Import agent JSON</span>
          <Upload aria-hidden="true" />
        </DropdownMenuItem>
        <DropdownMenuSeparator />
        <DropdownMenuItem
          testId="agents-show-archived"
          onSelect={(): void => {
            setShowArchived((prev) => !prev);
          }}
        >
          <span>Show archived</span>
          {showArchived ? (
            <Check className="text-primary" aria-hidden="true" />
          ) : null}
        </DropdownMenuItem>
      </ActionMenu>
      <Button
        variant="secondary"
        size="sm"
        testId="new-agent-by-chat-button"
        onClick={(): void => {
          setIsChatModalOpen(true);
        }}
      >
        <Sparkles className="h-3.5 w-3.5" aria-hidden="true" />
        <span>New agent by chat</span>
      </Button>
      <Button
        variant="primary"
        size="sm"
        onClick={(): void => {
          handleOpenCreateEditor();
        }}
        testId="new-agent-button"
      >
        <span>+ New agent</span>
      </Button>
    </>
  );

  const countLabel = `${String(visibleAgents.length)} agent${visibleAgents.length === 1 ? '' : 's'}`;

  const headerMeta: ReactElement = (
    <span className="flex min-w-0 items-center gap-1.5 text-[13px] text-muted-foreground">
      {!isProjectContext ? (
        <>
          <span className="truncate">Global agent library</span>
          <span aria-hidden="true">·</span>
        </>
      ) : null}
      <span data-testid="agents-count-badge" className="shrink-0 tabular-nums">
        {countLabel}
      </span>
      {showArchived ? (
        <>
          <span aria-hidden="true">·</span>
          <span className="shrink-0">archived shown</span>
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
      className="flex min-h-0 flex-1 overflow-hidden bg-background text-foreground"
    >
      <div className="prometheon-sidebar-scroll min-w-0 flex-1 overflow-y-auto">
        <PageContainer width="wide" className="gap-6">
          <div className="flex flex-col gap-4">
            {isProjectContext ? (
              <div className="flex flex-wrap items-center justify-between gap-x-6 gap-y-3">
                <div className="flex min-w-0 flex-wrap items-center gap-3">
                  {/* Scope filter (project context only) */}
                  <div
                    role="tablist"
                    aria-label="Filter agents by scope"
                    data-testid="agent-scope-filter-tabs"
                    className="inline-flex items-center gap-0.5 rounded-md bg-muted p-0.5"
                  >
                    {SCOPE_FILTER_OPTIONS.map((option) => {
                      const isSelected = effectiveScopeFilter === option.id;
                      const count = getScopeCount(option.id);
                      return (
                        <button
                          key={option.id}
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
                          <span>{option.label}</span>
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
              <PageHeader title="Agents" meta={headerMeta} actions={headerActions} />
            )}

            {/* Detected host CLIs: one quiet status line */}
            <div
              data-testid="detected-providers-strip"
              className="flex flex-wrap items-center gap-x-2 gap-y-1.5 text-xs text-muted-foreground"
            >
              <span className="inline-flex items-center gap-1.5 tabular-nums">
                <Terminal className="h-3.5 w-3.5" aria-hidden="true" />
                <span>
                  {`Host CLIs ${String(installedCount)}/${String(providerStrip.length)}`}
                </span>
              </span>
              {providerStrip.map((entry) => (
                <span
                  key={entry.id}
                  data-testid={`provider-pill-${entry.id}`}
                  title={
                    entry.installed
                      ? `${entry.displayName} is installed${entry.version !== null ? ` (${entry.version})` : ''}`
                      : `${entry.displayName} is not installed`
                  }
                  className={
                    entry.installed
                      ? 'inline-flex items-center gap-1.5 px-1 text-xs text-foreground'
                      : 'inline-flex items-center gap-1.5 px-1 text-xs text-muted-foreground'
                  }
                >
                  <span
                    aria-hidden="true"
                    className={
                      entry.installed
                        ? 'size-1.5 shrink-0 rounded-full bg-status-success'
                        : 'size-1.5 shrink-0 rounded-full bg-status-idle'
                    }
                  />
                  <span>{entry.displayName}</span>
                  {entry.installed && entry.version !== null ? (
                    <span className="font-mono text-[11px] text-muted-foreground">
                      {formatProviderVersion(entry.version)}
                    </span>
                  ) : !entry.installed ? (
                    <span>Uninstalled</span>
                  ) : null}
                </span>
              ))}
              <Button
                variant="ghost"
                size="xs"
                disabled={isRefreshing}
                onClick={(): void => {
                  void runRefreshProviders();
                }}
                ariaLabel="Refresh CLIs"
                title="Re-detect installed host CLIs"
                testId="refresh-clis-button"
              >
                <RefreshCw
                  className={
                    isRefreshing ? 'h-3.5 w-3.5 animate-spin' : 'h-3.5 w-3.5'
                  }
                  aria-hidden="true"
                />
                <span>{isRefreshing ? 'Refreshing...' : 'Refresh'}</span>
              </Button>
            </div>

            {/* Category filter chips */}
            <div
              role="group"
              aria-label="Filter agents by category"
              className="flex flex-wrap items-center gap-1"
            >
              <button
                type="button"
                data-testid="agents-category-filter-All"
                aria-pressed={categoryFilter === 'All'}
                onClick={(): void => {
                  setCategoryFilter('All');
                }}
                className={chipClass(categoryFilter === 'All')}
              >
                <span>All</span>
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
                    type="button"
                    data-testid={`agents-category-filter-${cat}`}
                    aria-pressed={isSelected}
                    onClick={(): void => {
                      setCategoryFilter(cat);
                    }}
                    className={chipClass(isSelected)}
                  >
                    <span>{cat === 'None' ? 'Uncategorized' : meta.label}</span>
                    <span className="tabular-nums text-muted-foreground">
                      {String(categoryCounts[cat])}
                    </span>
                  </button>
                );
              })}
            </div>
          </div>

          <ErrorBanner
            title="Agent Roster Error"
            messages={rosterBannerMessages}
            onDismiss={handleDismissRosterError}
            testId="agents-error-banner"
          />

          <div className="min-w-0">
            {loadingAgents ? (
              <p
                data-testid="agents-loading"
                className="py-6 text-[13px] text-muted-foreground"
              >
                Loading agent profiles...
              </p>
            ) : visibleAgents.length === 0 ? (
              <div
                data-testid="agents-empty-state"
                className="flex flex-wrap items-center gap-3 py-6"
              >
                <p className="text-[13px] text-muted-foreground">
                  No agents in this view yet. Create one backed by an installed
                  host CLI to fill Base Flow role slots.
                </p>
                <Button
                  variant="secondary"
                  size="sm"
                  onClick={(): void => {
                    handleOpenCreateEditor();
                  }}
                  testId="empty-new-agent-button"
                >
                  <span>+ New agent</span>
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
                    <Sparkles className="h-3.5 w-3.5" aria-hidden="true" />
                    <span>Load starter CLI &amp; role agents</span>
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
                            ? 'Uncategorized'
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
                          return (
                            <AgentCard
                              key={agent.id}
                              agent={agent}
                              providers={providers}
                              viewMode={viewMode}
                              showCategory={false}
                              scopeLabel={
                                isProjectContext
                                  ? isProjectScoped
                                    ? 'Project'
                                    : 'Global'
                                  : undefined
                              }
                              onSelect={handleOpenEditEditor}
                              onEdit={handleOpenEditEditor}
                              onDuplicate={(selected): void => {
                                void runDuplicateAgent(selected);
                              }}
                              onDelete={(selected): void => {
                                void runDeleteAgent(selected);
                              }}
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

          {/* Library: one quiet line instead of an empty side column */}
          {!isProjectContext ? (
            <p
              data-testid="agents-library-callout"
              className="text-[13px] text-muted-foreground"
            >
              Nothing from the Library is installed yet.{' '}
              <button
                type="button"
                data-testid="agents-open-library-link"
                onClick={handleOpenLibraryClick}
                className="cursor-pointer text-foreground underline decoration-border-strong underline-offset-4 transition-colors hover:text-primary"
              >
                Open the Library
              </button>
            </p>
          ) : null}
        </PageContainer>
      </div>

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
                  Import Declarative Agent JSON
                </h3>
              </div>
              <button
                type="button"
                aria-label="Close import agent JSON modal"
                data-testid="agent-import-close"
                disabled={isImporting}
                onClick={handleCloseImportModal}
                className="rounded-md p-1 text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground disabled:opacity-50"
              >
                <X className="h-4 w-4" aria-hidden="true" />
              </button>
            </div>

            <p className="mb-4 text-xs leading-relaxed text-muted-foreground">
              Upload a declarative{' '}
              <code className="font-mono text-foreground">AgentConfigFile</code>{' '}
              (<code className="font-mono text-foreground">.json</code>) or paste
              raw JSON below. Schema version, harness class mapping, safe IDs,
              and zero-credential checks are enforced before saving.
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
                  <Upload
                    className="h-3.5 w-3.5 text-muted-foreground"
                    aria-hidden="true"
                  />
                  <span>Choose .json file</span>
                </label>
                <input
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
                    className="truncate font-mono text-[11px] text-muted-foreground"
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
                  Declarative Agent JSON
                </label>
                <textarea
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
                title="Invalid Agent Definition"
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
                  Cancel
                </Button>
                <Button
                  type="submit"
                  variant="primary"
                  size="sm"
                  disabled={isImporting}
                  testId="agent-import-submit"
                >
                  {isImporting ? 'Importing...' : 'Import Agent'}
                </Button>
              </div>
            </form>
          </div>
        </div>
      ) : null}

      {/* New Agent by Chat Modal */}
      {isChatModalOpen ? (
        <div
          className="fixed inset-0 z-50 flex items-center justify-center bg-scrim p-4 backdrop-blur-xs"
          onClick={(event): void => {
            if (event.target === event.currentTarget) {
              setIsChatModalOpen(false);
            }
          }}
        >
          <div
            role="dialog"
            aria-modal="true"
            aria-label="New agent by chat"
            data-testid="new-agent-by-chat-modal"
            className="w-full max-w-lg rounded-xl border border-border bg-popover p-5 text-popover-foreground shadow-pop"
          >
            <div className="mb-2 flex items-center justify-between gap-2">
              <div className="flex items-center gap-2">
                <h3 className="text-sm font-semibold text-popover-foreground">
                  New agent by chat
                </h3>
              </div>
              <button
                type="button"
                aria-label="Close new agent by chat"
                onClick={(): void => {
                  setIsChatModalOpen(false);
                }}
                className="rounded-md p-1 text-muted-foreground hover:bg-accent hover:text-accent-foreground"
              >
                <X className="h-4 w-4" aria-hidden="true" />
              </button>
            </div>

            <p className="mb-3 text-xs text-muted-foreground">
              Describe the specialist you want and we will pre-configure its
              category, permissions, and prompt template in the editor.
            </p>

            <form onSubmit={handleChatCreateSubmit} className="space-y-3">
              <textarea
                data-testid="new-agent-chat-input"
                aria-label="Describe the agent you want"
                rows={3}
                value={chatPrompt}
                onChange={(event): void => {
                  setChatPrompt(event.currentTarget.value);
                }}
                placeholder="Describe the agent you want to create..."
                className="w-full rounded-md border border-input bg-field p-3 text-sm text-foreground placeholder:text-muted-foreground transition-colors hover:border-border-strong focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25"
              />

              <div className="flex flex-wrap gap-1.5">
                {chatPromptSuggestions.map((suggestion) => (
                  <button
                    key={suggestion}
                    type="button"
                    onClick={(): void => {
                      setChatPrompt(suggestion);
                    }}
                    className="cursor-pointer rounded-sm bg-secondary px-2 py-1 text-[11px] text-secondary-foreground transition-colors hover:bg-accent hover:text-accent-foreground"
                  >
                    {suggestion}
                  </button>
                ))}
              </div>

              <div className="flex items-center justify-end gap-2 pt-2">
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  onClick={(): void => {
                    setIsChatModalOpen(false);
                  }}
                >
                  Cancel
                </Button>
                <Button
                  type="submit"
                  variant="primary"
                  size="sm"
                  disabled={chatPrompt.trim().length === 0}
                  testId="new-agent-chat-submit"
                >
                  Continue to Editor
                </Button>
              </div>
            </form>
          </div>
        </div>
      ) : null}
    </section>
  );
}
