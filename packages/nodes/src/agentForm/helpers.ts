import {
  ASSET_CANDIDATES_DEFAULT,
  ASSET_TRIES_DEFAULT,
  agentKindOf,
  buildAgentOutputContract,
  defaultAssetFolder,
  validateAgentFields,
  validateAssetWorker,
  validateEnvNames,
} from '@prometheon/contracts';
import type {
  AgentId,
  AgentKind,
  AgentProfile,
  AgentRuntimeConfig,
  AgentUiMetadata,
  AssetWorkerConfig,
  CreateAgentProfileRequest,
  DataFieldDef,
  DefaultCli,
  EffortId,
  HarnessId,
  HarnessOverview,
  InvocationPreview,
  OutputKind,
  ProjectId,
  ToolPermissions,
  UpdateAgentProfileRequest,
  Value,
} from '@prometheon/contracts';
import {
  createDefaultAgentUiMetadata,
  findHarnessOverview,
  getCatalogModelsForProvider,
  getSupportedEffortsForModel,
  pickDefaultHarnessModel,
} from '../agentHelpers';
import { dataFieldErrors } from '../dataFieldWords';
import type { AgentFormValues, AgentScopeChoice } from './shared';

export const AGENT_PROMPT_VARIABLES: readonly string[] = [
  '{{brief}}',
  '{{requirement}}',
  '{{card.title}}',
  '{{card.brief}}',
  '{{card.acceptance_criteria}}',
  '{{project.name}}',
  '{{project.root_path}}',
  '{{iteration}}',
  '{{max_iterations}}',
  '{{artifacts.<name>}}',
  '{{workspace_path}}',
];

export const CUSTOM_MODEL_SENTINEL = '__custom__';
export const DEFAULT_TIMEOUT_SECS = 1800;
export const COMMAND_PREVIEW_DEBOUNCE_MS = 150;
const STRICT_NON_NEG_INT_RE = /^\d+$/;

export type CommandPreviewError =
  | { readonly kind: 'offline' }
  | { readonly kind: 'daemon'; readonly message: string };

export interface CommandPreviewState {
  readonly preview: InvocationPreview | null;
  readonly error: CommandPreviewError | null;
}

export type EffectiveCommandPreview =
  | { readonly status: 'offline' }
  | { readonly status: 'loading' }
  | { readonly status: 'error'; readonly message: string }
  | { readonly status: 'ready'; readonly preview: InvocationPreview };

export const INITIAL_COMMAND_PREVIEW_STATE: CommandPreviewState = {
  preview: null,
  error: null,
};

export function classifyCommandPreviewError(err: unknown): CommandPreviewError {
  if (err instanceof TypeError) {
    return { kind: 'offline' };
  }
  if (err instanceof Error) {
    const message = err.message.trim();
    if (message.length > 0) {
      return { kind: 'daemon', message };
    }
  }
  return { kind: 'daemon', message: 'Command preview failed.' };
}

export const KNOWN_INLINE_ERROR_FIELDS: ReadonlySet<string> = new Set([
  'name',
  'role',
  'avatar',
  'context_mode',
  'ui_meta.context_mode',
  'env_names',
  'ui_meta.env_names',
  'runtime.provider',
  'runtime.model',
  'runtime.effort',
  'runtime.source_path',
  'runtime.system_prompt',
  'runtime.main_prompt',
  'output_contract.expected_files',
  'output_contract.check_command',
  'output_contract.accepted_mimes',
  'output_contract.fields',
  'budgets.timeout_secs',
  'budgets.max_turns',
  'budgets.max_consults',
]);

export function isKnownInlineErrorField(field: string): boolean {
  return (
    KNOWN_INLINE_ERROR_FIELDS.has(field) ||
    field.startsWith('runtime.asset_worker.') ||
    field === 'output_contract.kind' ||
    /^(?:ui_meta\.)?env_names\[\d+\]$/.test(field) ||
    /^output_contract\.fields\[\d+\]\.(?:name|description|field_type)$/.test(field)
  );
}

export function parseStrictNonNegInt(raw: string): number | null {
  const trimmed = raw.trim();
  if (!STRICT_NON_NEG_INT_RE.test(trimmed)) {
    return null;
  }
  const parsed = Number.parseInt(trimmed, 10);
  if (!Number.isSafeInteger(parsed)) {
    return null;
  }
  return parsed;
}

