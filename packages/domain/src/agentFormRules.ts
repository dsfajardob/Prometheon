import type {
  AgentId,
  AgentProfile,
  ApiErrorEnvelope,
  CatalogModel,
  CreateAgentProfileRequest,
  DetectedProvider,
  EffortId,
  FieldValidationError,
  HarnessId,
  OutputContract,
  OutputKind,
  ProjectId,
  ToolPermissions,
  UpdateAgentProfileRequest,
  Value,
} from '@prometheon/contracts';

export const PROMPT_TEMPLATE_VARIABLES: readonly string[] = [
  '{{brief}}',
  '{{requirement}}',
  '{{project.name}}',
  '{{project.root_path}}',
  '{{iteration}}',
  '{{max_iterations}}',
];

export const CORE_INSTRUCTION_WARN_CHARS: number = 8000;

export const DEFAULT_AGENT_TIMEOUT_SECS: number = 300;

const DEFAULT_INSTRUCTION_HEADINGS: ReadonlySet<string> = new Set([
  '## global rules',
  '## architecture guidelines',
  '## working with the folders',
]);

const WINDOWS_DRIVE_PREFIX_RE = /^[A-Za-z]:/;

export interface AgentDraft {
  projectId: ProjectId | null;
  name: string;
  role: string;
  provider: HarnessId;
  model: string;
  effort: EffortId | null;
  systemPrompt: string;
  mainPrompt: string;
  tools: ToolPermissions;
  outputKind: OutputKind;
  expectedFilesText: string;
  checkCommand: string;
  acceptedMimesText: string;
  timeoutSecs: number;
  maxTurns: number | null;
  maxConsults: number | null;
  avatarCasHash?: string | null | undefined;
  jsonSchema?: Value | null | undefined;
}

export function isEffectivelyEmptyInstruction(md: string): boolean {
  const lines = md.split(/\r?\n/);
  for (const line of lines) {
    const trimmed = line.trim();
    if (trimmed.length === 0) {
      continue;
    }
    if (DEFAULT_INSTRUCTION_HEADINGS.has(trimmed.toLowerCase())) {
      continue;
    }
    return false;
  }
  return true;
}

export function estimateTokenCount(text: string): number {
  return Math.floor(text.length / 4);
}

export function isSafeRelativePath(raw: string): boolean {
  if (raw.includes('\0')) {
    return false;
  }
  const trimmed = raw.trim();
  if (trimmed.length === 0) {
    return false;
  }
  if (trimmed.startsWith('/') || trimmed.startsWith('\\')) {
    return false;
  }
  if (WINDOWS_DRIVE_PREFIX_RE.test(trimmed)) {
    return false;
  }

  const segments = trimmed.split(/[/\\]/);
  let hasContentSegment = false;
  for (const segment of segments) {
    if (segment === '..') {
      return false;
    }
    if (segment.length > 0 && segment !== '.') {
      hasContentSegment = true;
    }
  }
  return hasContentSegment;
}

export function getModelsForProvider(
  providers: readonly DetectedProvider[],
  providerId: HarnessId,
): readonly CatalogModel[] {
  const provider = providers.find((item) => item.id === providerId);
  return provider !== undefined ? provider.catalog_models : [];
}

