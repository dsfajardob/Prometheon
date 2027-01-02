import {
  buildAgentOutputContract,
  validateAgentFields,
  validateDataFields,
  validateEnvNames,
} from '@prometheon/contracts';
import type {
  AgentId,
  AgentProfile,
  ApiErrorEnvelope,
  AssetWorkerConfig,
  ContextMode,
  CreateAgentProfileRequest,
  DataFieldDef,
  EffortId,
  FieldValidationError,
  HarnessId,
  HarnessModelDef,
  HarnessOverview,
  OutputKind,
  ProjectId,
  ToolPermissions,
  UpdateAgentProfileRequest,
  Value,
} from '@prometheon/contracts';

export { ALL_DATA_FIELD_TYPES, RESERVED_DATA_FIELD_NAMES, validateDataFields, validateEnvNames } from '@prometheon/contracts';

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
  contextMode?: ContextMode | null | undefined;
  envNames?: readonly string[] | undefined;
  dataFields?: readonly DataFieldDef[] | undefined;
  /** The agent's asset settings, carried unchanged unless the form changes them. */
  assetWorker?: AssetWorkerConfig | undefined;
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

export function getModelsForProvider(
  harnesses: readonly HarnessOverview[],
  providerId: HarnessId,
): readonly HarnessModelDef[] {
  const harness = harnesses.find(
    (item) => item.descriptor.harness_id === providerId,
  );
  return harness !== undefined ? harness.descriptor.models : [];
}

export function getSupportedEfforts(
  harnesses: readonly HarnessOverview[],
  providerId: HarnessId,
  modelId: string,
): readonly EffortId[] | null {
  const trimmedModel = modelId.trim();
  if (trimmedModel.length === 0) {
    return null;
  }
  const models = getModelsForProvider(harnesses, providerId);
  const catalogModel = models.find((item) => item.id === trimmedModel);
  if (catalogModel === undefined) {
    return null;
  }
  return catalogModel.efforts;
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

export function createEmptyAgentDraft(
  harnesses: readonly HarnessOverview[],
  projectId: ProjectId | null = null,
): AgentDraft {
  const firstInstalled = harnesses.find((item) => item.detection.installed);
  const firstModel = firstInstalled?.descriptor.models[0];
  const defaultEffort = firstModel?.efforts[0] ?? null;

  return {
    projectId,
    name: '',
    role: '',
    provider:
      firstInstalled !== undefined ? firstInstalled.descriptor.harness_id : '',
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
  let assetWorker: AssetWorkerConfig | undefined;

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
      if (runtime.asset_worker != null) assetWorker = { ...runtime.asset_worker, ways: [...runtime.asset_worker.ways] };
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
  let dataFields: DataFieldDef[] | undefined;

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
      if (contract.fields !== undefined && contract.fields !== null) {
        dataFields = contract.fields.map((item) => ({ ...item }));
      }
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
  if (dataFields !== undefined) draft.dataFields = dataFields;
  if (assetWorker !== undefined) draft.assetWorker = assetWorker;
  if (profile.ui_meta?.context_mode != null) draft.contextMode = profile.ui_meta.context_mode;
  if (profile.ui_meta?.env_names != null) draft.envNames = [...profile.ui_meta.env_names];

  return draft;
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
      ...(draft.assetWorker !== undefined
        ? { asset_worker: { ...draft.assetWorker, ways: [...draft.assetWorker.ways] } }
        : {}),
    },
    output_contract:
      draft.outputKind === 'Data' && draft.dataFields !== undefined
        ? { kind: 'data', json_schema: draft.jsonSchema ?? null, fields: draft.dataFields.map((item) => ({ ...item })) }
        : buildAgentOutputContract(draft),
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
  harnesses: readonly HarnessOverview[],
  existingAgents: readonly AgentProfile[],
  editingAgentId?: AgentId,
): Record<string, string> {
  const matched =
    draft.provider !== ''
      ? harnesses.find((item) => item.descriptor.harness_id === draft.provider)
      : undefined;
  const trimmedModel = draft.model.trim();
  return {
    ...validateAgentFields({
      projectId: draft.projectId,
      name: draft.name,
      role: draft.role,
      agentKind: 'cli_harness',
      provider: draft.provider,
      providerInstalled: matched !== undefined && matched.detection.installed,
      model: trimmedModel,
      effort: draft.effort,
      supportedEfforts:
        draft.provider !== '' && trimmedModel.length > 0
          ? getSupportedEfforts(harnesses, draft.provider, trimmedModel)
          : null,
      outputKind: draft.outputKind,
      expectedFilesText: draft.expectedFilesText,
      timeoutSecs: draft.timeoutSecs,
      maxTurns: draft.maxTurns,
      maxConsults: draft.maxConsults,
      existingAgents,
      editingAgentId,
    }),
    ...(draft.envNames !== undefined ? validateEnvNames(draft.envNames) : {}),
    ...(draft.outputKind === 'Data' && draft.dataFields !== undefined ? validateDataFields(draft.dataFields) : {}),
  };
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

/** Unique non-empty human-readable messages from API validation fields, in daemon order. */
export function collectFieldErrorMessages(
  fields: readonly FieldValidationError[],
): string[] {
  const seen = new Set<string>();
  const messages: string[] = [];
  for (const item of fields) {
    const msg = item.message.trim();
    if (msg.length > 0 && !seen.has(msg)) {
      seen.add(msg);
      messages.push(msg);
    }
  }
  return messages;
}

/** Appends any fieldless (`field === ''`) validation messages to `detail` so none are dropped. */
export function formatApiDetailWithUnkeyedFields(
  detail: string,
  fields: readonly FieldValidationError[],
): string {
  const unkeyed = collectFieldErrorMessages(
    fields.filter((item) => item.field.trim().length === 0),
  );
  const trimmedDetail = detail.trim();
  if (unkeyed.length === 0) return trimmedDetail;
  const extras = unkeyed.filter((msg) => msg !== trimmedDetail);
  if (trimmedDetail.length === 0) return extras.join(' ');
  return extras.length > 0 ? `${trimmedDetail}: ${extras.join(' ')}` : trimmedDetail;
}
