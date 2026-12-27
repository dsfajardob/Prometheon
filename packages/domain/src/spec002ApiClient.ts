import type {
  ChosenBranch,
  DashboardBucket,
  DashboardFilterOption,
  DashboardSeries,
  DashboardValueKind,
  HomeStripResponse,
  ProjectDashboardFilter,
  ProjectDashboardResponse,
  ProjectMeasure,
  ProjectTileDef,
  ProjectTileId,
  ProjectTileInput,
  ProjectTileMode,
  ProjectTilePatch,
  ProjectTileSource,
  LoopGuardConfig,
  AgentBackingKind,
  AgentCategory,
  AgentId,
  AgentProfile,
  AgentRuntimeConfig,
  AgentUiMetadata,
  AssetWorkerConfig,
  CommitAuthorMode,
  ContextMode,
  CoordinatorCommandKind,
  CopySpecToProjectRequest,
  CopySpecToProjectResponse,
  CreateAgentProfileRequest,
  CreateProjectRequest,
  CreateProjectSpecRequest,
  DataFieldDef,
  DataFieldType,
  DefaultCli,
  DeliveryPolicy,
  DiffFileStatus,
  EffortId,
  FlowRoleSlot,
  FlowSlotEdge,
  FlowSlotLoopBack,
  FlowTemplate,
  FlowTemplateId,
  FolderAccessMode,
  FolderAssetRules,
  FolderLinkStatus,
  FolderPreflightCategory,
  FolderPreflightCheck,
  FolderPreflightReport,
  FolderPreflightStatus,
  GitInitPreview,
  HarnessId,
  ImportProjectSpecRequest,
  InvocationBudgets,
  LinkedFolder,
  LinkedFolderInput,
  OutputContract,
  PlanQuotaWindow,
  Project,
  ProjectFlowBinding,
  ProjectFlowView,
  ProjectId,
  ProjectPreferenceOverrides,
  ProjectSettings,
  ProjectSpecDetail,
  ProjectSpecStatus,
  ProjectSpecSummary,
  ProjectSpecVersion,
  RagStrategyInfo,
  RunProjectFlowRequest,
  RunStatus,
  SessionId,
  SessionStatus,
  SlotReadiness,
  SpecCardColumnCounts,
  SpecDiffLine,
  SpecDiffLineKind,
  SpecDocument,
  SpecDocumentDiff,
  SpecId,
  SpecLinkedSessionSummary,
  SpecProgressReport,
  SpecVersionDiff,
  StartRunResponse,
  ToolPermissions,
  UpdateAgentProfileRequest,
  UpdateFlowBindingRequest,
  UpdateProjectRequest,
  UpdateProjectSpecRequest,
  Value,
  YoloConfig,
} from '@prometheon/contracts';
import { ASSET_WAYS } from '@prometheon/contracts';
import { ALL_DATA_FIELD_TYPES } from './agentFormRules';
import { parseFallbackEntry, parseGateKind, parsePluginOverrides } from './apiClient';
import {
  expectArray,
  expectBoolean,
  expectNullableNumber,
  expectNullableString,
  expectNumber,
  expectRecord,
  expectString,
  expectStringArray,
  fetchJson,
  fetchJsonWithEtag,
  fetchVoid,
  isRecord,
  normalizeBaseUrl,
  parseFieldValidationError,
  parseNullableOutputKind,
  Spec002ApiError,
  Spec002ConcurrencyConflictError,
  archivedQuery,
  deleteWithBranches,
  type ListArchivedOptions,
} from './wireHelpers';

export { Spec002ApiError, Spec002ConcurrencyConflictError };

export interface UpdateAgentRequestOptions {
  readonly ifMatchRevision?: number | undefined;
}

export type CreateLinkedFolderRequest = LinkedFolderInput & {
  readonly init_git?: boolean | undefined;
};

export type CreateFolderResponse =
  | { readonly kind: 'linked'; readonly folder: LinkedFolder }
  | { readonly kind: 'git_init_preview'; readonly preview: GitInitPreview };

