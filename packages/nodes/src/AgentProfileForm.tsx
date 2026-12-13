import { useState } from 'react';
import type { ChangeEvent, FormEvent, ReactElement } from 'react';
import {
  ALL_EFFORT_LEVELS,
  ALL_OUTPUT_KINDS,
} from '@prometheon/contracts';
import type {
  AgentId,
  AgentProfile,
  CliProviderId,
  CreateAgentProfileRequest,
  DetectedProvider,
  EffortLevel,
  OutputContract,
  OutputKind,
  ProjectId,
  ToolPermissions,
  UpdateAgentProfileRequest,
  Value,
} from '@prometheon/contracts';
import {
  Badge,
  Button,
  ErrorBanner,
  FieldErrorText,
  NativeSelect,
  PromptTextarea,
} from '@prometheon/ui';
import type { NativeSelectOption } from '@prometheon/ui';
import { ShieldCheck } from 'lucide-react';
import {
  getAllProviderEntries,
  getCatalogModelsForProvider,
  getSupportedEffortsForModel,
  isSafeRelativePath,
  parseDelimitedList,
} from './agentHelpers';
import { joinClassNames } from './classNames';

export const AGENT_PROMPT_VARIABLES: readonly string[] = [
  '{{brief}}',
  '{{requirement}}',
  '{{project.name}}',
  '{{project.root_path}}',
  '{{iteration}}',
  '{{max_iterations}}',
];

const CUSTOM_MODEL_SENTINEL = '__custom__';
const DEFAULT_TIMEOUT_SECS = 300;
const STRICT_NON_NEG_INT_RE = /^\d+$/;

