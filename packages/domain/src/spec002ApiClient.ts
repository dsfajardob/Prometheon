import { FLOW_TEMPLATE_SINGLE_AGENT } from '@prometheon/contracts';
import type {
  AgentId,
  AgentProfile,
  AgentRuntimeConfig,
  ApiErrorEnvelope,
  BaseFlowKind,
  CatalogModel,
  CliProviderId,
  CopySpecToProjectRequest,
  CopySpecToProjectResponse,
  CreateAgentProfileRequest,
  CreateProjectRequest,
  CreateProjectSpecRequest,
  DetectedProvider,
  EffortLevel,
  FieldValidationError,
  FlowRoleSlot,
  FlowTemplate,
  FlowTemplateId,
  FolderAccessMode,
  InvocationBudgets,
  LinkedFolder,
  OutputContract,
  OutputKind,
  Project,
  ProjectFlowBinding,
  ProjectFlowView,
  ProjectId,
  ProjectSpecDetail,
  ProjectSpecStatus,
  ProjectSpecSummary,
  ProjectSpecVersion,
  RunSingleAgentFlowRequest,
  RunStatus,
  SlotReadiness,
  SpecId,
  StartRunResponse,
  ToolPermissions,
  UpdateAgentProfileRequest,
  UpdateFlowBindingRequest,
  UpdateProjectRequest,
  UpdateProjectSpecRequest,
  Value,
} from '@prometheon/contracts';

export class Spec002ApiError extends Error {
  readonly status: number;
  readonly detail: string;
  readonly fields: readonly FieldValidationError[];

  constructor(
    status: number,
    detail: string,
    fields: readonly FieldValidationError[] = [],
  ) {
    super(detail);
    this.name = 'Spec002ApiError';
    this.status = status;
    this.detail = detail;
    this.fields = fields;
  }
}