export interface Spec002ApiClient {
  listProjects(opts?: ListArchivedOptions): Promise<Project[]>;
  createProject(req: CreateProjectRequest): Promise<Project>;
  getProject(id: ProjectId): Promise<Project>;
  updateProject(id: ProjectId, req: UpdateProjectRequest): Promise<Project>;
  /** Soft delete; `deleteBranches` are the ticked undelivered branches, taken at purge. */
  deleteProject(id: ProjectId, deleteBranches?: readonly ChosenBranch[]): Promise<void>;
  listProjectRagStrategies(projectId: ProjectId): Promise<RagStrategyInfo[]>;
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
  importProjectSpec?: ((projectId: ProjectId, req: ImportProjectSpecRequest) => Promise<ProjectSpecDetail>) | undefined;
  diffSpecVersions?: ((specId: SpecId, verA: number, verB: number) => Promise<SpecVersionDiff>) | undefined;
  getSpecProgress?: ((specId: SpecId) => Promise<SpecProgressReport>) | undefined;
  listFlowTemplates(): Promise<FlowTemplate[]>;
  listProjectFlows(projectId: ProjectId): Promise<ProjectFlowView[]>;
  updateProjectFlowBinding(
    projectId: ProjectId,
    flowId: FlowTemplateId,
    req: UpdateFlowBindingRequest,
  ): Promise<ProjectFlowView>;
  runSingleAgentFlow(
    projectId: ProjectId,
    req: RunProjectFlowRequest,
    flowId: FlowTemplateId,
  ): Promise<StartRunResponse>;
  listAgents(projectId?: ProjectId, opts?: ListArchivedOptions): Promise<AgentProfile[]>;
  createAgent(req: CreateAgentProfileRequest): Promise<AgentProfile>;
  getAgent(id: AgentId): Promise<AgentProfile>;
  updateAgent(
    id: AgentId,
    req: UpdateAgentProfileRequest,
    options?: UpdateAgentRequestOptions,
  ): Promise<AgentProfile>;
  deleteAgent(id: AgentId): Promise<void>;
  getAgentRevision?: ((id: AgentId) => number | null) | undefined;
  listProjectFolders?: ((projectId: ProjectId) => Promise<LinkedFolder[]>) | undefined;
  createProjectFolder?: ((projectId: ProjectId, req: CreateLinkedFolderRequest) => Promise<CreateFolderResponse>) | undefined;
  updateFolder?: ((folderId: string, req: LinkedFolderInput) => Promise<LinkedFolder>) | undefined;
  deleteFolder?: ((folderId: string) => Promise<void>) | undefined;
  listFolderBranches?: ((folderId: string) => Promise<string[]>) | undefined;
  getFolderPreflight?: ((folderId: string) => Promise<FolderPreflightReport>) | undefined;
  /** `POST /api/folders/git-init/preview`: what Git init would commit; writes nothing. */
  previewFolderGitInit?: ((folderId: string) => Promise<GitInitPreview>) | undefined;
  /** `POST /api/folders/git-init` with `confirm: true` and the accepted `.gitignore` lines. */
  initFolderGit?: ((folderId: string, gitignore: readonly string[]) => Promise<LinkedFolder>) | undefined;
  /** `POST /api/folders/{id}/preview/accept`: marks a proposed or unread preview command accepted. */
  acceptFolderPreview?: ((folderId: string) => Promise<LinkedFolder>) | undefined;
  /** The project's Dashboard for a filter (`GET /api/projects/{id}/dashboard`). */
  getProjectDashboard?: (projectId: ProjectId, filter: ProjectDashboardFilter) => Promise<ProjectDashboardResponse>;
  /** The Dashboard's CSV for a filter (`GET /api/projects/{id}/dashboard/csv`), fetched so the request carries its Origin. */
  downloadProjectDashboardCsv?: (projectId: ProjectId, filter: ProjectDashboardFilter) => Promise<Blob>;
  createProjectTile?: (projectId: ProjectId, input: ProjectTileInput) => Promise<ProjectTileDef>;
  updateProjectTile?: (projectId: ProjectId, tileId: ProjectTileId, patch: ProjectTilePatch) => Promise<ProjectTileDef>;
  deleteProjectTile?: (projectId: ProjectId, tileId: ProjectTileId) => Promise<void>;
  /** The last 30 days across the projects, from the daemon's kept session numbers. */
  getHomeStrip?: () => Promise<HomeStripResponse>;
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

export function parseHarnessId(value: unknown, field: string): HarnessId {
  if (typeof value === 'string' && value.trim().length > 0) {
    return value.trim();
  }
  throw new Error(`Invalid HarnessId for ${field}`);
}

export function parseEffortId(value: unknown, field: string): EffortId {
  if (typeof value === 'string' && value.trim().length > 0) {
    return value.trim().toLowerCase();
  }
  throw new Error(`Invalid EffortId for ${field}`);
}

export function parseNullableEffortId(
  value: unknown,
  field: string,
): EffortId | null {
  if (value === undefined || value === null) {
    return null;
  }
  return parseEffortId(value, field);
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

function parseRunStatus(value: unknown, field: string): RunStatus {
  switch (value) {
    case 'Queued':
    case 'Running':
    case 'Succeeded':
    case 'Failed':
    case 'Cancelled':
    case 'Interrupted':
      return value;
    default:
      throw new Error(`Invalid RunStatus for ${field}`);
  }
}

function parseFolderLinkStatus(v: unknown, f: string): FolderLinkStatus {
  if (v === 'Ready' || v === 'NotFound' || v === 'NotWritable' || v === 'NonGit') return v;
  throw new Error(`Invalid FolderLinkStatus for ${f}`);
}
function parseGitInitPreview(v: unknown, f: string): GitInitPreview {
  const r = expectRecord(v, f);
  return { path: expectString(r['path'], `${f}.path`), file_count: expectNumber(r['file_count'], `${f}.file_count`), sample_files: expectStringArray(r['sample_files'], `${f}.sample_files`), ignored_count: expectNumber(r['ignored_count'], `${f}.ignored_count`), proposed_branch: expectString(r['proposed_branch'], `${f}.proposed_branch`), ...(r['proposed_gitignore'] != null ? { proposed_gitignore: expectStringArray(r['proposed_gitignore'], `${f}.proposed_gitignore`) } : {}) };
}
function tryParsePreviewRecord(r: Record<string, unknown>): GitInitPreview | null {
  if (r['git_init_preview'] != null) return parseGitInitPreview(r['git_init_preview'], 'git_init_preview');
  if (r['preview'] != null) return parseGitInitPreview(r['preview'], 'preview');
  if (typeof r['path'] === 'string' && typeof r['file_count'] === 'number' && typeof r['proposed_branch'] === 'string') return parseGitInitPreview(r, 'GitInitPreview');
  return null;
}
function parsePreflightCat(v: unknown, f: string): FolderPreflightCategory {
  if (v === 'Layout' || v === 'State' || v === 'Rules' || v === 'Names' || v === 'Place') return v;
  throw new Error(`Invalid FolderPreflightCategory for ${f}`);
}
function parsePreflightStatus(v: unknown, f: string): FolderPreflightStatus {
  if (v === 'Pass' || v === 'Warn' || v === 'Fail') return v;
  throw new Error(`Invalid FolderPreflightStatus for ${f}`);
}
function parseFolderPreflightReport(v: unknown, f: string): FolderPreflightReport {
  const r = expectRecord(v, f);
  const checks = expectArray(r['checks'], `${f}.checks`).map((item, i): FolderPreflightCheck => {
    const c = expectRecord(item, `${f}.checks[${String(i)}]`);
    return {
      id: expectString(c['id'], `${f}.checks[${String(i)}].id`), category: parsePreflightCat(c['category'], `${f}.checks[${String(i)}].category`),
      status: parsePreflightStatus(c['status'], `${f}.checks[${String(i)}].status`), summary: expectString(c['summary'], `${f}.checks[${String(i)}].summary`),
      ...(c['remediation'] !== undefined ? { remediation: expectNullableString(c['remediation'], `${f}.checks[${String(i)}].remediation`) } : {}),
    };
  });
  return { ...(r['folder_id'] !== undefined ? { folder_id: expectNullableString(r['folder_id'], `${f}.folder_id`) } : {}), path: expectString(r['path'], `${f}.path`), is_git_repo: expectBoolean(r['is_git_repo'], `${f}.is_git_repo`), overall_status: parsePreflightStatus(r['overall_status'], `${f}.overall_status`), checks };
}
export function parseLinkedFolder(value: unknown, field: string): LinkedFolder {
  const rec = expectRecord(value, field);
  return {
    id: expectString(rec['id'], `${field}.id`), path: expectString(rec['path'], `${field}.path`), label: expectString(rec['label'], `${field}.label`),
    is_primary_output: expectBoolean(rec['is_primary_output'], `${field}.is_primary_output`), access: parseFolderAccessMode(rec['access'], `${field}.access`),
    is_writable_on_disk: expectBoolean(rec['is_writable_on_disk'], `${field}.is_writable_on_disk`), git_branch: expectNullableString(rec['git_branch'], `${field}.git_branch`),
    description: expectString(rec['description'], `${field}.description`),
    ...(rec['default_target_branch'] !== undefined ? { default_target_branch: expectNullableString(rec['default_target_branch'], `${field}.default_target_branch`) } : {}),
    ...(rec['check_command'] !== undefined ? { check_command: expectNullableString(rec['check_command'], `${field}.check_command`) } : {}),
    ...(rec['junit_report_path'] !== undefined ? { junit_report_path: expectNullableString(rec['junit_report_path'], `${field}.junit_report_path`) } : {}),
    ...(rec['preview_command'] !== undefined ? { preview_command: expectNullableString(rec['preview_command'], `${field}.preview_command`) } : {}),
    ...(rec['preview_path'] !== undefined ? { preview_path: expectNullableString(rec['preview_path'], `${field}.preview_path`) } : {}),
    ...(rec['proposed_preview_command'] !== undefined ? { proposed_preview_command: expectNullableString(rec['proposed_preview_command'], `${field}.proposed_preview_command`) } : {}),
    ...(rec['preview_command_read_at_utc_ms'] !== undefined ? { preview_command_read_at_utc_ms: expectNullableNumber(rec['preview_command_read_at_utc_ms'], `${field}.preview_command_read_at_utc_ms`) } : {}),
    ...(rec['preview_first_start_warned_at_utc_ms'] !== undefined ? { preview_first_start_warned_at_utc_ms: expectNullableNumber(rec['preview_first_start_warned_at_utc_ms'], `${field}.preview_first_start_warned_at_utc_ms`) } : {}),
    ...(rec['hooks_enabled'] !== undefined ? { hooks_enabled: parseOpt(rec['hooks_enabled'], (v) => expectBoolean(v, `${field}.hooks_enabled`)) } : {}),
    ...(rec['allow_submodule_commits'] !== undefined ? { allow_submodule_commits: parseOpt(rec['allow_submodule_commits'], (v) => expectBoolean(v, `${field}.allow_submodule_commits`)) } : {}),
    ...(rec['ignored_files_to_copy'] !== undefined ? { ignored_files_to_copy: parseOpt(rec['ignored_files_to_copy'], (v) => expectStringArray(v, `${field}.ignored_files_to_copy`)) } : {}),
    ...(rec['is_git_repo'] !== undefined ? { is_git_repo: parseOpt(rec['is_git_repo'], (v) => expectBoolean(v, `${field}.is_git_repo`)) } : {}),
    ...(rec['link_status'] !== undefined ? { link_status: parseOpt(rec['link_status'], (v) => parseFolderLinkStatus(v, `${field}.link_status`)) } : {}),
    ...(rec['asset_rules'] !== undefined ? { asset_rules: parseOpt(rec['asset_rules'], (v) => parseFolderAssetRules(v, `${field}.asset_rules`)) } : {}),
  };
}

/** A folder's asset rules; a part left out stays out, and an empty list of paths stays empty (no check). */
function parseFolderAssetRules(value: unknown, field: string): FolderAssetRules {
  const rec = expectRecord(value, field);
  return {
    ...(rec['asset_paths'] !== undefined ? { asset_paths: parseOpt(rec['asset_paths'], (v) => expectStringArray(v, `${field}.asset_paths`)) } : {}),
    ...(rec['max_file_bytes'] !== undefined ? { max_file_bytes: expectNullableNumber(rec['max_file_bytes'], `${field}.max_file_bytes`) } : {}),
  };
}

export const DEFAULT_RAG_STRATEGIES: readonly RagStrategyInfo[] = [
  { id: 'none', label: 'None', description: 'Explicit files and project instructions without retrieval indexing.', available: true, unavailable_reason: null },
  { id: 'bm25', label: 'BM25 Keyword', description: 'Fast local lexical search across indexed workspace files.', available: true, unavailable_reason: null },
  { id: 'semantic', label: 'Semantic Embeddings', description: 'Vector similarity retrieval over workspace chunks.', available: false, unavailable_reason: 'Local embedding index not configured.' },
  { id: 'hybrid', label: 'Hybrid (BM25 + Semantic)', description: 'Combines lexical BM25 scoring with vector similarity.', available: false, unavailable_reason: 'Requires an available semantic embedding index.' },
];

function parseOpt<T>(value: unknown, parser: (v: unknown) => T): T | null {
  return value === undefined || value === null ? null : parser(value);
}

function parseDeliveryPolicyField(value: unknown, field: string): DeliveryPolicy {
  if (
    value === 'AfterEachCard' ||
    value === 'AfterEachRoundIntegration' ||
    value === 'AfterFinalTurn' ||
    value === 'Manual'
  ) {
    return value;
  }
  throw new Error(`Invalid DeliveryPolicy for ${field}`);
}

function parseCommitAuthorModeField(value: unknown, field: string): CommitAuthorMode {
  if (value === 'KeepAgentName' || value === 'UseGitConfig') return value;
  throw new Error(`Invalid CommitAuthorMode for ${field}`);
}

function parseProjectDefaultCli(value: unknown, field: string): DefaultCli {
  const rec = expectRecord(value, field);
  return {
    harness_id: parseHarnessId(rec['harness_id'], `${field}.harness_id`),
    ...(rec['model'] !== undefined ? { model: expectNullableString(rec['model'], `${field}.model`) } : {}),
    ...(rec['effort'] !== undefined ? { effort: parseOpt(rec['effort'], (v) => parseEffortId(v, `${field}.effort`)) } : {}),
  };
}

function parseProjectPreferences(value: unknown, field: string): ProjectPreferenceOverrides {
  const rec = expectRecord(value, field);
  return {
    ...(rec['default_cli'] !== undefined ? { default_cli: parseOpt(rec['default_cli'], (v) => parseProjectDefaultCli(v, `${field}.default_cli`)) } : {}),
    ...(rec['default_max_parallel_cards'] !== undefined
      ? { default_max_parallel_cards: expectNullableNumber(rec['default_max_parallel_cards'], `${field}.default_max_parallel_cards`) }
      : {}),
  };
}

function parseProjectYolo(value: unknown, field: string): YoloConfig {
  const rec = expectRecord(value, field);
  return {
    ...(rec['auto_resolve_gates'] !== undefined
      ? { auto_resolve_gates: parseOpt(rec['auto_resolve_gates'], (v) => expectArray(v, `${field}.auto_resolve_gates`).map((g, i) => parseGateKind(g, `${field}.auto_resolve_gates[${String(i)}]`))) }
      : {}),
    ...(rec['auto_answer_questions'] !== undefined
      ? { auto_answer_questions: parseOpt(rec['auto_answer_questions'], (v) => expectBoolean(v, `${field}.auto_answer_questions`)) }
      : {}),
  };
}

export function parseProjectSettings(value: unknown, field: string): ProjectSettings {
  const rec = expectRecord(value, field);
  const out: ProjectSettings = {};
  if (rec['rag_strategy'] !== undefined) out.rag_strategy = expectNullableString(rec['rag_strategy'], `${field}.rag_strategy`);
  if (rec['git_name'] !== undefined) out.git_name = expectNullableString(rec['git_name'], `${field}.git_name`);
  if (rec['git_email'] !== undefined) out.git_email = expectNullableString(rec['git_email'], `${field}.git_email`);
  if (rec['yolo_defaults'] !== undefined) out.yolo_defaults = parseOpt(rec['yolo_defaults'], (v) => expectBoolean(v, `${field}.yolo_defaults`));
  if (rec['delivery_policy'] !== undefined) out.delivery_policy = parseOpt(rec['delivery_policy'], (v) => parseDeliveryPolicyField(v, `${field}.delivery_policy`));
  if (rec['commit_author_mode'] !== undefined) out.commit_author_mode = parseOpt(rec['commit_author_mode'], (v) => parseCommitAuthorModeField(v, `${field}.commit_author_mode`));
  if (rec['card_commits'] !== undefined) out.card_commits = parseOpt(rec['card_commits'], (v) => expectBoolean(v, `${field}.card_commits`));
  if (rec['tidy_up'] !== undefined) out.tidy_up = parseOpt(rec['tidy_up'], (v) => expectBoolean(v, `${field}.tidy_up`));
  if (rec['clean_code_patterns'] !== undefined) out.clean_code_patterns = parseOpt(rec['clean_code_patterns'], (v) => expectStringArray(v, `${field}.clean_code_patterns`));
  if (rec['note_limit'] !== undefined) out.note_limit = expectNullableNumber(rec['note_limit'], `${field}.note_limit`);
  if (rec['documents_folder'] !== undefined) out.documents_folder = expectNullableString(rec['documents_folder'], `${field}.documents_folder`);
  if (rec['documents_of_record'] !== undefined) out.documents_of_record = parseOpt(rec['documents_of_record'], (v) => expectBoolean(v, `${field}.documents_of_record`));
  if (rec['documents_folder_id'] !== undefined) out.documents_folder_id = expectNullableString(rec['documents_folder_id'], `${field}.documents_folder_id`);
  if (rec['env_names'] !== undefined) out.env_names = parseOpt(rec['env_names'], (v) => expectStringArray(v, `${field}.env_names`));
  if (rec['disabled_node_ids'] !== undefined) out.disabled_node_ids = parseOpt(rec['disabled_node_ids'], (v) => expectStringArray(v, `${field}.disabled_node_ids`));
  if (rec['yolo'] !== undefined) out.yolo = parseOpt(rec['yolo'], (v) => parseProjectYolo(v, `${field}.yolo`));
  if (rec['include_specs_as_context'] !== undefined) out.include_specs_as_context = parseOpt(rec['include_specs_as_context'], (v) => expectBoolean(v, `${field}.include_specs_as_context`));
  if (rec['preferences'] !== undefined) out.preferences = parseOpt(rec['preferences'], (v) => parseProjectPreferences(v, `${field}.preferences`));
  return out;
}

export function serializeProjectSettings(settings: ProjectSettings): ProjectSettings {
  const out: ProjectSettings = {};
  if (settings.rag_strategy !== undefined) out.rag_strategy = settings.rag_strategy;
  if (settings.git_name !== undefined) out.git_name = settings.git_name;
  if (settings.git_email !== undefined) out.git_email = settings.git_email;
  if (settings.yolo_defaults !== undefined) out.yolo_defaults = settings.yolo_defaults;
  if (settings.delivery_policy !== undefined) out.delivery_policy = settings.delivery_policy;
  if (settings.commit_author_mode !== undefined) out.commit_author_mode = settings.commit_author_mode;
  if (settings.card_commits !== undefined) out.card_commits = settings.card_commits;
  if (settings.tidy_up !== undefined) out.tidy_up = settings.tidy_up;
  if (settings.clean_code_patterns !== undefined) out.clean_code_patterns = settings.clean_code_patterns === null ? null : [...settings.clean_code_patterns];
  if (settings.note_limit !== undefined) out.note_limit = settings.note_limit;
  if (settings.documents_folder !== undefined) out.documents_folder = settings.documents_folder;
  if (settings.documents_of_record !== undefined) out.documents_of_record = settings.documents_of_record;
  if (settings.documents_folder_id !== undefined) out.documents_folder_id = settings.documents_folder_id;
  if (settings.env_names !== undefined) out.env_names = settings.env_names === null ? null : [...settings.env_names];
  if (settings.disabled_node_ids !== undefined) out.disabled_node_ids = settings.disabled_node_ids === null ? null : [...settings.disabled_node_ids];
  if (settings.yolo !== undefined) out.yolo = settings.yolo === null ? null : { ...settings.yolo };
  if (settings.include_specs_as_context !== undefined) out.include_specs_as_context = settings.include_specs_as_context;
  if (settings.preferences !== undefined) out.preferences = settings.preferences === null ? null : { ...settings.preferences };
  return out;
}

export function serializeUpdateProjectRequest(req: UpdateProjectRequest): UpdateProjectRequest {
  const out: UpdateProjectRequest = {};
  if (req.name !== undefined) out.name = req.name;
  if (req.description !== undefined) out.description = req.description;
  if (req.asset_output_subdir !== undefined) out.asset_output_subdir = req.asset_output_subdir;
  if (req.core_instruction !== undefined) out.core_instruction = req.core_instruction;
  if (req.linked_folders !== undefined) out.linked_folders = req.linked_folders;
  if (req.settings !== undefined) out.settings = req.settings === null ? null : serializeProjectSettings(req.settings);
  return out;
}

export function parseRagStrategyInfo(value: unknown, field: string): RagStrategyInfo {
  const rec = expectRecord(value, field);
  return {
    id: expectString(rec['id'], `${field}.id`),
    label: expectString(rec['label'], `${field}.label`),
    description: expectString(rec['description'], `${field}.description`),
    available: expectBoolean(rec['available'], `${field}.available`),
    ...(rec['unavailable_reason'] !== undefined
      ? { unavailable_reason: expectNullableString(rec['unavailable_reason'], `${field}.unavailable_reason`) }
      : {}),
  };
}

function isRagFallbackError(err: unknown): boolean {
  return err instanceof Spec002ApiError ? err.status === 404 : err instanceof Error;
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
    ...(rec['available'] !== undefined
      ? {
          available:
            rec['available'] === null
              ? null
              : expectBoolean(rec['available'], `${field}.available`),
        }
      : {}),
    ...(rec['settings'] !== undefined
      ? {
          settings:
            rec['settings'] === null
              ? null
              : parseProjectSettings(rec['settings'], `${field}.settings`),
        }
      : {}),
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

function parseSpecDoc(v: unknown, f: string): SpecDocument {
  const r = expectRecord(v, f);
  return { path: expectString(r['path'], `${f}.path`), content: expectString(r['content'], `${f}.content`) };
}

function parseProjectSpecVersion(value: unknown, field: string): ProjectSpecVersion {
  const rec = expectRecord(value, field);
  return {
    id: expectString(rec['id'], `${field}.id`),
    spec_id: expectString(rec['spec_id'], `${field}.spec_id`),
    version: expectNumber(rec['version'], `${field}.version`),
    markdown_body: expectString(rec['markdown_body'], `${field}.markdown_body`),
    author_label: expectString(rec['author_label'], `${field}.author_label`),
    created_at_utc_ms: expectNumber(rec['created_at_utc_ms'], `${field}.created_at_utc_ms`),
    ...(rec['documents'] !== undefined ? { documents: parseOpt(rec['documents'], (d) => expectArray(d, `${field}.documents`).map((x, i) => parseSpecDoc(x, `${field}.documents[${String(i)}]`))) } : {}),
  };
}

export const parseDiffStatus = (v: unknown, f: string): DiffFileStatus => { if (v === 'added' || v === 'modified' || v === 'deleted' || v === 'renamed') return v; throw new Error(`Invalid DiffFileStatus for ${f}`); };
export const parseDiffKind = (v: unknown, f: string): SpecDiffLineKind => { if (v === 'context' || v === 'added' || v === 'removed') return v; throw new Error(`Invalid SpecDiffLineKind for ${f}`); };
const parseSessStatus = (v: unknown, f: string): SessionStatus => { if (v === 'Running' || v === 'NeedsYou' || v === 'BlockedNeedsYou' || v === 'Paused' || v === 'Completed' || v === 'Failed' || v === 'Stopped' || v === 'StoppedAtLimit' || v === 'Pausing' || v === 'Cancelled' || v === 'BetweenRounds') return v; throw new Error(`Invalid SessionStatus for ${f}`); };
const parseCardCounts = (v: unknown, f: string): SpecCardColumnCounts => {
  const r = expectRecord(v, f);
  return { backlog: expectNumber(r['backlog'], `${f}.backlog`), in_progress: expectNumber(r['in_progress'], `${f}.in_progress`), to_test: expectNumber(r['to_test'], `${f}.to_test`), human_review: expectNumber(r['human_review'], `${f}.human_review`), done: expectNumber(r['done'], `${f}.done`), blocked: expectNumber(r['blocked'], `${f}.blocked`) };
};
function parseSpecVersionDiff(v: unknown, f: string): SpecVersionDiff {
  const r = expectRecord(v, f);
  return {
    from_version: expectNumber(r['from_version'], `${f}.from_version`), to_version: expectNumber(r['to_version'], `${f}.to_version`),
    total_added_lines: expectNumber(r['total_added_lines'], `${f}.total_added_lines`), total_removed_lines: expectNumber(r['total_removed_lines'], `${f}.total_removed_lines`),
    documents: expectArray(r['documents'], `${f}.documents`).map((d, i): SpecDocumentDiff => {
      const dr = expectRecord(d, `${f}.d[${String(i)}]`);
      return {
        path: expectString(dr['path'], `${f}.path`), status: parseDiffStatus(dr['status'], `${f}.status`),
        added_lines: expectNumber(dr['added_lines'], `${f}.added`), removed_lines: expectNumber(dr['removed_lines'], `${f}.removed`),
        lines: expectArray(dr['lines'], `${f}.lines`).map((l): SpecDiffLine => {
          const lr = expectRecord(l, `${f}.line`);
          return { kind: parseDiffKind(lr['kind'], `${f}.kind`), text: expectString(lr['text'], `${f}.text`), ...(lr['old_line'] !== undefined ? { old_line: expectNullableNumber(lr['old_line'], `${f}.old_line`) } : {}), ...(lr['new_line'] !== undefined ? { new_line: expectNullableNumber(lr['new_line'], `${f}.new_line`) } : {}) };
        }),
      };
    }),
  };
}
function parseSpecProgressReport(v: unknown, f: string): SpecProgressReport {
  const r = expectRecord(v, f);
  return {
    spec_id: expectString(r['spec_id'], `${f}.spec_id`), current_version: expectNumber(r['current_version'], `${f}.current_version`),
    card_counts: parseCardCounts(r['card_counts'], `${f}.card_counts`), total_cards: expectNumber(r['total_cards'], `${f}.total_cards`),
    done_cards: expectNumber(r['done_cards'], `${f}.done_cards`), non_done_cards: expectNumber(r['non_done_cards'], `${f}.non_done_cards`),
    all_sessions_completed: expectBoolean(r['all_sessions_completed'], `${f}.all_sessions_completed`), suggest_done: expectBoolean(r['suggest_done'], `${f}.suggest_done`),
    linked_sessions: expectArray(r['linked_sessions'], `${f}.linked_sessions`).map((s, i): SpecLinkedSessionSummary => {
      const sr = expectRecord(s, `${f}.s[${String(i)}]`);
      const sid: SessionId = expectString(sr['session_id'], `${f}.session_id`);
      return { session_id: sid, title: expectString(sr['title'], `${f}.title`), status: parseSessStatus(sr['status'], `${f}.status`), ...(sr['spec_version'] !== undefined ? { spec_version: expectNullableNumber(sr['spec_version'], `${f}.spec_version`) } : {}), card_counts: parseCardCounts(sr['card_counts'], `${f}.card_counts`), total_cards: expectNumber(sr['total_cards'], `${f}.total_cards`), done_cards: expectNumber(sr['done_cards'], `${f}.done_cards`), non_done_cards: expectNumber(sr['non_done_cards'], `${f}.non_done_cards`), updated_at_utc_ms: expectNumber(sr['updated_at_utc_ms'], `${f}.updated_at_utc_ms`) };
    }),
  };
}
function serializeSpecBody(req: CreateProjectSpecRequest | UpdateProjectSpecRequest | ImportProjectSpecRequest): string {
  const docs = req.documents;
  return JSON.stringify(docs === undefined ? req : { ...req, documents: docs === null ? null : docs.map((d) => ({ path: d.path, content: d.content })) });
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
  const turnTitle =
    rec['turn_title'] !== undefined
      ? expectNullableString(rec['turn_title'], `${field}.turn_title`)
      : null;
  const isLoopMember =
    rec['is_loop_member'] !== undefined && rec['is_loop_member'] !== null
      ? expectBoolean(rec['is_loop_member'], `${field}.is_loop_member`)
      : null;
  return {
    slot_key: expectString(rec['slot_key'], `${field}.slot_key`),
    label: expectString(rec['label'], `${field}.label`),
    description: expectString(rec['description'], `${field}.description`),
    required_output: parseNullableOutputKind(
      rec['required_output'],
      `${field}.required_output`,
    ),
    required: expectBoolean(rec['required'], `${field}.required`),
    ...(turnTitle !== null ? { turn_title: turnTitle } : {}),
    ...(isLoopMember !== null ? { is_loop_member: isLoopMember } : {}),
  };
}

function parseFlowSlotEdge(value: unknown, field: string): FlowSlotEdge {
  const rec = expectRecord(value, field);
  return {
    from_slot_key: expectString(
      rec['from_slot_key'],
      `${field}.from_slot_key`,
    ),
    to_slot_key: expectString(rec['to_slot_key'], `${field}.to_slot_key`),
  };
}

function parseFlowSlotLoopBack(
  value: unknown,
  field: string,
): FlowSlotLoopBack {
  const rec = expectRecord(value, field);
  return {
    from_slot_key: expectString(
      rec['from_slot_key'],
      `${field}.from_slot_key`,
    ),
    to_slot_key: expectString(rec['to_slot_key'], `${field}.to_slot_key`),
    label: expectString(rec['label'], `${field}.label`),
  };
}

function parseFlowTemplate(value: unknown, field: string): FlowTemplate {
  const rec = expectRecord(value, field);
  const slotEdges =
    rec['slot_edges'] !== undefined && rec['slot_edges'] !== null
      ? expectArray(rec['slot_edges'], `${field}.slot_edges`).map((item, idx) =>
          parseFlowSlotEdge(item, `${field}.slot_edges[${String(idx)}]`),
        )
      : null;
  const loopBacks =
    rec['loop_backs'] !== undefined && rec['loop_backs'] !== null
      ? expectArray(rec['loop_backs'], `${field}.loop_backs`).map((item, idx) =>
          parseFlowSlotLoopBack(item, `${field}.loop_backs[${String(idx)}]`),
        )
      : null;
  return {
    id: expectString(rec['id'], `${field}.id`),
    name: expectString(rec['name'], `${field}.name`),
    summary: expectString(rec['summary'], `${field}.summary`),
    role_slots: expectArray(rec['role_slots'], `${field}.role_slots`).map(
      (item, idx) =>
        parseFlowRoleSlot(item, `${field}.role_slots[${String(idx)}]`),
    ),
    ...(slotEdges !== null ? { slot_edges: slotEdges } : {}),
    ...(loopBacks !== null ? { loop_backs: loopBacks } : {}),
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

export function parseToolPermissions(value: unknown, field: string): ToolPermissions {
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

/** Reads a block as Rust does: an unknown way is refused, each way is kept once in the enum's order. */
export function parseAssetWorkerConfig(value: unknown, field: string): AssetWorkerConfig {
  const rec = expectRecord(value, field);
  const ways = expectArray(rec['ways'], `${field}.ways`).map((item, idx) => {
    const way = ASSET_WAYS.find((known) => known === item);
    if (way === undefined) throw new Error(`Invalid AssetWay for ${field}.ways[${String(idx)}]`);
    return way;
  });
  return {
    ways: ASSET_WAYS.filter((way) => ways.includes(way)),
    output_path: expectString(rec['output_path'], `${field}.output_path`),
    ...(rec['max_tries'] !== undefined ? { max_tries: expectNumber(rec['max_tries'], `${field}.max_tries`) } : {}),
    ...(rec['candidate_count'] !== undefined
      ? { candidate_count: expectNumber(rec['candidate_count'], `${field}.candidate_count`) }
      : {}),
    ...(rec['watch_folder'] !== undefined
      ? { watch_folder: expectNullableString(rec['watch_folder'], `${field}.watch_folder`) }
      : {}),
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
        provider: parseHarnessId(rec['provider'], `${field}.provider`),
        model: expectString(rec['model'], `${field}.model`),
        effort: parseNullableEffortId(rec['effort'], `${field}.effort`),
        system_prompt: expectString(
          rec['system_prompt'],
          `${field}.system_prompt`,
        ),
        main_prompt: expectString(rec['main_prompt'], `${field}.main_prompt`),
        tools: parseToolPermissions(rec['tools'], `${field}.tools`),
        ...(rec['asset_worker'] !== undefined && rec['asset_worker'] !== null
          ? { asset_worker: parseAssetWorkerConfig(rec['asset_worker'], `${field}.asset_worker`) }
          : {}),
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

export function parseContextMode(value: unknown, field: string): ContextMode | null {
  if (value === undefined || value === null) return null;
  if (value === 'resume' || value === 'fresh') return value;
  throw new Error(`Invalid ContextMode for ${field}`);
}

// Keyed by the generated type, so a command added to the contract fails to compile until it is listed.
const COORDINATOR_COMMAND_KINDS: Readonly<Record<CoordinatorCommandKind, true>> = {
  session_state: true, read_artifact: true, pause_session: true, resume_session: true,
  create_card: true, return_card_to_backlog: true, request_cards_step: true,
};

function isCoordinatorCommandKind(value: unknown): value is CoordinatorCommandKind {
  return typeof value === 'string' && Object.hasOwn(COORDINATOR_COMMAND_KINDS, value);
}

/** An agent definition's `coordinator_commands`: `null` when missing, and a name that is no command is refused. */
export function parseCoordinatorCommands(value: unknown, field: string): CoordinatorCommandKind[] | null {
  if (value === undefined || value === null) return null;
  return expectArray(value, field).map((item, idx) => {
    if (isCoordinatorCommandKind(item)) return item;
    throw new Error(`Invalid CoordinatorCommandKind for ${field}[${String(idx)}]`);
  });
}

export function parseDataFieldType(value: unknown, field: string): DataFieldType {
  const matched = ALL_DATA_FIELD_TYPES.find((item) => item === value);
  if (matched !== undefined) return matched;
  throw new Error(`Invalid DataFieldType for ${field}`);
}

export function parseDataFieldDef(value: unknown, field: string): DataFieldDef {
  const rec = expectRecord(value, field);
  return {
    name: expectString(rec['name'], `${field}.name`),
    field_type: parseDataFieldType(rec['field_type'], `${field}.field_type`),
    ...(rec['required'] !== undefined ? { required: expectBoolean(rec['required'], `${field}.required`) } : {}),
    ...(rec['description'] !== undefined ? { description: expectNullableString(rec['description'], `${field}.description`) } : {}),
  };
}

export function parseOutputContract(value: unknown, field: string): OutputContract {
  const rec = expectRecord(value, field);
  const kind = expectString(rec['kind'], `${field}.kind`);
  switch (kind) {
    case 'any':
      return { kind: 'any' };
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
        ...(rec['fields'] !== undefined
          ? { fields: rec['fields'] === null ? null : expectArray(rec['fields'], `${field}.fields`).map((item, idx) => parseDataFieldDef(item, `${field}.fields[${String(idx)}]`)) }
          : {}),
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
    case 'cards':
      return {
        kind: 'cards',
        placeholder_note: expectNullableString(
          rec['placeholder_note'],
          `${field}.placeholder_note`,
        ),
      };
    default:
      throw new Error(`Invalid OutputContract.kind for ${field}`);
  }
}

export function parseInvocationBudgets(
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

export function parseAgentCategory(value: unknown, field: string): AgentCategory {
  switch (value) {
    case 'None':
    case 'Cli':
    case 'Dev':
    case 'Artist':
    case 'Product':
    case 'Qa':
    case 'Research':
    case 'Writer':
      return value;
    default:
      throw new Error(`Invalid AgentCategory for ${field}`);
  }
}

function parsePlanQuotaWindow(
  value: unknown,
  field: string,
): PlanQuotaWindow {
  const rec = expectRecord(value, field);
  return {
    label: expectString(rec['label'], `${field}.label`),
    used_percent: expectNumber(rec['used_percent'], `${field}.used_percent`),
    reset_note: expectString(rec['reset_note'], `${field}.reset_note`),
  };
}

export function parseAgentBackingKind(
  value: unknown,
  field: string,
): AgentBackingKind {
  if (typeof value !== 'string') {
    throw new Error(`Invalid AgentBackingKind for ${field}`);
  }
  switch (value) {
    case 'CliHarnessClass':
    case 'ConfigFile':
      return value;
    default:
      throw new Error(`Invalid AgentBackingKind for ${field}`);
  }
}

export function parseNullableAgentBackingKind(
  value: unknown,
  field: string,
): AgentBackingKind | null {
  if (value === undefined || value === null) {
    return null;
  }
  return parseAgentBackingKind(value, field);
}

function parseAgentUiMetadata(
  value: unknown,
  field: string,
): AgentUiMetadata {
  const rec = expectRecord(value, field);
  return {
    category: parseAgentCategory(rec['category'], `${field}.category`),
    archived: expectBoolean(rec['archived'], `${field}.archived`),
    icon_glyph: expectNullableString(rec['icon_glyph'], `${field}.icon_glyph`),
    icon_color: expectNullableString(rec['icon_color'], `${field}.icon_color`),
    brain_write: expectBoolean(rec['brain_write'], `${field}.brain_write`),
    ...(typeof rec['knowledge_enabled'] === 'boolean' ? { knowledge_enabled: rec['knowledge_enabled'] } : {}),
    stop_on_repeat: expectBoolean(
      rec['stop_on_repeat'],
      `${field}.stop_on_repeat`,
    ),
    fallback_models: expectStringArray(
      rec['fallback_models'],
      `${field}.fallback_models`,
    ),
    fallback_when_judging: expectBoolean(
      rec['fallback_when_judging'],
      `${field}.fallback_when_judging`,
    ),
    quota_windows: expectArray(
      rec['quota_windows'],
      `${field}.quota_windows`,
    ).map((item, idx) =>
      parsePlanQuotaWindow(item, `${field}.quota_windows[${String(idx)}]`),
    ),
    backing_kind: parseNullableAgentBackingKind(
      rec['backing_kind'],
      `${field}.backing_kind`,
    ),
    harness_class: expectNullableString(
      rec['harness_class'],
      `${field}.harness_class`,
    ),
    config_file_path: expectNullableString(
      rec['config_file_path'],
      `${field}.config_file_path`,
    ),
    capabilities:
      rec['capabilities'] === undefined || rec['capabilities'] === null
        ? null
        : expectStringArray(rec['capabilities'], `${field}.capabilities`),
    ...(rec['context_mode'] !== undefined ? { context_mode: parseContextMode(rec['context_mode'], `${field}.context_mode`) } : {}),
    ...(rec['env_names'] !== undefined ? { env_names: rec['env_names'] === null ? null : expectStringArray(rec['env_names'], `${field}.env_names`) } : {}),
    ...(rec['sort_index'] !== undefined ? { sort_index: expectNullableNumber(rec['sort_index'], `${field}.sort_index`) } : {}),
    ...(rec['fallbacks'] !== undefined ? { fallbacks: rec['fallbacks'] === null ? null : expectArray(rec['fallbacks'], `${field}.fallbacks`).map((item, idx) => parseFallbackEntry(item, `${field}.fallbacks[${String(idx)}]`)) } : {}),
    ...(rec['plugins'] !== undefined ? { plugins: parsePluginOverrides(rec['plugins'], `${field}.plugins`) } : {}),
    ...(rec['coordinator_commands'] !== undefined ? { coordinator_commands: parseCoordinatorCommands(rec['coordinator_commands'], `${field}.coordinator_commands`) } : {}),
    ...(rec['avatar_file'] !== undefined ? { avatar_file: expectNullableString(rec['avatar_file'], `${field}.avatar_file`) } : {}),
  };
}

export function parseLoopGuard(value: unknown, field: string): LoopGuardConfig {
  const rec = expectRecord(value, field);
  return {
    ...(rec['enabled'] !== undefined ? { enabled: expectBoolean(rec['enabled'], `${field}.enabled`) } : {}),
    ...(rec['repeat_threshold'] !== undefined ? { repeat_threshold: expectNumber(rec['repeat_threshold'], `${field}.repeat_threshold`) } : {}),
  };
}

export function parseAgentProfile(value: unknown, field: string): AgentProfile {
  const rec = expectRecord(value, field);
  const rawUiMeta = rec['ui_meta'];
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
    ui_meta:
      rawUiMeta === undefined || rawUiMeta === null
        ? null
        : parseAgentUiMetadata(rawUiMeta, `${field}.ui_meta`),
    ...(rec['loop_guard'] !== undefined && rec['loop_guard'] !== null
      ? { loop_guard: parseLoopGuard(rec['loop_guard'], `${field}.loop_guard`) }
      : {}),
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

export function createSpec002ApiClient(baseUrl: string): Spec002ApiClient {
  const normalizedBase = normalizeBaseUrl(baseUrl);
  const agentRevisions = new Map<AgentId, number>();

  const recordAgentEtag = (id: AgentId, revision: number | null): void => {
    if (revision !== null) {
      agentRevisions.set(id, revision);
    }
  };

  return {
    listProjects(opts?: ListArchivedOptions): Promise<Project[]> {
      return fetchJson(
        `${normalizedBase}/api/projects${archivedQuery(opts)}`,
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
          body: JSON.stringify(serializeUpdateProjectRequest(req)),
        },
        (raw) => parseProject(raw, 'Project'),
      );
    },

    deleteProject(id: ProjectId, deleteBranches?: readonly ChosenBranch[]): Promise<void> {
      return fetchVoid(`${normalizedBase}/api/projects/${encodeURIComponent(id)}`, deleteWithBranches(deleteBranches));
    },

    async listProjectRagStrategies(
      projectId: ProjectId,
    ): Promise<RagStrategyInfo[]> {
      try {
        return await fetchJson(
          `${normalizedBase}/api/projects/${encodeURIComponent(projectId)}/rag-strategies`,
          { method: 'GET' },
          (raw) =>
            expectArray(raw, 'RagStrategyInfo[]').map((item, idx) =>
              parseRagStrategyInfo(item, `RagStrategyInfo[${String(idx)}]`),
            ),
        );
      } catch (err: unknown) {
        if (isRagFallbackError(err)) {
          return DEFAULT_RAG_STRATEGIES.map((strategy) => ({ ...strategy }));
        }
        throw err;
      }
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

    createProjectSpec(projectId, req) {
      return fetchJson(`${normalizedBase}/api/projects/${encodeURIComponent(projectId)}/specs`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: serializeSpecBody(req) }, (raw) => parseProjectSpecDetail(raw, 'ProjectSpecDetail'));
    },
    getSpec(specId) {
      return fetchJson(`${normalizedBase}/api/specs/${encodeURIComponent(specId)}`, { method: 'GET' }, (raw) => parseProjectSpecDetail(raw, 'ProjectSpecDetail'));
    },
    updateSpec(specId, req) {
      return fetchJson(`${normalizedBase}/api/specs/${encodeURIComponent(specId)}`, { method: 'PATCH', headers: { 'Content-Type': 'application/json' }, body: serializeSpecBody(req) }, (raw) => parseProjectSpecDetail(raw, 'ProjectSpecDetail'));
    },
    copySpecToProject(specId, req) {
      return fetchJson(`${normalizedBase}/api/specs/${encodeURIComponent(specId)}/copy-to-project`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(req ?? {}) }, (raw) => parseCopySpecToProjectResponse(raw, 'CopySpecToProjectResponse'));
    },
    importProjectSpec(projectId, req) {
      return fetchJson(`${normalizedBase}/api/projects/${encodeURIComponent(projectId)}/specs/import`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: serializeSpecBody(req) }, (raw) => parseProjectSpecDetail(raw, 'ProjectSpecDetail'));
    },
    diffSpecVersions(specId, verA, verB) {
      return fetchJson(`${normalizedBase}/api/specs/${encodeURIComponent(specId)}/versions/${encodeURIComponent(String(verA))}/diff/${encodeURIComponent(String(verB))}`, { method: 'GET' }, (raw) => parseSpecVersionDiff(raw, 'SpecVersionDiff'));
    },
    getSpecProgress(specId) {
      return fetchJson(`${normalizedBase}/api/specs/${encodeURIComponent(specId)}/progress`, { method: 'GET' }, (raw) => parseSpecProgressReport(raw, 'SpecProgressReport'));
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
      req: RunProjectFlowRequest,
      flowId: FlowTemplateId,
    ): Promise<StartRunResponse> {
      return fetchJson(
        `${normalizedBase}/api/projects/${encodeURIComponent(projectId)}/flows/${encodeURIComponent(flowId)}/runs`,
        {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify(req),
        },
        (raw) => parseStartRunResponse(raw, 'StartRunResponse'),
      );
    },

    listAgents(projectId?: ProjectId, opts?: ListArchivedOptions): Promise<AgentProfile[]> {
      const query =
        projectId !== undefined
          ? `?project_id=${encodeURIComponent(projectId)}${archivedQuery(opts, '&')}`
          : archivedQuery(opts);
      return fetchJson(
        `${normalizedBase}/api/agents${query}`,
        { method: 'GET' },
        (raw) =>
          expectArray(raw, 'AgentProfile[]').map((item, idx) =>
            parseAgentProfile(item, `AgentProfile[${String(idx)}]`),
          ),
      );
    },

    async createAgent(req: CreateAgentProfileRequest): Promise<AgentProfile> {
      const res = await fetchJsonWithEtag(`${normalizedBase}/api/agents`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(req) }, (raw) => parseAgentProfile(raw, 'AgentProfile'));
      recordAgentEtag(res.data.id, res.revision);
      return res.data;
    },
    async getAgent(id: AgentId): Promise<AgentProfile> {
      const res = await fetchJsonWithEtag(`${normalizedBase}/api/agents/${encodeURIComponent(id)}`, { method: 'GET' }, (raw) => parseAgentProfile(raw, 'AgentProfile'));
      recordAgentEtag(res.data.id, res.revision);
      return res.data;
    },
    async updateAgent(id: AgentId, req: UpdateAgentProfileRequest, options?: UpdateAgentRequestOptions): Promise<AgentProfile> {
      const headers: Record<string, string> = { 'Content-Type': 'application/json' };
      if (options?.ifMatchRevision !== undefined) headers['If-Match'] = `"${String(options.ifMatchRevision)}"`;
      const res = await fetchJsonWithEtag(`${normalizedBase}/api/agents/${encodeURIComponent(id)}`, { method: 'PUT', headers, body: JSON.stringify(req) }, (raw) => parseAgentProfile(raw, 'AgentProfile'));
      recordAgentEtag(res.data.id, res.revision);
      return res.data;
    },
    async deleteAgent(id: AgentId): Promise<void> {
      await fetchVoid(`${normalizedBase}/api/agents/${encodeURIComponent(id)}`, { method: 'DELETE' });
      agentRevisions.delete(id);
    },
    getAgentRevision(id: AgentId): number | null { return agentRevisions.get(id) ?? null; },

    listProjectFolders(projectId) {
      return fetchJson(`${normalizedBase}/api/projects/${encodeURIComponent(projectId)}/folders`, { method: 'GET' }, (raw) =>
        expectArray(raw, 'LinkedFolder[]').map((item, i) => parseLinkedFolder(item, `LinkedFolder[${String(i)}]`)),
      );
    },
    async createProjectFolder(projectId, req) {
      const res = await fetch(`${normalizedBase}/api/projects/${encodeURIComponent(projectId)}/folders`, {
        method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(req),
      });
      const rawText = await res.text();
      if (rawText.trim().length === 0) throw new Spec002ApiError(res.status, res.statusText || `HTTP ${String(res.status)}`, []);
      let parsed: unknown;
      try { parsed = JSON.parse(rawText); } catch (err: unknown) {
        throw new Spec002ApiError(res.status, !res.ok ? rawText : err instanceof Error ? err.message : 'Invalid JSON', []);
      }
      if ((res.ok || res.status === 409) && isRecord(parsed)) {
        const preview = tryParsePreviewRecord(parsed);
        if (preview !== null) return { kind: 'git_init_preview', preview };
      }
      if (res.ok) return { kind: 'linked', folder: parseLinkedFolder(parsed, 'LinkedFolder') };
      const detail = isRecord(parsed) && typeof parsed['detail'] === 'string' ? parsed['detail'] : isRecord(parsed) && typeof parsed['message'] === 'string' ? parsed['message'] : rawText;
      const fields = isRecord(parsed) && Array.isArray(parsed['fields']) ? parsed['fields'].map((x, i) => parseFieldValidationError(x, `fields[${String(i)}]`)) : [];
      throw new Spec002ApiError(res.status, detail, fields);
    },
    updateFolder(folderId, req) {
      return fetchJson(`${normalizedBase}/api/folders/${encodeURIComponent(folderId)}`, { method: 'PUT', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(req) }, (raw) =>
        parseLinkedFolder(raw, 'LinkedFolder'),
      );
    },
    deleteFolder(folderId) {
      return fetchVoid(`${normalizedBase}/api/folders/${encodeURIComponent(folderId)}`, { method: 'DELETE' });
    },
    listFolderBranches(folderId) {
      return fetchJson(`${normalizedBase}/api/folders/${encodeURIComponent(folderId)}/branches`, { method: 'GET' }, (raw) =>
        Array.isArray(raw) ? expectStringArray(raw, 'branches') : expectStringArray(expectRecord(raw, 'branches')['branches'], 'branches'),
      );
    },
    getFolderPreflight(folderId) {
      return fetchJson(`${normalizedBase}/api/folders/${encodeURIComponent(folderId)}/preflight`, { method: 'GET' }, (raw) =>
        parseFolderPreflightReport(raw, 'FolderPreflightReport'),
      );
    },
    previewFolderGitInit(folderId) {
      return fetchJson(`${normalizedBase}/api/folders/git-init/preview`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ folder_id: folderId }) }, (raw) =>
        parseGitInitPreview(raw, 'GitInitPreview'),
      );
    },
    initFolderGit(folderId, gitignore) {
      return fetchJson(`${normalizedBase}/api/folders/git-init`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ folder_id: folderId, confirm: true, gitignore: [...gitignore] }) }, (raw) =>
        parseLinkedFolder(raw, 'LinkedFolder'),
      );
    },
    acceptFolderPreview(folderId) {
      return fetchJson(`${normalizedBase}/api/folders/${encodeURIComponent(folderId)}/preview/accept`, { method: 'POST' }, (raw) =>
        parseLinkedFolder(raw, 'LinkedFolder'),
      );
    },
    getProjectDashboard(projectId, filter) {
      return fetchJson(`${normalizedBase}/api/projects/${encodeURIComponent(projectId)}/dashboard${dashboardQuery(filter)}`, { method: 'GET' }, (raw) => parseProjectDashboardResponse(raw));
    },
    async downloadProjectDashboardCsv(projectId, filter) {
      const res = await fetch(`${normalizedBase}/api/projects/${encodeURIComponent(projectId)}/dashboard/csv${dashboardQuery(filter)}`, { method: 'GET' });
      if (!res.ok) throw new Spec002ApiError(res.status, `The CSV could not be made (HTTP ${String(res.status)})`, []);
      return res.blob();
    },
    createProjectTile(projectId, input) {
      return fetchJson(`${normalizedBase}/api/projects/${encodeURIComponent(projectId)}/dashboard/tiles`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(input) }, (raw) => parseProjectTileDef(raw, 'ProjectTileDef'));
    },
    updateProjectTile(projectId, tileId, patch) {
      return fetchJson(`${normalizedBase}/api/projects/${encodeURIComponent(projectId)}/dashboard/tiles/${encodeURIComponent(tileId)}`, { method: 'PATCH', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(patch) }, (raw) => parseProjectTileDef(raw, 'ProjectTileDef'));
    },
    deleteProjectTile(projectId, tileId) {
      return fetchVoid(`${normalizedBase}/api/projects/${encodeURIComponent(projectId)}/dashboard/tiles/${encodeURIComponent(tileId)}`, { method: 'DELETE' });
    },
    getHomeStrip() {
      return fetchJson(`${normalizedBase}/api/dashboard/home-strip`, { method: 'GET' }, (raw) => parseHomeStripResponse(raw));
    },
  };
}