export function createDefaultTools(): ToolPermissions {
  return {
    read: true,
    edit: true,
    shell: false,
    web: false,
    library_item_ids: [],
  };
}

export function createInitialFormValues(
  initialAgent: AgentProfile | null | undefined,
  projectId: ProjectId | null | undefined,
  harnesses: readonly HarnessOverview[],
  defaultCli?: DefaultCli | null,
): AgentFormValues {
  const firstInstalled = harnesses.find((entry) => entry.detection.installed);
  // A new agent starts from the default CLI when it is installed, else from the first installed CLI.
  const installedDefault =
    defaultCli != null
      ? harnesses.find((entry) => entry.detection.installed && entry.descriptor.harness_id === defaultCli.harness_id)
      : undefined;
  const hasProjectContext =
    projectId !== undefined &&
    projectId !== null &&
    projectId.trim().length > 0;

  const defaultUi = createDefaultAgentUiMetadata();

  if (initialAgent === undefined || initialAgent === null) {
    const start = installedDefault ?? firstInstalled;
    const initialProvider: HarnessId =
      start !== undefined ? start.descriptor.harness_id : '';
    const firstModel =
      start !== undefined
        ? (installedDefault !== undefined ? start.descriptor.models.find((m) => m.id === defaultCli?.model) : undefined) ??
          pickDefaultHarnessModel(start.descriptor)
        : undefined;

    return {
      scope: hasProjectContext ? 'project' : 'global',
      name: '',
      role: '',
      agentKind: 'cli_harness',
      customSourcePath: '',
      customRecognizedFramework: 'Python',
      customEnabled: false,
      customApprovedHash: null,
      category: defaultUi.category,
      archived: defaultUi.archived,
      iconGlyph: '*',
      iconColor: 'rose',
      plugins: undefined,
      stopOnRepeat: defaultUi.stop_on_repeat,
      fallbackModels: [...defaultUi.fallback_models],
      fallbackWhenJudging: defaultUi.fallback_when_judging,
      quotaWindows: [...defaultUi.quota_windows],
      provider: initialProvider,
      isCustomModel: false,
      catalogModelId: firstModel !== undefined ? firstModel.id : '',
      customModel: '',
      effort: installedDefault !== undefined ? (defaultCli?.effort ?? null) : null,
      systemPrompt: '',
      mainPrompt: '',
      tools: createDefaultTools(),
      outputKind: 'Text',
      expectedFilesText: '',
      checkCommand: '',
      acceptedMimesText: '',
      timeoutSecsText: String(DEFAULT_TIMEOUT_SECS),
      maxTurnsText: '',
      maxConsultsText: '',
      avatarCasHash: null,
      avatarFile: null,
      avatarUpdatedAt: 0,
      contextMode: null,
      envNames: [],
      dataFields: [],
      jsonSchema: null,
    };
  }

  let agentKind: AgentKind = 'cli_harness';
  let customSourcePath = '';
  let customRecognizedFramework = 'Python';
  let customEnabled = false;
  let customApprovedHash: string | null = null;
  let provider: HarnessId =
    firstInstalled !== undefined ? firstInstalled.descriptor.harness_id : '';
  let isCustomModel = false;
  let catalogModelId = '';
  let customModel = '';
  let effort: EffortId | null = null;
  let systemPrompt = '';
  let mainPrompt = '';
  let tools: ToolPermissions = createDefaultTools();
  let assetWorker: AssetWorkerConfig | undefined;

  const runtime = initialAgent.runtime;
  switch (runtime.runtime_kind) {
    case 'cli_harness': {
      agentKind = agentKindOf(runtime);
      provider = runtime.provider;
      const trimmedRuntimeModel = runtime.model.trim();
      const models = getCatalogModelsForProvider(harnesses, runtime.provider);
      const matchedCatalog = models.find((item) => item.id === trimmedRuntimeModel);
      if (trimmedRuntimeModel.length === 0) {
        isCustomModel = false;
        catalogModelId = '';
        customModel = '';
      } else if (matchedCatalog !== undefined) {
        isCustomModel = false;
        catalogModelId = matchedCatalog.id;
        customModel = '';
      } else {
        isCustomModel = true;
        catalogModelId = '';
        customModel = runtime.model;
      }
      effort = runtime.effort ?? null;
      systemPrompt = runtime.system_prompt;
      mainPrompt = runtime.main_prompt;
      tools = {
        read: runtime.tools.read,
        edit: runtime.tools.edit,
        shell: runtime.tools.shell,
        web: runtime.tools.web,
        library_item_ids: [...runtime.tools.library_item_ids],
      };
      if (runtime.asset_worker != null) assetWorker = { ...runtime.asset_worker, ways: [...runtime.asset_worker.ways] };
      break;
    }
    case 'custom_program': {
      agentKind = 'custom_program';
      customSourcePath = runtime.source_path;
      customRecognizedFramework = runtime.recognized_framework ?? 'Python';
      customEnabled = runtime.enabled;
      customApprovedHash = runtime.approved_hash ?? null;
      const firstModel =
        firstInstalled !== undefined
          ? pickDefaultHarnessModel(firstInstalled.descriptor)
          : undefined;
      isCustomModel = firstModel === undefined;
      catalogModelId = firstModel !== undefined ? firstModel.id : '';
      break;
    }
    default: {
      const unreachable: never = runtime;
      throw new Error(`Unsupported runtime kind: ${String(unreachable)}`);
    }
  }

  let outputKind: OutputKind = 'Text';
  let expectedFilesText = '';
  let checkCommand = '';
  let acceptedMimesText = '';
  let jsonSchema: Value | null = null;
  let dataFields: DataFieldDef[] = [];

  const contract = initialAgent.output_contract;
  switch (contract.kind) {
    case 'any':
      outputKind = 'Any';
      break;
    case 'text':
      outputKind = 'Text';
      expectedFilesText = contract.expected_files.join('\n');
      break;
    case 'code':
      outputKind = 'Code';
      checkCommand = contract.check_command ?? '';
      break;
    case 'data':
      outputKind = 'Data';
      jsonSchema = contract.json_schema ?? null;
      dataFields =
        contract.fields !== undefined && contract.fields !== null
          ? contract.fields.map((item) => ({ ...item }))
          : [];
      break;
    case 'verdict':
      outputKind = 'Verdict';
      break;
    case 'asset':
      outputKind = 'Asset';
      acceptedMimesText = contract.accepted_mimes.join(', ');
      break;
    case 'cards':
      outputKind = 'Cards';
      break;
    default: {
      const unreachable: never = contract;
      throw new Error(`Unsupported output contract: ${String(unreachable)}`);
    }
  }

  const initialScope: AgentScopeChoice =
    initialAgent.project_id !== undefined && initialAgent.project_id !== null
      ? 'project'
      : 'global';

  const uiMeta = initialAgent.ui_meta ?? defaultUi;

  return {
    scope: initialScope,
    name: initialAgent.name,
    role: initialAgent.role,
    agentKind,
    customSourcePath,
    customRecognizedFramework,
    customEnabled,
    customApprovedHash,
    category: uiMeta.category,
    archived: uiMeta.archived,
    iconGlyph: uiMeta.icon_glyph ?? '*',
    iconColor: uiMeta.icon_color ?? 'rose',
    plugins: uiMeta.plugins != null ? { ...uiMeta.plugins } : undefined,
    stopOnRepeat: uiMeta.stop_on_repeat,
    fallbackModels: [...uiMeta.fallback_models],
    fallbackWhenJudging: uiMeta.fallback_when_judging,
    quotaWindows: [...uiMeta.quota_windows],
    provider,
    isCustomModel,
    catalogModelId,
    customModel,
    effort,
    systemPrompt,
    mainPrompt,
    tools,
    outputKind,
    expectedFilesText,
    checkCommand,
    acceptedMimesText,
    timeoutSecsText: String(initialAgent.budgets.timeout_secs),
    maxTurnsText:
      initialAgent.budgets.max_turns !== undefined &&
      initialAgent.budgets.max_turns !== null
        ? String(initialAgent.budgets.max_turns)
        : '',
    maxConsultsText:
      initialAgent.budgets.max_consults !== undefined &&
      initialAgent.budgets.max_consults !== null
        ? String(initialAgent.budgets.max_consults)
        : '',
    avatarCasHash: initialAgent.avatar_cas_hash ?? null,
    avatarFile: uiMeta.avatar_file ?? null,
    avatarUpdatedAt: initialAgent.updated_at_utc_ms,
    contextMode: uiMeta.context_mode ?? null,
    envNames:
      uiMeta.env_names !== undefined && uiMeta.env_names !== null
        ? [...uiMeta.env_names]
        : [],
    dataFields,
    jsonSchema,
    ...(assetWorker !== undefined ? { assetWorker } : {}),
  };
}

