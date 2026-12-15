import { useEffect, useState } from 'react';
import type { ChangeEvent, FormEvent, ReactElement } from 'react';
import { ALL_OUTPUT_KINDS, getOutputContractKind } from '@prometheon/contracts';
import type {
  AgentBackingKind,
  AgentCategory,
  AgentConfigFileDocument,
  AgentId,
  AgentProfile,
  AgentRuntimeConfig,
  AgentUiMetadata,
  CreateAgentProfileRequest,
  EffortId,
  HarnessCommandReport,
  HarnessId,
  HarnessOverview,
  InvocationPreview,
  InvocationPreviewRequest,
  OutputContract,
  OutputKind,
  PlanQuotaWindow,
  ProjectId,
  RunHarnessCommandRequest,
  ToolPermissions,
  UpdateAgentProfileRequest,
  Value,
} from '@prometheon/contracts';
import {
  ActionMenu,
  Badge,
  Button,
  DropdownMenuItem,
  DropdownMenuSeparator,
  ErrorBanner,
  FieldErrorText,
  NativeSelect,
  PromptTextarea,
} from '@prometheon/ui';
import type { NativeSelectOption } from '@prometheon/ui';
import {
  Archive,
  Code2,
  FlaskConical,
  History,
  Plus,
  ShieldCheck,
  Sparkles,
  Terminal,
  Trash2,
  TriangleAlert,
  X,
} from 'lucide-react';
import {
  AGENT_CATEGORIES_META,
  AGENT_ICON_COLORS,
  AGENT_ICON_GLYPHS,
  buildPreviewAgentConfigJson,
  createDefaultAgentUiMetadata,
  findHarnessOverview,
  formatEffortLabel,
  getAgentCategoryMeta,
  getAgentIconColorMeta,
  getAvailableEffortsForProvider,
  getCatalogModelsForProvider,
  getDefaultProviderBinaryName,
  getHarnessClassNameForProvider,
  getSupportedEffortsForModel,
  isRunnableHarnessCommand,
  isSafeRelativePath,
  matchSupportedEffort,
  parseDelimitedList,
  parseEffortId,
  parseHarnessId,
  pickDefaultHarnessModel,
  resolveProviderDisplayName,
} from './agentHelpers';
import { joinClassNames } from './classNames';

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

const CUSTOM_MODEL_SENTINEL = '__custom__';
const DEFAULT_TIMEOUT_SECS = 1800;
const COMMAND_PREVIEW_DEBOUNCE_MS = 150;
const STRICT_NON_NEG_INT_RE = /^\d+$/;

type CommandPreviewError =
  | { readonly kind: 'offline' }
  | { readonly kind: 'daemon'; readonly message: string };

interface CommandPreviewState {
  readonly preview: InvocationPreview | null;
  readonly error: CommandPreviewError | null;
}

type EffectiveCommandPreview =
  | { readonly status: 'offline' }
  | { readonly status: 'loading' }
  | { readonly status: 'error'; readonly message: string }
  | { readonly status: 'ready'; readonly preview: InvocationPreview };

const INITIAL_COMMAND_PREVIEW_STATE: CommandPreviewState = {
  preview: null,
  error: null,
};