// ─── Project dashboard (FTR-PROJECTDASH) ────────────────────────────────────

/** Every measure, checked complete by the compiler. */
export const PROJECT_MEASURES: Readonly<Record<ProjectMeasure, true>> = {
  succeeded: true, duration_ms: true, tokens: true, reported_cost_usd: true, fallback_moves: true, stuck_runs: true,
  cards_done: true, cards_sent_back: true, first_try_qa_passes: true, commits: true, lines_changed: true,
};
const TILE_MODES: Readonly<Record<ProjectTileMode, true>> = { big_number: true, line: true, bars: true, table: true };
const BUCKETS: Readonly<Record<DashboardBucket, true>> = { day: true, week: true };
const VALUE_KINDS: Readonly<Record<DashboardValueKind, true>> = { number: true, list: true, text: true, boolean: true, json: true };

function dashKey<T extends string>(keys: Readonly<Record<T, true>>, value: unknown, field: string): T {
  const found = Object.keys(keys).find((k): k is T => k === value);
  if (found === undefined) throw new Error(`${field} is not a known value`);
  return found;
}

export function parseProjectTileDef(value: unknown, field: string): ProjectTileDef {
  const rec = expectRecord(value, field);
  const src = expectRecord(rec['source'], `${field}.source`);
  const source: ProjectTileSource = src['kind'] === 'pin'
    ? { kind: 'pin', pin_name: expectString(src['pin_name'], `${field}.source.pin_name`) }
    : { kind: 'measure', measure: dashKey(PROJECT_MEASURES, src['measure'], `${field}.source.measure`) };
  return {
    id: expectString(rec['id'], `${field}.id`),
    project_id: expectString(rec['project_id'], `${field}.project_id`),
    title: expectString(rec['title'], `${field}.title`),
    source,
    mode: dashKey(TILE_MODES, rec['mode'], `${field}.mode`),
    position: expectNumber(rec['position'], `${field}.position`),
  };
}