/** The form after a kind is chosen. An asset worker starts with no way, the proposed folder, 3 tries, 1 candidate and an Asset output. */
export function withAgentKind(prev: AgentFormValues, kind: AgentKind, projectAssetSubdir: string | undefined): AgentFormValues {
  if (kind !== 'asset_worker') return { ...prev, agentKind: kind };
  const assetWorker: AssetWorkerConfig = prev.assetWorker ?? {
    ways: [],
    output_path: defaultAssetFolder(projectAssetSubdir ?? ''),
    max_tries: ASSET_TRIES_DEFAULT,
    candidate_count: ASSET_CANDIDATES_DEFAULT,
  };
  return { ...prev, agentKind: kind, outputKind: 'Asset', assetWorker };
}

/** What keeps an asset worker from being saved, by field; empty for the other kinds. */
export function assetWorkerProblems(values: AgentFormValues, harnesses: readonly HarnessOverview[]): Record<string, string> {
  if (values.agentKind !== 'asset_worker' || values.assetWorker === undefined) return {};
  const capabilities = values.provider !== '' ? (findHarnessOverview(harnesses, values.provider)?.descriptor.capabilities ?? null) : null;
  const problems: Record<string, string> = {};
  for (const error of validateAssetWorker(values.assetWorker, values.tools, buildAgentOutputContract(values), capabilities)) {
    problems[error.field] ??= error.message;
  }
  return problems;
}