export function getSupportedEfforts(
  providers: readonly DetectedProvider[],
  providerId: HarnessId,
  modelId: string,
): readonly EffortId[] | null {
  const trimmedModel = modelId.trim();
  if (trimmedModel.length === 0) {
    return null;
  }
  const models = getModelsForProvider(providers, providerId);
  const catalogModel = models.find((item) => item.id === trimmedModel);
  if (catalogModel === undefined) {
    return null;
  }
  return catalogModel.supported_efforts;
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

function parseDelimitedList(raw: string): string[] {
  return raw
    .split(/[\r\n,]+/)
    .map((entry) => entry.trim())
    .filter((entry) => entry.length > 0);
}

export function createEmptyAgentDraft(
  providers: readonly DetectedProvider[],
  projectId: ProjectId | null = null,
): AgentDraft {
  const firstInstalled = providers.find((item) => item.installed);
  const firstModel = firstInstalled?.catalog_models[0];
  const defaultEffort = firstModel?.supported_efforts[0] ?? null;

  return {
    projectId,
    name: '',
    role: '',
    provider: firstInstalled !== undefined ? firstInstalled.id : '',
    model: firstModel !== undefined ? firstModel.id : '',
    effort: defaultEffort,
    systemPrompt: '',
    mainPrompt: '',
    tools: createDefaultTools(),
    outputKind: 'Text',
    expectedFilesText: '',
    checkCommand: '',
    acceptedMimesText: '',
    timeoutSecs: DEFAULT_AGENT_TIMEOUT_SECS,
    maxTurns: null,
    maxConsults: null,
  };
}

export function agentProfileToDraft(profile: AgentProfile): AgentDraft {
  let provider: HarnessId = '';
  let model = '';
  let effort: EffortId | null = null;
  let systemPrompt = '';
  let mainPrompt = '';
  let tools: ToolPermissions = createDefaultTools();

  const runtime = profile.runtime;
  switch (runtime.runtime_kind) {
    case 'cli_harness':
      provider = runtime.provider;
      model = runtime.model;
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
    case 'custom_program':
      break;
    default: {
      const unreachable: never = runtime;
      throw new Error(`Unsupported runtime kind: ${String(unreachable)}`);
    }
  }

  let outputKind: OutputKind = 'Text';
  let expectedFilesText = '';
  let checkCommand = '';
  let acceptedMimesText = '';
  let jsonSchema: Value | null | undefined;

  const contract = profile.output_contract;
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

  const draft: AgentDraft = {
    projectId: profile.project_id ?? null,
    name: profile.name,
    role: profile.role,
    provider,
    model,
    effort,
    systemPrompt,
    mainPrompt,
    tools,
    outputKind,
    expectedFilesText,
    checkCommand,
    acceptedMimesText,
    timeoutSecs: profile.budgets.timeout_secs,
    maxTurns: profile.budgets.max_turns ?? null,
    maxConsults: profile.budgets.max_consults ?? null,
  };

  if (
    profile.avatar_cas_hash !== undefined &&
    profile.avatar_cas_hash !== null
  ) {
    draft.avatarCasHash = profile.avatar_cas_hash;
  }
  if (jsonSchema !== undefined && jsonSchema !== null) {
    draft.jsonSchema = jsonSchema;
  }

  return draft;
}

function buildOutputContract(draft: AgentDraft): OutputContract {
  switch (draft.outputKind) {
    case 'Any':
      return { kind: 'any' };
    case 'Text':
      return {
        kind: 'text',
        expected_files: parseDelimitedList(draft.expectedFilesText),
      };
    case 'Code': {
      const trimmedCommand = draft.checkCommand.trim();
      return {
        kind: 'code',
        check_command: trimmedCommand.length > 0 ? trimmedCommand : null,
      };
    }
    case 'Data':
      return {
        kind: 'data',
        json_schema: draft.jsonSchema ?? null,
      };
    case 'Verdict':
      return {
        kind: 'verdict',
      };
    case 'Asset':
      return {
        kind: 'asset',
        accepted_mimes: parseDelimitedList(draft.acceptedMimesText),
      };
    case 'Cards':
      return {
        kind: 'cards',
        placeholder_note: 'Structured Kanban board cards output',
      };
    default: {
      const unreachable: never = draft.outputKind;
      return unreachable;
    }
  }
}

function buildSharedAgentPayload(draft: AgentDraft): UpdateAgentProfileRequest {
  if (draft.provider === '') {
    throw new Error(
      'A CLI provider must be selected before submitting an agent profile.',
    );
  }

  return {
    name: draft.name.trim(),
    role: draft.role.trim(),
    avatar_cas_hash: draft.avatarCasHash ?? null,
    runtime: {
      runtime_kind: 'cli_harness',
      provider: draft.provider,
      model: draft.model.trim(),
      effort: draft.effort,
      system_prompt: draft.systemPrompt,
      main_prompt: draft.mainPrompt,
      tools: {
        read: draft.tools.read,
        edit: draft.tools.edit,
        shell: draft.tools.shell,
        web: draft.tools.web,
        library_item_ids: [...draft.tools.library_item_ids],
      },
    },
    output_contract: buildOutputContract(draft),
    budgets: {
      timeout_secs: Math.trunc(draft.timeoutSecs),
      max_turns: draft.maxTurns !== null ? Math.trunc(draft.maxTurns) : null,
      max_consults:
        draft.maxConsults !== null ? Math.trunc(draft.maxConsults) : null,
    },
  };
}

export function draftToCreateRequest(
  draft: AgentDraft,
): CreateAgentProfileRequest {
  return {
    project_id: draft.projectId,
    ...buildSharedAgentPayload(draft),
  };
}

export function draftToUpdateRequest(
  draft: AgentDraft,
): UpdateAgentProfileRequest {
  return buildSharedAgentPayload(draft);
}

export function validateAgentDraft(
  draft: AgentDraft,
  providers: readonly DetectedProvider[],
  existingAgents: readonly AgentProfile[],
  editingAgentId?: AgentId,
): Record<string, string> {
  const errors: Record<string, string> = {};

  const trimmedName = draft.name.trim();
  if (trimmedName.length === 0) {
    errors['name'] = 'Agent name is required.';
  } else {
    const targetLower = trimmedName.toLowerCase();
    const duplicate = existingAgents.find((existing) => {
      if (editingAgentId !== undefined && existing.id === editingAgentId) {
        return false;
      }
      const existingScope = existing.project_id ?? null;
      if (existingScope !== draft.projectId) {
        return false;
      }
      return existing.name.trim().toLowerCase() === targetLower;
    });
    if (duplicate !== undefined) {
      errors['name'] =
        `An agent named "${trimmedName}" already exists in this scope.`;
    }
  }

  if (draft.role.trim().length === 0) {
    errors['role'] = 'Agent role is required.';
  }

  if (draft.provider === '') {
    errors['runtime.provider'] = 'Select an installed CLI provider.';
  } else {
    const detected = providers.find((item) => item.id === draft.provider);
    if (detected === undefined || !detected.installed) {
      errors['runtime.provider'] =
        'Selected CLI provider is not installed on this machine.';
    }
  }

  const trimmedModel = draft.model.trim();
  if (trimmedModel.length === 0) {
    errors['runtime.model'] = 'Model name is required.';
  } else if (draft.provider !== '') {
    const supportedEfforts = getSupportedEfforts(
      providers,
      draft.provider,
      trimmedModel,
    );
    if (supportedEfforts !== null) {
      if (supportedEfforts.length === 0) {
        if (draft.effort !== null) {
          errors['runtime.effort'] =
            `Model "${trimmedModel}" does not support effort levels.`;
        }
      } else if (draft.effort !== null) {
        const requestedEffort = draft.effort;
        if (
          !supportedEfforts.some(
            (item) =>
              item === requestedEffort ||
              item.toLowerCase() === requestedEffort.toLowerCase(),
          )
        ) {
          errors['runtime.effort'] =
            `Model "${trimmedModel}" does not support effort "${requestedEffort}". Supported: ${supportedEfforts.join(', ')}.`;
        }
      }
    }
  }

  if (draft.outputKind === 'Text') {
    const files = parseDelimitedList(draft.expectedFilesText);
    const invalidPath = files.find((entry) => !isSafeRelativePath(entry));
    if (invalidPath !== undefined) {
      errors['output_contract.expected_files'] =
        `Invalid relative file path "${invalidPath}". Paths must be relative and cannot traverse parent directories.`;
    }
  }

  if (
    !Number.isFinite(draft.timeoutSecs) ||
    !Number.isInteger(draft.timeoutSecs) ||
    draft.timeoutSecs <= 0
  ) {
    errors['budgets.timeout_secs'] =
      'Timeout must be a positive whole number of seconds.';
  }

  if (
    draft.maxTurns !== null &&
    (!Number.isFinite(draft.maxTurns) ||
      !Number.isInteger(draft.maxTurns) ||
      draft.maxTurns <= 0)
  ) {
    errors['budgets.max_turns'] = 'Max turns must be a positive whole number.';
  }

  if (
    draft.maxConsults !== null &&
    (!Number.isFinite(draft.maxConsults) ||
      !Number.isInteger(draft.maxConsults) ||
      draft.maxConsults < 0)
  ) {
    errors['budgets.max_consults'] =
      'Max consults must be zero or a positive whole number.';
  }

  return errors;
}

export function mapApiErrorsToFields(
  error: ApiErrorEnvelope | readonly FieldValidationError[],
): Record<string, string> {
  const fields: readonly FieldValidationError[] =
    'fields' in error ? error.fields : error;
  const mapped: Record<string, string> = {};
  for (const item of fields) {
    if (item.field.length > 0 && mapped[item.field] === undefined) {
      mapped[item.field] = item.message;
    }
  }
  return mapped;
}
