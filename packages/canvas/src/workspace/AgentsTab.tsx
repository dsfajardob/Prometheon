import { useEffect, useMemo, useRef, useState } from 'react';
import type { ChangeEvent, FormEvent, ReactElement } from 'react';
import { ALL_CLI_PROVIDER_IDS } from '@prometheon/contracts';
import type {
  AgentCategory,
  AgentConfigFileDocument,
  AgentId,
  AgentProfile,
  CliProviderId,
  CreateAgentProfileRequest,
  DetectedProvider,
  EffortLevel,
  ExecuteHarnessCommandRequest,
  ExecuteHarnessCommandResponse,
  OutputContract,
  ProjectId,
  UpdateAgentProfileRequest,
} from '@prometheon/contracts';
import {
  Spec002ApiError,
  buildAgentConfigFileDocument,
  defaultDefinitionRegistry,
  getHarnessClass,
  mapApiErrorsToFields,
  useAgentRosterStore,
  useNavigationStore,
} from '@prometheon/domain';
import type { HarnessConfigApiClient } from '@prometheon/domain';
import {
  AGENT_BUILDER_PRESETS,
  AgentCard,
  InsideAgentEditor,
  createDefaultAgentUiMetadata,
  getAgentCategoryMeta,
  getDefaultProviderDisplayName,
} from '@prometheon/nodes';
import { Badge, Button, ErrorBanner } from '@prometheon/ui';
import {
  ArrowLeft,
  Check,
  CheckCircle2,
  CircleSlash,
  Download,
  FileCode2,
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
  { id: 'global', label: 'Global Library' },
  { id: 'project', label: 'Project Only' },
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

const CHAT_PROMPT_SUGGESTIONS: readonly string[] = [
  'Rust backend architect on Claude',
  '3D asset and texture artist',
  'Strict QA reviewer that verifies builds',
  'Product manager drafting technical specs',
];

function buildProviderStripEntries(
  providers: readonly DetectedProvider[],
): readonly ProviderStripEntry[] {
  return ALL_CLI_PROVIDER_IDS.map((id) => {
    const matched = providers.find((provider) => provider.id === id);
    if (matched !== undefined) {
      return {
        id,
        displayName:
          matched.display_name.trim().length > 0
            ? matched.display_name
            : getDefaultProviderDisplayName(id),
        installed: matched.installed,
        version:
          matched.version !== undefined &&
          matched.version !== null &&
          matched.version.trim().length > 0
            ? matched.version.trim()
            : null,
      };
    }
    return {
      id,
      displayName: getDefaultProviderDisplayName(id),
      installed: false,
      version: null,
    };
  });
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

function resolveProviderFromDescription(
  lowerText: string,
  providers: readonly DetectedProvider[],
): CliProviderId {
  const candidates: ReadonlyArray<{
    readonly keywords: readonly string[];
    readonly provider: CliProviderId;
  }> = [
    { keywords: ['claude'], provider: 'ClaudeCode' },
    { keywords: ['codex', 'gpt', 'openai'], provider: 'Codex' },
    { keywords: ['antigravity', 'gemini', 'agy'], provider: 'Antigravity' },
    { keywords: ['opencode'], provider: 'OpenCode' },
    { keywords: ['hermes'], provider: 'Hermes' },
    { keywords: ['pi '], provider: 'Pi' },
  ];

  for (const candidate of candidates) {
    if (candidate.keywords.some((kw) => lowerText.includes(kw))) {
      const matched = providers.find((p) => p.id === candidate.provider);
      if (matched !== undefined && matched.installed) {
        return candidate.provider;
      }
    }
  }

  const firstInstalled = providers.find((p) => p.installed);
  return firstInstalled !== undefined ? firstInstalled.id : 'ClaudeCode';
}

function buildOutputContractForKind(
  kind: 'Any' | 'Text' | 'Code' | 'Data' | 'Verdict' | 'Asset' | 'Cards',
): OutputContract {
  switch (kind) {
    case 'Any':
      return { kind: 'any' };
    case 'Text':
      return { kind: 'text', expected_files: ['docs/spec.md'] };
    case 'Code':
      return { kind: 'code', check_command: null };
    case 'Data':
      return { kind: 'data', json_schema: null };
    case 'Verdict':
      return { kind: 'verdict' };
    case 'Asset':
      return {
        kind: 'asset',
        accepted_mimes: ['image/png', 'model/gltf-binary'],
      };
    case 'Cards':
      return {
        kind: 'cards',
        placeholder_note: null,
      };
    default:
      return kind satisfies never;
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

function buildDraftAgentFromDescription(
  description: string,
  providers: readonly DetectedProvider[],
  projectId: ProjectId | null,
): AgentProfile {
  const trimmed = description.trim();
  const lower = trimmed.toLowerCase();

  let matchedPreset = AGENT_BUILDER_PRESETS[2]; // Backend Dev fallback
  if (lower.includes('artist') || lower.includes('3d') || lower.includes('image') || lower.includes('asset')) {
    matchedPreset =
      AGENT_BUILDER_PRESETS.find((p) => p.id === 'artist') ?? matchedPreset;
  } else if (lower.includes('qa') || lower.includes('review') || lower.includes('test')) {
    matchedPreset =
      AGENT_BUILDER_PRESETS.find((p) => p.id === 'qa-reviewer') ??
      matchedPreset;
  } else if (lower.includes('product') || lower.includes('pm') || lower.includes('spec')) {
    matchedPreset =
      AGENT_BUILDER_PRESETS.find((p) => p.id === 'pm') ?? matchedPreset;
  } else if (lower.includes('architect')) {
    matchedPreset =
      AGENT_BUILDER_PRESETS.find((p) => p.id === 'architect') ?? matchedPreset;
  } else if (lower.includes('frontend') || lower.includes('react') || lower.includes('ui')) {
    matchedPreset =
      AGENT_BUILDER_PRESETS.find((p) => p.id === 'frontend-dev') ??
      matchedPreset;
  } else if (lower.includes('raw') || lower.includes('cli')) {
    matchedPreset =
      AGENT_BUILDER_PRESETS.find((p) => p.id === 'raw-cli') ?? matchedPreset;
  }

  let category: AgentCategory = matchedPreset?.category ?? 'Dev';
  if (lower.includes('research') || lower.includes('spike')) {
    category = 'Research';
  } else if (lower.includes('writer') || lower.includes('doc')) {
    category = 'Writer';
  }

  const providerId = resolveProviderFromDescription(lower, providers);
  const detectedProvider = providers.find((p) => p.id === providerId);
  const defaultModel =
    detectedProvider?.catalog_models[0]?.id ?? 'claude-sonnet-4-6';

  const now = Date.now();
  const baseUi = createDefaultAgentUiMetadata();

  return {
    id: '__draft__',
    project_id: projectId,
    name:
      trimmed.length > 0 && trimmed.length <= 40
        ? trimmed
        : (matchedPreset?.name ?? 'Custom Agent'),
    role: trimmed.length > 0 ? trimmed : (matchedPreset?.role ?? 'Specialist Agent'),
    avatar_cas_hash: null,
    runtime: {
      runtime_kind: 'cli_harness',
      provider: providerId,
      model: defaultModel,
      effort: null,
      system_prompt: matchedPreset?.systemPrompt ?? '',
      main_prompt: matchedPreset?.mainPrompt ?? '',
      tools: {
        read: matchedPreset?.tools.read ?? true,
        edit: matchedPreset?.tools.edit ?? true,
        shell: matchedPreset?.tools.shell ?? false,
        web: matchedPreset?.tools.web ?? false,
        library_item_ids: [],
      },
    },
    output_contract: buildOutputContractForKind(
      matchedPreset?.outputKind ?? 'Code',
    ),
    budgets: {
      timeout_secs: 1800,
      max_turns: 50,
      max_consults: 10,
    },
    ui_meta: {
      ...baseUi,
      category,
      icon_glyph: matchedPreset?.iconGlyph ?? '*',
      icon_color: matchedPreset?.iconColor ?? 'rose',
    },
    created_at_utc_ms: now,
    updated_at_utc_ms: now,
  };
}

export function AgentsTab(props: AgentsTabProps): ReactElement {
  const {
    projectId,
    projectName,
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
    const provider: CliProviderId =
      targetAgent.runtime.runtime_kind === 'cli_harness'
        ? targetAgent.runtime.provider
        : 'ClaudeCode';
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
      return getHarnessClass(provider).executeOfflineCommand(agentId, req);
    };
  }, [editorState, harnessClient]);

  const isProjectContext = projectId !== null && projectId.trim().length > 0;
  const effectiveScopeFilter: AgentScopeFilter = isProjectContext
    ? scopeFilter
    : 'global';

  const providerStrip = useMemo<readonly ProviderStripEntry[]>(
    () => buildProviderStripEntries(providers),
    [providers],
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
    nextEffort: EffortLevel | null,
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
          <div className="mx-auto flex w-full max-w-3xl flex-wrap items-center justify-between gap-3 px-6 pt-5">
            <button
              type="button"
              onClick={handleCloseEditor}
              className="inline-flex cursor-pointer items-center gap-1.5 text-xs text-muted-foreground transition-colors hover:text-foreground"
            >
              <ArrowLeft className="h-3.5 w-3.5" aria-hidden="true" />
              <span>Back to Agents</span>
            </button>
            <div className="flex items-center gap-2.5">
              {exportableAgentJson !== null && editorState.mode === 'edit' ? (
                <Button
                  type="button"
                  variant="secondary"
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
              <span className="text-xs text-muted-foreground">
                {editorState.mode === 'edit'
                  ? `Edit Agent · ${editorState.agent.name}`
                  : 'New Agent Profile'}
              </span>
            </div>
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
            serverErrors={editorServerErrors}
            submitting={submittingForm}
            configDocument={resolvedConfigDocument}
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

  return (
    <section
      data-testid="agents-tab"
      data-scope={isProjectContext ? 'project' : 'global'}
      className="flex min-h-0 flex-1 overflow-hidden bg-background text-foreground"
    >
      <div className="prometheon-sidebar-scroll min-w-0 flex-1 overflow-y-auto px-8 py-6">
        <div className="mx-auto max-w-6xl space-y-5">
          {/* Header Bar matching agent_screen.png */}
          <header className="flex flex-wrap items-center justify-between gap-4">
            <div className="flex flex-wrap items-center gap-3">
              <h2 className="text-xl font-semibold tracking-tight text-foreground">
                {isProjectContext ? 'Agent Roster' : 'Agents'}
              </h2>
              {!isProjectContext ? (
                <Badge tone="neutral">Global Agent Library</Badge>
              ) : (
                <Badge tone="neutral">{projectName ?? 'Workspace'}</Badge>
              )}
              <Badge
                tone="neutral"
                testId="agents-count-badge"
                className="tabular-nums"
              >
                {`${String(visibleAgents.length)} agent${visibleAgents.length === 1 ? '' : 's'}`}
              </Badge>
            </div>

            <div className="flex flex-wrap items-center gap-2.5">
              {/* List | Cards Segmented Toggle */}
              <div
                role="group"
                aria-label="Agent view mode"
                className="inline-flex items-center rounded-lg border border-border bg-muted p-0.5"
              >
                <button
                  type="button"
                  data-testid="agents-view-list"
                  aria-pressed={viewMode === 'list'}
                  onClick={(): void => {
                    setViewMode('list');
                  }}
                  className={
                    viewMode === 'list'
                      ? 'inline-flex cursor-pointer items-center gap-1.5 rounded-md bg-card px-2.5 py-1 text-xs font-medium text-card-foreground shadow-2xs'
                      : 'inline-flex cursor-pointer items-center gap-1.5 rounded-md px-2.5 py-1 text-xs text-muted-foreground hover:text-foreground'
                  }
                >
                  <List className="h-3.5 w-3.5" aria-hidden="true" />
                  <span>List</span>
                </button>
                <button
                  type="button"
                  data-testid="agents-view-cards"
                  aria-pressed={viewMode === 'cards'}
                  onClick={(): void => {
                    setViewMode('cards');
                  }}
                  className={
                    viewMode === 'cards'
                      ? 'inline-flex cursor-pointer items-center gap-1.5 rounded-md bg-card px-2.5 py-1 text-xs font-medium text-card-foreground shadow-2xs'
                      : 'inline-flex cursor-pointer items-center gap-1.5 rounded-md px-2.5 py-1 text-xs text-muted-foreground hover:text-foreground'
                  }
                >
                  <LayoutGrid className="h-3.5 w-3.5" aria-hidden="true" />
                  <span>Cards</span>
                </button>
              </div>

              {/* Show archived */}
              <label className="flex cursor-pointer items-center gap-1.5 px-1 text-xs text-muted-foreground select-none hover:text-foreground">
                <input
                  type="checkbox"
                  data-testid="agents-show-archived"
                  checked={showArchived}
                  onChange={(event): void => {
                    setShowArchived(event.currentTarget.checked);
                  }}
                  className="h-3.5 w-3.5 rounded border-input bg-card accent-primary"
                />
                <span>Show archived</span>
              </label>

              <Button
                variant="secondary"
                size="sm"
                testId="agents-import-json-button"
                onClick={handleOpenImportModal}
              >
                <Upload className="h-3.5 w-3.5" aria-hidden="true" />
                <span>Import Agent JSON</span>
              </Button>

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
            </div>
          </header>

          {/* Category Filter Pills Bar */}
          <div
            role="group"
            aria-label="Filter agents by category"
            className="flex flex-wrap items-center gap-1.5"
          >
            <button
              type="button"
              data-testid="agents-category-filter-All"
              aria-pressed={categoryFilter === 'All'}
              onClick={(): void => {
                setCategoryFilter('All');
              }}
              className={
                categoryFilter === 'All'
                  ? 'inline-flex cursor-pointer items-center gap-2 rounded-full bg-primary-solid px-3 py-1 text-xs font-medium text-primary-solid-foreground shadow-2xs transition-colors'
                  : 'inline-flex cursor-pointer items-center gap-2 rounded-full border border-border bg-card px-3 py-1 text-xs font-medium text-secondary-foreground transition-colors hover:border-border-strong hover:text-foreground'
              }
            >
              <span>All</span>
              <span
                className={
                  categoryFilter === 'All'
                    ? 'rounded-full bg-primary-solid-foreground/20 px-1.5 py-0.2 font-mono text-[10px] tabular-nums text-primary-foreground'
                    : 'rounded-full bg-muted px-1.5 py-0.2 font-mono text-[10px] tabular-nums text-muted-foreground'
                }
              >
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
                  className={
                    isSelected
                      ? 'inline-flex cursor-pointer items-center gap-2 rounded-full bg-primary-solid px-3 py-1 text-xs font-medium text-primary-solid-foreground shadow-2xs transition-colors'
                      : 'inline-flex cursor-pointer items-center gap-2 rounded-full border border-border bg-card px-3 py-1 text-xs font-medium text-secondary-foreground transition-colors hover:border-border-strong hover:text-foreground'
                  }
                >
                  <span>{meta.displayBadge}</span>
                  <span
                    className={
                      isSelected
                        ? 'rounded-full bg-primary-solid-foreground/20 px-1.5 py-0.2 font-mono text-[10px] tabular-nums text-primary-foreground'
                        : 'rounded-full bg-muted px-1.5 py-0.2 font-mono text-[10px] tabular-nums text-muted-foreground'
                    }
                  >
                    {String(categoryCounts[cat])}
                  </span>
                </button>
              );
            })}
          </div>

          {/* Detected Host CLIs Strip */}
          <div
            data-testid="detected-providers-strip"
            className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-border bg-card px-4 py-2.5 shadow-2xs"
          >
            <div className="flex min-w-0 flex-1 flex-wrap items-center gap-2">
              <span className="inline-flex items-center gap-1.5 text-[11px] font-semibold uppercase tracking-wider tabular-nums text-muted-foreground">
                <Terminal
                  className="h-3.5 w-3.5 text-muted-foreground"
                  aria-hidden="true"
                />
                <span>
                  {`Host CLIs (${String(installedCount)}/${String(providerStrip.length)})`}
                </span>
              </span>

              <div className="flex flex-wrap items-center gap-1.5">
                {providerStrip.map((entry) => (
                  <Badge
                    key={entry.id}
                    tone={entry.installed ? 'success' : 'neutral'}
                    testId={`provider-pill-${entry.id}`}
                    className={
                      entry.installed
                        ? 'font-mono text-[11px] tabular-nums'
                        : 'font-mono text-[11px] opacity-65'
                    }
                  >
                    {entry.installed ? (
                      <CheckCircle2
                        className="h-3 w-3 shrink-0 text-status-success"
                        aria-hidden="true"
                      />
                    ) : (
                      <CircleSlash
                        className="h-3 w-3 shrink-0 text-muted-foreground"
                        aria-hidden="true"
                      />
                    )}
                    <span>{entry.displayName}</span>
                    {entry.installed && entry.version !== null ? (
                      <span className="text-status-success">
                        {entry.version}
                      </span>
                    ) : !entry.installed ? (
                      <span className="text-muted-foreground">Uninstalled</span>
                    ) : null}
                  </Badge>
                ))}
              </div>
            </div>

            <Button
              variant="secondary"
              size="sm"
              disabled={isRefreshing}
              onClick={(): void => {
                void runRefreshProviders();
              }}
              testId="refresh-clis-button"
            >
              <RefreshCw
                className={
                  isRefreshing ? 'h-3.5 w-3.5 animate-spin' : 'h-3.5 w-3.5'
                }
                aria-hidden="true"
              />
              <span>{isRefreshing ? 'Refreshing...' : 'Refresh CLIs'}</span>
            </Button>
          </div>

          <ErrorBanner
            title="Agent Roster Error"
            messages={rosterBannerMessages}
            onDismiss={handleDismissRosterError}
            testId="agents-error-banner"
          />

          {/* Scope Filter Tabs (Project Context Only) */}
          {isProjectContext ? (
            <div
              role="tablist"
              aria-label="Filter agents by scope"
              data-testid="agent-scope-filter-tabs"
              className="flex flex-wrap items-center gap-1.5"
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
                        ? 'inline-flex cursor-pointer items-center gap-1.5 rounded-lg border border-border-strong bg-secondary px-3 py-1.5 text-xs font-medium text-secondary-foreground shadow-2xs transition-colors'
                        : 'inline-flex cursor-pointer items-center gap-1.5 rounded-lg border border-border bg-card px-3 py-1.5 text-xs font-medium text-muted-foreground transition-colors hover:border-border-strong hover:text-foreground'
                    }
                  >
                    <span>{option.label}</span>
                    <span className="rounded-full bg-muted px-1.5 py-0.5 font-mono text-[10px] tabular-nums text-secondary-foreground">
                      {String(count)}
                    </span>
                  </button>
                );
              })}
            </div>
          ) : null}

          {/* Main Content + Right Library Callout (Global mode) */}
          <div
            className={
              !isProjectContext
                ? 'grid grid-cols-1 items-start gap-6 xl:grid-cols-[minmax(0,1fr)_220px]'
                : 'block'
            }
          >
            <div className="min-w-0">
              {loadingAgents ? (
                <p
                  data-testid="agents-loading"
                  className="py-6 text-xs text-muted-foreground"
                >
                  Loading agent profiles...
                </p>
              ) : visibleAgents.length === 0 ? (
                <div
                  data-testid="agents-empty-state"
                  className="space-y-2 rounded-xl border border-dashed border-border bg-card/70 p-8 text-center"
                >
                  <p className="text-sm font-medium text-foreground">
                    No agent profiles in this view
                  </p>
                  <p className="text-xs text-muted-foreground">
                    Create an Agent Profile backed by an installed host CLI to
                    bind it onto Base Flow role slots.
                  </p>
                  <div className="flex flex-wrap items-center justify-center gap-2 pt-2">
                    <Button
                      variant="primary"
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
                        variant="secondary"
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
                </div>
              ) : (
                <div data-testid="agents-roster-grid" className="space-y-6">
                  {groupedAgentSections.map((group) => {
                    const meta = getAgentCategoryMeta(group.category);
                    const headingText =
                      group.category === 'None'
                        ? 'UNCATEGORIZED'
                        : meta.displayBadge.toUpperCase();

                    return (
                      <section
                        key={group.category}
                        data-testid={`agents-group-${group.category}`}
                        className="space-y-3"
                      >
                        <div className="flex items-center gap-2">
                          <span className="text-[11px] font-semibold tracking-wider text-muted-foreground">
                            {headingText}
                          </span>
                          <span
                            data-testid={`agents-group-count-${group.category}`}
                            className="rounded-full border border-border bg-card px-1.5 py-0.5 font-mono text-[10px] leading-none tabular-nums text-muted-foreground"
                          >
                            {String(group.agents.length)}
                          </span>
                        </div>

                        <div
                          className={
                            viewMode === 'list'
                              ? 'flex flex-col gap-2.5'
                              : 'grid grid-cols-1 gap-4 lg:grid-cols-2'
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

            {/* Right-hand Library Callout Card matching agent_screen.png */}
            {!isProjectContext ? (
              <aside
                data-testid="agents-library-callout"
                className="space-y-2 rounded-2xl border border-border bg-card p-4 shadow-2xs"
              >
                <h3 className="text-xs font-semibold text-card-foreground">
                  Library
                </h3>
                <p className="text-xs leading-relaxed text-muted-foreground">
                  Nothing is installed yet.{' '}
                  <button
                    type="button"
                    data-testid="agents-open-library-link"
                    onClick={handleOpenLibraryClick}
                    className="cursor-pointer underline decoration-border-strong underline-offset-4 transition-colors hover:text-foreground"
                  >
                    Open the Library
                  </button>
                </p>
              </aside>
            ) : null}
          </div>
        </div>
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
            className="w-full max-w-2xl rounded-2xl border border-border bg-popover p-5 text-popover-foreground shadow-2xl"
          >
            <div className="mb-3 flex items-center justify-between gap-2 border-b border-border pb-3">
              <div className="flex items-center gap-2">
                <FileCode2
                  className="h-4 w-4 text-status-running"
                  aria-hidden="true"
                />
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

            <p className="mb-3 text-xs leading-relaxed text-muted-foreground">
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
              <div className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-border bg-muted px-3 py-2.5">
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
                  className="max-w-xs text-xs text-muted-foreground file:mr-2.5 file:cursor-pointer file:rounded-md file:border file:border-border file:bg-card file:px-2.5 file:py-1 file:text-xs file:font-medium file:text-card-foreground hover:file:border-border-strong"
                />
                {importFileName !== null ? (
                  <Badge tone="neutral" className="font-mono text-[11px]">
                    {importFileName}
                  </Badge>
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
                    '{\n  "schema_version": 1,\n  "agent_id": "agt_custom_planner",\n  "name": "Custom Planner",\n  "harness_class": "ClaudeCodeHarness"\n}'
                  }
                  className="w-full rounded-xl border border-input bg-card p-3 font-mono text-xs leading-relaxed text-card-foreground placeholder:text-muted-foreground hover:border-border-strong focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25"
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
            className="w-full max-w-lg rounded-2xl border border-border bg-popover p-5 text-popover-foreground shadow-2xl"
          >
            <div className="mb-3 flex items-center justify-between gap-2">
              <div className="flex items-center gap-2">
                <Sparkles
                  className="h-4 w-4 text-primary"
                  aria-hidden="true"
                />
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
                placeholder="e.g. Rust backend architect on Claude"
                className="w-full rounded-xl border border-input bg-card p-3 text-sm text-card-foreground placeholder:text-muted-foreground hover:border-border-strong focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25"
              />

              <div className="flex flex-wrap gap-1.5">
                {CHAT_PROMPT_SUGGESTIONS.map((suggestion) => (
                  <button
                    key={suggestion}
                    type="button"
                    onClick={(): void => {
                      setChatPrompt(suggestion);
                    }}
                    className="rounded-full border border-border bg-secondary px-2.5 py-1 text-[11px] text-secondary-foreground transition-colors hover:border-border-strong hover:bg-accent hover:text-accent-foreground"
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