export function getEffectiveModel(values: AgentFormValues): string {
  return values.isCustomModel ? values.customModel : values.catalogModelId;
}

export function parseOptionalBudgetInt(text: string): number | null {
  if (text.trim().length === 0) {
    return null;
  }
  return parseStrictNonNegInt(text) ?? Number.NaN;
}

export function validateFormValues(
  values: AgentFormValues,
  effectiveProjectId: ProjectId | null,
  harnesses: readonly HarnessOverview[],
  existingAgents: readonly AgentProfile[],
  editingAgentId: AgentId | undefined,
): Record<string, string> {
  const detected =
    values.provider !== ''
      ? findHarnessOverview(harnesses, values.provider)
      : undefined;
  const trimmedModel = getEffectiveModel(values).trim();
  const errors = validateAgentFields({
    projectId: effectiveProjectId,
    name: values.name,
    role: values.role,
    agentKind: values.agentKind === 'custom_program' ? 'custom_program' : 'cli_harness',
    provider: values.provider,
    providerInstalled: detected !== undefined && detected.detection.installed,
    model: trimmedModel,
    effort: values.effort,
    supportedEfforts:
      values.provider !== '' && trimmedModel.length > 0
        ? getSupportedEffortsForModel(harnesses, values.provider, trimmedModel)
        : null,
    customSourcePath: values.customSourcePath,
    outputKind: values.outputKind,
    expectedFilesText: values.expectedFilesText,
    timeoutSecs: parseStrictNonNegInt(values.timeoutSecsText),
    maxTurns: parseOptionalBudgetInt(values.maxTurnsText),
    maxConsults: parseOptionalBudgetInt(values.maxConsultsText),
    existingAgents,
    editingAgentId,
  });

  if (values.agentKind !== 'custom_program') {
    if (!values.isCustomModel && trimmedModel.length === 0) {
      delete errors['runtime.model'];
    } else if (values.isCustomModel && trimmedModel.length === 0) {
      errors['runtime.model'] = 'Model name is required.';
    }
  }

  return {
    ...errors,
    ...assetWorkerProblems(values, harnesses),
    ...validateEnvNames(values.envNames),
    ...(values.outputKind === 'Data' && (values.dataFields.length > 0 || values.jsonSchema === null)
      ? dataFieldErrors(values.dataFields)
      : {}),
  };
}