function parseSeries(value: unknown, field: string): DashboardSeries {
  const rec = expectRecord(value, field);
  const unit = expectNullableString(rec['unit'] ?? null, `${field}.unit`);
  const version = expectNullableString(rec['flow_version_id'] ?? null, `${field}.flow_version_id`);
  return {
    name: expectString(rec['name'], `${field}.name`),
    value_kind: dashKey(VALUE_KINDS, rec['value_kind'], `${field}.value_kind`),
    ...(unit === null ? {} : { unit }),
    ...(version === null ? {} : { flow_version_id: version }),
    points: expectArray(rec['points'], `${field}.points`).map((p, i) => {
      const point = expectRecord(p, `${field}.points[${String(i)}]`);
      return {
        bucket_start_utc_ms: expectNumber(point['bucket_start_utc_ms'], 'point.bucket_start_utc_ms'),
        value: expectNullableNumber(point['value'] ?? null, 'point.value'),
        sessions: expectNumber(point['sessions'], 'point.sessions'),
      };
    }),
  };
}

function parseOptions(value: unknown, field: string): DashboardFilterOption[] {
  return expectArray(value, field).map((o, i) => {
    const rec = expectRecord(o, `${field}[${String(i)}]`);
    return { id: expectString(rec['id'], 'option.id'), label: expectString(rec['label'], 'option.label') };
  });
}