export interface Spec002ApiClient {
  getProviders(refresh?: boolean): Promise<DetectedProvider[]>;
  listProjects(): Promise<Project[]>;
  createProject(req: CreateProjectRequest): Promise<Project>;
  getProject(id: ProjectId): Promise<Project>;
  updateProject(id: ProjectId, req: UpdateProjectRequest): Promise<Project>;
  deleteProject(id: ProjectId): Promise<void>;
  listProjectSpecs(
    projectId: ProjectId,
    includeArchived?: boolean,
  ): Promise<ProjectSpecSummary[]>;
  createProjectSpec(
    projectId: ProjectId,
    req: CreateProjectSpecRequest,
  ): Promise<ProjectSpecDetail>;
  getSpec(specId: SpecId): Promise<ProjectSpecDetail>;
  updateSpec(
    specId: SpecId,
    req: UpdateProjectSpecRequest,
  ): Promise<ProjectSpecDetail>;
  copySpecToProject(
    specId: SpecId,
    req?: CopySpecToProjectRequest,
  ): Promise<CopySpecToProjectResponse>;
  listFlowTemplates(): Promise<FlowTemplate[]>;
  listProjectFlows(projectId: ProjectId): Promise<ProjectFlowView[]>;
  updateProjectFlowBinding(
    projectId: ProjectId,
    flowId: FlowTemplateId,
    req: UpdateFlowBindingRequest,
  ): Promise<ProjectFlowView>;
  runSingleAgentFlow(
    projectId: ProjectId,
    req: RunSingleAgentFlowRequest,
  ): Promise<StartRunResponse>;
  listAgents(projectId?: ProjectId): Promise<AgentProfile[]>;
  createAgent(req: CreateAgentProfileRequest): Promise<AgentProfile>;
  getAgent(id: AgentId): Promise<AgentProfile>;
  updateAgent(
    id: AgentId,
    req: UpdateAgentProfileRequest,
  ): Promise<AgentProfile>;
  deleteAgent(id: AgentId): Promise<void>;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function expectRecord(value: unknown, field: string): Record<string, unknown> {
  if (!isRecord(value)) {
    throw new Error(`Expected object for ${field}`);
  }
  return value;
}

function expectArray(value: unknown, field: string): unknown[] {
  if (!Array.isArray(value)) {
    throw new Error(`Expected array for ${field}`);
  }
  return value;
}

function expectString(value: unknown, field: string): string {
  if (typeof value !== 'string') {
    throw new Error(`Expected string for ${field}`);
  }
  return value;
}

function expectNumber(value: unknown, field: string): number {
  if (typeof value !== 'number' || !Number.isFinite(value)) {
    throw new Error(`Expected finite number for ${field}`);
  }
  return value;
}

function expectBoolean(value: unknown, field: string): boolean {
  if (typeof value !== 'boolean') {
    throw new Error(`Expected boolean for ${field}`);
  }
  return value;
}

function expectNullableString(value: unknown, field: string): string | null {
  if (value === undefined || value === null) {
    return null;
  }
  return expectString(value, field);
}

function expectNullableNumber(value: unknown, field: string): number | null {
  if (value === undefined || value === null) {
    return null;
  }
  return expectNumber(value, field);
}

function expectStringArray(value: unknown, field: string): string[] {
  return expectArray(value, field).map((item, idx) =>
    expectString(item, `${field}[${String(idx)}]`),
  );
}

function parseJsonValue(value: unknown, field: string): Value {
  if (
    value === null ||
    typeof value === 'boolean' ||
    typeof value === 'string'
  ) {
    return value;
  }
  if (typeof value === 'number') {
    if (!Number.isFinite(value)) {
      throw new Error(`Expected finite number for ${field}`);
    }
    return value;
  }
  if (Array.isArray(value)) {
    return value.map((item, idx) =>
      parseJsonValue(item, `${field}[${String(idx)}]`),
    );
  }
  if (isRecord(value)) {
    const out: Record<string, Value> = {};
    for (const [key, entry] of Object.entries(value)) {
      if (entry !== undefined) {
        out[key] = parseJsonValue(entry, `${field}.${key}`);
      }
    }
    return out;
  }
  throw new Error(`Expected JSON value for ${field}`);
}

function parseCliProviderId(value: unknown, field: string): CliProviderId {
  switch (value) {
    case 'ClaudeCode':
    case 'Codex':
    case 'Antigravity':
    case 'Pi':
    case 'Hermes':
    case 'OpenCode':
      return value;
    default:
      throw new Error(`Invalid CliProviderId for ${field}`);
  }
}

function parseEffortLevel(value: unknown, field: string): EffortLevel {
  switch (value) {
    case 'Low':
    case 'Medium':
    case 'High':
    case 'Max':
      return value;
    default:
      throw new Error(`Invalid EffortLevel for ${field}`);
  }
}

function parseNullableEffortLevel(
  value: unknown,
  field: string,
): EffortLevel | null {
  if (value === undefined || value === null) {
    return null;
  }
  return parseEffortLevel(value, field);
}

function parseFolderAccessMode(
  value: unknown,
  field: string,
): FolderAccessMode {
  switch (value) {
    case 'ReadWrite':
    case 'ReadOnly':
      return value;
    default:
      throw new Error(`Invalid FolderAccessMode for ${field}`);
  }
}

function parseProjectSpecStatus(
  value: unknown,
  field: string,
): ProjectSpecStatus {
  switch (value) {
    case 'Draft':
    case 'InProgress':
    case 'Done':
    case 'Archived':
      return value;
    default:
      throw new Error(`Invalid ProjectSpecStatus for ${field}`);
  }
}

function parseBaseFlowKind(value: unknown, field: string): BaseFlowKind {
  switch (value) {
    case 'SingleAgent':
    case 'SoftwareTeam':
      return value;
    default:
      throw new Error(`Invalid BaseFlowKind for ${field}`);
  }
}

function parseOutputKind(value: unknown, field: string): OutputKind {
  switch (value) {
    case 'Text':
    case 'Code':
    case 'Data':
    case 'Verdict':
    case 'Asset':
      return value;
    default:
      throw new Error(`Invalid OutputKind for ${field}`);
  }
}

function parseNullableOutputKind(
  value: unknown,
  field: string,
): OutputKind | null {
  if (value === undefined || value === null) {
    return null;
  }
  return parseOutputKind(value, field);
}

function parseRunStatus(value: unknown, field: string): RunStatus {
  switch (value) {
    case 'Queued':
    case 'Running':
    case 'Succeeded':
    case 'Failed':
    case 'Cancelled':
      return value;
    default:
      throw new Error(`Invalid RunStatus for ${field}`);
  }
}

function parseCatalogModel(value: unknown, field: string): CatalogModel {
  const rec = expectRecord(value, field);
  return {
    id: expectString(rec['id'], `${field}.id`),
    label: expectString(rec['label'], `${field}.label`),
    supported_efforts: expectArray(
      rec['supported_efforts'],
      `${field}.supported_efforts`,
    ).map((item, idx) =>
      parseEffortLevel(item, `${field}.supported_efforts[${String(idx)}]`),
    ),
  };
}

function parseDetectedProvider(value: unknown, field: string): DetectedProvider {
  const rec = expectRecord(value, field);
  return {
    id: parseCliProviderId(rec['id'], `${field}.id`),
    display_name: expectString(rec['display_name'], `${field}.display_name`),
    binary_name: expectString(rec['binary_name'], `${field}.binary_name`),
    installed: expectBoolean(rec['installed'], `${field}.installed`),
    version: expectNullableString(rec['version'], `${field}.version`),
    resolved_path: expectNullableString(
      rec['resolved_path'],
      `${field}.resolved_path`,
    ),
    catalog_models: expectArray(
      rec['catalog_models'],
      `${field}.catalog_models`,
    ).map((item, idx) =>
      parseCatalogModel(item, `${field}.catalog_models[${String(idx)}]`),
    ),
  };
}

function parseLinkedFolder(value: unknown, field: string): LinkedFolder {
  const rec = expectRecord(value, field);
  return {
    id: expectString(rec['id'], `${field}.id`),
    path: expectString(rec['path'], `${field}.path`),
    label: expectString(rec['label'], `${field}.label`),
    is_primary_output: expectBoolean(
      rec['is_primary_output'],
      `${field}.is_primary_output`,
    ),
    access: parseFolderAccessMode(rec['access'], `${field}.access`),
    is_writable_on_disk: expectBoolean(
      rec['is_writable_on_disk'],
      `${field}.is_writable_on_disk`,
    ),
    git_branch: expectNullableString(rec['git_branch'], `${field}.git_branch`),
    description: expectString(rec['description'], `${field}.description`),
  };
}

function parseProject(value: unknown, field: string): Project {
  const rec = expectRecord(value, field);
  return {
    id: expectString(rec['id'], `${field}.id`),
    name: expectString(rec['name'], `${field}.name`),
    description: expectString(rec['description'], `${field}.description`),
    root_path: expectString(rec['root_path'], `${field}.root_path`),
    asset_output_subdir: expectString(
      rec['asset_output_subdir'],
      `${field}.asset_output_subdir`,
    ),
    linked_folders: expectArray(
      rec['linked_folders'],
      `${field}.linked_folders`,
    ).map((item, idx) =>
      parseLinkedFolder(item, `${field}.linked_folders[${String(idx)}]`),
    ),
    core_instruction: expectString(
      rec['core_instruction'],
      `${field}.core_instruction`,
    ),
    created_at_utc_ms: expectNumber(
      rec['created_at_utc_ms'],
      `${field}.created_at_utc_ms`,
    ),
    updated_at_utc_ms: expectNumber(
      rec['updated_at_utc_ms'],
      `${field}.updated_at_utc_ms`,
    ),
  };
}

function parseProjectSpecSummary(
  value: unknown,
  field: string,
): ProjectSpecSummary {
  const rec = expectRecord(value, field);
  return {
    id: expectString(rec['id'], `${field}.id`),
    project_id: expectString(rec['project_id'], `${field}.project_id`),
    title: expectString(rec['title'], `${field}.title`),
    status: parseProjectSpecStatus(rec['status'], `${field}.status`),
    current_version: expectNumber(
      rec['current_version'],
      `${field}.current_version`,
    ),
    updated_at_utc_ms: expectNumber(
      rec['updated_at_utc_ms'],
      `${field}.updated_at_utc_ms`,
    ),
  };
}

function parseProjectSpecVersion(
  value: unknown,
  field: string,
): ProjectSpecVersion {
  const rec = expectRecord(value, field);
  return {
    id: expectString(rec['id'], `${field}.id`),
    spec_id: expectString(rec['spec_id'], `${field}.spec_id`),
    version: expectNumber(rec['version'], `${field}.version`),
    markdown_body: expectString(rec['markdown_body'], `${field}.markdown_body`),
    author_label: expectString(rec['author_label'], `${field}.author_label`),
    created_at_utc_ms: expectNumber(
      rec['created_at_utc_ms'],
      `${field}.created_at_utc_ms`,
    ),
  };
}

function parseProjectSpecDetail(
  value: unknown,
  field: string,
): ProjectSpecDetail {
  const rec = expectRecord(value, field);
  return {
    spec: parseProjectSpecSummary(rec['spec'], `${field}.spec`),
    versions: expectArray(rec['versions'], `${field}.versions`).map(
      (item, idx) =>
        parseProjectSpecVersion(item, `${field}.versions[${String(idx)}]`),
    ),
  };
}

function parseCopySpecToProjectResponse(
  value: unknown,
  field: string,
): CopySpecToProjectResponse {
  const rec = expectRecord(value, field);
  return {
    written_path: expectString(rec['written_path'], `${field}.written_path`),
    version: expectNumber(rec['version'], `${field}.version`),
    bytes_written: expectNumber(rec['bytes_written'], `${field}.bytes_written`),
  };
}

function parseFlowRoleSlot(value: unknown, field: string): FlowRoleSlot {
  const rec = expectRecord(value, field);
  return {
    slot_key: expectString(rec['slot_key'], `${field}.slot_key`),
    label: expectString(rec['label'], `${field}.label`),
    description: expectString(rec['description'], `${field}.description`),
    required_output: parseNullableOutputKind(
      rec['required_output'],
      `${field}.required_output`,
    ),
    required: expectBoolean(rec['required'], `${field}.required`),
  };
}

function parseFlowTemplate(value: unknown, field: string): FlowTemplate {
  const rec = expectRecord(value, field);
  return {
    id: expectString(rec['id'], `${field}.id`),
    kind: parseBaseFlowKind(rec['kind'], `${field}.kind`),
    name: expectString(rec['name'], `${field}.name`),
    summary: expectString(rec['summary'], `${field}.summary`),
    role_slots: expectArray(rec['role_slots'], `${field}.role_slots`).map(
      (item, idx) =>
        parseFlowRoleSlot(item, `${field}.role_slots[${String(idx)}]`),
    ),
    runnable_in_current_tier: expectBoolean(
      rec['runnable_in_current_tier'],
      `${field}.runnable_in_current_tier`,
    ),
  };
}

function parseFieldValidationError(
  value: unknown,
  field: string,
): FieldValidationError {
  const rec = expectRecord(value, field);
  return {
    field: expectString(rec['field'], `${field}.field`),
    code: expectString(rec['code'], `${field}.code`),
    message: expectString(rec['message'], `${field}.message`),
  };
}

function parseProjectFlowBinding(
  value: unknown,
  field: string,
): ProjectFlowBinding {
  const rec = expectRecord(value, field);
  const rawAssignments = expectRecord(
    rec['slot_assignments'],
    `${field}.slot_assignments`,
  );
  const slotAssignments: Record<string, AgentId> = {};
  for (const [slotKey, agentId] of Object.entries(rawAssignments)) {
    if (agentId !== undefined) {
      slotAssignments[slotKey] = expectString(
        agentId,
        `${field}.slot_assignments.${slotKey}`,
      );
    }
  }
  return {
    project_id: expectString(rec['project_id'], `${field}.project_id`),
    flow_template_id: expectString(
      rec['flow_template_id'],
      `${field}.flow_template_id`,
    ),
    slot_assignments: slotAssignments,
    updated_at_utc_ms: expectNumber(
      rec['updated_at_utc_ms'],
      `${field}.updated_at_utc_ms`,
    ),
  };
}

function parseSlotReadiness(value: unknown, field: string): SlotReadiness {
  const rec = expectRecord(value, field);
  return {
    slot_key: expectString(rec['slot_key'], `${field}.slot_key`),
    agent_id: expectNullableString(rec['agent_id'], `${field}.agent_id`),
    valid: expectBoolean(rec['valid'], `${field}.valid`),
    issues: expectArray(rec['issues'], `${field}.issues`).map((item, idx) =>
      parseFieldValidationError(item, `${field}.issues[${String(idx)}]`),
    ),
  };
}

function parseProjectFlowView(value: unknown, field: string): ProjectFlowView {
  const rec = expectRecord(value, field);
  return {
    template: parseFlowTemplate(rec['template'], `${field}.template`),
    binding: parseProjectFlowBinding(rec['binding'], `${field}.binding`),
    ready_to_run: expectBoolean(rec['ready_to_run'], `${field}.ready_to_run`),
    slot_readiness: expectArray(
      rec['slot_readiness'],
      `${field}.slot_readiness`,
    ).map((item, idx) =>
      parseSlotReadiness(item, `${field}.slot_readiness[${String(idx)}]`),
    ),
  };
}

function parseStartRunResponse(value: unknown, field: string): StartRunResponse {
  const rec = expectRecord(value, field);
  return {
    run_id: expectString(rec['run_id'], `${field}.run_id`),
    flow_id: expectString(rec['flow_id'], `${field}.flow_id`),
    status: parseRunStatus(rec['status'], `${field}.status`),
  };
}

function parseToolPermissions(value: unknown, field: string): ToolPermissions {
  const rec = expectRecord(value, field);
  return {
    read: expectBoolean(rec['read'], `${field}.read`),
    edit: expectBoolean(rec['edit'], `${field}.edit`),
    shell: expectBoolean(rec['shell'], `${field}.shell`),
    web: expectBoolean(rec['web'], `${field}.web`),
    library_item_ids: expectStringArray(
      rec['library_item_ids'],
      `${field}.library_item_ids`,
    ),
  };
}

function parseAgentRuntimeConfig(
  value: unknown,
  field: string,
): AgentRuntimeConfig {
  const rec = expectRecord(value, field);
  const runtimeKind = expectString(
    rec['runtime_kind'],
    `${field}.runtime_kind`,
  );
  switch (runtimeKind) {
    case 'cli_harness':
      return {
        runtime_kind: 'cli_harness',
        provider: parseCliProviderId(rec['provider'], `${field}.provider`),
        model: expectString(rec['model'], `${field}.model`),
        effort: parseNullableEffortLevel(rec['effort'], `${field}.effort`),
        system_prompt: expectString(
          rec['system_prompt'],
          `${field}.system_prompt`,
        ),
        main_prompt: expectString(rec['main_prompt'], `${field}.main_prompt`),
        tools: parseToolPermissions(rec['tools'], `${field}.tools`),
      };
    case 'custom_program':
      return {
        runtime_kind: 'custom_program',
        source_path: expectString(rec['source_path'], `${field}.source_path`),
        approved_hash: expectNullableString(
          rec['approved_hash'],
          `${field}.approved_hash`,
        ),
        recognized_framework: expectNullableString(
          rec['recognized_framework'],
          `${field}.recognized_framework`,
        ),
        enabled: expectBoolean(rec['enabled'], `${field}.enabled`),
      };
    default:
      throw new Error(`Invalid AgentRuntimeConfig.runtime_kind for ${field}`);
  }
}

function parseOutputContract(value: unknown, field: string): OutputContract {
  const rec = expectRecord(value, field);
  const kind = expectString(rec['kind'], `${field}.kind`);
  switch (kind) {
    case 'text':
      return {
        kind: 'text',
        expected_files: expectStringArray(
          rec['expected_files'],
          `${field}.expected_files`,
        ),
      };
    case 'code':
      return {
        kind: 'code',
        check_command: expectNullableString(
          rec['check_command'],
          `${field}.check_command`,
        ),
      };
    case 'data':
      return {
        kind: 'data',
        json_schema:
          rec['json_schema'] === undefined || rec['json_schema'] === null
            ? null
            : parseJsonValue(rec['json_schema'], `${field}.json_schema`),
      };
    case 'verdict':
      return { kind: 'verdict' };
    case 'asset':
      return {
        kind: 'asset',
        accepted_mimes: expectStringArray(
          rec['accepted_mimes'],
          `${field}.accepted_mimes`,
        ),
      };
    default:
      throw new Error(`Invalid OutputContract.kind for ${field}`);
  }
}

function parseInvocationBudgets(
  value: unknown,
  field: string,
): InvocationBudgets {
  const rec = expectRecord(value, field);
  return {
    timeout_secs: expectNumber(rec['timeout_secs'], `${field}.timeout_secs`),
    max_turns: expectNullableNumber(rec['max_turns'], `${field}.max_turns`),
    max_consults: expectNullableNumber(
      rec['max_consults'],
      `${field}.max_consults`,
    ),
  };
}

function parseAgentProfile(value: unknown, field: string): AgentProfile {
  const rec = expectRecord(value, field);
  return {
    id: expectString(rec['id'], `${field}.id`),
    project_id: expectNullableString(rec['project_id'], `${field}.project_id`),
    name: expectString(rec['name'], `${field}.name`),
    role: expectString(rec['role'], `${field}.role`),
    avatar_cas_hash: expectNullableString(
      rec['avatar_cas_hash'],
      `${field}.avatar_cas_hash`,
    ),
    runtime: parseAgentRuntimeConfig(rec['runtime'], `${field}.runtime`),
    output_contract: parseOutputContract(
      rec['output_contract'],
      `${field}.output_contract`,
    ),
    budgets: parseInvocationBudgets(rec['budgets'], `${field}.budgets`),
    created_at_utc_ms: expectNumber(
      rec['created_at_utc_ms'],
      `${field}.created_at_utc_ms`,
    ),
    updated_at_utc_ms: expectNumber(
      rec['updated_at_utc_ms'],
      `${field}.updated_at_utc_ms`,
    ),
  };
}

function tryParseApiErrorEnvelope(value: unknown): ApiErrorEnvelope | null {
  if (!isRecord(value)) {
    return null;
  }
  const rawStatus = value['status'];
  const rawDetail = value['detail'];
  if (
    typeof rawStatus !== 'number' ||
    !Number.isFinite(rawStatus) ||
    typeof rawDetail !== 'string'
  ) {
    return null;
  }
  const rawFields = value['fields'];
  if (rawFields === undefined) {
    return {
      status: rawStatus,
      detail: rawDetail,
      fields: [],
    };
  }
  if (!Array.isArray(rawFields)) {
    return null;
  }
  try {
    const fields = rawFields.map((item, idx) =>
      parseFieldValidationError(item, `fields[${String(idx)}]`),
    );
    return {
      status: rawStatus,
      detail: rawDetail,
      fields,
    };
  } catch {
    return null;
  }
}

function normalizeBaseUrl(baseUrl: string): string {
  return baseUrl.replace(/\/+$/, '');
}

async function throwForErrorResponse(response: Response): Promise<never> {
  const status = response.status;
  const fallbackMessage = response.statusText || `HTTP ${String(status)}`;
  let rawText = '';
  try {
    rawText = await response.text();
  } catch {
    throw new Spec002ApiError(status, fallbackMessage, []);
  }

  if (rawText.trim().length > 0) {
    try {
      const parsedJson: unknown = JSON.parse(rawText);
      const envelope = tryParseApiErrorEnvelope(parsedJson);
      if (envelope !== null) {
        throw new Spec002ApiError(status, envelope.detail, envelope.fields);
      }
    } catch (err: unknown) {
      if (err instanceof Spec002ApiError) {
        throw err;
      }
    }
    throw new Spec002ApiError(status, rawText, []);
  }

  throw new Spec002ApiError(status, fallbackMessage, []);
}

async function fetchJson<T>(
  url: string,
  init: RequestInit,
  parser: (raw: unknown) => T,
): Promise<T> {
  const response = await fetch(url, init);
  if (!response.ok) {
    return throwForErrorResponse(response);
  }
  const text = await response.text();
  try {
    const parsed: unknown = JSON.parse(text);
    return parser(parsed);
  } catch (err: unknown) {
    const detail =
      err instanceof Error ? err.message : 'Failed to parse JSON response';
    throw new Spec002ApiError(response.status, detail, []);
  }
}

async function fetchVoid(url: string, init: RequestInit): Promise<void> {
  const response = await fetch(url, init);
  if (!response.ok) {
    return throwForErrorResponse(response);
  }
}

export function createSpec002ApiClient(baseUrl: string): Spec002ApiClient {
  const normalizedBase = normalizeBaseUrl(baseUrl);

  return {
    getProviders(refresh?: boolean): Promise<DetectedProvider[]> {
      const query = refresh === true ? '?refresh=true' : '';
      return fetchJson(
        `${normalizedBase}/api/providers${query}`,
        { method: 'GET' },
        (raw) =>
          expectArray(raw, 'DetectedProvider[]').map((item, idx) =>
            parseDetectedProvider(item, `DetectedProvider[${String(idx)}]`),
          ),
      );
    },

    listProjects(): Promise<Project[]> {
      return fetchJson(
        `${normalizedBase}/api/projects`,
        { method: 'GET' },
        (raw) =>
          expectArray(raw, 'Project[]').map((item, idx) =>
            parseProject(item, `Project[${String(idx)}]`),
          ),
      );
    },

    createProject(req: CreateProjectRequest): Promise<Project> {
      return fetchJson(
        `${normalizedBase}/api/projects`,
        {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify(req),
        },
        (raw) => parseProject(raw, 'Project'),
      );
    },

    getProject(id: ProjectId): Promise<Project> {
      return fetchJson(
        `${normalizedBase}/api/projects/${encodeURIComponent(id)}`,
        { method: 'GET' },
        (raw) => parseProject(raw, 'Project'),
      );
    },

    updateProject(id: ProjectId, req: UpdateProjectRequest): Promise<Project> {
      return fetchJson(
        `${normalizedBase}/api/projects/${encodeURIComponent(id)}`,
        {
          method: 'PATCH',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify(req),
        },
        (raw) => parseProject(raw, 'Project'),
      );
    },

    deleteProject(id: ProjectId): Promise<void> {
      return fetchVoid(
        `${normalizedBase}/api/projects/${encodeURIComponent(id)}`,
        { method: 'DELETE' },
      );
    },

    listProjectSpecs(
      projectId: ProjectId,
      includeArchived?: boolean,
    ): Promise<ProjectSpecSummary[]> {
      const query = includeArchived === true ? '?include_archived=true' : '';
      return fetchJson(
        `${normalizedBase}/api/projects/${encodeURIComponent(projectId)}/specs${query}`,
        { method: 'GET' },
        (raw) =>
          expectArray(raw, 'ProjectSpecSummary[]').map((item, idx) =>
            parseProjectSpecSummary(item, `ProjectSpecSummary[${String(idx)}]`),
          ),
      );
    },

    createProjectSpec(
      projectId: ProjectId,
      req: CreateProjectSpecRequest,
    ): Promise<ProjectSpecDetail> {
      return fetchJson(
        `${normalizedBase}/api/projects/${encodeURIComponent(projectId)}/specs`,
        {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify(req),
        },
        (raw) => parseProjectSpecDetail(raw, 'ProjectSpecDetail'),
      );
    },

    getSpec(specId: SpecId): Promise<ProjectSpecDetail> {
      return fetchJson(
        `${normalizedBase}/api/specs/${encodeURIComponent(specId)}`,
        { method: 'GET' },
        (raw) => parseProjectSpecDetail(raw, 'ProjectSpecDetail'),
      );
    },

    updateSpec(
      specId: SpecId,
      req: UpdateProjectSpecRequest,
    ): Promise<ProjectSpecDetail> {
      return fetchJson(
        `${normalizedBase}/api/specs/${encodeURIComponent(specId)}`,
        {
          method: 'PATCH',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify(req),
        },
        (raw) => parseProjectSpecDetail(raw, 'ProjectSpecDetail'),
      );
    },

    copySpecToProject(
      specId: SpecId,
      req?: CopySpecToProjectRequest,
    ): Promise<CopySpecToProjectResponse> {
      return fetchJson(
        `${normalizedBase}/api/specs/${encodeURIComponent(specId)}/copy-to-project`,
        {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify(req ?? {}),
        },
        (raw) =>
          parseCopySpecToProjectResponse(raw, 'CopySpecToProjectResponse'),
      );
    },

    listFlowTemplates(): Promise<FlowTemplate[]> {
      return fetchJson(
        `${normalizedBase}/api/flow-templates`,
        { method: 'GET' },
        (raw) =>
          expectArray(raw, 'FlowTemplate[]').map((item, idx) =>
            parseFlowTemplate(item, `FlowTemplate[${String(idx)}]`),
          ),
      );
    },

    listProjectFlows(projectId: ProjectId): Promise<ProjectFlowView[]> {
      return fetchJson(
        `${normalizedBase}/api/projects/${encodeURIComponent(projectId)}/flows`,
        { method: 'GET' },
        (raw) =>
          expectArray(raw, 'ProjectFlowView[]').map((item, idx) =>
            parseProjectFlowView(item, `ProjectFlowView[${String(idx)}]`),
          ),
      );
    },

    updateProjectFlowBinding(
      projectId: ProjectId,
      flowId: FlowTemplateId,
      req: UpdateFlowBindingRequest,
    ): Promise<ProjectFlowView> {
      return fetchJson(
        `${normalizedBase}/api/projects/${encodeURIComponent(projectId)}/flows/${encodeURIComponent(flowId)}`,
        {
          method: 'PUT',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify(req),
        },
        (raw) => parseProjectFlowView(raw, 'ProjectFlowView'),
      );
    },

    runSingleAgentFlow(
      projectId: ProjectId,
      req: RunSingleAgentFlowRequest,
    ): Promise<StartRunResponse> {
      return fetchJson(
        `${normalizedBase}/api/projects/${encodeURIComponent(projectId)}/flows/${encodeURIComponent(FLOW_TEMPLATE_SINGLE_AGENT)}/runs`,
        {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify(req),
        },
        (raw) => parseStartRunResponse(raw, 'StartRunResponse'),
      );
    },

    listAgents(projectId?: ProjectId): Promise<AgentProfile[]> {
      const query =
        projectId !== undefined
          ? `?project_id=${encodeURIComponent(projectId)}`
          : '';
      return fetchJson(
        `${normalizedBase}/api/agents${query}`,
        { method: 'GET' },
        (raw) =>
          expectArray(raw, 'AgentProfile[]').map((item, idx) =>
            parseAgentProfile(item, `AgentProfile[${String(idx)}]`),
          ),
      );
    },

    createAgent(req: CreateAgentProfileRequest): Promise<AgentProfile> {
      return fetchJson(
        `${normalizedBase}/api/agents`,
        {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify(req),
        },
        (raw) => parseAgentProfile(raw, 'AgentProfile'),
      );
    },

    getAgent(id: AgentId): Promise<AgentProfile> {
      return fetchJson(
        `${normalizedBase}/api/agents/${encodeURIComponent(id)}`,
        { method: 'GET' },
        (raw) => parseAgentProfile(raw, 'AgentProfile'),
      );
    },

    updateAgent(
      id: AgentId,
      req: UpdateAgentProfileRequest,
    ): Promise<AgentProfile> {
      return fetchJson(
        `${normalizedBase}/api/agents/${encodeURIComponent(id)}`,
        {
          method: 'PUT',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify(req),
        },
        (raw) => parseAgentProfile(raw, 'AgentProfile'),
      );
    },

    deleteAgent(id: AgentId): Promise<void> {
      return fetchVoid(
        `${normalizedBase}/api/agents/${encodeURIComponent(id)}`,
        { method: 'DELETE' },
      );
    },
  };
}