export function buildRuntimePayload(
  values: AgentFormValues,
  effectiveEffort: EffortId | null,
): AgentRuntimeConfig {
  if (values.agentKind === 'custom_program') {
    const trimmedFramework = values.customRecognizedFramework.trim();
    return {
      runtime_kind: 'custom_program',
      source_path: values.customSourcePath.trim(),
      approved_hash: values.customApprovedHash,
      recognized_framework:
        trimmedFramework.length > 0 ? trimmedFramework : null,
      enabled: values.customEnabled,
    };
  }

  if (values.provider === '') {
    throw new Error('CLI provider must be selected before submitting.');
  }

  return {
    runtime_kind: 'cli_harness',
    provider: values.provider,
    model: getEffectiveModel(values).trim(),
    effort: effectiveEffort,
    system_prompt: values.systemPrompt,
    main_prompt: values.mainPrompt,
    tools: {
      read: values.tools.read,
      edit: values.tools.edit,
      shell: values.tools.shell,
      web: values.tools.web,
      library_item_ids: [...values.tools.library_item_ids],
    },
    ...(values.agentKind === 'asset_worker' && values.assetWorker !== undefined
      ? { asset_worker: { ...values.assetWorker, ways: [...values.assetWorker.ways] } }
      : {}),
  };
}

export function buildSubmissionPayload(
  values: AgentFormValues,
  isEditing: boolean,
  effectiveProjectId: ProjectId | null,
  effectiveEffort: EffortId | null,
  existingUiMeta: AgentUiMetadata | null | undefined,
): CreateAgentProfileRequest | UpdateAgentProfileRequest {
  const parsedTimeout =
    parseStrictNonNegInt(values.timeoutSecsText) ?? DEFAULT_TIMEOUT_SECS;
  const parsedMaxTurns =
    values.maxTurnsText.trim().length > 0
      ? parseStrictNonNegInt(values.maxTurnsText)
      : null;
  const parsedMaxConsults =
    values.maxConsultsText.trim().length > 0
      ? parseStrictNonNegInt(values.maxConsultsText)
      : null;

  const uiMeta: AgentUiMetadata = {
    category: values.category,
    archived: values.archived,
    icon_glyph: values.iconGlyph.trim().length > 0 ? values.iconGlyph : null,
    icon_color: values.iconColor.trim().length > 0 ? values.iconColor : null,
    stop_on_repeat: values.stopOnRepeat,
    fallback_models: [...values.fallbackModels],
    fallback_when_judging: values.fallbackWhenJudging,
    quota_windows: [...values.quotaWindows],
    ...(existingUiMeta?.backing_kind !== undefined
      ? { backing_kind: existingUiMeta.backing_kind }
      : {}),
    ...(existingUiMeta?.harness_class !== undefined
      ? { harness_class: existingUiMeta.harness_class }
      : {}),
    ...(existingUiMeta?.config_file_path !== undefined
      ? { config_file_path: existingUiMeta.config_file_path }
      : {}),
    ...(existingUiMeta?.capabilities !== undefined
      ? { capabilities: existingUiMeta.capabilities }
      : {}),
    ...(values.contextMode !== null
      ? { context_mode: values.contextMode }
      : existingUiMeta?.context_mode !== undefined ? { context_mode: existingUiMeta.context_mode } : {}),
    ...(values.envNames.length > 0 || existingUiMeta?.env_names !== undefined ? { env_names: [...values.envNames] } : {}),
    ...(existingUiMeta?.sort_index !== undefined ? { sort_index: existingUiMeta.sort_index } : {}),
    ...(values.avatarFile !== null || existingUiMeta?.avatar_file !== undefined ? { avatar_file: values.avatarFile } : {}),
    ...(values.plugins !== undefined
      ? { plugins: { ...values.plugins } }
      : existingUiMeta?.plugins !== undefined
        ? { plugins: null }
        : {}),
    ...(existingUiMeta?.coordinator_commands !== undefined
      ? { coordinator_commands: existingUiMeta.coordinator_commands }
      : {}),
  };

  const outputContract =
    values.outputKind === 'Data' && (values.dataFields.length > 0 || values.jsonSchema === null)
      ? { kind: 'data' as const, json_schema: values.jsonSchema, fields: values.dataFields.map((item) => ({ ...item })) }
      : buildAgentOutputContract(values);

  const shared: UpdateAgentProfileRequest = {
    name: values.name.trim(),
    role: values.role.trim(),
    avatar_cas_hash: values.avatarCasHash,
    runtime: buildRuntimePayload(values, effectiveEffort),
    output_contract: outputContract,
    budgets: {
      timeout_secs: parsedTimeout,
      max_turns: parsedMaxTurns,
      max_consults: parsedMaxConsults,
    },
    ui_meta: uiMeta,
  };

  if (isEditing) {
    return shared;
  }

  const createPayload: CreateAgentProfileRequest = {
    project_id: effectiveProjectId,
    ...shared,
  };
  return createPayload;
}