/** The answer to `GET /api/projects/{id}/dashboard`. */
export function parseProjectDashboardResponse(value: unknown, field: string = 'ProjectDashboardResponse'): ProjectDashboardResponse {
  const rec = expectRecord(value, field);
  const filter = expectRecord(rec['filter'], `${field}.filter`);
  return {
    project_id: expectString(rec['project_id'], `${field}.project_id`),
    filter: dashboardFilter(filter),
    bucket: dashKey(BUCKETS, rec['bucket'], `${field}.bucket`),
    bucket_starts_utc_ms: expectArray(rec['bucket_starts_utc_ms'], `${field}.bucket_starts_utc_ms`).map((n) => expectNumber(n, 'bucket start')),
    tiles: expectArray(rec['tiles'], `${field}.tiles`).map((t, i) => {
      const view = expectRecord(t, `${field}.tiles[${String(i)}]`);
      const unit = expectNullableString(view['unit'] ?? null, 'tile.unit');
      return {
        tile: parseProjectTileDef(view['tile'], 'tile.tile'),
        ...(unit === null ? {} : { unit }),
        series: expectArray(view['series'], 'tile.series').map((s, j) => parseSeries(s, `tile.series[${String(j)}]`)),
        ...(view['other_units'] == null ? {} : { other_units: expectStringArray(view['other_units'], 'tile.other_units') }),
      };
    }),
    flows: parseOptions(rec['flows'], `${field}.flows`),
    triggers: parseOptions(rec['triggers'], `${field}.triggers`),
  };
}