function classifyCommandPreviewError(err: unknown): CommandPreviewError {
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

function formatInvocationPreview(preview: InvocationPreview): string {
  return [preview.program, ...preview.args]
    .map((token) =>
      token.length === 0
        ? "''"
        : /[\s"'\\]/.test(token)
          ? JSON.stringify(token)
          : token,
    )
    .join(' ');
}

const CUSTOM_FRAMEWORK_OPTIONS: readonly NativeSelectOption[] = [
  { value: 'Python', label: 'Python' },
  { value: 'LangGraph', label: 'LangGraph' },
  { value: 'ADK', label: 'ADK' },
  { value: 'CrewAI', label: 'CrewAI' },
];

const SAMPLE_PROMPT_VARIABLES: Readonly<Record<string, string>> = {
  '{{brief}}': 'Implement user authentication flow with unit tests',
  '{{requirement}}': 'Support local CLI sessions with zero stored credentials',
  '{{card.title}}': 'Auth Middleware',
  '{{card.brief}}': 'Add session verification middleware and integration tests',
  '{{card.acceptance_criteria}}': 'All workspace tests pass with zero warnings',
  '{{project.name}}': 'Prometheon',
  '{{project.root_path}}': '/workspace/prometheon',
  '{{iteration}}': '1',
  '{{max_iterations}}': '5',
  '{{workspace_path}}': '/workspace/prometheon',
};

const KNOWN_INLINE_ERROR_FIELDS: ReadonlySet<string> = new Set([
  'name',
  'role',
  'runtime.provider',
  'runtime.model',
  'runtime.effort',
  'runtime.source_path',
  'runtime.system_prompt',
  'runtime.main_prompt',
  'output_contract.expected_files',
  'output_contract.check_command',
  'output_contract.accepted_mimes',
  'budgets.timeout_secs',
  'budgets.max_turns',
  'budgets.max_consults',
]);

export type AgentScopeChoice = 'global' | 'project';

export interface AgentVersionSnapshot {
  readonly version: number;
  readonly updated_at_utc_ms: number;
  readonly note?: string | undefined;
}

export interface AgentNamedItem {
  readonly id: string;
  readonly name: string;
}

export interface AgentFormValues {
  readonly scope: AgentScopeChoice;
  readonly name: string;
  readonly role: string;
  readonly agentKind: 'cli_harness' | 'custom_program';
  readonly customSourcePath: string;
  readonly customRecognizedFramework: string;
  readonly customEnabled: boolean;
  readonly customApprovedHash: string | null;
  readonly category: AgentCategory;
  readonly archived: boolean;
  readonly iconGlyph: string;
  readonly iconColor: string;
  readonly brainWrite: boolean;
  readonly stopOnRepeat: boolean;
  readonly fallbackModels: readonly string[];
  readonly fallbackWhenJudging: boolean;
  readonly quotaWindows: readonly PlanQuotaWindow[];
  readonly provider: HarnessId;
  readonly isCustomModel: boolean;
  readonly catalogModelId: string;
  readonly customModel: string;
  readonly effort: EffortId | null;
  readonly systemPrompt: string;
  readonly mainPrompt: string;
  readonly tools: ToolPermissions;
  readonly outputKind: OutputKind;
  readonly expectedFilesText: string;
  readonly checkCommand: string;
  readonly acceptedMimesText: string;
  readonly timeoutSecsText: string;
  readonly maxTurnsText: string;
  readonly maxConsultsText: string;
  readonly avatarCasHash: string | null;
  readonly jsonSchema: Value | null;
}

export interface AgentProfileFormProps {
  readonly initialAgent?: AgentProfile | null | undefined;
  readonly projectId?: ProjectId | null | undefined;
  readonly harnesses: readonly HarnessOverview[];
  readonly existingAgents: readonly AgentProfile[];
  readonly templateAgents?: readonly AgentProfile[] | undefined;
  readonly serverErrors?: Readonly<Record<string, string>> | undefined;
  readonly submitting?: boolean | undefined;
  readonly layout?: 'drawer' | 'page' | undefined;
  readonly onSubmit: (
    payload: CreateAgentProfileRequest | UpdateAgentProfileRequest,
  ) => void | Promise<void>;
  readonly onCancel: () => void;
  readonly onDelete?: ((agent: AgentProfile) => void) | undefined;
  readonly onExecuteHarnessCommand?:
    | ((
        harnessId: HarnessId,
        req: RunHarnessCommandRequest,
      ) => Promise<HarnessCommandReport>)
    | undefined;
  readonly onPreviewHarnessInvocation?:
    | ((
        harnessId: HarnessId,
        req: InvocationPreviewRequest,
      ) => Promise<InvocationPreview>)
    | undefined;
  readonly configDocument?: AgentConfigFileDocument | null | undefined;
  readonly availableFallbackModels?: readonly string[] | undefined;
  readonly librarySkills?: readonly AgentNamedItem[] | undefined;
  readonly mcpServers?: readonly AgentNamedItem[] | undefined;
  readonly versions?: readonly AgentVersionSnapshot[] | undefined;
  readonly className?: string | undefined;
}

function parseOutputKind(raw: string): OutputKind {
  switch (raw) {
    case 'Any':
    case 'Text':
    case 'Code':
    case 'Data':
    case 'Verdict':
    case 'Asset':
    case 'Cards':
      return raw;
    default:
      return 'Text';
  }
}

function parseStrictNonNegInt(raw: string): number | null {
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

function getOutputKindDescription(kind: OutputKind): string {
  switch (kind) {
    case 'Any':
      return 'Unconstrained raw CLI harness output (text, code, files, or JSON).';
    case 'Text':
      return 'Produces markdown or text documents (e.g. specs, reports, summaries).';
    case 'Code':
      return "Commits on the card's branch";
    case 'Data':
      return 'Produces structured JSON data for downstream planning or routing steps.';
    case 'Verdict':
      return 'Emits an Approve / Reject review verdict for loop quality gates.';
    case 'Asset':
      return 'Produces binary or media deliverables (images, 3D models, videos, audio).';
    case 'Cards':
      return 'Emits structured Kanban board task cards.';
    default:
      return kind satisfies never;
  }
}

function createDefaultTools(): ToolPermissions {
  return {
    read: true,
    edit: true,
    shell: false,
    web: false,
    library_item_ids: [],
  };
}

function renderSamplePrompt(template: string): string {
  let rendered = template;
  for (const [variable, sample] of Object.entries(SAMPLE_PROMPT_VARIABLES)) {
    rendered = rendered.split(variable).join(sample);
  }
  rendered = rendered.replace(/\{\{artifacts\.([^}]+)\}\}/g, 'artifacts/$1');
  return rendered;
}

function createInitialFormValues(
  initialAgent: AgentProfile | null | undefined,
  projectId: ProjectId | null | undefined,
  harnesses: readonly HarnessOverview[],
): AgentFormValues {
  const firstInstalled = harnesses.find((entry) => entry.detection.installed);
  const hasProjectContext =
    projectId !== undefined &&
    projectId !== null &&
    projectId.trim().length > 0;

  const defaultUi = createDefaultAgentUiMetadata();

  if (initialAgent === undefined || initialAgent === null) {
    const initialProvider: HarnessId =
      firstInstalled !== undefined ? firstInstalled.descriptor.harness_id : '';
    const firstModel =
      firstInstalled !== undefined
        ? pickDefaultHarnessModel(firstInstalled.descriptor)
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
      brainWrite: defaultUi.brain_write,
      stopOnRepeat: defaultUi.stop_on_repeat,
      fallbackModels: [...defaultUi.fallback_models],
      fallbackWhenJudging: defaultUi.fallback_when_judging,
      quotaWindows: [...defaultUi.quota_windows],
      provider: initialProvider,
      isCustomModel: firstModel === undefined,
      catalogModelId: firstModel !== undefined ? firstModel.id : '',
      customModel: '',
      effort: null,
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
      jsonSchema: null,
    };
  }

  let agentKind: 'cli_harness' | 'custom_program' = 'cli_harness';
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

  const runtime = initialAgent.runtime;
  switch (runtime.runtime_kind) {
    case 'cli_harness': {
      agentKind = 'cli_harness';
      provider = runtime.provider;
      const models = getCatalogModelsForProvider(harnesses, runtime.provider);
      const matchedCatalog = models.find((item) => item.id === runtime.model);
      if (matchedCatalog !== undefined) {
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
    brainWrite: uiMeta.brain_write,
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
    jsonSchema,
  };
}

function getEffectiveModel(values: AgentFormValues): string {
  return values.isCustomModel ? values.customModel : values.catalogModelId;
}

function validateFormValues(
  values: AgentFormValues,
  effectiveProjectId: ProjectId | null,
  harnesses: readonly HarnessOverview[],
  existingAgents: readonly AgentProfile[],
  editingAgentId: AgentId | undefined,
): Record<string, string> {
  const errors: Record<string, string> = {};

  const trimmedName = values.name.trim();
  if (trimmedName.length === 0) {
    errors['name'] = 'Agent name is required.';
  } else {
    const targetLower = trimmedName.toLowerCase();
    const duplicate = existingAgents.find((existing) => {
      if (editingAgentId !== undefined && existing.id === editingAgentId) {
        return false;
      }
      const existingScope = existing.project_id ?? null;
      if (existingScope !== effectiveProjectId) {
        return false;
      }
      return existing.name.trim().toLowerCase() === targetLower;
    });
    if (duplicate !== undefined) {
      errors['name'] =
        `An agent named "${trimmedName}" already exists in this scope.`;
    }
  }

  if (values.role.trim().length === 0) {
    errors['role'] = 'Agent role is required.';
  }

  if (values.agentKind === 'cli_harness') {
    if (values.provider === '') {
      errors['runtime.provider'] = 'Select an installed CLI provider.';
    } else {
      const detected = findHarnessOverview(harnesses, values.provider);
      if (detected === undefined || !detected.detection.installed) {
        errors['runtime.provider'] =
          'Selected CLI provider is not installed on this machine.';
      }
    }

    const trimmedModel = getEffectiveModel(values).trim();
    if (trimmedModel.length === 0) {
      errors['runtime.model'] = 'Model name is required.';
    } else if (values.provider !== '') {
      const supportedEfforts = getSupportedEffortsForModel(
        harnesses,
        values.provider,
        trimmedModel,
      );
      if (supportedEfforts !== null) {
        if (supportedEfforts.length === 0) {
          if (values.effort !== null) {
            errors['runtime.effort'] =
              `Model "${trimmedModel}" does not support effort levels.`;
          }
        } else if (
          values.effort !== null &&
          matchSupportedEffort(supportedEfforts, values.effort) === null
        ) {
          errors['runtime.effort'] =
            `Model "${trimmedModel}" does not support effort "${values.effort}". Supported: ${supportedEfforts.join(', ')}.`;
        }
      }
    }
  } else {
    if (values.customSourcePath.trim().length === 0) {
      errors['runtime.source_path'] = 'Source file path is required.';
    }
  }

  if (values.outputKind === 'Text') {
    const files = parseDelimitedList(values.expectedFilesText);
    const invalidPath = files.find((entry) => !isSafeRelativePath(entry));
    if (invalidPath !== undefined) {
      errors['output_contract.expected_files'] =
        `Invalid relative file path "${invalidPath}". Paths must be relative and cannot traverse parent directories.`;
    }
  }

  const parsedTimeout = parseStrictNonNegInt(values.timeoutSecsText);
  if (parsedTimeout === null || parsedTimeout <= 0) {
    errors['budgets.timeout_secs'] =
      'Timeout must be a positive whole number of seconds.';
  }

  if (values.maxTurnsText.trim().length > 0) {
    const parsedMaxTurns = parseStrictNonNegInt(values.maxTurnsText);
    if (parsedMaxTurns === null || parsedMaxTurns <= 0) {
      errors['budgets.max_turns'] = 'Max turns must be a positive whole number.';
    }
  }

  if (values.maxConsultsText.trim().length > 0) {
    const parsedMaxConsults = parseStrictNonNegInt(values.maxConsultsText);
    if (parsedMaxConsults === null || parsedMaxConsults < 0) {
      errors['budgets.max_consults'] =
        'Max consults must be zero or a positive whole number.';
    }
  }

  return errors;
}

function buildOutputContract(values: AgentFormValues): OutputContract {
  switch (values.outputKind) {
    case 'Any':
      return { kind: 'any' };
    case 'Text':
      return {
        kind: 'text',
        expected_files: parseDelimitedList(values.expectedFilesText),
      };
    case 'Code': {
      const trimmedCommand = values.checkCommand.trim();
      return {
        kind: 'code',
        check_command: trimmedCommand.length > 0 ? trimmedCommand : null,
      };
    }
    case 'Data':
      return {
        kind: 'data',
        json_schema: values.jsonSchema,
      };
    case 'Verdict':
      return {
        kind: 'verdict',
      };
    case 'Asset':
      return {
        kind: 'asset',
        accepted_mimes: parseDelimitedList(values.acceptedMimesText),
      };
    case 'Cards':
      return {
        kind: 'cards',
        placeholder_note: 'Structured Kanban board cards output',
      };
    default:
      return values.outputKind satisfies never;
  }
}

function buildRuntimePayload(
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
  };
}

function buildPreviewProfileSnapshot(
  values: AgentFormValues,
  initialAgent: AgentProfile | null | undefined,
  effectiveProjectId: ProjectId | null,
  effectiveEffort: EffortId | null,
): AgentProfile {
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

  const existingMeta = initialAgent?.ui_meta;
  const uiMeta: AgentUiMetadata = {
    category: values.category,
    archived: values.archived,
    icon_glyph: values.iconGlyph.trim().length > 0 ? values.iconGlyph : null,
    icon_color: values.iconColor.trim().length > 0 ? values.iconColor : null,
    brain_write: values.brainWrite,
    stop_on_repeat: values.stopOnRepeat,
    fallback_models: [...values.fallbackModels],
    fallback_when_judging: values.fallbackWhenJudging,
    quota_windows: [...values.quotaWindows],
    ...(existingMeta?.backing_kind !== undefined
      ? { backing_kind: existingMeta.backing_kind }
      : {}),
    ...(existingMeta?.harness_class !== undefined
      ? { harness_class: existingMeta.harness_class }
      : {}),
    ...(existingMeta?.config_file_path !== undefined
      ? { config_file_path: existingMeta.config_file_path }
      : {}),
    ...(existingMeta?.capabilities !== undefined
      ? { capabilities: existingMeta.capabilities }
      : {}),
  };

  return {
    id: initialAgent?.id ?? 'agt_preview_draft',
    project_id: effectiveProjectId,
    name: values.name.trim() || 'Draft Agent',
    role: values.role.trim() || 'Configured Agent',
    avatar_cas_hash: values.avatarCasHash,
    runtime: buildRuntimePayload(values, effectiveEffort),
    output_contract: buildOutputContract(values),
    budgets: {
      timeout_secs: parsedTimeout,
      max_turns: parsedMaxTurns,
      max_consults: parsedMaxConsults,
    },
    ui_meta: uiMeta,
    created_at_utc_ms: initialAgent?.created_at_utc_ms ?? 0,
    updated_at_utc_ms: initialAgent?.updated_at_utc_ms ?? 0,
  };
}

function buildSubmissionPayload(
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
    brain_write: values.brainWrite,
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
  };

  const shared: UpdateAgentProfileRequest = {
    name: values.name.trim(),
    role: values.role.trim(),
    avatar_cas_hash: values.avatarCasHash,
    runtime: buildRuntimePayload(values, effectiveEffort),
    output_contract: buildOutputContract(values),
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

export function AgentProfileForm(props: AgentProfileFormProps): ReactElement {
  const {
    initialAgent,
    projectId,
    harnesses,
    existingAgents,
    templateAgents,
    serverErrors,
    submitting = false,
    layout = 'drawer',
    onSubmit,
    onCancel,
    onDelete,
    onExecuteHarnessCommand,
    onPreviewHarnessInvocation,
    configDocument,
    availableFallbackModels,
    librarySkills = [],
    mcpServers = [],
    versions = [],
    className,
  } = props;

  const isEditing = initialAgent !== undefined && initialAgent !== null;
  const isPageLayout = layout === 'page';
  const hasProjectContext =
    projectId !== undefined &&
    projectId !== null &&
    projectId.trim().length > 0;
  const trackedKey = isEditing
    ? `edit:${initialAgent.id}:${String(initialAgent.updated_at_utc_ms)}`
    : `create:${projectId ?? '__global__'}`;

  const [lastTrackedKey, setLastTrackedKey] = useState<string>(trackedKey);
  const [lastHarnesses, setLastHarnesses] =
    useState<readonly HarnessOverview[]>(harnesses);
  const [values, setValues] = useState<AgentFormValues>(() =>
    createInitialFormValues(initialAgent, projectId, harnesses),
  );
  const [localErrors, setLocalErrors] = useState<Record<string, string>>({});

  // Rich editor UI state
  const [isPicturePickerOpen, setIsPicturePickerOpen] = useState<boolean>(false);
  const [isAddingFallback, setIsAddingFallback] = useState<boolean>(false);
  const [customFallbackInput, setCustomFallbackInput] = useState<string>('');
  const [isPromptLabOpen, setIsPromptLabOpen] = useState<boolean>(false);
  const [isBuilderOpen, setIsBuilderOpen] = useState<boolean>(false);
  const [isVersionsOpen, setIsVersionsOpen] = useState<boolean>(false);
  const [testResult, setTestResult] = useState<{
    readonly ok: boolean;
    readonly summary: string;
  } | null>(null);
  const [isConfigJsonOpen, setIsConfigJsonOpen] = useState<boolean>(false);
  const [isCommandPreviewOpen, setIsCommandPreviewOpen] =
    useState<boolean>(false);
  const [runningHarnessCmd, setRunningHarnessCmd] = useState<string | null>(
    null,
  );
  const [harnessCommandOutput, setHarnessCommandOutput] =
    useState<HarnessCommandReport | null>(null);
  const [harnessCommandError, setHarnessCommandError] = useState<string | null>(
    null,
  );
  const [commandPreviewState, setCommandPreviewState] =
    useState<CommandPreviewState>(INITIAL_COMMAND_PREVIEW_STATE);

  const hasOpenPopover =
    isPicturePickerOpen ||
    isPromptLabOpen ||
    isBuilderOpen ||
    isVersionsOpen;

  useEffect((): (() => void) | undefined => {
    if (!hasOpenPopover) {
      return undefined;
    }
    function handleEscapeKey(event: KeyboardEvent): void {
      if (event.key === 'Escape') {
        event.stopPropagation();
        setIsPicturePickerOpen(false);
        setIsPromptLabOpen(false);
        setIsBuilderOpen(false);
        setIsVersionsOpen(false);
      }
    }
    window.addEventListener('keydown', handleEscapeKey);
    return (): void => {
      window.removeEventListener('keydown', handleEscapeKey);
    };
  }, [hasOpenPopover]);

  if (lastTrackedKey !== trackedKey) {
    setLastTrackedKey(trackedKey);
    setLastHarnesses(harnesses);
    setValues(createInitialFormValues(initialAgent, projectId, harnesses));
    setLocalErrors({});
    setIsPicturePickerOpen(false);
    setIsAddingFallback(false);
    setIsPromptLabOpen(false);
    setIsBuilderOpen(false);
    setIsVersionsOpen(false);
    setTestResult(null);
    setIsConfigJsonOpen(false);
    setIsCommandPreviewOpen(false);
    setRunningHarnessCmd(null);
    setHarnessCommandOutput(null);
    setHarnessCommandError(null);
    setCommandPreviewState(INITIAL_COMMAND_PREVIEW_STATE);
  } else if (lastHarnesses !== harnesses) {
    setLastHarnesses(harnesses);
    if (isEditing && values.provider !== '' && values.isCustomModel) {
      const loadedModels = getCatalogModelsForProvider(harnesses, values.provider);
      const matchedCatalog = loadedModels.find(
        (item) => item.id === values.customModel.trim(),
      );
      if (matchedCatalog !== undefined) {
        setValues((prev) => ({
          ...prev,
          isCustomModel: false,
          catalogModelId: matchedCatalog.id,
          customModel: '',
        }));
      }
    }
  }

  // If harnesses finish loading after mount on a fresh create form with no provider selected yet,
  // auto-select the first installed harness and its default catalog model.
  const firstInstalledHarness = harnesses.find(
    (item) => item.detection.installed,
  );
  if (
    !isEditing &&
    values.provider === '' &&
    firstInstalledHarness !== undefined
  ) {
    const firstModel = pickDefaultHarnessModel(
      firstInstalledHarness.descriptor,
    );
    setValues((prev) => ({
      ...prev,
      provider: firstInstalledHarness.descriptor.harness_id,
      isCustomModel: firstModel === undefined,
      catalogModelId: firstModel !== undefined ? firstModel.id : '',
      effort: null,
    }));
  }

  const effectiveProjectId: ProjectId | null = isEditing
    ? (initialAgent.project_id ?? null)
    : hasProjectContext && values.scope === 'project'
      ? projectId
      : null;

  const mergedErrors: Record<string, string> = {
    ...(serverErrors ?? {}),
    ...localErrors,
  };

  function getFieldError(field: string): string | undefined {
    const value = mergedErrors[field];
    return value !== undefined && value.trim().length > 0 ? value : undefined;
  }

  function clearLocalErrors(fields: readonly string[]): void {
    setLocalErrors((prev) => {
      let changed = false;
      const next: Record<string, string> = { ...prev };
      for (const field of fields) {
        if (field in next) {
          delete next[field];
          changed = true;
        }
      }
      return changed ? next : prev;
    });
  }

  const unmatchedServerErrors: string[] = [];
  if (serverErrors !== undefined) {
    for (const [field, message] of Object.entries(serverErrors)) {
      if (
        !KNOWN_INLINE_ERROR_FIELDS.has(field) &&
        message.trim().length > 0
      ) {
        unmatchedServerErrors.push(message.trim());
      }
    }
  }

  const providerOptions: readonly NativeSelectOption[] = harnesses.map(
    (entry) => {
      const name =
        entry.descriptor.display_name.trim().length > 0
          ? entry.descriptor.display_name
          : entry.descriptor.harness_id;
      const version = entry.detection.version?.trim() ?? '';
      return {
        value: entry.descriptor.harness_id,
        label: entry.detection.installed
          ? version.length > 0
            ? `${name} (${version})`
            : name
          : `${name} (Not installed)`,
        disabled: !entry.detection.installed,
      };
    },
  );

  const catalogModels =
    values.provider !== ''
      ? getCatalogModelsForProvider(harnesses, values.provider)
      : [];

  const modelOptions: readonly NativeSelectOption[] = [
    ...catalogModels.map((model) => ({
      value: model.id,
      label:
        model.label.trim() === model.id
          ? model.id
          : `${model.label} (${model.id})`,
    })),
    {
      value: CUSTOM_MODEL_SENTINEL,
      label: 'Custom model...',
    },
  ];

  const modelSelectValue = values.isCustomModel
    ? CUSTOM_MODEL_SENTINEL
    : values.catalogModelId;

  const effectiveModel = getEffectiveModel(values);
  const catalogSupportedEfforts =
    values.provider !== ''
      ? getSupportedEffortsForModel(
          harnesses,
          values.provider,
          effectiveModel,
        )
      : null;

  const effortNotSupportedByCatalog =
    catalogSupportedEfforts !== null && catalogSupportedEfforts.length === 0;

  const customModelEfforts = getAvailableEffortsForProvider(
    harnesses,
    values.provider,
    values.effort,
  );

  const effortOptions: readonly NativeSelectOption[] =
    effortNotSupportedByCatalog
      ? [{ value: '', label: 'None' }]
      : catalogSupportedEfforts !== null
        ? [
            { value: '', label: 'Default' },
            ...catalogSupportedEfforts.map((level) => ({
              value: level,
              label: formatEffortLabel(level),
            })),
          ]
        : [
            { value: '', label: 'Default' },
            ...customModelEfforts.map((level) => ({
              value: level,
              label: formatEffortLabel(level),
            })),
          ];

  const resolvedEffortValue: EffortId | null = effortNotSupportedByCatalog
    ? null
    : catalogSupportedEfforts !== null
      ? matchSupportedEffort(catalogSupportedEfforts, values.effort)
      : matchSupportedEffort(customModelEfforts, values.effort) ??
        values.effort;

  const effortHint = effortNotSupportedByCatalog
    ? 'Not supported by this model'
    : catalogSupportedEfforts !== null
      ? `Supported levels: ${catalogSupportedEfforts.join(', ')}.`
      : customModelEfforts.length > 0
        ? `Custom model — available levels: ${customModelEfforts.join(', ')}.`
        : 'Custom model — uses CLI default effort.';

  const outputKindOptions: readonly NativeSelectOption[] = ALL_OUTPUT_KINDS.map(
    (kind) => ({
      value: kind,
      label: kind,
    }),
  );

  function handleProviderChange(raw: string): void {
    const nextProvider = parseHarnessId(raw);
    const nextHarness =
      nextProvider !== ''
        ? findHarnessOverview(harnesses, nextProvider)
        : undefined;
    const firstModel =
      nextHarness !== undefined
        ? pickDefaultHarnessModel(nextHarness.descriptor)
        : undefined;

    setValues((prev) => {
      let nextEffort = prev.effort;
      if (firstModel !== undefined) {
        nextEffort =
          firstModel.efforts.length === 0
            ? null
            : matchSupportedEffort(firstModel.efforts, nextEffort);
      }

      return {
        ...prev,
        provider: nextProvider,
        isCustomModel: firstModel === undefined,
        catalogModelId: firstModel !== undefined ? firstModel.id : '',
        customModel: firstModel !== undefined ? '' : prev.customModel,
        effort: nextEffort,
      };
    });
    setHarnessCommandOutput(null);
    setHarnessCommandError(null);
    setCommandPreviewState((prev) =>
      prev.error !== null ? { preview: prev.preview, error: null } : prev,
    );
    clearLocalErrors(['runtime.provider', 'runtime.model', 'runtime.effort']);
  }

  function handleModelSelectChange(raw: string): void {
    if (raw === CUSTOM_MODEL_SENTINEL) {
      setValues((prev) => ({
        ...prev,
        isCustomModel: true,
      }));
      clearLocalErrors(['runtime.model', 'runtime.effort']);
      return;
    }

    setValues((prev) => {
      const supported =
        prev.provider !== ''
          ? getSupportedEffortsForModel(harnesses, prev.provider, raw)
          : null;
      let nextEffort = prev.effort;
      if (supported !== null) {
        nextEffort =
          supported.length === 0
            ? null
            : matchSupportedEffort(supported, nextEffort);
      }
      return {
        ...prev,
        isCustomModel: false,
        catalogModelId: raw,
        effort: nextEffort,
      };
    });
    clearLocalErrors(['runtime.model', 'runtime.effort']);
  }

  function handleCustomModelChange(event: ChangeEvent<HTMLInputElement>): void {
    const nextCustom = event.currentTarget.value;
    setValues((prev) => {
      const supported =
        prev.provider !== ''
          ? getSupportedEffortsForModel(
              harnesses,
              prev.provider,
              nextCustom,
            )
          : null;
      let nextEffort = prev.effort;
      if (supported !== null) {
        nextEffort =
          supported.length === 0
            ? null
            : matchSupportedEffort(supported, nextEffort);
      }
      return {
        ...prev,
        customModel: nextCustom,
        effort: nextEffort,
      };
    });
    clearLocalErrors(['runtime.model', 'runtime.effort']);
  }

  function handleEffortChange(raw: string): void {
    setValues((prev) => ({
      ...prev,
      effort: parseEffortId(raw),
    }));
    clearLocalErrors(['runtime.effort']);
  }

  function handleToolToggle(
    toolKey: 'read' | 'edit' | 'shell' | 'web',
    checked: boolean,
  ): void {
    setValues((prev) => ({
      ...prev,
      tools: {
        ...prev.tools,
        [toolKey]: checked,
      },
    }));
  }

  function handleAddFallbackModel(modelLabel: string): void {
    const trimmed = modelLabel.trim();
    if (trimmed.length === 0) {
      return;
    }
    setValues((prev) => {
      if (prev.fallbackModels.includes(trimmed)) {
        return prev;
      }
      return {
        ...prev,
        fallbackModels: [...prev.fallbackModels, trimmed],
      };
    });
  }

  function handleRemoveFallbackModel(modelLabel: string): void {
    setValues((prev) => ({
      ...prev,
      fallbackModels: prev.fallbackModels.filter((item) => item !== modelLabel),
    }));
  }

  const roleTemplates: readonly AgentProfile[] =
    templateAgents ?? existingAgents;

  function handleApplyRoleTemplate(template: AgentProfile): void {
    const outputKind = getOutputContractKind(template.output_contract);
    const runtime = template.runtime;
    setValues((prev) => ({
      ...prev,
      name: prev.name.trim().length === 0 ? template.name : prev.name,
      role: template.role,
      category: template.ui_meta?.category ?? 'None',
      iconGlyph: template.ui_meta?.icon_glyph ?? prev.iconGlyph,
      iconColor: template.ui_meta?.icon_color ?? prev.iconColor,
      ...(runtime.runtime_kind === 'cli_harness'
        ? {
            systemPrompt: runtime.system_prompt,
            mainPrompt: runtime.main_prompt,
            tools: {
              ...prev.tools,
              read: runtime.tools.read,
              edit: runtime.tools.edit,
              shell: runtime.tools.shell,
              web: runtime.tools.web,
            },
          }
        : {}),
      outputKind,
    }));
    setIsBuilderOpen(false);
    clearLocalErrors(['name', 'role']);
  }

  function handleRunDryTest(): void {
    const normalizedValues: AgentFormValues = {
      ...values,
      effort: resolvedEffortValue,
    };
    const errs = validateFormValues(
      normalizedValues,
      effectiveProjectId,
      harnesses,
      existingAgents,
      isEditing ? initialAgent.id : undefined,
    );
    const errMessages = Object.values(errs);
    if (errMessages.length > 0) {
      setLocalErrors(errs);
      setTestResult({
        ok: false,
        summary: `Dry-run check failed (${String(errMessages.length)} issue${errMessages.length === 1 ? '' : 's'}): ${errMessages[0] ?? 'Check highlighted fields.'}`,
      });
      return;
    }
    if (values.agentKind === 'custom_program' && !values.customEnabled) {
      setTestResult({
        ok: false,
        summary:
          'Custom source file is not enabled yet. Check "I have read this code, enable" to run it.',
      });
      return;
    }

    const runtimeLabel =
      values.agentKind === 'cli_harness' && values.provider !== ''
        ? `${resolveProviderDisplayName(harnesses, values.provider)} · ${getEffectiveModel(values).trim()}`
        : `Custom (${values.customRecognizedFramework})`;
    setTestResult({
      ok: true,
      summary: `Ready to run via ${runtimeLabel} · Output: ${values.outputKind}`,
    });
  }

  function handleFormSubmit(event: FormEvent<HTMLFormElement>): void {
    event.preventDefault();
    if (submitting) {
      return;
    }

    const normalizedValues: AgentFormValues = {
      ...values,
      effort: resolvedEffortValue,
    };

    const validationErrors = validateFormValues(
      normalizedValues,
      effectiveProjectId,
      harnesses,
      existingAgents,
      isEditing ? initialAgent.id : undefined,
    );

    if (Object.keys(validationErrors).length > 0) {
      setLocalErrors(validationErrors);
      return;
    }

    setLocalErrors({});
    const payload = buildSubmissionPayload(
      normalizedValues,
      isEditing,
      effectiveProjectId,
      resolvedEffortValue,
      initialAgent?.ui_meta,
    );
    const maybePromise = onSubmit(payload);
    if (maybePromise !== undefined) {
      void maybePromise;
    }
  }

  const nameError = getFieldError('name');
  const roleError = getFieldError('role');
  const providerError = getFieldError('runtime.provider');
  const modelError = getFieldError('runtime.model');
  const effortError = getFieldError('runtime.effort');
  const sourcePathError = getFieldError('runtime.source_path');
  const expectedFilesError = getFieldError('output_contract.expected_files');
  const checkCommandError = getFieldError('output_contract.check_command');
  const acceptedMimesError = getFieldError('output_contract.accepted_mimes');
  const timeoutError = getFieldError('budgets.timeout_secs');
  const maxTurnsError = getFieldError('budgets.max_turns');
  const maxConsultsError = getFieldError('budgets.max_consults');

  const inputBaseClass =
    'h-8 w-full rounded-md border bg-field px-2.5 text-xs text-foreground placeholder:text-muted-foreground transition-colors focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25 disabled:cursor-not-allowed disabled:opacity-50';

  const selectedCategoryMeta = getAgentCategoryMeta(values.category);
  const iconColorMeta = getAgentIconColorMeta(values.iconColor);
  const providerDisplayName =
    values.provider !== ''
      ? resolveProviderDisplayName(harnesses, values.provider)
      : 'Selected Provider';

  const quotaWindowsToRender: readonly PlanQuotaWindow[] = values.quotaWindows;

  const fallbackSuggestions: readonly {
    readonly id: string;
    readonly label: string;
  }[] = (
    availableFallbackModels !== undefined
      ? Array.from(new Set(availableFallbackModels)).map((id) => ({
          id,
          label: id,
        }))
      : catalogModels.map((model) => ({
          id: model.id,
          label: model.label,
        }))
  ).filter((candidate) => !values.fallbackModels.includes(candidate.id));

  const promptsAreEmpty =
    values.systemPrompt.trim() === '' && values.mainPrompt.trim() === '';

  const activeProvider: HarnessId | null =
    values.agentKind === 'cli_harness' && values.provider !== ''
      ? values.provider
      : null;

  useEffect((): (() => void) | undefined => {
    if (
      !isCommandPreviewOpen ||
      activeProvider === null ||
      onPreviewHarnessInvocation === undefined
    ) {
      return undefined;
    }
    let cancelled = false;
    const trimmedModel = effectiveModel.trim();
    const timer = setTimeout((): void => {
      setCommandPreviewState((prev) =>
        prev.error !== null ? { preview: prev.preview, error: null } : prev,
      );
      void onPreviewHarnessInvocation(activeProvider, {
        model: trimmedModel.length > 0 ? trimmedModel : null,
        effort: resolvedEffortValue,
        system_prompt: values.systemPrompt,
        prompt: values.mainPrompt,
      })
        .then((preview) => {
          if (!cancelled) {
            setCommandPreviewState({ preview, error: null });
          }
        })
        .catch((err: unknown): void => {
          if (!cancelled) {
            setCommandPreviewState({
              preview: null,
              error: classifyCommandPreviewError(err),
            });
          }
        });
    }, COMMAND_PREVIEW_DEBOUNCE_MS);
    return (): void => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [
    isCommandPreviewOpen,
    activeProvider,
    effectiveModel,
    resolvedEffortValue,
    values.systemPrompt,
    values.mainPrompt,
    onPreviewHarnessInvocation,
  ]);

  const effectiveCommandPreview: EffectiveCommandPreview =
    onPreviewHarnessInvocation === undefined || activeProvider === null
      ? { status: 'offline' }
      : commandPreviewState.error !== null
        ? commandPreviewState.error.kind === 'offline'
          ? { status: 'offline' }
          : { status: 'error', message: commandPreviewState.error.message }
        : commandPreviewState.preview !== null
          ? { status: 'ready', preview: commandPreviewState.preview }
          : { status: 'loading' };

  const backingKind: AgentBackingKind =
    configDocument?.backing_kind ??
    initialAgent?.ui_meta?.backing_kind ??
    'ConfigFile';

  const selectedHarness =
    activeProvider !== null
      ? findHarnessOverview(harnesses, activeProvider)
      : undefined;

  const resolvedHarnessClass: string | null =
    activeProvider !== null
      ? (configDocument?.harness_class ??
        initialAgent?.ui_meta?.harness_class ??
        getHarnessClassNameForProvider(activeProvider, harnesses))
      : null;

  const resolvedBinaryName: string | null =
    activeProvider !== null
      ? getDefaultProviderBinaryName(activeProvider, harnesses)
      : null;

  const resolvedConfigPath: string =
    configDocument?.file_path ??
    initialAgent?.ui_meta?.config_file_path ??
    (isEditing ? `agents/${initialAgent.id}.json` : 'agents/draft-agent.json');

  const personalizedCommands = selectedHarness?.descriptor.commands ?? [];

  async function handleRunPersonalizedCommand(command: string): Promise<void> {
    if (
      activeProvider === null ||
      runningHarnessCmd !== null ||
      onExecuteHarnessCommand === undefined
    ) {
      return;
    }
    setRunningHarnessCmd(command);
    setHarnessCommandError(null);
    try {
      const result = await onExecuteHarnessCommand(activeProvider, {
        command,
      });
      setHarnessCommandOutput(result);
    } catch (err: unknown) {
      const message =
        err instanceof Error ? err.message : 'Failed to execute harness command.';
      setHarnessCommandOutput(null);
      setHarnessCommandError(message);
    } finally {
      setRunningHarnessCmd(null);
    }
  }

  const previewConfigJson: string =
    configDocument?.raw_json !== undefined &&
    configDocument.raw_json.trim().length > 0
      ? configDocument.raw_json
      : activeProvider !== null
        ? buildPreviewAgentConfigJson(
            buildPreviewProfileSnapshot(
              {
                ...values,
                effort: resolvedEffortValue,
              },
              initialAgent,
              effectiveProjectId,
              resolvedEffortValue,
            ),
            harnesses,
          )
        : '';

  const displayHeading =
    values.name.trim().length > 0
      ? values.name.trim()
      : isEditing
        ? initialAgent.name
        : 'New Agent';

  return (
    <form
      noValidate
      onSubmit={handleFormSubmit}
      data-testid="agent-profile-form"
      data-layout={layout}
      className={joinClassNames('flex flex-col gap-9 text-foreground', className)}
    >
      {/* Top Action Bar for InsideAgentEditor / page layout */}
      {isPageLayout ? (
        <header className="flex flex-col gap-3">
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div className="flex min-w-0 items-center gap-2.5">
              <h1 className="truncate text-lg font-semibold tracking-tight text-foreground">
                {displayHeading}
              </h1>
              {values.archived ? (
                <Badge tone="neutral" testId="agent-archived-badge">
                  Archived
                </Badge>
              ) : null}
            </div>

            <div className="flex flex-wrap items-center gap-1.5">
              <Button
                type="button"
                variant="secondary"
                size="sm"
                testId="agent-editor-test-btn"
                onClick={handleRunDryTest}
              >
                <FlaskConical
                  className="h-3.5 w-3.5 shrink-0"
                  aria-hidden="true"
                />
                <span>Test</span>
              </Button>

              <Button
                type="button"
                variant="ghost"
                size="sm"
                disabled={submitting}
                onClick={onCancel}
                testId="agent-form-cancel"
              >
                Cancel
              </Button>

              <Button
                type="submit"
                variant="primary"
                size="sm"
                disabled={submitting}
                testId="agent-form-submit"
              >
                {submitting ? 'Saving...' : 'Save'}
              </Button>

              <ActionMenu
                ariaLabel="More agent actions"
                testId="agent-editor-more-actions"
              >
                <DropdownMenuItem
                  testId="agent-editor-versions-btn"
                  onSelect={(): void => {
                    setIsVersionsOpen((prev) => !prev);
                    setIsBuilderOpen(false);
                  }}
                >
                  <span>Versions</span>
                  <History aria-hidden="true" />
                </DropdownMenuItem>
                <DropdownMenuItem
                  testId="agent-editor-prompt-lab-btn"
                  onSelect={(): void => {
                    setIsPromptLabOpen((prev) => !prev);
                  }}
                >
                  <span>{isPromptLabOpen ? 'Hide prompt lab' : 'Prompt lab'}</span>
                  <FlaskConical aria-hidden="true" />
                </DropdownMenuItem>
                <DropdownMenuItem
                  testId="agent-editor-builder-btn"
                  onSelect={(): void => {
                    setIsBuilderOpen((prev) => !prev);
                    setIsVersionsOpen(false);
                  }}
                >
                  <span>Role templates</span>
                  <Sparkles aria-hidden="true" />
                </DropdownMenuItem>
                <DropdownMenuSeparator />
                <DropdownMenuItem
                  testId="agent-editor-archive-btn"
                  onSelect={(): void => {
                    setValues((prev) => ({ ...prev, archived: !prev.archived }));
                  }}
                >
                  <span>{values.archived ? 'Unarchive agent' : 'Archive agent'}</span>
                  <Archive aria-hidden="true" />
                </DropdownMenuItem>
                {isEditing && onDelete !== undefined ? (
                  <DropdownMenuItem
                    destructive
                    testId="agent-editor-delete-btn"
                    onSelect={(): void => {
                      onDelete(initialAgent);
                    }}
                  >
                    <span>Delete agent</span>
                    <Trash2 aria-hidden="true" />
                  </DropdownMenuItem>
                ) : null}
              </ActionMenu>
            </div>
          </div>

          {/* Versions Popover */}
          {isVersionsOpen ? (
            <div
              data-testid="agent-versions-popover"
              className="rounded-md bg-muted/50 p-3 text-xs text-foreground"
            >
              <div className="mb-2 flex items-center justify-between">
                <span className="font-medium text-foreground">
                  Profile versions
                </span>
                <button
                  type="button"
                  onClick={(): void => {
                    setIsVersionsOpen(false);
                  }}
                  className="text-muted-foreground transition-colors hover:text-foreground"
                >
                  Close
                </button>
              </div>
              {versions.length > 0 ? (
                <ul className="space-y-1">
                  {versions.map((ver) => (
                    <li
                      key={ver.version}
                      className="flex items-center justify-between py-1"
                    >
                      <span className="font-mono text-foreground">
                        {`v${String(ver.version)}`}
                        {ver.note !== undefined ? ` — ${ver.note}` : ''}
                      </span>
                      <span className="text-[11px] tabular-nums text-muted-foreground">
                        {new Date(ver.updated_at_utc_ms).toLocaleDateString()}
                      </span>
                    </li>
                  ))}
                </ul>
              ) : (
                <p className="text-muted-foreground">
                  {isEditing
                    ? `Current version · updated ${new Date(initialAgent.updated_at_utc_ms).toLocaleString()}`
                    : 'Unsaved draft — version history starts after first save.'}
                </p>
              )}
            </div>
          ) : null}

          {/* Builder Presets Popover */}
          {isBuilderOpen ? (
            <div
              data-testid="agent-builder-popover"
              className="rounded-md bg-muted/50 p-3 text-foreground"
            >
              <div className="mb-2 flex items-center justify-between">
                <span className="text-xs font-medium text-foreground">
                  Role templates
                </span>
                <button
                  type="button"
                  onClick={(): void => {
                    setIsBuilderOpen(false);
                  }}
                  className="text-xs text-muted-foreground transition-colors hover:text-foreground"
                >
                  Close
                </button>
              </div>
              {roleTemplates.length > 0 ? (
                <div className="flex flex-wrap gap-1.5">
                  {roleTemplates.map((template) => (
                    <button
                      key={template.id}
                      type="button"
                      data-testid={`agent-builder-preset-${template.id}`}
                      onClick={(): void => {
                        handleApplyRoleTemplate(template);
                      }}
                      className="inline-flex cursor-pointer items-center gap-1.5 rounded-md bg-secondary px-2.5 py-1.5 text-xs text-secondary-foreground transition-colors hover:bg-accent hover:text-accent-foreground"
                    >
                      {template.ui_meta?.icon_glyph !== undefined &&
                      template.ui_meta.icon_glyph !== null &&
                      template.ui_meta.icon_glyph.trim().length > 0 ? (
                        <span className="font-mono">
                          {template.ui_meta.icon_glyph}
                        </span>
                      ) : null}
                      <span>{template.name}</span>
                    </button>
                  ))}
                </div>
              ) : (
                <p className="text-xs text-muted-foreground">
                  No agent definitions available.
                </p>
              )}
            </div>
          ) : null}

          {/* Prompt Lab Live Preview */}
          {isPromptLabOpen ? (
            <div
              data-testid="agent-prompt-lab-panel"
              className="space-y-2 rounded-md bg-muted/50 p-3.5 text-xs text-foreground"
            >
              <div className="flex items-center justify-between">
                <span className="font-medium text-foreground">
                  Prompt lab · live preview with sample variables
                </span>
                <button
                  type="button"
                  onClick={(): void => {
                    setIsPromptLabOpen(false);
                  }}
                  className="text-muted-foreground transition-colors hover:text-foreground"
                >
                  Close
                </button>
              </div>
              <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                <div className="min-w-0">
                  <p className="mb-1 text-[11px] font-medium text-muted-foreground">
                    System prompt
                  </p>
                  <pre className="whitespace-pre-wrap font-mono text-[11px] text-foreground">
                    {values.systemPrompt.trim().length > 0
                      ? renderSamplePrompt(values.systemPrompt)
                      : '(CLI built-in default)'}
                  </pre>
                </div>
                <div className="min-w-0">
                  <p className="mb-1 text-[11px] font-medium text-muted-foreground">
                    Main prompt
                  </p>
                  <pre className="whitespace-pre-wrap font-mono text-[11px] text-foreground">
                    {values.mainPrompt.trim().length > 0
                      ? renderSamplePrompt(values.mainPrompt)
                      : '(Task brief passed directly to CLI)'}
                  </pre>
                </div>
              </div>
            </div>
          ) : null}

          {/* Dry-run Test Banner */}
          {testResult !== null ? (
            <div
              role="status"
              data-testid="agent-editor-test-banner"
              className={joinClassNames(
                'flex items-center justify-between gap-2 rounded-md px-3 py-2 text-xs',
                testResult.ok
                  ? 'bg-status-success/10 text-status-success'
                  : 'bg-status-warning/10 text-status-warning',
              )}
            >
              <span>{testResult.summary}</span>
              <button
                type="button"
                aria-label="Dismiss test result"
                onClick={(): void => {
                  setTestResult(null);
                }}
                className="text-current opacity-70 hover:opacity-100"
              >
                <X className="h-3.5 w-3.5" aria-hidden="true" />
              </button>
            </div>
          ) : null}
        </header>
      ) : null}

      {unmatchedServerErrors.length > 0 ? (
        <ErrorBanner
          title="Could not save agent profile"
          messages={unmatchedServerErrors}
          testId="agent-form-error-banner"
        />
      ) : null}

      {/* Scope Selection */}
      {!isEditing && hasProjectContext ? (
        <fieldset className="flex flex-col gap-1.5">
          <legend className="text-xs font-medium text-foreground">
            Agent scope
          </legend>
          <div
            role="radiogroup"
            aria-label="Agent scope"
            className="grid grid-cols-2 gap-2"
          >
            <label
              className={joinClassNames(
                'flex cursor-pointer items-center gap-2 rounded-md px-3 py-2 text-xs font-medium transition-colors',
                values.scope === 'global'
                  ? 'bg-primary/14 text-foreground'
                  : 'bg-secondary text-muted-foreground hover:bg-accent hover:text-foreground',
              )}
            >
              <input
                type="radio"
                name="agent-scope"
                value="global"
                checked={values.scope === 'global'}
                disabled={submitting}
                onChange={(): void => {
                  setValues((prev) => ({ ...prev, scope: 'global' }));
                  clearLocalErrors(['name']);
                }}
                className="accent-primary"
              />
              <span>Global Library</span>
            </label>

            <label
              className={joinClassNames(
                'flex cursor-pointer items-center gap-2 rounded-md px-3 py-2 text-xs font-medium transition-colors',
                values.scope === 'project'
                  ? 'bg-primary/14 text-foreground'
                  : 'bg-secondary text-muted-foreground hover:bg-accent hover:text-foreground',
              )}
            >
              <input
                type="radio"
                name="agent-scope"
                value="project"
                checked={values.scope === 'project'}
                disabled={submitting}
                onChange={(): void => {
                  setValues((prev) => ({ ...prev, scope: 'project' }));
                  clearLocalErrors(['name']);
                }}
                className="accent-primary"
              />
              <span>This Project</span>
            </label>
          </div>
        </fieldset>
      ) : (
        <div className="flex items-center gap-2">
          <span className="text-xs text-muted-foreground">Scope</span>
          <Badge tone={effectiveProjectId !== null ? 'info' : 'neutral'}>
            {effectiveProjectId !== null ? 'This Project' : 'Global Library'}
          </Badge>
        </div>
      )}

      {/* Identity Section */}
      <section className="space-y-4">
        <h2 className="text-sm font-semibold tracking-tight text-foreground">Identity</h2>

        <div className="flex flex-col gap-5 sm:flex-row sm:items-start">
          {/* Square Icon Preview + Choose picture */}
          <div className="flex shrink-0 flex-col items-center gap-2">
            <div
              data-testid="agent-identity-icon-preview"
              className={joinClassNames(
                'flex h-14 w-14 items-center justify-center rounded-lg font-mono text-xl font-semibold select-none',
                iconColorMeta.boxClassName,
              )}
            >
              <span>{values.iconGlyph || '*'}</span>
            </div>

            <Button
              type="button"
              variant="secondary"
              size="sm"
              testId="agent-choose-picture-btn"
              onClick={(): void => {
                setIsPicturePickerOpen((prev) => !prev);
              }}
            >
              Choose picture
            </Button>

            {isPicturePickerOpen ? (
              <div
                data-testid="agent-picture-picker"
                className="w-52 space-y-2.5 rounded-lg border border-border bg-popover p-3 text-popover-foreground shadow-pop"
              >
                <div className="flex items-center justify-between">
                  <span className="text-xs font-medium text-popover-foreground">
                    Icon
                  </span>
                  <button
                    type="button"
                    data-testid="agent-picture-picker-close"
                    onClick={(): void => {
                      setIsPicturePickerOpen(false);
                    }}
                    className="text-xs text-muted-foreground transition-colors hover:text-foreground"
                  >
                    Close
                  </button>
                </div>
                <div>
                  <p className="mb-1.5 text-[11px] text-muted-foreground">
                    Glyph
                  </p>
                  <div className="grid grid-cols-4 gap-1">
                    {AGENT_ICON_GLYPHS.map((glyph) => (
                      <button
                        key={glyph}
                        type="button"
                        data-testid={`agent-glyph-${glyph}`}
                        onClick={(): void => {
                          setValues((prev) => ({ ...prev, iconGlyph: glyph }));
                        }}
                        className={joinClassNames(
                          'flex h-8 cursor-pointer items-center justify-center rounded-md font-mono text-xs transition-colors',
                          values.iconGlyph === glyph
                            ? 'bg-primary/14 text-primary'
                            : 'bg-secondary text-muted-foreground hover:bg-accent hover:text-foreground',
                        )}
                      >
                        {glyph}
                      </button>
                    ))}
                  </div>
                </div>
                <div>
                  <p className="mb-1.5 text-[11px] text-muted-foreground">
                    Accent
                  </p>
                  <div className="flex flex-wrap gap-1.5">
                    {AGENT_ICON_COLORS.map((color) => (
                      <button
                        key={color.id}
                        type="button"
                        aria-label={`Icon color ${color.label}`}
                        data-testid={`agent-icon-color-${color.id}`}
                        onClick={(): void => {
                          setValues((prev) => ({
                            ...prev,
                            iconColor: color.id,
                          }));
                        }}
                        className={joinClassNames(
                          'h-5 w-5 cursor-pointer rounded-full transition-[transform,opacity]',
                          color.swatchClassName,
                          values.iconColor === color.id
                            ? 'scale-110 ring-2 ring-ring/60 ring-offset-2 ring-offset-popover'
                            : 'opacity-75 hover:opacity-100',
                        )}
                      />
                    ))}
                  </div>
                </div>
              </div>
            ) : null}
          </div>

          {/* Name, Role, Kind, Category */}
          <div className="min-w-0 flex-1 space-y-4">
            <div className="flex flex-col gap-1">
              <label
                htmlFor="agent-name"
                className="flex items-center gap-1 text-xs font-medium text-foreground"
              >
                <span>Name</span>
                <span aria-hidden="true" className="text-destructive">
                  *
                </span>
              </label>
              <input
                id="agent-name"
                name="name"
                type="text"
                required
                disabled={submitting}
                value={values.name}
                placeholder="Agent name"
                aria-invalid={nameError !== undefined}
                {...(nameError !== undefined
                  ? { 'aria-describedby': 'agent-name-error' }
                  : { 'aria-describedby': 'agent-name-hint' })}
                onChange={(event): void => {
                  const nextName = event.currentTarget.value;
                  setValues((prev) => ({ ...prev, name: nextName }));
                  clearLocalErrors(['name']);
                }}
                className={joinClassNames(
                  inputBaseClass,
                  nameError !== undefined
                    ? 'border-status-error/70 focus:border-status-error focus:ring-status-error/25'
                    : 'border-input hover:border-border-strong',
                )}
              />
              <p
                id="agent-name-hint"
                className="text-[11px] leading-4 text-muted-foreground"
              >
                Unique in the library. Other agents address this agent by this
                name.
              </p>
              <FieldErrorText id="agent-name-error" message={nameError} />
            </div>

            <div className="flex flex-col gap-1">
              <label
                htmlFor="agent-role"
                className="flex items-center gap-1 text-xs font-medium text-foreground"
              >
                <span>Role description</span>
                <span aria-hidden="true" className="text-destructive">
                  *
                </span>
              </label>
              <input
                id="agent-role"
                name="role"
                type="text"
                required
                disabled={submitting}
                value={values.role}
                placeholder="Describe this agent's role"
                aria-invalid={roleError !== undefined}
                {...(roleError !== undefined
                  ? { 'aria-describedby': 'agent-role-error' }
                  : {})}
                onChange={(event): void => {
                  const nextRole = event.currentTarget.value;
                  setValues((prev) => ({ ...prev, role: nextRole }));
                  clearLocalErrors(['role']);
                }}
                className={joinClassNames(
                  inputBaseClass,
                  roleError !== undefined
                    ? 'border-status-error/70 focus:border-status-error focus:ring-status-error/25'
                    : 'border-input hover:border-border-strong',
                )}
              />
              <p className="text-[11px] leading-4 text-muted-foreground">
                Shown on the node and in the team roster given to other agents.
              </p>
              <FieldErrorText id="agent-role-error" message={roleError} />
            </div>

            {/* Agent Kind Toggle (CLI Harness vs Custom Program (Source File)) */}
            <div className="flex flex-col gap-1.5">
              <span className="text-xs font-medium text-foreground">
                Agent kind
              </span>
              <div className="inline-flex w-fit gap-0.5 rounded-md bg-muted p-0.5">
                <button
                  type="button"
                  data-testid="agent-kind-cli-harness"
                  disabled={submitting}
                  onClick={(): void => {
                    setValues((prev) => ({ ...prev, agentKind: 'cli_harness' }));
                    clearLocalErrors(['runtime.source_path']);
                  }}
                  className={joinClassNames(
                    'h-7 cursor-pointer rounded-sm px-3 text-xs font-medium transition-colors',
                    values.agentKind === 'cli_harness'
                      ? 'bg-card text-foreground shadow-card'
                      : 'text-muted-foreground hover:text-foreground',
                  )}
                >
                  CLI Harness
                </button>
                <button
                  type="button"
                  data-testid="agent-kind-custom-program"
                  disabled={submitting}
                  onClick={(): void => {
                    setValues((prev) => ({
                      ...prev,
                      agentKind: 'custom_program',
                    }));
                    clearLocalErrors([
                      'runtime.provider',
                      'runtime.model',
                      'runtime.effort',
                    ]);
                  }}
                  className={joinClassNames(
                    'h-7 cursor-pointer rounded-sm px-3 text-xs font-medium transition-colors',
                    values.agentKind === 'custom_program'
                      ? 'bg-card text-foreground shadow-card'
                      : 'text-muted-foreground hover:text-foreground',
                  )}
                >
                  Custom Program (Source File)
                </button>
              </div>
            </div>

            {/* Category Pill Bar */}
            <div className="flex flex-col gap-2">
              <span className="text-xs font-medium text-foreground">
                Category
              </span>
              <div className="flex flex-wrap gap-1.5">
                {AGENT_CATEGORIES_META.map((meta) => {
                  const isActive = values.category === meta.id;
                  return (
                    <button
                      key={meta.id}
                      type="button"
                      disabled={submitting}
                      data-testid={`agent-category-pill-${meta.id}`}
                      aria-pressed={isActive}
                      onClick={(): void => {
                        setValues((prev) => ({ ...prev, category: meta.id }));
                      }}
                      className={joinClassNames(
                        'inline-flex h-7 cursor-pointer items-center gap-1.5 rounded-md px-2.5 text-xs font-medium transition-colors',
                        isActive
                          ? 'bg-primary/14 text-foreground'
                          : 'bg-secondary text-muted-foreground hover:bg-accent hover:text-foreground',
                      )}
                    >
                      <span>{meta.label}</span>
                    </button>
                  );
                })}
              </div>
              <div className="space-y-0.5 text-[11px] leading-4 text-muted-foreground">
                <p>{selectedCategoryMeta.description}</p>
                <p>Groups the agent in the library and the flow editor palette.</p>
              </div>
            </div>
          </div>
        </div>
      </section>

      {/* Runtime / Model Section */}
      {values.agentKind === 'cli_harness' ? (
        <section className="space-y-4">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <h2 className="text-sm font-semibold tracking-tight text-foreground">Model</h2>
            <span className="inline-flex items-center gap-1 text-[11px] text-status-success">
              <ShieldCheck
                className="h-3.5 w-3.5 shrink-0"
                aria-hidden="true"
              />
              <span>Zero credentials stored</span>
            </span>
          </div>

          <div className="grid grid-cols-1 gap-4 sm:grid-cols-3">
            <NativeSelect
              id="agent-provider"
              name="runtime.provider"
              label="Provider"
              required
              disabled={submitting}
              value={values.provider}
              placeholder="Select an installed CLI provider"
              options={providerOptions}
              hint="Inherits active host CLI login — no API keys stored."
              error={providerError}
              onChange={handleProviderChange}
            />

            <div className="flex flex-col gap-2">
              <NativeSelect
                id="agent-model"
                name="runtime.model"
                label="Model"
                required
                disabled={submitting || values.provider === ''}
                value={modelSelectValue}
                options={modelOptions}
                error={values.isCustomModel ? undefined : modelError}
                onChange={handleModelSelectChange}
              />

              {values.isCustomModel ? (
                <div className="flex flex-col gap-1">
                  <label
                    htmlFor="agent-custom-model"
                    className="text-xs font-medium text-foreground"
                  >
                    Custom Model Name
                  </label>
                  <input
                    id="agent-custom-model"
                    name="runtime.custom_model"
                    type="text"
                    required
                    disabled={submitting}
                    value={values.customModel}
                    placeholder="Enter custom model id"
                    aria-invalid={modelError !== undefined}
                    {...(modelError !== undefined
                      ? { 'aria-describedby': 'agent-custom-model-error' }
                      : {})}
                    onChange={handleCustomModelChange}
                    className={joinClassNames(
                      inputBaseClass,
                      'font-mono text-xs',
                      modelError !== undefined
                        ? 'border-status-error/70 focus:border-status-error focus:ring-status-error/25'
                        : 'border-input hover:border-border-strong',
                    )}
                  />
                  <FieldErrorText
                    id="agent-custom-model-error"
                    message={modelError}
                  />
                </div>
              ) : null}
            </div>

            <NativeSelect
              id="agent-effort"
              name="runtime.effort"
              label="Effort"
              disabled={submitting || effortNotSupportedByCatalog}
              value={resolvedEffortValue ?? ''}
              options={effortOptions}
              hint={effortHint}
              error={effortError}
              onChange={handleEffortChange}
            />
          </div>

          {/* Plan Quota Window Card */}
          <div
            data-testid="agent-plan-quota-card"
            className={
              quotaWindowsToRender.length > 0
                ? 'space-y-3 rounded-md bg-muted/50 p-3.5'
                : 'space-y-1.5'
            }
          >
            <p className="text-xs font-medium text-foreground">
              {`Plan of ${providerDisplayName}`}
            </p>
            {quotaWindowsToRender.length === 0 ? (
              <p
                data-testid="agent-plan-quota-empty"
                className="text-xs text-muted-foreground"
              >
                No plan usage reported yet.
              </p>
            ) : (
              <div className="space-y-2.5">
                {quotaWindowsToRender.map((win, idx) => {
                  const clamped = Math.max(0, Math.min(100, win.used_percent));
                  const rounded = Math.round(clamped);
                  const isCritical = clamped >= 95;
                  return (
                    <div
                      key={`${win.label}-${String(idx)}`}
                      className="space-y-1"
                    >
                      <div className="flex items-center justify-between gap-2 text-xs">
                        <span className="text-muted-foreground">
                          {win.label}
                        </span>
                        <span
                          className={joinClassNames(
                            'inline-flex items-center gap-1 tabular-nums',
                            isCritical
                              ? 'font-medium text-status-error'
                              : 'text-muted-foreground',
                          )}
                        >
                          <span>{`${String(rounded)}%`}</span>
                          {isCritical ? (
                            <TriangleAlert
                              className="h-3.5 w-3.5 shrink-0 text-status-error"
                              aria-hidden="true"
                            />
                          ) : null}
                        </span>
                      </div>
                      <div className="h-1.5 w-full overflow-hidden rounded-full bg-secondary">
                        <div
                          style={{ width: `${String(clamped)}%` }}
                          className={joinClassNames(
                            'h-full rounded-full transition-[width] duration-200',
                            isCritical ? 'bg-status-error' : 'bg-primary/70',
                          )}
                        />
                      </div>
                      {win.reset_note.trim().length > 0 ? (
                        <p className="text-[11px] text-muted-foreground">
                          {win.reset_note}
                        </p>
                      ) : null}
                    </div>
                  );
                })}
              </div>
            )}
          </div>

          {/* If it runs out fallback selector */}
          <div data-testid="agent-fallback-section" className="space-y-2.5">
            <p className="text-xs font-medium text-foreground">If it runs out</p>

            {values.fallbackModels.length === 0 ? (
              <p className="text-xs text-muted-foreground">
                Nothing is chosen. When its model cannot be used, the agent stops
                and goes on when it is back.
              </p>
            ) : (
              <div className="flex flex-wrap gap-1.5">
                {values.fallbackModels.map((fallbackModel, idx) => (
                  <span
                    key={fallbackModel}
                    data-testid={`agent-fallback-selected-${String(idx)}`}
                    className="inline-flex items-center gap-1.5 rounded-sm bg-secondary px-2 py-1 text-xs text-secondary-foreground"
                  >
                    <span>{fallbackModel}</span>
                    <button
                      type="button"
                      aria-label={`Remove fallback ${fallbackModel}`}
                      onClick={(): void => {
                        handleRemoveFallbackModel(fallbackModel);
                      }}
                      className="rounded-full text-muted-foreground transition-colors hover:text-foreground"
                    >
                      <X className="h-3 w-3" aria-hidden="true" />
                    </button>
                  </span>
                ))}
              </div>
            )}

            <div className="flex flex-wrap items-center gap-1.5">
              {fallbackSuggestions.map((candidate) => (
                <button
                  key={candidate.id}
                  type="button"
                  disabled={submitting}
                  onClick={(): void => {
                    handleAddFallbackModel(candidate.id);
                  }}
                  className="inline-flex cursor-pointer items-center gap-1 rounded-sm px-2 py-1 text-xs text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground"
                >
                  <Plus className="h-3 w-3 shrink-0" aria-hidden="true" />
                  <span>{candidate.label}</span>
                </button>
              ))}

              <button
                type="button"
                disabled={submitting}
                data-testid="agent-fallback-add-btn"
                onClick={(): void => {
                  setIsAddingFallback((prev) => !prev);
                }}
                className="inline-flex cursor-pointer items-center gap-1 rounded-sm px-2 py-1 text-xs font-medium text-primary transition-colors hover:bg-primary/10"
              >
                <Plus className="h-3 w-3 shrink-0" aria-hidden="true" />
                <span>Add a model</span>
              </button>
            </div>

            {isAddingFallback ? (
              <div className="flex items-center gap-2">
                <input
                  type="text"
                  data-testid="agent-fallback-custom-input"
                  aria-label="Custom fallback model"
                  value={customFallbackInput}
                  onChange={(event): void => {
                    setCustomFallbackInput(event.currentTarget.value);
                  }}
                  placeholder="Enter fallback model id"
                  className="h-8 min-w-0 flex-1 rounded-md border border-input bg-field px-2.5 font-mono text-xs text-foreground placeholder:text-muted-foreground transition-colors hover:border-border-strong focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25"
                />
                <Button
                  type="button"
                  variant="secondary"
                  size="sm"
                  testId="agent-fallback-custom-submit"
                  disabled={customFallbackInput.trim().length === 0}
                  onClick={(): void => {
                    handleAddFallbackModel(customFallbackInput);
                    setCustomFallbackInput('');
                    setIsAddingFallback(false);
                  }}
                >
                  Add
                </Button>
              </div>
            ) : null}

            <label
              htmlFor="agent-fallback-when-judging"
              className="flex cursor-pointer items-center gap-2 pt-1 text-xs text-foreground"
            >
              <input
                id="agent-fallback-when-judging"
                type="checkbox"
                disabled={submitting}
                checked={values.fallbackWhenJudging}
                onChange={(event): void => {
                  const checked = event.currentTarget.checked;
                  setValues((prev) => ({
                    ...prev,
                    fallbackWhenJudging: checked,
                  }));
                }}
                className="h-3.5 w-3.5 accent-primary"
              />
              <span className="underline decoration-dotted underline-offset-4">
                Also when it judges
              </span>
              <span className="text-muted-foreground">
                Otherwise it waits for its own model whenever it gives a verdict
              </span>
            </label>
          </div>

          {/* CLI Harness Class & Personalized Commands Panel */}
          {activeProvider !== null && resolvedHarnessClass !== null ? (
            <div
              data-testid="agent-personalized-commands"
              className="space-y-3"
            >
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex min-w-0 flex-wrap items-center gap-2">
                  <Terminal
                    className="h-3.5 w-3.5 shrink-0 text-muted-foreground"
                    aria-hidden="true"
                  />
                  <span className="font-mono text-xs font-medium text-foreground">
                    {`${resolvedHarnessClass} (${resolvedBinaryName ?? ''})`}
                  </span>
                  <span
                    className={joinClassNames(
                      'inline-flex items-center rounded-sm px-1.5 py-0.5 text-[11px] font-medium leading-4',
                      backingKind === 'CliHarnessClass'
                        ? 'bg-status-running/14 text-status-running'
                        : 'bg-secondary text-secondary-foreground',
                    )}
                  >
                    {backingKind === 'CliHarnessClass'
                      ? 'Direct CLI Harness Class'
                      : `Config File -> ${resolvedHarnessClass}`}
                  </span>
                  {backingKind !== 'CliHarnessClass' ? (
                    <span className="font-mono text-[11px] text-muted-foreground">
                      {resolvedConfigPath}
                    </span>
                  ) : null}
                </div>

                <div className="flex flex-wrap items-center gap-1.5">
                  <Button
                    type="button"
                    variant="ghost"
                    size="sm"
                    testId="agent-toggle-command-preview"
                    onClick={(): void => {
                      if (!isCommandPreviewOpen) {
                        setCommandPreviewState((prev) =>
                          prev.error !== null
                            ? { preview: prev.preview, error: null }
                            : prev,
                        );
                      }
                      setIsCommandPreviewOpen((prev) => !prev);
                    }}
                  >
                    <Terminal
                      className="h-3.5 w-3.5 shrink-0"
                      aria-hidden="true"
                    />
                    <span>
                      {isCommandPreviewOpen
                        ? 'Hide Command Preview'
                        : 'View Command Preview'}
                    </span>
                  </Button>
                  {backingKind !== 'CliHarnessClass' ? (
                    <Button
                      type="button"
                      variant="ghost"
                      size="sm"
                      testId="agent-toggle-config-json"
                      onClick={(): void => {
                        setIsConfigJsonOpen((prev) => !prev);
                      }}
                    >
                      <Code2 className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
                      <span>
                        {isConfigJsonOpen ? 'Hide Config JSON' : 'View Config JSON'}
                      </span>
                    </Button>
                  ) : null}
                </div>
              </div>

              {isCommandPreviewOpen ? (
                <pre
                  data-testid="agent-invocation-preview"
                  className={joinClassNames(
                    'min-h-10 max-h-40 overflow-auto whitespace-pre-wrap break-words rounded-md bg-muted p-3 font-mono text-[11px] leading-relaxed',
                    effectiveCommandPreview.status === 'ready'
                      ? 'text-foreground'
                      : effectiveCommandPreview.status === 'error'
                        ? 'text-status-error'
                        : 'text-muted-foreground',
                  )}
                >
                  {effectiveCommandPreview.status === 'ready' ? (
                    <span data-testid="agent-invocation-preview-command">
                      {formatInvocationPreview(effectiveCommandPreview.preview)}
                    </span>
                  ) : effectiveCommandPreview.status === 'loading' ? (
                    <span data-testid="agent-invocation-preview-loading">
                      Loading command preview...
                    </span>
                  ) : effectiveCommandPreview.status === 'error' ? (
                    <span data-testid="agent-invocation-preview-error">
                      {effectiveCommandPreview.message}
                    </span>
                  ) : (
                    <span data-testid="agent-invocation-preview-offline">
                      Command preview unavailable while the daemon is offline.
                    </span>
                  )}
                </pre>
              ) : null}

              {isConfigJsonOpen && previewConfigJson.length > 0 ? (
                <pre
                  data-testid="agent-config-json-preview"
                  className="max-h-64 overflow-auto rounded-md bg-muted p-3 font-mono text-[11px] leading-relaxed text-foreground"
                >
                  {previewConfigJson}
                </pre>
              ) : null}

              <div className="space-y-1.5">
                <p className="text-xs font-medium text-muted-foreground">
                  Personalized commands
                </p>
                <div className="space-y-1.5">
                  {personalizedCommands.map((cmd) => {
                    const runnable = isRunnableHarnessCommand(cmd);
                    const isRunningThis = runningHarnessCmd === cmd.command;
                    return (
                      <div
                        key={cmd.command}
                        data-testid={
                          runnable ? undefined : `harness-cmd-info-${cmd.command}`
                        }
                        className="flex flex-wrap items-center justify-between gap-2 rounded-md bg-muted/50 px-2.5 py-1.5 text-xs"
                      >
                        <div className="min-w-0 flex-1">
                          <div className="flex flex-wrap items-center gap-2">
                            <span className="font-mono text-foreground">
                              {cmd.command}
                            </span>
                            <span className="font-medium text-foreground">
                              {cmd.label}
                            </span>
                            {!runnable ? (
                              <span className="text-[11px] text-muted-foreground">
                                Interactive session only
                              </span>
                            ) : null}
                          </div>
                          <p className="text-[11px] text-muted-foreground">
                            {cmd.description}
                          </p>
                        </div>
                        {runnable ? (
                          <Button
                            type="button"
                            variant="secondary"
                            size="sm"
                            testId={`harness-cmd-${cmd.command}`}
                            disabled={
                              runningHarnessCmd !== null ||
                              onExecuteHarnessCommand === undefined
                            }
                            onClick={(): void => {
                              void handleRunPersonalizedCommand(cmd.command);
                            }}
                          >
                            {isRunningThis ? 'Running...' : 'Run'}
                          </Button>
                        ) : null}
                      </div>
                    );
                  })}
                </div>
              </div>

              {harnessCommandError !== null ? (
                <div
                  data-testid="harness-command-output"
                  className="rounded-md bg-status-error/10 p-2.5 font-mono text-[11px] text-status-error"
                >
                  {harnessCommandError}
                </div>
              ) : harnessCommandOutput !== null ? (
                <div
                  data-testid="harness-command-output"
                  className="space-y-1.5 rounded-md bg-muted p-2.5"
                >
                  <div className="flex flex-wrap items-center justify-between gap-2 text-[11px]">
                    <span className="font-mono text-foreground">
                      {harnessCommandOutput.invoked}
                    </span>
                    <div className="flex flex-wrap items-center gap-2 tabular-nums text-muted-foreground">
                      {harnessCommandOutput.exit_code !== undefined &&
                      harnessCommandOutput.exit_code !== null ? (
                        <span
                          className={
                            harnessCommandOutput.exit_code === 0
                              ? 'text-muted-foreground'
                              : 'text-status-error'
                          }
                        >
                          {`exit ${String(harnessCommandOutput.exit_code)}`}
                        </span>
                      ) : !harnessCommandOutput.timed_out ? (
                        <span className="text-status-error">
                          ended by signal
                        </span>
                      ) : null}
                      {harnessCommandOutput.timed_out ? (
                        <span className="text-status-warning">timed out</span>
                      ) : null}
                    </div>
                  </div>
                  <pre className="whitespace-pre-wrap font-mono text-[11px] leading-relaxed text-foreground">
                    {harnessCommandOutput.raw.length > 0
                      ? harnessCommandOutput.raw
                      : '(no output)'}
                  </pre>
                </div>
              ) : null}
            </div>
          ) : null}
        </section>
      ) : (
        <section className="space-y-4">
          <h2 className="text-sm font-semibold tracking-tight text-foreground">Custom Source Runtime</h2>

          <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
            <div className="flex flex-col gap-1">
              <label
                htmlFor="agent-custom-source-path"
                className="text-xs font-medium text-foreground"
              >
                Source File Path
              </label>
              <input
                id="agent-custom-source-path"
                name="runtime.source_path"
                type="text"
                disabled={submitting}
                value={values.customSourcePath}
                placeholder="agents/custom_worker.py"
                aria-invalid={sourcePathError !== undefined}
                onChange={(event): void => {
                  const nextPath = event.currentTarget.value;
                  setValues((prev) => ({
                    ...prev,
                    customSourcePath: nextPath,
                  }));
                  clearLocalErrors(['runtime.source_path']);
                }}
                className={joinClassNames(
                  inputBaseClass,
                  'font-mono text-xs',
                  sourcePathError !== undefined
                    ? 'border-status-error/70 focus:border-status-error focus:ring-status-error/25'
                    : 'border-input hover:border-border-strong',
                )}
              />
              <FieldErrorText
                id="agent-custom-source-path-error"
                message={sourcePathError}
              />
            </div>

            <NativeSelect
              id="agent-custom-framework"
              name="runtime.recognized_framework"
              label="Recognized Framework"
              disabled={submitting}
              value={values.customRecognizedFramework}
              options={CUSTOM_FRAMEWORK_OPTIONS}
              onChange={(nextFramework): void => {
                setValues((prev) => ({
                  ...prev,
                  customRecognizedFramework: nextFramework,
                }));
              }}
            />
          </div>

          <label
            htmlFor="agent-custom-enabled"
            className="flex cursor-pointer items-center gap-2 text-xs text-foreground"
          >
            <input
              id="agent-custom-enabled"
              type="checkbox"
              disabled={submitting}
              checked={values.customEnabled}
              onChange={(event): void => {
                const checked = event.currentTarget.checked;
                setValues((prev) => ({ ...prev, customEnabled: checked }));
              }}
              className="h-3.5 w-3.5 accent-primary"
            />
            <span>I have read this code, enable</span>
          </label>
        </section>
      )}

      {/* Prompts Section */}
      <section className="space-y-4">
        <h2 className="text-sm font-semibold tracking-tight text-foreground">Prompts</h2>

        {promptsAreEmpty ? (
          <div
            data-testid="agent-empty-prompts-notice"
            className="text-[13px] text-muted-foreground"
          >
            Empty prompts keep this CLI&apos;s native built-in behavior without
            overriding its system prompt.
          </div>
        ) : null}

        <PromptTextarea
          id="agent-system-prompt"
          name="runtime.system_prompt"
          label="System prompt"
          rows={4}
          showMetrics
          disabled={submitting}
          value={values.systemPrompt}
          placeholder="System instructions for this agent..."
          error={getFieldError('runtime.system_prompt')}
          onChange={(nextValue): void => {
            setValues((prev) => ({ ...prev, systemPrompt: nextValue }));
            clearLocalErrors(['runtime.system_prompt']);
          }}
        />

        <PromptTextarea
          id="agent-main-prompt"
          name="runtime.main_prompt"
          label="Main prompt"
          rows={5}
          showMetrics
          disabled={submitting}
          value={values.mainPrompt}
          variables={AGENT_PROMPT_VARIABLES}
          placeholder="Task prompt template (supports {{brief}}, {{workspace_path}})..."
          hint="The template of every run. Click a variable chip to insert it at the cursor."
          error={getFieldError('runtime.main_prompt')}
          onChange={(nextValue): void => {
            setValues((prev) => ({ ...prev, mainPrompt: nextValue }));
            clearLocalErrors(['runtime.main_prompt']);
          }}
        />
      </section>

      {/* Skills and tools Section */}
      <section className="space-y-4">
        <h2 className="text-sm font-semibold tracking-tight text-foreground">Skills and tools</h2>

        <div className="space-y-1.5">
          <p className="text-xs font-medium text-foreground">Skills</p>
          {librarySkills.length > 0 ? (
            <div className="flex flex-wrap gap-1.5">
              {librarySkills.map((skill) => {
                const selected = values.tools.library_item_ids.includes(
                  skill.id,
                );
                return (
                  <button
                    key={skill.id}
                    type="button"
                    disabled={submitting}
                    onClick={(): void => {
                      setValues((prev) => ({
                        ...prev,
                        tools: {
                          ...prev.tools,
                          library_item_ids: selected
                            ? prev.tools.library_item_ids.filter(
                                (id) => id !== skill.id,
                              )
                            : [...prev.tools.library_item_ids, skill.id],
                        },
                      }));
                    }}
                    className={joinClassNames(
                      'cursor-pointer rounded-sm px-2 py-1 text-xs transition-colors',
                      selected
                        ? 'bg-primary/14 text-foreground'
                        : 'bg-secondary text-muted-foreground hover:bg-accent hover:text-foreground',
                    )}
                  >
                    {skill.name}
                  </button>
                );
              })}
            </div>
          ) : (
            <p className="text-xs text-muted-foreground">
              No skills in the library yet.
            </p>
          )}
        </div>

        <fieldset className="space-y-2.5">
          <legend className="text-xs font-medium text-foreground">
            Permissions
          </legend>
          <div className="flex flex-col gap-2">
            {(
              [
                {
                  key: 'read',
                  label: 'Read',
                  description: 'Read and search files',
                  id: 'agent-tool-read',
                },
                {
                  key: 'edit',
                  label: 'Edit',
                  description: 'Create and change files',
                  id: 'agent-tool-edit',
                },
                {
                  key: 'shell',
                  label: 'Shell',
                  description: 'Run commands',
                  id: 'agent-tool-shell',
                },
                {
                  key: 'web',
                  label: 'Web',
                  description: 'Search and fetch from the web',
                  id: 'agent-tool-web',
                },
              ] as const
            ).map((item) => {
              const checked = values.tools[item.key];
              return (
                <label
                  key={item.key}
                  htmlFor={item.id}
                  className="flex cursor-pointer items-center gap-2.5 text-xs text-foreground"
                >
                  <input
                    id={item.id}
                    type="checkbox"
                    disabled={submitting}
                    checked={checked}
                    onChange={(event): void => {
                      handleToolToggle(item.key, event.currentTarget.checked);
                    }}
                    className="h-3.5 w-3.5 accent-primary"
                  />
                  <span className="font-medium text-foreground">
                    {item.label}
                  </span>
                  <span className="text-muted-foreground">
                    {item.description}
                  </span>
                </label>
              );
            })}
          </div>

          {values.tools.shell ? (
            <div
              role="note"
              data-testid="agent-shell-warning"
              className="mt-2 flex items-start gap-2.5 rounded-md bg-status-warning/10 px-3 py-2.5 text-xs leading-relaxed text-status-warning"
            >
              <TriangleAlert
                className="mt-0.5 h-4 w-4 shrink-0 text-status-warning"
                aria-hidden="true"
              />
              <span>
                With Shell this agent can run any command you can, with your
                permissions. It is not in a sandbox on any CLI: commands can
                read, change or delete files anywhere on this machine, also in
                folders linked as read only.
              </span>
            </div>
          ) : null}
        </fieldset>

        {/* Project Brain */}
        <div className="space-y-1.5">
          <p className="text-xs font-medium text-foreground">Project Brain</p>
          <label
            htmlFor="agent-brain-write"
            className="flex cursor-pointer items-center gap-2.5 text-xs"
          >
            <input
              id="agent-brain-write"
              type="checkbox"
              disabled={submitting}
              checked={values.brainWrite}
              onChange={(event): void => {
                const checked = event.currentTarget.checked;
                setValues((prev) => ({ ...prev, brainWrite: checked }));
              }}
              className="h-3.5 w-3.5 accent-primary"
            />
            <span className="font-medium text-foreground underline decoration-dotted underline-offset-4">
              May write to the Brain
            </span>
            <span className="text-muted-foreground">
              A flow, a project or a session can say otherwise
            </span>
          </label>
        </div>

        {/* MCP servers */}
        <div className="space-y-1.5">
          <p className="text-xs font-medium text-foreground">MCP servers</p>
          {mcpServers.length > 0 ? (
            <div className="flex flex-wrap gap-1.5">
              {mcpServers.map((server) => (
                <Badge key={server.id} tone="neutral">
                  {server.name}
                </Badge>
              ))}
            </div>
          ) : (
            <p className="text-xs text-muted-foreground">
              No MCP servers registered yet.
            </p>
          )}
        </div>
      </section>

      {/* Output Section */}
      <section className="space-y-3">
        <h2 className="text-sm font-semibold tracking-tight text-foreground">Output</h2>

        <NativeSelect
          id="agent-output-kind"
          name="output_contract.kind"
          label="Output type"
          disabled={submitting}
          value={values.outputKind}
          options={outputKindOptions}
          hint={getOutputKindDescription(values.outputKind)}
          onChange={(raw): void => {
            setValues((prev) => ({
              ...prev,
              outputKind: parseOutputKind(raw),
            }));
            clearLocalErrors([
              'output_contract.expected_files',
              'output_contract.check_command',
              'output_contract.accepted_mimes',
            ]);
          }}
        />

        {values.outputKind === 'Text' ? (
          <div className="flex flex-col gap-1">
            <label
              htmlFor="agent-expected-files"
              className="text-xs font-medium text-foreground"
            >
              Expected Files (optional)
            </label>
            <textarea
              id="agent-expected-files"
              name="output_contract.expected_files"
              rows={2}
              disabled={submitting}
              value={values.expectedFilesText}
              placeholder="docs/product-spec.md, notes/summary.md"
              aria-invalid={expectedFilesError !== undefined}
              {...(expectedFilesError !== undefined
                ? { 'aria-describedby': 'agent-expected-files-error' }
                : {})}
              onChange={(event): void => {
                const nextText = event.currentTarget.value;
                setValues((prev) => ({
                  ...prev,
                  expectedFilesText: nextText,
                }));
                clearLocalErrors(['output_contract.expected_files']);
              }}
              className={joinClassNames(
                'w-full resize-y rounded-md border bg-field px-2.5 py-2 font-mono text-xs text-foreground placeholder:text-muted-foreground transition-colors focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25 disabled:cursor-not-allowed disabled:opacity-50',
                expectedFilesError !== undefined
                  ? 'border-status-error/70 focus:border-status-error focus:ring-status-error/25'
                  : 'border-input hover:border-border-strong',
              )}
            />
            <p className="text-[11px] leading-4 text-muted-foreground">
              Comma or newline-separated safe relative paths (no{' '}
              <code className="font-mono text-foreground">..</code> or absolute
              paths).
            </p>
            <FieldErrorText
              id="agent-expected-files-error"
              message={expectedFilesError}
            />
          </div>
        ) : null}

        {values.outputKind === 'Code' ? (
          <div className="flex flex-col gap-1">
            <label
              htmlFor="agent-check-command"
              className="text-xs font-medium text-foreground"
            >
              Check Command (optional)
            </label>
            <input
              id="agent-check-command"
              name="output_contract.check_command"
              type="text"
              disabled={submitting}
              value={values.checkCommand}
              placeholder="e.g. pnpm test && cargo test"
              aria-invalid={checkCommandError !== undefined}
              {...(checkCommandError !== undefined
                ? { 'aria-describedby': 'agent-check-command-error' }
                : {})}
              onChange={(event): void => {
                const nextCommand = event.currentTarget.value;
                setValues((prev) => ({
                  ...prev,
                  checkCommand: nextCommand,
                }));
                clearLocalErrors(['output_contract.check_command']);
              }}
              className={joinClassNames(
                inputBaseClass,
                'font-mono text-xs',
                checkCommandError !== undefined
                  ? 'border-status-error/70 focus:border-status-error focus:ring-status-error/25'
                  : 'border-input hover:border-border-strong',
              )}
            />
            <FieldErrorText
              id="agent-check-command-error"
              message={checkCommandError}
            />
          </div>
        ) : null}

        {values.outputKind === 'Asset' ? (
          <div className="flex flex-col gap-1">
            <label
              htmlFor="agent-accepted-mimes"
              className="text-xs font-medium text-foreground"
            >
              Accepted MIME Types (optional)
            </label>
            <input
              id="agent-accepted-mimes"
              name="output_contract.accepted_mimes"
              type="text"
              disabled={submitting}
              value={values.acceptedMimesText}
              placeholder="image/png, model/gltf-binary, video/mp4"
              aria-invalid={acceptedMimesError !== undefined}
              {...(acceptedMimesError !== undefined
                ? { 'aria-describedby': 'agent-accepted-mimes-error' }
                : {})}
              onChange={(event): void => {
                const nextMimes = event.currentTarget.value;
                setValues((prev) => ({
                  ...prev,
                  acceptedMimesText: nextMimes,
                }));
                clearLocalErrors(['output_contract.accepted_mimes']);
              }}
              className={joinClassNames(
                inputBaseClass,
                'font-mono text-xs',
                acceptedMimesError !== undefined
                  ? 'border-status-error/70 focus:border-status-error focus:ring-status-error/25'
                  : 'border-input hover:border-border-strong',
              )}
            />
            <p className="text-[11px] leading-4 text-muted-foreground">
              Comma-separated MIME types accepted from this agent.
            </p>
            <FieldErrorText
              id="agent-accepted-mimes-error"
              message={acceptedMimesError}
            />
          </div>
        ) : null}

        {values.outputKind === 'Cards' ? (
          <div
            role="note"
            data-testid="cards-output-notice"
            className="rounded-md bg-primary/10 px-3 py-2 text-xs text-foreground"
          >
            Structured Kanban Cards — this output contract materializes typed
            board cards in the Session Board view.
          </div>
        ) : null}
      </section>

      {/* Limits & Loop guard Section */}
      <fieldset className="space-y-4">
        <legend className="mb-4 text-sm font-semibold tracking-tight text-foreground">Limits</legend>

        <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
          <div className="flex flex-col gap-1">
            <label
              htmlFor="agent-timeout-secs"
              className="text-xs font-medium text-foreground"
            >
              Timeout (seconds)
            </label>
            <input
              id="agent-timeout-secs"
              name="budgets.timeout_secs"
              type="number"
              min={1}
              step={1}
              required
              disabled={submitting}
              value={values.timeoutSecsText}
              aria-invalid={timeoutError !== undefined}
              {...(timeoutError !== undefined
                ? { 'aria-describedby': 'agent-timeout-secs-error' }
                : {})}
              onChange={(event): void => {
                const nextTimeout = event.currentTarget.value;
                setValues((prev) => ({
                  ...prev,
                  timeoutSecsText: nextTimeout,
                }));
                clearLocalErrors(['budgets.timeout_secs']);
              }}
              className={joinClassNames(
                inputBaseClass,
                'tabular-nums',
                timeoutError !== undefined
                  ? 'border-status-error/70 focus:border-status-error focus:ring-status-error/25'
                  : 'border-input hover:border-border-strong',
              )}
            />
            <FieldErrorText
              id="agent-timeout-secs-error"
              message={timeoutError}
            />
          </div>

          <div className="flex flex-col gap-1">
            <label
              htmlFor="agent-max-turns"
              className="text-xs font-medium text-foreground"
            >
              Max agent turns
            </label>
            <input
              id="agent-max-turns"
              name="budgets.max_turns"
              type="number"
              min={1}
              step={1}
              disabled={submitting}
              value={values.maxTurnsText}
              placeholder="Unlimited"
              aria-invalid={maxTurnsError !== undefined}
              {...(maxTurnsError !== undefined
                ? { 'aria-describedby': 'agent-max-turns-error' }
                : {})}
              onChange={(event): void => {
                const nextMaxTurns = event.currentTarget.value;
                setValues((prev) => ({
                  ...prev,
                  maxTurnsText: nextMaxTurns,
                }));
                clearLocalErrors(['budgets.max_turns']);
              }}
              className={joinClassNames(
                inputBaseClass,
                'tabular-nums',
                maxTurnsError !== undefined
                  ? 'border-status-error/70 focus:border-status-error focus:ring-status-error/25'
                  : 'border-input hover:border-border-strong',
              )}
            />
            <FieldErrorText
              id="agent-max-turns-error"
              message={maxTurnsError}
            />
          </div>

          <div className="flex flex-col gap-1">
            <label
              htmlFor="agent-max-consults"
              className="text-xs font-medium text-foreground"
            >
              Max consults per run
            </label>
            <input
              id="agent-max-consults"
              name="budgets.max_consults"
              type="number"
              min={0}
              step={1}
              disabled={submitting}
              value={values.maxConsultsText}
              placeholder="Unlimited"
              aria-invalid={maxConsultsError !== undefined}
              {...(maxConsultsError !== undefined
                ? { 'aria-describedby': 'agent-max-consults-error' }
                : {})}
              onChange={(event): void => {
                const nextMaxConsults = event.currentTarget.value;
                setValues((prev) => ({
                  ...prev,
                  maxConsultsText: nextMaxConsults,
                }));
                clearLocalErrors(['budgets.max_consults']);
              }}
              className={joinClassNames(
                inputBaseClass,
                'tabular-nums',
                maxConsultsError !== undefined
                  ? 'border-status-error/70 focus:border-status-error focus:ring-status-error/25'
                  : 'border-input hover:border-border-strong',
              )}
            />
            <FieldErrorText
              id="agent-max-consults-error"
              message={maxConsultsError}
            />
          </div>
        </div>

        {/* Loop guard */}
        <div className="space-y-1.5 pt-1">
          <p className="text-xs font-medium text-foreground">Loop guard</p>
          <label
            htmlFor="agent-stop-on-repeat"
            className="flex cursor-pointer items-start gap-2.5 text-xs"
          >
            <input
              id="agent-stop-on-repeat"
              data-testid="agent-stop-on-repeat"
              type="checkbox"
              disabled={submitting}
              checked={values.stopOnRepeat}
              onChange={(event): void => {
                const checked = event.currentTarget.checked;
                setValues((prev) => ({ ...prev, stopOnRepeat: checked }));
              }}
              className="mt-0.5 h-3.5 w-3.5 accent-primary"
            />
            <span className="leading-relaxed">
              <span className="font-medium text-foreground underline decoration-dotted underline-offset-4">
                Stop it when it repeats itself
              </span>{' '}
              <span className="text-muted-foreground">
                The same calls with the same results, and nothing written,
                answered or delivered between
              </span>
            </span>
          </label>
        </div>
      </fieldset>

      {/* Form Footer Actions (in drawer layout; page layout puts Save/Cancel in Top Action Bar) */}
      {!isPageLayout ? (
        <div className="flex items-center justify-end gap-2 border-t border-border pt-4">
          <Button
            type="button"
            variant="secondary"
            disabled={submitting}
            onClick={onCancel}
            testId="agent-form-cancel"
          >
            Cancel
          </Button>
          <Button
            type="submit"
            variant="primary"
            disabled={submitting}
            testId="agent-form-submit"
          >
            {submitting
              ? 'Saving...'
              : isEditing
                ? 'Save Changes'
                : 'Create Agent'}
          </Button>
        </div>
      ) : null}
    </form>
  );
}