const KNOWN_INLINE_ERROR_FIELDS: ReadonlySet<string> = new Set([
  'name',
  'role',
  'runtime.provider',
  'runtime.model',
  'runtime.effort',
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

export interface AgentFormValues {
  readonly scope: AgentScopeChoice;
  readonly name: string;
  readonly role: string;
  readonly provider: CliProviderId | '';
  readonly isCustomModel: boolean;
  readonly catalogModelId: string;
  readonly customModel: string;
  readonly effort: EffortLevel | null;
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
  readonly providers: readonly DetectedProvider[];
  readonly existingAgents: readonly AgentProfile[];
  readonly serverErrors?: Readonly<Record<string, string>> | undefined;
  readonly submitting?: boolean | undefined;
  readonly onSubmit: (
    payload: CreateAgentProfileRequest | UpdateAgentProfileRequest,
  ) => void | Promise<void>;
  readonly onCancel: () => void;
  readonly className?: string | undefined;
}

function parseCliProviderId(raw: string): CliProviderId | '' {
  switch (raw) {
    case 'ClaudeCode':
    case 'Codex':
    case 'Antigravity':
    case 'Pi':
    case 'Hermes':
    case 'OpenCode':
      return raw;
    default:
      return '';
  }
}

function parseEffortLevel(raw: string): EffortLevel | null {
  switch (raw) {
    case 'Low':
    case 'Medium':
    case 'High':
    case 'Max':
      return raw;
    default:
      return null;
  }
}

function parseOutputKind(raw: string): OutputKind {
  switch (raw) {
    case 'Text':
    case 'Code':
    case 'Data':
    case 'Verdict':
    case 'Asset':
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
    case 'Text':
      return 'Produces markdown or text documents (e.g. specs, reports, summaries).';
    case 'Code':
      return 'Edits project source code in-place and can optionally verify with a check command.';
    case 'Data':
      return 'Produces structured JSON data for downstream planning or routing steps.';
    case 'Verdict':
      return 'Emits an Approve / Reject review verdict for loop quality gates.';
    case 'Asset':
      return 'Produces binary or media deliverables (images, 3D models, videos, audio).';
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

function createInitialFormValues(
  initialAgent: AgentProfile | null | undefined,
  projectId: ProjectId | null | undefined,
  providers: readonly DetectedProvider[],
): AgentFormValues {
  const allProviders = getAllProviderEntries(providers);
  const firstInstalled = allProviders.find((entry) => entry.installed);
  const hasProjectContext =
    projectId !== undefined &&
    projectId !== null &&
    projectId.trim().length > 0;

  if (initialAgent === undefined || initialAgent === null) {
    const initialProvider: CliProviderId | '' =
      firstInstalled !== undefined ? firstInstalled.id : '';
    const firstModel =
      initialProvider !== ''
        ? getCatalogModelsForProvider(providers, initialProvider)[0]
        : undefined;

    return {
      scope: hasProjectContext ? 'project' : 'global',
      name: '',
      role: '',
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

  let provider: CliProviderId | '' =
    firstInstalled !== undefined ? firstInstalled.id : '';
  let isCustomModel = false;
  let catalogModelId = '';
  let customModel = '';
  let effort: EffortLevel | null = null;
  let systemPrompt = '';
  let mainPrompt = '';
  let tools: ToolPermissions = createDefaultTools();

  const runtime = initialAgent.runtime;
  switch (runtime.runtime_kind) {
    case 'cli_harness': {
      provider = runtime.provider;
      const models = getCatalogModelsForProvider(providers, runtime.provider);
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
      const firstModel =
        provider !== ''
          ? getCatalogModelsForProvider(providers, provider)[0]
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
    default: {
      const unreachable: never = contract;
      throw new Error(`Unsupported output contract: ${String(unreachable)}`);
    }
  }

  const initialScope: AgentScopeChoice =
    initialAgent.project_id !== undefined && initialAgent.project_id !== null
      ? 'project'
      : 'global';

  return {
    scope: initialScope,
    name: initialAgent.name,
    role: initialAgent.role,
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
  providers: readonly DetectedProvider[],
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

  if (values.provider === '') {
    errors['runtime.provider'] = 'Select an installed CLI provider.';
  } else {
    const detected = providers.find((item) => item.id === values.provider);
    if (detected === undefined || !detected.installed) {
      errors['runtime.provider'] =
        'Selected CLI provider is not installed on this machine.';
    }
  }

  const trimmedModel = getEffectiveModel(values).trim();
  if (trimmedModel.length === 0) {
    errors['runtime.model'] = 'Model name is required.';
  } else if (values.provider !== '') {
    const supportedEfforts = getSupportedEffortsForModel(
      providers,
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
        !supportedEfforts.includes(values.effort)
      ) {
        errors['runtime.effort'] =
          `Model "${trimmedModel}" does not support effort "${values.effort}". Supported: ${supportedEfforts.join(', ')}.`;
      }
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
    default:
      return values.outputKind satisfies never;
  }
}

function buildSubmissionPayload(
  values: AgentFormValues,
  isEditing: boolean,
  effectiveProjectId: ProjectId | null,
  effectiveEffort: EffortLevel | null,
): CreateAgentProfileRequest | UpdateAgentProfileRequest {
  if (values.provider === '') {
    throw new Error('CLI provider must be selected before submitting.');
  }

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

  const shared: UpdateAgentProfileRequest = {
    name: values.name.trim(),
    role: values.role.trim(),
    avatar_cas_hash: values.avatarCasHash,
    runtime: {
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
    },
    output_contract: buildOutputContract(values),
    budgets: {
      timeout_secs: parsedTimeout,
      max_turns: parsedMaxTurns,
      max_consults: parsedMaxConsults,
    },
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
    providers,
    existingAgents,
    serverErrors,
    submitting = false,
    onSubmit,
    onCancel,
    className,
  } = props;

  const isEditing = initialAgent !== undefined && initialAgent !== null;
  const hasProjectContext =
    projectId !== undefined &&
    projectId !== null &&
    projectId.trim().length > 0;
  const trackedKey = isEditing
    ? `edit:${initialAgent.id}:${String(initialAgent.updated_at_utc_ms)}`
    : `create:${projectId ?? '__global__'}`;

  const [lastTrackedKey, setLastTrackedKey] = useState<string>(trackedKey);
  const [hadProvidersOnInit, setHadProvidersOnInit] = useState<boolean>(
    providers.length > 0,
  );
  const [values, setValues] = useState<AgentFormValues>(() =>
    createInitialFormValues(initialAgent, projectId, providers),
  );
  const [localErrors, setLocalErrors] = useState<Record<string, string>>({});

  if (lastTrackedKey !== trackedKey) {
    setLastTrackedKey(trackedKey);
    setHadProvidersOnInit(providers.length > 0);
    setValues(createInitialFormValues(initialAgent, projectId, providers));
    setLocalErrors({});
  } else if (!hadProvidersOnInit && providers.length > 0) {
    setHadProvidersOnInit(true);
    if (isEditing && values.provider !== '' && values.isCustomModel) {
      const loadedModels = getCatalogModelsForProvider(
        providers,
        values.provider,
      );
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

  // If providers finish loading after mount on a fresh create form with no provider selected yet,
  // auto-select the first installed provider and its first catalog model.
  const allProviders = getAllProviderEntries(providers);
  const firstInstalledProvider = allProviders.find((item) => item.installed);
  if (
    !isEditing &&
    values.provider === '' &&
    firstInstalledProvider !== undefined
  ) {
    const firstModel = firstInstalledProvider.catalog_models[0];
    setValues((prev) => ({
      ...prev,
      provider: firstInstalledProvider.id,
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

  const providerOptions: readonly NativeSelectOption[] = allProviders.map(
    (provider) => ({
      value: provider.id,
      label: provider.installed
        ? provider.version !== undefined &&
          provider.version !== null &&
          provider.version.trim().length > 0
          ? `${provider.display_name} (${provider.version.trim()})`
          : provider.display_name
        : `${provider.display_name} (Not installed)`,
      disabled: !provider.installed,
    }),
  );

  const catalogModels =
    values.provider !== ''
      ? getCatalogModelsForProvider(providers, values.provider)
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
      ? getSupportedEffortsForModel(providers, values.provider, effectiveModel)
      : null;

  const effortNotSupportedByCatalog =
    catalogSupportedEfforts !== null && catalogSupportedEfforts.length === 0;

  const effortOptions: readonly NativeSelectOption[] =
    effortNotSupportedByCatalog
      ? [{ value: '', label: 'None' }]
      : catalogSupportedEfforts !== null
        ? [
            { value: '', label: 'Default' },
            ...catalogSupportedEfforts.map((level) => ({
              value: level,
              label: level,
            })),
          ]
        : [
            { value: '', label: 'Default' },
            ...ALL_EFFORT_LEVELS.map((level) => ({
              value: level,
              label: level,
            })),
          ];

  const resolvedEffortValue: EffortLevel | null = effortNotSupportedByCatalog
    ? null
    : catalogSupportedEfforts !== null &&
        values.effort !== null &&
        !catalogSupportedEfforts.includes(values.effort)
      ? null
      : values.effort;

  const effortHint = effortNotSupportedByCatalog
    ? 'Not supported by this model'
    : catalogSupportedEfforts !== null
      ? `Supported levels: ${catalogSupportedEfforts.join(', ')}.`
      : 'Custom model — supports Default, Low, Medium, High, or Max.';

  const outputKindOptions: readonly NativeSelectOption[] = ALL_OUTPUT_KINDS.map(
    (kind) => ({
      value: kind,
      label: kind,
    }),
  );

  function handleProviderChange(raw: string): void {
    const nextProvider = parseCliProviderId(raw);
    const nextModels =
      nextProvider !== ''
        ? getCatalogModelsForProvider(providers, nextProvider)
        : [];
    const firstModel = nextModels[0];

    setValues((prev) => {
      let nextEffort = prev.effort;
      if (firstModel !== undefined) {
        if (
          firstModel.supported_efforts.length === 0 ||
          (nextEffort !== null &&
            !firstModel.supported_efforts.includes(nextEffort))
        ) {
          nextEffort = null;
        }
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
          ? getSupportedEffortsForModel(providers, prev.provider, raw)
          : null;
      let nextEffort = prev.effort;
      if (supported !== null) {
        if (
          supported.length === 0 ||
          (nextEffort !== null && !supported.includes(nextEffort))
        ) {
          nextEffort = null;
        }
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
          ? getSupportedEffortsForModel(providers, prev.provider, nextCustom)
          : null;
      let nextEffort = prev.effort;
      if (supported !== null) {
        if (
          supported.length === 0 ||
          (nextEffort !== null && !supported.includes(nextEffort))
        ) {
          nextEffort = null;
        }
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
      effort: parseEffortLevel(raw),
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
      providers,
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
  const expectedFilesError = getFieldError('output_contract.expected_files');
  const checkCommandError = getFieldError('output_contract.check_command');
  const acceptedMimesError = getFieldError('output_contract.accepted_mimes');
  const timeoutError = getFieldError('budgets.timeout_secs');
  const maxTurnsError = getFieldError('budgets.max_turns');
  const maxConsultsError = getFieldError('budgets.max_consults');

  const inputBaseClass =
    'h-9 w-full rounded-md border bg-slate-900 px-3 text-sm text-slate-100 placeholder:text-slate-500 transition-colors focus:border-cyan-400 focus:outline-none focus:ring-2 focus:ring-cyan-400/25 disabled:cursor-not-allowed disabled:border-slate-800 disabled:bg-slate-950/70 disabled:text-slate-500';

  return (
    <form
      noValidate
      onSubmit={handleFormSubmit}
      data-testid="agent-profile-form"
      className={joinClassNames('flex flex-col gap-5 text-slate-100', className)}
    >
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
          <legend className="text-xs font-medium text-slate-200">
            Agent Scope
          </legend>
          <div
            role="radiogroup"
            aria-label="Agent scope"
            className="grid grid-cols-2 gap-2"
          >
            <label
              className={joinClassNames(
                'flex cursor-pointer items-center gap-2 rounded-lg border px-3 py-2 text-xs font-medium transition-colors',
                values.scope === 'global'
                  ? 'border-cyan-500/60 bg-cyan-500/10 text-cyan-200'
                  : 'border-slate-800 bg-slate-900/90 text-slate-300 hover:border-slate-700',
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
                className="accent-cyan-400"
              />
              <span>Global Library</span>
            </label>

            <label
              className={joinClassNames(
                'flex cursor-pointer items-center gap-2 rounded-lg border px-3 py-2 text-xs font-medium transition-colors',
                values.scope === 'project'
                  ? 'border-cyan-500/60 bg-cyan-500/10 text-cyan-200'
                  : 'border-slate-800 bg-slate-900/90 text-slate-300 hover:border-slate-700',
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
                className="accent-cyan-400"
              />
              <span>This Project</span>
            </label>
          </div>
        </fieldset>
      ) : (
        <div className="flex items-center justify-between rounded-lg border border-slate-800 bg-slate-950/60 px-3 py-2">
          <span className="text-xs text-slate-400">Scope</span>
          <Badge tone={effectiveProjectId !== null ? 'info' : 'neutral'}>
            {effectiveProjectId !== null ? 'This Project' : 'Global Library'}
          </Badge>
        </div>
      )}

      {/* Identity Section */}
      <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
        <div className="flex flex-col gap-1">
          <label
            htmlFor="agent-name"
            className="flex items-center gap-1 text-xs font-medium text-slate-200"
          >
            <span>Name</span>
            <span aria-hidden="true" className="text-rose-400">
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
            placeholder="e.g. Backend Dev"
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
                ? 'border-rose-500/70 focus:border-rose-400 focus:ring-rose-400/25'
                : 'border-slate-700 hover:border-slate-600',
            )}
          />
          <p id="agent-name-hint" className="text-[11px] leading-4 text-slate-400">
            Unique handle for <code className="font-mono text-slate-300">ask_agent</code>{' '}
            consultation (case-insensitive).
          </p>
          <FieldErrorText id="agent-name-error" message={nameError} />
        </div>

        <div className="flex flex-col gap-1">
          <label
            htmlFor="agent-role"
            className="flex items-center gap-1 text-xs font-medium text-slate-200"
          >
            <span>Role</span>
            <span aria-hidden="true" className="text-rose-400">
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
            placeholder="e.g. Rust Systems Engineer"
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
                ? 'border-rose-500/70 focus:border-rose-400 focus:ring-rose-400/25'
                : 'border-slate-700 hover:border-slate-600',
            )}
          />
          <p className="text-[11px] leading-4 text-slate-400">
            Short role badge displayed on Agent Cards and flow slots.
          </p>
          <FieldErrorText id="agent-role-error" message={roleError} />
        </div>
      </div>

      {/* CLI Runtime Section (Zero Credentials; CustomProgram hidden in SPEC-002) */}
      <div className="space-y-4 rounded-xl border border-slate-800 bg-slate-950/50 p-3.5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <h3 className="text-xs font-semibold uppercase tracking-wider text-slate-300">
            CLI Harness Runtime
          </h3>
          <span className="inline-flex items-center gap-1 text-[11px] text-emerald-300/90">
            <ShieldCheck className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
            <span>Zero credentials stored</span>
          </span>
        </div>

        <NativeSelect
          id="agent-provider"
          name="runtime.provider"
          label="CLI Provider"
          required
          disabled={submitting}
          value={values.provider}
          placeholder="Select an installed CLI provider"
          options={providerOptions}
          hint="Inherits active host CLI login — no API keys stored."
          error={providerError}
          onChange={handleProviderChange}
        />

        <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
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
                  className="text-xs font-medium text-slate-200"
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
                  placeholder="e.g. claude-experimental-v2"
                  aria-invalid={modelError !== undefined}
                  {...(modelError !== undefined
                    ? { 'aria-describedby': 'agent-custom-model-error' }
                    : {})}
                  onChange={handleCustomModelChange}
                  className={joinClassNames(
                    inputBaseClass,
                    'font-mono text-xs',
                    modelError !== undefined
                      ? 'border-rose-500/70 focus:border-rose-400 focus:ring-rose-400/25'
                      : 'border-slate-700 hover:border-slate-600',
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
      </div>

      {/* Prompts Section */}
      <div className="space-y-4">
        <PromptTextarea
          id="agent-system-prompt"
          name="runtime.system_prompt"
          label="System Prompt"
          rows={4}
          showMetrics
          disabled={submitting}
          value={values.systemPrompt}
          placeholder="Define persona, architecture principles, and coding standards..."
          error={getFieldError('runtime.system_prompt')}
          onChange={(nextValue): void => {
            setValues((prev) => ({ ...prev, systemPrompt: nextValue }));
            clearLocalErrors(['runtime.system_prompt']);
          }}
        />

        <PromptTextarea
          id="agent-main-prompt"
          name="runtime.main_prompt"
          label="Main Prompt"
          rows={5}
          showMetrics
          disabled={submitting}
          value={values.mainPrompt}
          variables={AGENT_PROMPT_VARIABLES}
          placeholder="Execute the task described in {{brief}} inside {{project.root_path}}..."
          hint="Click a template variable chip to insert it at the cursor."
          error={getFieldError('runtime.main_prompt')}
          onChange={(nextValue): void => {
            setValues((prev) => ({ ...prev, mainPrompt: nextValue }));
            clearLocalErrors(['runtime.main_prompt']);
          }}
        />
      </div>

      {/* Tool Permissions */}
      <fieldset className="space-y-2 rounded-xl border border-slate-800 bg-slate-950/50 p-3.5">
        <legend className="px-1 text-xs font-semibold uppercase tracking-wider text-slate-300">
          Tool Permissions
        </legend>
        <div className="grid grid-cols-2 gap-2 sm:grid-cols-4">
          {(
            [
              { key: 'read', label: 'Read', id: 'agent-tool-read' },
              { key: 'edit', label: 'Edit', id: 'agent-tool-edit' },
              { key: 'shell', label: 'Shell', id: 'agent-tool-shell' },
              { key: 'web', label: 'Web', id: 'agent-tool-web' },
            ] as const
          ).map((item) => {
            const checked = values.tools[item.key];
            return (
              <label
                key={item.key}
                htmlFor={item.id}
                className={joinClassNames(
                  'flex cursor-pointer items-center gap-2 rounded-lg border px-3 py-2 text-xs font-medium transition-colors',
                  checked
                    ? 'border-cyan-500/50 bg-cyan-500/10 text-cyan-200'
                    : 'border-slate-800 bg-slate-900/90 text-slate-300 hover:border-slate-700',
                )}
              >
                <input
                  id={item.id}
                  type="checkbox"
                  disabled={submitting}
                  checked={checked}
                  onChange={(event): void => {
                    handleToolToggle(item.key, event.currentTarget.checked);
                  }}
                  className="accent-cyan-400"
                />
                <span>{item.label}</span>
              </label>
            );
          })}
        </div>
      </fieldset>

      {/* Output Contract */}
      <div className="space-y-3 rounded-xl border border-slate-800 bg-slate-950/50 p-3.5">
        <NativeSelect
          id="agent-output-kind"
          name="output_contract.kind"
          label="Output Contract"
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
              className="text-xs font-medium text-slate-200"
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
                'w-full resize-y rounded-md border bg-slate-900 px-3 py-2 font-mono text-xs text-slate-100 placeholder:text-slate-500 transition-colors focus:border-cyan-400 focus:outline-none focus:ring-2 focus:ring-cyan-400/25 disabled:cursor-not-allowed disabled:opacity-50',
                expectedFilesError !== undefined
                  ? 'border-rose-500/70 focus:border-rose-400 focus:ring-rose-400/25'
                  : 'border-slate-700 hover:border-slate-600',
              )}
            />
            <p className="text-[11px] leading-4 text-slate-400">
              Comma or newline-separated safe relative paths (no{' '}
              <code className="font-mono text-slate-300">..</code> or absolute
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
              className="text-xs font-medium text-slate-200"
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
                  ? 'border-rose-500/70 focus:border-rose-400 focus:ring-rose-400/25'
                  : 'border-slate-700 hover:border-slate-600',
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
              className="text-xs font-medium text-slate-200"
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
                  ? 'border-rose-500/70 focus:border-rose-400 focus:ring-rose-400/25'
                  : 'border-slate-700 hover:border-slate-600',
              )}
            />
            <p className="text-[11px] leading-4 text-slate-400">
              Comma-separated MIME types accepted from this agent.
            </p>
            <FieldErrorText
              id="agent-accepted-mimes-error"
              message={acceptedMimesError}
            />
          </div>
        ) : null}
      </div>

      {/* Invocation Budgets */}
      <fieldset className="space-y-3 rounded-xl border border-slate-800 bg-slate-950/50 p-3.5">
        <legend className="px-1 text-xs font-semibold uppercase tracking-wider text-slate-300">
          Invocation Budgets
        </legend>

        <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
          <div className="flex flex-col gap-1">
            <label
              htmlFor="agent-timeout-secs"
              className="text-xs font-medium text-slate-200"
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
                'font-mono tabular-nums',
                timeoutError !== undefined
                  ? 'border-rose-500/70 focus:border-rose-400 focus:ring-rose-400/25'
                  : 'border-slate-700 hover:border-slate-600',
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
              className="text-xs font-medium text-slate-200"
            >
              Max Turns (optional)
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
                'font-mono tabular-nums',
                maxTurnsError !== undefined
                  ? 'border-rose-500/70 focus:border-rose-400 focus:ring-rose-400/25'
                  : 'border-slate-700 hover:border-slate-600',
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
              className="text-xs font-medium text-slate-200"
            >
              Max Consults (optional)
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
                'font-mono tabular-nums',
                maxConsultsError !== undefined
                  ? 'border-rose-500/70 focus:border-rose-400 focus:ring-rose-400/25'
                  : 'border-slate-700 hover:border-slate-600',
              )}
            />
            <FieldErrorText
              id="agent-max-consults-error"
              message={maxConsultsError}
            />
          </div>
        </div>
      </fieldset>

      {/* Form Footer Actions */}
      <div className="flex items-center justify-end gap-2 border-t border-slate-800 pt-4">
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
    </form>
  );
}