function dashboardFilter(rec: Record<string, unknown>): ProjectDashboardFilter {
  const text = (k: string): string | null => expectNullableString(rec[k] ?? null, `filter.${k}`);
  const num = (k: string): number | null => expectNullableNumber(rec[k] ?? null, `filter.${k}`);
  const [flow, trigger, from, to] = [text('flow_id'), text('trigger_id'), num('from_utc_ms'), num('to_utc_ms')];
  return {
    ...(flow === null ? {} : { flow_id: flow }),
    ...(trigger === null ? {} : { trigger_id: trigger }),
    ...(from === null ? {} : { from_utc_ms: from }),
    ...(to === null ? {} : { to_utc_ms: to }),
    ...(rec['bucket'] == null ? {} : { bucket: dashKey(BUCKETS, rec['bucket'], 'filter.bucket') }),
  };
}

/** The answer to `GET /api/dashboard/home-strip`. */
export function parseHomeStripResponse(value: unknown, field: string = 'HomeStripResponse'): HomeStripResponse {
  const rec = expectRecord(value, field);
  const n = (k: string): number => expectNumber(rec[k], `${field}.${k}`);
  const cost = expectNullableNumber(rec['reported_cost_usd'] ?? null, `${field}.reported_cost_usd`);
  return {
    from_utc_ms: n('from_utc_ms'), to_utc_ms: n('to_utc_ms'), sessions: n('sessions'), succeeded: n('succeeded'), failed: n('failed'),
    cards_done: n('cards_done'), tokens: n('tokens'), duration_ms: n('duration_ms'),
    ...(cost === null ? {} : { reported_cost_usd: cost }),
    days: expectArray(rec['days'], `${field}.days`).map((d, i) => {
      const day = expectRecord(d, `${field}.days[${String(i)}]`);
      return { day_start_utc_ms: expectNumber(day['day_start_utc_ms'], 'day.day_start_utc_ms'), sessions: expectNumber(day['sessions'], 'day.sessions'), tokens: expectNumber(day['tokens'], 'day.tokens') };
    }),
  };
}

/** The query of a dashboard filter, for the dashboard and its CSV. */
export function dashboardQuery(filter: ProjectDashboardFilter): string {
  const params = new URLSearchParams();
  for (const [key, value] of Object.entries(filter)) {
    if (value !== undefined && value !== null) params.set(key, String(value));
  }
  const text = params.toString();
  return text.length === 0 ? '' : `?${text}`;
}
