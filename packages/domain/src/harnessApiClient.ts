import {
  KNOWN_AGENT_CONFIG_KEYS,
  KNOWN_AGENT_OVERRIDE_KEYS,
  extractLegacySwitchBooleans,
  isLegacySwitchWritable,
  isPluginSwitchWritable,
} from '@prometheon/contracts';
import type {
  AgentConfigFile,
  AgentConfigFileDocument,
  AgentId,
  AgentOverride,
  AgentProfile,
  ArchiveFlowResponse,
  BundledFlowImportResponse,
  DefinitionUpdate,
  DefinitionUpdates,
  DeliveryPolicy,
  EntityVersionDetail,
  EntityVersionSummary,
  ExportSecretWarning,
  FlowAgentBindingDef,
  FlowAppetitePolicy,
  FlowCodeBindingDef,
  FlowConfigFile,
  FlowConfigFileDocument,
  FlowConnectionDef,
  FlowConsumerRef,
  FlowEndpointNodeDef,
  FlowGraph,
  FlowTemplateListEntry,
  FlowId,
  FlowInputBindingDef,
  FlowLoopBindingDef,
  FlowRouterBindingDef,
  FlowSettings,
  FlowSubFlowBindingDef,
  FlowTreeBundle,
  FlowUseCountsEntry,
  HarnessCapabilities,
  HarnessCommandReport,
  HarnessCommandSpec,
  HarnessDescriptor,
  HarnessDetection,
  HarnessId,
  HarnessOverview,
  HarnessReportSection,
  ImportQuarantineReport,
  InstantiateTemplateResponse,
  InvocationPreview,
  InvocationPreviewRequest,
  LoginState,
  MultiAgentWay,
  NodeId,
  PluginListEntry,
  ReportFact,
  ReportMeter,
  ReportTone,
  RunHarnessCommandRequest,
} from '@prometheon/contracts';
import { parseContractInput, parseContractOutput } from './customAgentsClient';
import { parseFlowAppetitePolicy } from './estimateApiClient';
import { findSecretPatternMatches, hasBearerToken } from './secretScan';
import {
  parseAgentOverride,
  parseEdgeInteraction,
  parseEdgeKind,
  parseFallbackEntry,
  parseFlowDefaultPinDef,
  parseFlowGraph,
  parseFlowRepeat,
  parseFlowInputMediaKind,
  parseFlowNodeTurnTask,
  parseFlowRoundDef,
  parseFlowInterfaceDef,
  parseFlowTalkLineDef,
  parseFlowTurnDef,
  parseFlowValue,
  parseHandoffMode,
  parseLoopPolicy,
  parseNodePosition,
  parseNullableFlowGateRole,
  parsePluginOverrides,
  parseQuestionAskingPolicy,
  parseRouterBranchRule,
  parseSubFlowFields,
  parseYoloConfig,
} from './apiClient';
import {
  parseAgentBackingKind,
  parseAgentCategory,
  parseAgentProfile,
  parseAssetWorkerConfig,
  parseContextMode,
  parseCoordinatorCommands,
  parseDataFieldDef,
  parseHarnessId,
  parseInvocationBudgets,
  parseLoopGuard,
  parseNullableAgentBackingKind,
  parseNullableEffortId,
  parseOutputContract,
  parseToolPermissions,
} from './spec002ApiClient';
import { parseEntityVersionDetail, parseEntityVersionSummary } from './versionsApiClient';
import { parseCodeProgramDef } from './wireParsers';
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
  fetchVoid,
  isRecord,
  normalizeBaseUrl,
  parseHarnessModelDef,
  parseNullableOutputKind,
  parseOutputKind,
  Spec002ApiError,
} from './wireHelpers';

export type {
  ExportSecretWarning,
  ImportFlowResponse,
  ImportQuarantineReport,
  InstantiateTemplateResponse,
} from '@prometheon/contracts';

export interface ImportFlowResult {
  readonly flow: FlowGraph;
  readonly quarantine?: ImportQuarantineReport | undefined;
  /** The file's flow name when another flow had it: the daemon saved it as `Name 2` instead. */
  readonly renamed_from?: string | undefined;
}

export type FlowConfigFileDocumentWithWarnings = FlowConfigFileDocument;

export interface HarnessConfigApiClient {
  listHarnesses(): Promise<HarnessOverview[]>;
  refreshHarnesses(): Promise<HarnessOverview[]>;
  seedDefaultAgents(): Promise<AgentProfile[]>;
  getAgentConfigFile(agentId: AgentId): Promise<AgentConfigFileDocument>;
  runHarnessCommand(
    harnessId: HarnessId,
    req: RunHarnessCommandRequest,
  ): Promise<HarnessCommandReport>;
  readonly previewHarnessInvocation?: (
    harnessId: HarnessId,
    req: InvocationPreviewRequest,
  ) => Promise<InvocationPreview>;
  listFlowGraphTemplates(): Promise<FlowTemplateListEntry[]>;
  readonly getFlowConfigFile?: (
    flowId: FlowId,
  ) => Promise<FlowConfigFileDocumentWithWarnings>;
  readonly deleteFlow?: (flowId: FlowId) => Promise<void>;
  readonly duplicateFlow?: (flowId: FlowId) => Promise<FlowGraph>;
  readonly getFlowTemplateConfigFile?: (
    templateId: FlowId,
  ) => Promise<FlowConfigFileDocumentWithWarnings>;
  readonly duplicateFlowTemplate?: (templateId: FlowId) => Promise<FlowGraph>;
  readonly deleteFlowTemplate?: (templateId: FlowId) => Promise<void>;
  readonly instantiateFlowTemplate?: (
    templateId: FlowId,
    options?: { readonly name?: string | undefined },
  ) => Promise<InstantiateTemplateResponse>;
  readonly importFlowConfig?: (
    config: FlowConfigFile,
    asTemplate?: boolean,
  ) => Promise<FlowGraph>;
  readonly importFlowConfigWithReport?: (
    config: FlowConfigFile,
    asTemplate?: boolean,
  ) => Promise<ImportFlowResult>;
  readonly exportFlowConfig?: (
    flowId: FlowId,
    isTemplate?: boolean,
  ) => Promise<FlowConfigFile>;
  /** `GET /api/flows/use-counts`: per flow, the flows it runs and the flows that run it. */
  readonly getFlowUseCounts?: () => Promise<FlowUseCountsEntry[]>;
  /** Archives a created flow (or brings it back); `used_by` names the flows that still run it. */
  readonly archiveFlow?: (flowId: FlowId, archived: boolean) => Promise<ArchiveFlowResponse>;
  /** The flow with every flow it runs, as one file (`export?bundle=true`). */
  readonly exportFlowTreeBundle?: (flowId: FlowId) => Promise<FlowTreeBundle>;
  /** Imports a bundle: every flow of it, or none. */
  readonly importFlowTreeBundle?: (bundle: FlowTreeBundle) => Promise<BundledFlowImportResponse>;
  readonly importAgentConfig?: (config: AgentConfigFile) => Promise<AgentProfile>;
  readonly exportAgentConfig?: (agentId: AgentId) => Promise<AgentConfigFile>;
  /** Shipped flow templates and agents newer than the user's copy; an empty list is the normal case. */
  readonly getDefinitionUpdates?: () => Promise<DefinitionUpdates>;
  /** Installs the shipped version; the user's copy is kept in the template's history. */
  readonly installFlowTemplateUpdate?: (templateId: string) => Promise<FlowConfigFileDocument>;
  readonly installAgentUpdate?: (agentId: string) => Promise<AgentConfigFileDocument>;
  /** The kept revisions of a flow template, newest first. */
  readonly listFlowTemplateVersions?: (templateId: string) => Promise<EntityVersionSummary[]>;
  readonly restoreFlowTemplateVersion?: (templateId: string, revision: number) => Promise<EntityVersionDetail>;
}

export interface FullHarnessConfigApiClient extends HarnessConfigApiClient {
  previewHarnessInvocation(
    harnessId: HarnessId,
    req: InvocationPreviewRequest,
  ): Promise<InvocationPreview>;
  getFlowConfigFile(flowId: FlowId): Promise<FlowConfigFileDocumentWithWarnings>;
  deleteFlow(flowId: FlowId): Promise<void>;
  duplicateFlow(flowId: FlowId): Promise<FlowGraph>;
  getFlowTemplateConfigFile(
    templateId: FlowId,
  ): Promise<FlowConfigFileDocumentWithWarnings>;
  duplicateFlowTemplate(templateId: FlowId): Promise<FlowGraph>;
  deleteFlowTemplate(templateId: FlowId): Promise<void>;
  instantiateFlowTemplate(
    templateId: FlowId,
    options?: { readonly name?: string | undefined },
  ): Promise<InstantiateTemplateResponse>;
  importFlowConfig(
    config: FlowConfigFile,
    asTemplate?: boolean,
  ): Promise<FlowGraph>;
  importFlowConfigWithReport(
    config: FlowConfigFile,
    asTemplate?: boolean,
  ): Promise<ImportFlowResult>;
  exportFlowConfig(
    flowId: FlowId,
    isTemplate?: boolean,
  ): Promise<FlowConfigFile>;
  importAgentConfig(config: AgentConfigFile): Promise<AgentProfile>;
  exportAgentConfig(agentId: AgentId): Promise<AgentConfigFile>;
  getDefinitionUpdates(): Promise<DefinitionUpdates>;
  installFlowTemplateUpdate(templateId: string): Promise<FlowConfigFileDocument>;
  installAgentUpdate(agentId: string): Promise<AgentConfigFileDocument>;
  listFlowTemplateVersions(templateId: string): Promise<EntityVersionSummary[]>;
  restoreFlowTemplateVersion(templateId: string, revision: number): Promise<EntityVersionDetail>;
}

function parseDefinitionUpdateList(value: unknown, field: string): DefinitionUpdate[] {
  return expectArray(value, field).map((item, idx) => {
    const r = expectRecord(item, `${field}[${String(idx)}]`);
    return {
      id: expectString(r['id'], `${field}[${String(idx)}].id`),
      installed_version: expectNumber(r['installed_version'], `${field}[${String(idx)}].installed_version`),
      available_version: expectNumber(r['available_version'], `${field}[${String(idx)}].available_version`),
    };
  });
}

export function parseDefinitionUpdates(value: unknown, field: string): DefinitionUpdates {
  const r = expectRecord(value, field);
  return {
    flow_templates: parseDefinitionUpdateList(r['flow_templates'], `${field}.flow_templates`),
    agents: parseDefinitionUpdateList(r['agents'], `${field}.agents`),
  };
}

/** A flow template, with the plugin it comes from while that plugin is on (missing otherwise). */
function parseFlowTemplateListEntry(value: unknown, field: string): FlowTemplateListEntry {
  const pluginId = expectRecord(value, field)['source_plugin_id'];
  if (pluginId !== undefined && pluginId !== null && typeof pluginId !== 'string') {
    throw new Error(`${field}.source_plugin_id must be a string`);
  }
  const graph = parseFlowGraph(value, field);
  return typeof pluginId === 'string' ? { ...graph, source_plugin_id: pluginId } : graph;
}

function parseHarnessCommandSpec(
  value: unknown,
  field: string,
): HarnessCommandSpec {
  const rec = expectRecord(value, field);
  return {
    command: expectString(rec['command'], `${field}.command`),
    label: expectString(rec['label'], `${field}.label`),
    description: expectString(rec['description'], `${field}.description`),
    cli_args_preview: expectString(rec['cli_args_preview'], `${field}.cli_args_preview`),
    ...(rec['args'] !== undefined
      ? { args: rec['args'] === null ? null : expectStringArray(rec['args'], `${field}.args`) }
      : {}),
    ...(rec['output_parser'] !== undefined
      ? { output_parser: expectNullableString(rec['output_parser'], `${field}.output_parser`) }
      : {}),
  };
}

function parseOptionalCapability(
  value: unknown,
  field: string,
): boolean {
  if (value === undefined) return false;
  return expectBoolean(value, field);
}

function parseHarnessCapabilities(
  value: unknown,
  field: string,
): HarnessCapabilities {
  const rec = expectRecord(value, field);
  return {
    structured_stream: expectBoolean(
      rec['structured_stream'],
      `${field}.structured_stream`,
    ),
    system_prompt: expectBoolean(
      rec['system_prompt'],
      `${field}.system_prompt`,
    ),
    resume: expectBoolean(rec['resume'], `${field}.resume`),
    fork: expectBoolean(rec['fork'], `${field}.fork`),
    reasoning_stream: expectBoolean(
      rec['reasoning_stream'],
      `${field}.reasoning_stream`,
    ),
    mcp: expectBoolean(rec['mcp'], `${field}.mcp`),
    sub_agents: expectBoolean(rec['sub_agents'], `${field}.sub_agents`),
    plan_windows: expectBoolean(rec['plan_windows'], `${field}.plan_windows`),
    list_models: expectBoolean(rec['list_models'], `${field}.list_models`),
    asset_generation: expectBoolean(
      rec['asset_generation'],
      `${field}.asset_generation`,
    ),
    reasoning: parseOptionalCapability(rec['reasoning'], `${field}.reasoning`),
    session_resume: parseOptionalCapability(
      rec['session_resume'],
      `${field}.session_resume`,
    ),
    session_fork: parseOptionalCapability(
      rec['session_fork'],
      `${field}.session_fork`,
    ),
    cost_reporting: parseOptionalCapability(
      rec['cost_reporting'],
      `${field}.cost_reporting`,
    ),
    web_tools: parseOptionalCapability(rec['web_tools'], `${field}.web_tools`),
    permission_rules: parseOptionalCapability(
      rec['permission_rules'],
      `${field}.permission_rules`,
    ),
    local_model_server: parseOptionalCapability(
      rec['local_model_server'],
      `${field}.local_model_server`,
    ),
    live_tool_events: parseOptionalCapability(
      rec['live_tool_events'],
      `${field}.live_tool_events`,
    ),
    holds_tool_limits: parseOptionalCapability(
      rec['holds_tool_limits'],
      `${field}.holds_tool_limits`,
    ),
  };
}

function parseLoginState(value: unknown, field: string): LoginState {
  if (value === 'signed_in' || value === 'signed_out' || value === 'unknown') {
    return value;
  }
  throw new Error(`Invalid LoginState for ${field}`);
}

function parseHarnessDescriptor(
  value: unknown,
  field: string,
): HarnessDescriptor {
  const rec = expectRecord(value, field);
  return {
    harness_id: parseHarnessId(rec['harness_id'], `${field}.harness_id`),
    harness_class: expectString(rec['harness_class'], `${field}.harness_class`),
    display_name: expectString(rec['display_name'], `${field}.display_name`),
    binary_name: expectString(rec['binary_name'], `${field}.binary_name`),
    capabilities: parseHarnessCapabilities(
      rec['capabilities'],
      `${field}.capabilities`,
    ),
    commands: expectArray(rec['commands'], `${field}.commands`).map(
      (item, idx) =>
        parseHarnessCommandSpec(item, `${field}.commands[${String(idx)}]`),
    ),
    models: expectArray(rec['models'], `${field}.models`).map((item, idx) =>
      parseHarnessModelDef(item, `${field}.models[${String(idx)}]`),
    ),
    ...(rec['default_model'] !== undefined
      ? {
          default_model: expectNullableString(
            rec['default_model'],
            `${field}.default_model`,
          ),
        }
      : {}),
    ...(rec['install_hint'] !== undefined
      ? {
          install_hint: expectNullableString(
            rec['install_hint'],
            `${field}.install_hint`,
          ),
        }
      : {}),
    ...(rec['checked_versions'] !== undefined
      ? {
          checked_versions: expectNullableString(
            rec['checked_versions'],
            `${field}.checked_versions`,
          ),
        }
      : {}),
    ...(rec['multi_agent'] !== undefined
      ? {
          multi_agent:
            rec['multi_agent'] === null
              ? null
              : parseMultiAgentWay(rec['multi_agent'], `${field}.multi_agent`),
        }
      : {}),
  };
}

/** How a CLI is asked to use several agents of its own (the node's Multi-agent switch). */
function parseMultiAgentWay(value: unknown, field: string): MultiAgentWay {
  const rec = expectRecord(value, field);
  return {
    prompt_line: expectString(rec['prompt_line'], `${field}.prompt_line`),
    ...(rec['quota_heavy'] !== undefined
      ? { quota_heavy: expectBoolean(rec['quota_heavy'], `${field}.quota_heavy`) }
      : {}),
  };
}

function parseHarnessDetection(
  value: unknown,
  field: string,
): HarnessDetection {
  const rec = expectRecord(value, field);
  return {
    harness_id: parseHarnessId(rec['harness_id'], `${field}.harness_id`),
    installed: expectBoolean(rec['installed'], `${field}.installed`),
    ...(rec['version'] !== undefined
      ? { version: expectNullableString(rec['version'], `${field}.version`) }
      : {}),
    ...(rec['resolved_path'] !== undefined
      ? {
          resolved_path: expectNullableString(
            rec['resolved_path'],
            `${field}.resolved_path`,
          ),
        }
      : {}),
    login: parseLoginState(rec['login'], `${field}.login`),
    ...(rec['checked_versions'] !== undefined
      ? {
          checked_versions:
            rec['checked_versions'] === null
              ? null
              : expectStringArray(
                  rec['checked_versions'],
                  `${field}.checked_versions`,
                ),
        }
      : {}),
    ...(rec['checked_version_notice'] !== undefined
      ? {
          checked_version_notice: expectNullableString(
            rec['checked_version_notice'],
            `${field}.checked_version_notice`,
          ),
        }
      : {}),
  };
}

export function parseHarnessOverview(
  value: unknown,
  field: string = 'HarnessOverview',
): HarnessOverview {
  const rec = expectRecord(value, field);
  return {
    descriptor: parseHarnessDescriptor(
      rec['descriptor'],
      `${field}.descriptor`,
    ),
    detection: parseHarnessDetection(rec['detection'], `${field}.detection`),
  };
}

export function parseAgentConfigFile(
  value: unknown,
  field: string = 'AgentConfigFile',
): AgentConfigFile {
  const rec = expectRecord(value, field);
  const base: AgentConfigFile = {
    schema_version: expectNumber(
      rec['schema_version'],
      `${field}.schema_version`,
    ),
    agent_id: expectString(rec['agent_id'], `${field}.agent_id`),
    name: expectString(rec['name'], `${field}.name`),
    role: expectString(rec['role'], `${field}.role`),
    category: parseAgentCategory(rec['category'], `${field}.category`),
    harness_class: expectString(rec['harness_class'], `${field}.harness_class`),
    provider: parseHarnessId(rec['provider'], `${field}.provider`),
    model: expectString(rec['model'], `${field}.model`),
    effort: parseNullableEffortId(rec['effort'], `${field}.effort`),
    system_prompt: expectString(rec['system_prompt'], `${field}.system_prompt`),
    main_prompt: expectString(rec['main_prompt'], `${field}.main_prompt`),
    output_contract: parseOutputContract(
      rec['output_contract'],
      `${field}.output_contract`,
    ),
    tools: parseToolPermissions(rec['tools'], `${field}.tools`),
    fallback_models: expectStringArray(
      rec['fallback_models'],
      `${field}.fallback_models`,
    ),
    fallback_when_judging: expectBoolean(
      rec['fallback_when_judging'],
      `${field}.fallback_when_judging`,
    ),
    capabilities: expectStringArray(
      rec['capabilities'],
      `${field}.capabilities`,
    ),
    budgets: parseInvocationBudgets(rec['budgets'], `${field}.budgets`),
  };

  const out: AgentConfigFile = {
    ...base,
    ...(rec['backing_kind'] !== undefined
      ? {
          backing_kind: parseNullableAgentBackingKind(
            rec['backing_kind'],
            `${field}.backing_kind`,
          ),
        }
      : {}),
    ...(rec['icon_glyph'] !== undefined
      ? {
          icon_glyph: expectNullableString(
            rec['icon_glyph'],
            `${field}.icon_glyph`,
          ),
        }
      : {}),
    ...(rec['icon_color'] !== undefined
      ? {
          icon_color: expectNullableString(
            rec['icon_color'],
            `${field}.icon_color`,
          ),
        }
      : {}),
    ...(rec['definition_version'] !== undefined
      ? {
          definition_version: expectNullableNumber(
            rec['definition_version'],
            `${field}.definition_version`,
          ),
        }
      : {}),
    // Every other key of the file, so an agent imported through the UI keeps all its settings.
    ...(rec['fallbacks'] !== undefined ? { fallbacks: orNull(rec['fallbacks'], `${field}.fallbacks`, listOf(parseFallbackEntry)) } : {}),
    ...(rec['context_mode'] !== undefined ? { context_mode: parseContextMode(rec['context_mode'], `${field}.context_mode`) } : {}),
    ...(rec['env_names'] !== undefined ? { env_names: orNull(rec['env_names'], `${field}.env_names`, expectStringArray) } : {}),
    ...(rec['sort_index'] !== undefined ? { sort_index: expectNullableNumber(rec['sort_index'], `${field}.sort_index`) } : {}),
    ...(rec['runtime_kind'] !== undefined ? { runtime_kind: expectNullableString(rec['runtime_kind'], `${field}.runtime_kind`) } : {}),
    ...(rec['source_path'] !== undefined ? { source_path: expectNullableString(rec['source_path'], `${field}.source_path`) } : {}),
    ...(rec['approved_hash'] !== undefined ? { approved_hash: expectNullableString(rec['approved_hash'], `${field}.approved_hash`) } : {}),
    ...(rec['recognized_framework'] !== undefined
      ? { recognized_framework: expectNullableString(rec['recognized_framework'], `${field}.recognized_framework`) }
      : {}),
    ...(rec['custom_program_enabled'] !== undefined
      ? { custom_program_enabled: orNull(rec['custom_program_enabled'], `${field}.custom_program_enabled`, expectBoolean) }
      : {}),
    ...(rec['library_item_id'] !== undefined ? { library_item_id: expectNullableString(rec['library_item_id'], `${field}.library_item_id`) } : {}),
    ...(rec['entry_rel_path'] !== undefined ? { entry_rel_path: expectNullableString(rec['entry_rel_path'], `${field}.entry_rel_path`) } : {}),
    ...(rec['declared_env_names'] !== undefined
      ? { declared_env_names: orNull(rec['declared_env_names'], `${field}.declared_env_names`, expectStringArray) }
      : {}),
    ...(rec['declared_timeout_secs'] !== undefined
      ? { declared_timeout_secs: expectNullableNumber(rec['declared_timeout_secs'], `${field}.declared_timeout_secs`) }
      : {}),
    ...(rec['model_hint'] !== undefined ? { model_hint: expectNullableString(rec['model_hint'], `${field}.model_hint`) } : {}),
    ...(rec['declaration_hash'] !== undefined ? { declaration_hash: expectNullableString(rec['declaration_hash'], `${field}.declaration_hash`) } : {}),
    ...(rec['declared_inputs'] !== undefined
      ? { declared_inputs: orNull(rec['declared_inputs'], `${field}.declared_inputs`, listOf(parseContractInput)) }
      : {}),
    ...(rec['declared_outputs'] !== undefined
      ? { declared_outputs: orNull(rec['declared_outputs'], `${field}.declared_outputs`, listOf(parseContractOutput)) }
      : {}),
    ...(rec['loop_guard'] !== undefined ? { loop_guard: orNull(rec['loop_guard'], `${field}.loop_guard`, parseLoopGuard) } : {}),
    ...(rec['asset_worker'] !== undefined ? { asset_worker: orNull(rec['asset_worker'], `${field}.asset_worker`, parseAssetWorkerConfig) } : {}),
    ...(rec['plugins'] !== undefined ? { plugins: parsePluginOverrides(rec['plugins'], `${field}.plugins`) } : {}),
    ...(rec['coordinator_commands'] !== undefined ? { coordinator_commands: parseCoordinatorCommands(rec['coordinator_commands'], `${field}.coordinator_commands`) } : {}),
  };
  const legacySwitches = extractLegacySwitchBooleans(rec, KNOWN_AGENT_CONFIG_KEYS);
  if (Object.keys(legacySwitches).length > 0) {
    Object.assign(out, legacySwitches);
  }
  return out;
}

function orNull<T>(raw: unknown, at: string, read: (value: unknown, field: string) => T): T | null {
  return raw === null ? null : read(raw, at);
}

function listOf<T>(read: (value: unknown, field: string) => T): (value: unknown, field: string) => T[] {
  return (value, field) => expectArray(value, field).map((item, idx) => read(item, `${field}[${String(idx)}]`));
}

export function parseAgentConfigFileDocument(
  value: unknown,
  field: string,
): AgentConfigFileDocument {
  const rec = expectRecord(value, field);
  const rawConfig = rec['config'];
  return {
    agent_id: expectString(rec['agent_id'], `${field}.agent_id`),
    backing_kind: parseAgentBackingKind(
      rec['backing_kind'],
      `${field}.backing_kind`,
    ),
    harness_class: expectString(rec['harness_class'], `${field}.harness_class`),
    file_path: expectNullableString(rec['file_path'], `${field}.file_path`),
    config:
      rawConfig === undefined || rawConfig === null
        ? null
        : parseAgentConfigFile(rawConfig, `${field}.config`),
    raw_json: expectString(rec['raw_json'], `${field}.raw_json`),
    ...(rec['update_available_version'] !== undefined
      ? {
          update_available_version: expectNullableNumber(
            rec['update_available_version'],
            `${field}.update_available_version`,
          ),
        }
      : {}),
  };
}

function parseReportTone(value: unknown, field: string): ReportTone {
  if (
    value === 'neutral' ||
    value === 'good' ||
    value === 'warning' ||
    value === 'critical'
  ) {
    return value;
  }
  throw new Error(`Invalid ReportTone for ${field}`);
}

function parseReportFact(value: unknown, field: string): ReportFact {
  const rec = expectRecord(value, field);
  return {
    label: expectString(rec['label'], `${field}.label`),
    value: expectString(rec['value'], `${field}.value`),
    tone: parseReportTone(rec['tone'], `${field}.tone`),
  };
}

function parseReportMeter(value: unknown, field: string): ReportMeter {
  const rec = expectRecord(value, field);
  return {
    label: expectString(rec['label'], `${field}.label`),
    used_percent: expectNumber(rec['used_percent'], `${field}.used_percent`),
    ...(rec['resets_at_utc_ms'] !== undefined
      ? { resets_at_utc_ms: expectNullableNumber(rec['resets_at_utc_ms'], `${field}.resets_at_utc_ms`) }
      : {}),
    ...(rec['note'] !== undefined
      ? { note: expectNullableString(rec['note'], `${field}.note`) }
      : {}),
    tone: parseReportTone(rec['tone'], `${field}.tone`),
  };
}

function parseHarnessReportSection(
  value: unknown,
  field: string,
): HarnessReportSection {
  const rec = expectRecord(value, field);
  const title = expectString(rec['title'], `${field}.title`);
  switch (rec['kind']) {
    case 'facts':
      return {
        kind: 'facts',
        title,
        items: expectArray(rec['items'], `${field}.items`).map((item, idx) =>
          parseReportFact(item, `${field}.items[${String(idx)}]`),
        ),
      };
    case 'meters':
      return {
        kind: 'meters',
        title,
        meters: expectArray(rec['meters'], `${field}.meters`).map((item, idx) =>
          parseReportMeter(item, `${field}.meters[${String(idx)}]`),
        ),
      };
    case 'table':
      return {
        kind: 'table',
        title,
        columns: expectStringArray(rec['columns'], `${field}.columns`),
        rows: expectArray(rec['rows'], `${field}.rows`).map((row, idx) =>
          expectStringArray(row, `${field}.rows[${String(idx)}]`),
        ),
      };
    case 'diff':
      return { kind: 'diff', title, patch: expectString(rec['patch'], `${field}.patch`) };
    case 'text':
      return { kind: 'text', title, body: expectString(rec['body'], `${field}.body`) };
    default:
      throw new Error(`Invalid HarnessReportSection kind for ${field}`);
  }
}

export function parseInvocationPreview(
  value: unknown,
  field: string = 'InvocationPreview',
): InvocationPreview {
  const rec = expectRecord(value, field);
  return {
    program: expectString(rec['program'], `${field}.program`),
    args: expectStringArray(rec['args'], `${field}.args`),
  };
}

export function parseHarnessCommandReport(
  value: unknown,
  field: string = 'HarnessCommandReport',
): HarnessCommandReport {
  const rec = expectRecord(value, field);
  return {
    harness_id: parseHarnessId(rec['harness_id'], `${field}.harness_id`),
    command: expectString(rec['command'], `${field}.command`),
    invoked: expectString(rec['invoked'], `${field}.invoked`),
    ...(rec['exit_code'] !== undefined
      ? { exit_code: expectNullableNumber(rec['exit_code'], `${field}.exit_code`) }
      : {}),
    timed_out: expectBoolean(rec['timed_out'], `${field}.timed_out`),
    executed_at_utc_ms: expectNumber(rec['executed_at_utc_ms'], `${field}.executed_at_utc_ms`),
    sections: expectArray(rec['sections'], `${field}.sections`).map((item, idx) =>
      parseHarnessReportSection(item, `${field}.sections[${String(idx)}]`),
    ),
    raw: expectString(rec['raw'], `${field}.raw`),
  };
}

function parseFlowEndpointNodeDef(
  value: unknown,
  field: string,
): FlowEndpointNodeDef {
  const rec = expectRecord(value, field);
  return {
    node_id: expectString(rec['node_id'], `${field}.node_id`),
    label: expectString(rec['label'], `${field}.label`),
    position: parseNodePosition(rec['position'], `${field}.position`),
  };
}

export function parseFlowInputBindingDef(
  value: unknown,
  field: string,
): FlowInputBindingDef {
  const rec = expectRecord(value, field);
  return {
    node_id: expectString(rec['node_id'], `${field}.node_id`),
    label: expectString(rec['label'], `${field}.label`),
    media_kind: parseFlowInputMediaKind(
      rec['media_kind'],
      `${field}.media_kind`,
    ),
    value: parseFlowValue(rec['value'], `${field}.value`),
    turn_id: expectNullableString(rec['turn_id'], `${field}.turn_id`),
    position: parseNodePosition(rec['position'], `${field}.position`),
  };
}

function parseFlowAgentBindingDef(
  value: unknown,
  field: string,
): FlowAgentBindingDef {
  const rec = expectRecord(value, field);
  const rawOutputKind = rec['output_kind'];
  const rawConsults = rec['consult_agent_names'];
  const rawOutputGlobs = rec['output_globs'];
  const rawOverrides = rec['overrides'];
  const rawOverridePatch = rec['override_patch'];
  const rawEnabled = rec['enabled'];
  const rawTurnTasks = rec['turn_tasks'];
  return {
    node_id: expectString(rec['node_id'], `${field}.node_id`),
    label: expectString(rec['label'], `${field}.label`),
    agent_id: expectNullableString(rec['agent_id'], `${field}.agent_id`),
    ...(rawOutputKind !== undefined
      ? {
          output_kind: parseNullableOutputKind(
            rawOutputKind,
            `${field}.output_kind`,
          ),
        }
      : {}),
    turn_id: expectNullableString(rec['turn_id'], `${field}.turn_id`),
    round_id: expectNullableString(rec['round_id'], `${field}.round_id`),
    parent_loop_id: expectNullableString(
      rec['parent_loop_id'],
      `${field}.parent_loop_id`,
    ),
    gate_role: parseNullableFlowGateRole(
      rec['gate_role'],
      `${field}.gate_role`,
    ),
    consult_agent_names:
      rawConsults === undefined || rawConsults === null
        ? null
        : expectStringArray(rawConsults, `${field}.consult_agent_names`),
    ...(rawOutputGlobs !== undefined
      ? {
          output_globs:
            rawOutputGlobs === null
              ? null
              : expectStringArray(rawOutputGlobs, `${field}.output_globs`),
        }
      : {}),
    ...(rawOverrides !== undefined
      ? {
          overrides:
            rawOverrides === null
              ? null
              : parseAgentOverride(rawOverrides, `${field}.overrides`),
        }
      : {}),
    ...(rawOverridePatch !== undefined
      ? { override_patch: rawOverridePatch === null ? null : parseAgentOverride(rawOverridePatch, `${field}.override_patch`) }
      : {}),
    ...(rawEnabled !== undefined
      ? { enabled: rawEnabled === null ? null : expectBoolean(rawEnabled, `${field}.enabled`) }
      : {}),
    ...(rawTurnTasks !== undefined
      ? {
          turn_tasks:
            rawTurnTasks === null
              ? null
              : expectArray(rawTurnTasks, `${field}.turn_tasks`).map((item, idx) =>
                  parseFlowNodeTurnTask(item, `${field}.turn_tasks[${String(idx)}]`),
                ),
        }
      : {}),
    ...(rec['owned_paths'] !== undefined
      ? { owned_paths: rec['owned_paths'] === null ? null : expectStringArray(rec['owned_paths'], `${field}.owned_paths`) }
      : {}),
    ...(rec['stops_yolo'] !== undefined
      ? { stops_yolo: rec['stops_yolo'] === null ? null : expectBoolean(rec['stops_yolo'], `${field}.stops_yolo`) }
      : {}),
    position: parseNodePosition(rec['position'], `${field}.position`),
  };
}

function parseFlowLoopBindingDef(
  value: unknown,
  field: string,
): FlowLoopBindingDef {
  const rec = expectRecord(value, field);
  return {
    node_id: expectString(rec['node_id'], `${field}.node_id`),
    label: expectString(rec['label'], `${field}.label`),
    turn_id: expectNullableString(rec['turn_id'], `${field}.turn_id`),
    round_id: expectNullableString(rec['round_id'], `${field}.round_id`),
    member_node_ids: expectStringArray(
      rec['member_node_ids'],
      `${field}.member_node_ids`,
    ),
    policy: parseLoopPolicy(rec['policy'], `${field}.policy`),
    position: parseNodePosition(rec['position'], `${field}.position`),
  };
}

function parseFlowRouterBindingDef(value: unknown, field: string): FlowRouterBindingDef {
  const rec = expectRecord(value, field);
  const rawRoutes = rec['routes'];
  const rawEnabled = rec['enabled'];
  return {
    node_id: expectString(rec['node_id'], `${field}.node_id`),
    label: expectString(rec['label'], `${field}.label`),
    turn_id: expectNullableString(rec['turn_id'], `${field}.turn_id`),
    round_id: expectNullableString(rec['round_id'], `${field}.round_id`),
    parent_loop_id: expectNullableString(rec['parent_loop_id'], `${field}.parent_loop_id`),
    route_field: expectNullableString(rec['route_field'], `${field}.route_field`),
    ...(rawRoutes !== undefined && rawRoutes !== null
      ? { routes: expectArray(rawRoutes, `${field}.routes`).map((item, idx) => parseRouterBranchRule(item, `${field}.routes[${String(idx)}]`)) }
      : {}),
    position: parseNodePosition(rec['position'], `${field}.position`),
    ...(rawEnabled !== undefined ? { enabled: rawEnabled === null ? null : expectBoolean(rawEnabled, `${field}.enabled`) } : {}),
  };
}

function parseFlowConnectionDef(
  value: unknown,
  field: string,
): FlowConnectionDef {
  const rec = expectRecord(value, field);
  const rawIsDefault = rec['is_default'];
  const rawFanOut = rec['fan_out'];
  const rawHandoffMode = rec['handoff_mode'];
  return {
    id: expectString(rec['id'], `${field}.id`),
    from_node: expectString(rec['from_node'], `${field}.from_node`),
    from_port: expectString(rec['from_port'], `${field}.from_port`),
    to_node: expectString(rec['to_node'], `${field}.to_node`),
    to_port: expectString(rec['to_port'], `${field}.to_port`),
    kind: parseEdgeKind(rec['kind'], `${field}.kind`),
    interaction: parseEdgeInteraction(rec['interaction'], `${field}.interaction`),
    ...(rec['when'] !== undefined ? { when: expectNullableString(rec['when'], `${field}.when`) } : {}),
    ...(rawIsDefault !== undefined ? { is_default: rawIsDefault === null ? null : expectBoolean(rawIsDefault, `${field}.is_default`) } : {}),
    ...(rawFanOut !== undefined ? { fan_out: rawFanOut === null ? null : expectBoolean(rawFanOut, `${field}.fan_out`) } : {}),
    ...(rawHandoffMode !== undefined
      ? { handoff_mode: rawHandoffMode === null ? null : parseHandoffMode(rawHandoffMode, `${field}.handoff_mode`) }
      : {}),
  };
}

/** Every delivery policy, keyed so the compiler refuses this list when the union changes. */
const DELIVERY_POLICIES: { readonly [K in DeliveryPolicy]: true } = {
  AfterEachCard: true, AfterEachRoundIntegration: true, AfterFinalTurn: true, Manual: true,
};

function isDeliveryPolicy(value: string): value is DeliveryPolicy {
  return Object.hasOwn(DELIVERY_POLICIES, value);
}

function parseFlowSettings(value: unknown, field: string): FlowSettings {
  const rec = expectRecord(value, field);
  const maxRounds = rec['max_rounds'];
  const delivery = rec['delivery_policy'];
  const author = rec['commit_author_mode'];
  return {
    ...parseYoloConfig(rec, field),
    ...(maxRounds !== undefined ? { max_rounds: expectNullableNumber(maxRounds, `${field}.max_rounds`) } : {}),
    ...(delivery !== undefined
      ? {
          delivery_policy:
            delivery === null || (typeof delivery === 'string' && isDeliveryPolicy(delivery))
              ? delivery
              : invalid(`DeliveryPolicy for ${field}.delivery_policy`),
        }
      : {}),
    ...(author !== undefined
      ? {
          commit_author_mode:
            author === null || author === 'KeepAgentName' || author === 'UseGitConfig'
              ? author
              : invalid(`CommitAuthorMode for ${field}.commit_author_mode`),
        }
      : {}),
  };
}

function invalid(what: string): never {
  throw new Error(`Invalid ${what}`);
}

function parseFlowCodeBindingDef(value: unknown, field: string): FlowCodeBindingDef {
  const rec = expectRecord(value, field);
  const language = rec['language'];
  const enabled = rec['enabled'];
  return {
    node_id: expectString(rec['node_id'], `${field}.node_id`),
    label: expectString(rec['label'], `${field}.label`),
    language: language === 'Python' || language === 'Shell' ? language : invalid(`CodeLanguage for ${field}.language`),
    script: expectString(rec['script'], `${field}.script`),
    output_kind: parseOutputKind(rec['output_kind'], `${field}.output_kind`),
    ...(rec['writes_code'] !== undefined ? { writes_code: expectBoolean(rec['writes_code'], `${field}.writes_code`) } : {}),
    ...(rec['timeout_secs'] !== undefined ? { timeout_secs: expectNumber(rec['timeout_secs'], `${field}.timeout_secs`) } : {}),
    ...(rec['env_names'] !== undefined ? { env_names: expectStringArray(rec['env_names'], `${field}.env_names`) } : {}),
    ...(rec['reviewed'] !== undefined ? { reviewed: expectBoolean(rec['reviewed'], `${field}.reviewed`) } : {}),
    ...(rec['data_fields'] !== undefined && rec['data_fields'] !== null
      ? { data_fields: expectArray(rec['data_fields'], `${field}.data_fields`).map((item, idx) => parseDataFieldDef(item, `${field}.data_fields[${String(idx)}]`)) }
      : {}),
    ...(rec['program'] !== undefined && rec['program'] !== null ? { program: parseCodeProgramDef(rec['program'], `${field}.program`) } : {}),
    ...(rec['turn_id'] !== undefined ? { turn_id: expectNullableString(rec['turn_id'], `${field}.turn_id`) } : {}),
    ...(rec['round_id'] !== undefined ? { round_id: expectNullableString(rec['round_id'], `${field}.round_id`) } : {}),
    ...(rec['parent_loop_id'] !== undefined
      ? { parent_loop_id: expectNullableString(rec['parent_loop_id'], `${field}.parent_loop_id`) }
      : {}),
    position: parseNodePosition(rec['position'], `${field}.position`),
    ...(enabled !== undefined ? { enabled: enabled === null ? null : expectBoolean(enabled, `${field}.enabled`) } : {}),
  };
}

function parseFlowSubFlowBindingDef(value: unknown, field: string): FlowSubFlowBindingDef {
  const rec = expectRecord(value, field);
  const enabled = rec['enabled'];
  return {
    node_id: expectString(rec['node_id'], `${field}.node_id`),
    label: expectString(rec['label'], `${field}.label`),
    ...parseSubFlowFields(rec, field),
    ...(rec['turn_id'] !== undefined ? { turn_id: expectNullableString(rec['turn_id'], `${field}.turn_id`) } : {}),
    ...(rec['round_id'] !== undefined ? { round_id: expectNullableString(rec['round_id'], `${field}.round_id`) } : {}),
    ...(rec['parent_loop_id'] !== undefined
      ? { parent_loop_id: expectNullableString(rec['parent_loop_id'], `${field}.parent_loop_id`) }
      : {}),
    position: parseNodePosition(rec['position'], `${field}.position`),
    ...(enabled !== undefined ? { enabled: enabled === null ? null : expectBoolean(enabled, `${field}.enabled`) } : {}),
  };
}

/** The UI's type holds an appetite only with all four numbers (the daemon fills a missing one). */
function parseFlowFileAppetite(value: unknown, field: string): FlowAppetitePolicy {
  const rec = expectRecord(value, field);
  for (const key of ['small_minutes', 'medium_minutes', 'large_minutes', 'overflow_ratio']) {
    if (rec[key] === undefined) {
      throw new Error(`Missing ${field}.${key}: give all four numbers of the appetite`);
    }
  }
  return parseFlowAppetitePolicy(rec, field);
}

export function parseFlowConfigFile(
  value: unknown,
  field: string = 'FlowConfigFile',
): FlowConfigFile {
  const rec = expectRecord(value, field);
  const rawRouters = rec['routers'];
  const rawTalkLines = rec['talk_lines'];
  const rawPrerequisites = rec['prerequisites'];
  const rawSortIndex = rec['sort_index'];
  const rawSettings = rec['settings'];
  const rawAppetite = rec['appetite'];
  const rawDefaultPins = rec['default_pins'];
  const rawRepeat = rec['repeat'];
  const rawInterface = rec['interface'];
  const rawCodeNodes = rec['code_nodes'];
  const rawSubflowNodes = rec['subflow_nodes'];
  return {
    schema_version: expectNumber(rec['schema_version'], `${field}.schema_version`),
    flow_id: expectString(rec['flow_id'], `${field}.flow_id`),
    name: expectString(rec['name'], `${field}.name`),
    description: expectString(rec['description'], `${field}.description`),
    is_template: expectBoolean(rec['is_template'], `${field}.is_template`),
    template_badge: expectNullableString(rec['template_badge'], `${field}.template_badge`),
    engine_class: expectString(rec['engine_class'], `${field}.engine_class`),
    start_node: parseFlowEndpointNodeDef(rec['start_node'], `${field}.start_node`),
    end_node: parseFlowEndpointNodeDef(rec['end_node'], `${field}.end_node`),
    rounds:
      rec['rounds'] === undefined || rec['rounds'] === null
        ? []
        : expectArray(rec['rounds'], `${field}.rounds`).map((item, idx) =>
            parseFlowRoundDef(item, `${field}.rounds[${String(idx)}]`),
          ),
    turns: expectArray(rec['turns'], `${field}.turns`).map((item, idx) =>
      parseFlowTurnDef(item, `${field}.turns[${String(idx)}]`),
    ),
    inputs: expectArray(rec['inputs'], `${field}.inputs`).map((item, idx) =>
      parseFlowInputBindingDef(item, `${field}.inputs[${String(idx)}]`),
    ),
    agents: expectArray(rec['agents'], `${field}.agents`).map((item, idx) =>
      parseFlowAgentBindingDef(item, `${field}.agents[${String(idx)}]`),
    ),
    loops: expectArray(rec['loops'], `${field}.loops`).map((item, idx) =>
      parseFlowLoopBindingDef(item, `${field}.loops[${String(idx)}]`),
    ),
    ...(rawRouters !== undefined
      ? {
          routers:
            rawRouters === null
              ? null
              : expectArray(rawRouters, `${field}.routers`).map((item, idx) =>
                  parseFlowRouterBindingDef(item, `${field}.routers[${String(idx)}]`),
                ),
        }
      : {}),
    ...(rawCodeNodes !== undefined
      ? {
          code_nodes:
            rawCodeNodes === null
              ? null
              : expectArray(rawCodeNodes, `${field}.code_nodes`).map((item, idx) =>
                  parseFlowCodeBindingDef(item, `${field}.code_nodes[${String(idx)}]`),
                ),
        }
      : {}),
    ...(rawSubflowNodes !== undefined
      ? {
          subflow_nodes:
            rawSubflowNodes === null
              ? null
              : expectArray(rawSubflowNodes, `${field}.subflow_nodes`).map((item, idx) =>
                  parseFlowSubFlowBindingDef(item, `${field}.subflow_nodes[${String(idx)}]`),
                ),
        }
      : {}),
    connections: expectArray(rec['connections'], `${field}.connections`).map(
      (item, idx) => parseFlowConnectionDef(item, `${field}.connections[${String(idx)}]`),
    ),
    ...(rawTalkLines !== undefined
      ? {
          talk_lines:
            rawTalkLines === null
              ? null
              : expectArray(rawTalkLines, `${field}.talk_lines`).map((item, idx) =>
                  parseFlowTalkLineDef(item, `${field}.talk_lines[${String(idx)}]`),
                ),
        }
      : {}),
    ...(rawPrerequisites !== undefined
      ? { prerequisites: rawPrerequisites === null ? null : expectStringArray(rawPrerequisites, `${field}.prerequisites`) }
      : {}),
    ...(rawSortIndex !== undefined ? { sort_index: expectNullableNumber(rawSortIndex, `${field}.sort_index`) } : {}),
    ...(rawSettings !== undefined
      ? { settings: rawSettings === null ? null : parseFlowSettings(rawSettings, `${field}.settings`) }
      : {}),
    ...(rec['definition_version'] !== undefined
      ? { definition_version: expectNullableNumber(rec['definition_version'], `${field}.definition_version`) }
      : {}),
    ...(rec['default_responder_agent_id'] !== undefined
      ? { default_responder_agent_id: expectNullableString(rec['default_responder_agent_id'], `${field}.default_responder_agent_id`) }
      : {}),
    ...(rec['question_policy'] !== undefined
      ? { question_policy: parseQuestionAskingPolicy(rec['question_policy'], `${field}.question_policy`) }
      : {}),
    ...(rec['max_questions_per_asking'] !== undefined
      ? { max_questions_per_asking: expectNullableNumber(rec['max_questions_per_asking'], `${field}.max_questions_per_asking`) }
      : {}),
    // The flow's own minutes per size: dropped here, an import through the UI lost them.
    ...(rawAppetite !== undefined
      ? { appetite: rawAppetite === null ? null : parseFlowFileAppetite(rawAppetite, `${field}.appetite`) }
      : {}),
    ...(rawDefaultPins !== undefined
      ? {
          default_pins:
            rawDefaultPins === null
              ? null
              : expectArray(rawDefaultPins, `${field}.default_pins`).map((item, idx) =>
                  parseFlowDefaultPinDef(item, `${field}.default_pins[${String(idx)}]`),
                ),
        }
      : {}),
    ...(rawRepeat !== undefined
      ? { repeat: rawRepeat === null ? null : parseFlowRepeat(rawRepeat, `${field}.repeat`) }
      : {}),
    ...(rawInterface !== undefined
      ? { interface: rawInterface === null ? null : parseFlowInterfaceDef(rawInterface, `${field}.interface`) }
      : {}),
    ...(rec['archived_at_utc_ms'] !== undefined
      ? { archived_at_utc_ms: expectNullableNumber(rec['archived_at_utc_ms'], `${field}.archived_at_utc_ms`) }
      : {}),
  };
}

function collectSecretWarningsForText(
  location: string,
  text: string | null | undefined,
  out: ExportSecretWarning[],
): void {
  if (text === undefined || text === null || text.length === 0) return;
  const patterns = [...findSecretPatternMatches(text)];
  if (hasBearerToken(text) && !patterns.includes('bearer-token')) {
    patterns.push('bearer-token');
  }
  for (const patternId of patterns) {
    out.push({
      location,
      pattern_id: patternId,
      message: `Possible credential pattern (${patternId}) detected in ${location}.`,
    });
  }
}

export function scanFlowConfigExportWarnings(
  config: FlowConfigFile,
): readonly ExportSecretWarning[] {
  const warnings: ExportSecretWarning[] = [];
  collectSecretWarningsForText('description', config.description, warnings);
  for (const turn of config.turns) {
    collectSecretWarningsForText(`turns.${turn.id}.description`, turn.description, warnings);
  }
  for (const input of config.inputs) {
    if (typeof input.value === 'object' && input.value !== null) {
      if ('Text' in input.value && input.value.Text !== undefined) {
        collectSecretWarningsForText(`inputs.${input.node_id}.value.Text`, input.value.Text, warnings);
      } else if ('Json' in input.value && input.value.Json !== undefined) {
        collectSecretWarningsForText(`inputs.${input.node_id}.value.Json`, JSON.stringify(input.value.Json), warnings);
      }
    }
  }
  for (const agent of config.agents) {
    for (const [layer, ov] of [
      ['overrides', agent.overrides],
      ['override_patch', agent.override_patch],
    ] as const) {
      if (ov === undefined || ov === null) continue;
      collectSecretWarningsForText(`agents.${agent.node_id}.${layer}.system_prompt`, ov.system_prompt, warnings);
      collectSecretWarningsForText(`agents.${agent.node_id}.${layer}.main_prompt`, ov.main_prompt, warnings);
      if (ov.env_names !== undefined && ov.env_names !== null && ov.env_names.length > 0) {
        collectSecretWarningsForText(`agents.${agent.node_id}.${layer}.env_names`, ov.env_names.join('\n'), warnings);
      }
    }
    for (const task of agent.turn_tasks ?? []) {
      collectSecretWarningsForText(`agents.${agent.node_id}.turn_tasks.${task.turn_id}.task_prompt`, task.task_prompt, warnings);
    }
  }
  for (const code of config.code_nodes ?? []) {
    collectSecretWarningsForText(`code_nodes.${code.node_id}.script`, code.script, warnings);
    const args = code.program?.args ?? [];
    if (args.length > 0) collectSecretWarningsForText(`code_nodes.${code.node_id}.program.args`, args.join('\n'), warnings);
    for (const input of code.program?.inputs ?? []) {
      if (input.value === undefined || input.value === null) continue;
      const shown = typeof input.value === 'string' ? input.value : JSON.stringify(input.value);
      collectSecretWarningsForText(`code_nodes.${code.node_id}.program.inputs.${input.name}.value`, shown, warnings);
    }
  }
  for (const sub of config.subflow_nodes ?? []) {
    collectSecretWarningsForText(`subflow_nodes.${sub.node_id}.input_template`, sub.input_template, warnings);
    for (const given of sub.given_bindings ?? []) {
      const text = given.value.from === 'text' ? given.value.text : null;
      collectSecretWarningsForText(`subflow_nodes.${sub.node_id}.given_bindings.${given.name}`, text, warnings);
    }
  }
  for (const conn of config.connections) {
    collectSecretWarningsForText(`connections.${conn.id}.when`, conn.when, warnings);
  }
  return warnings;
}

export function deriveQuarantineReportFromFlowConfig(
  config: FlowConfigFile,
  flow?: FlowGraph,
  knownAgents?: readonly AgentProfile[],
  installedPlugins?: readonly PluginListEntry[],
): ImportQuarantineReport {
  const unreviewedCodeNodeIds: NodeId[] = [];
  const requestedWriteSwitchNodeIds: NodeId[] = [];
  const requiredEnvNames: string[] = [];
  const seenEnv = new Set<string>();
  const agentById = new Map<AgentId, AgentProfile>((knownAgents ?? []).map((a) => [a.id, a]));
  const isUnreviewedCustom = (agentId: AgentId | null | undefined): boolean => {
    const p = agentId != null ? agentById.get(agentId) : undefined;
    return p?.runtime.runtime_kind === 'custom_program' && (!p.runtime.enabled || p.runtime.approved_hash == null);
  };
  const hasEnabledWriteSwitch = (ov: AgentOverride | null | undefined): boolean => {
    if (ov == null) return false;
    const inPlugins = Object.entries(ov.plugins ?? {}).some(([pid, p]) =>
      Object.entries(p.switches ?? {}).some(
        ([sid, v]) => v && isPluginSwitchWritable(installedPlugins, pid, sid),
      ),
    );
    if (inPlugins) return true;
    const legacy = extractLegacySwitchBooleans(ov, KNOWN_AGENT_OVERRIDE_KEYS);
    return Object.entries(legacy).some(
      ([k, v]) => v && isLegacySwitchWritable(installedPlugins, k),
    );
  };
  for (const agent of config.agents) {
    if (isUnreviewedCustom(agent.agent_id)) unreviewedCodeNodeIds.push(agent.node_id);
    if (hasEnabledWriteSwitch(agent.overrides) || hasEnabledWriteSwitch(agent.override_patch)) {
      requestedWriteSwitchNodeIds.push(agent.node_id);
    }
    for (const rawName of [...(agent.overrides?.env_names ?? []), ...(agent.override_patch?.env_names ?? [])]) {
      const trimmed = rawName.trim();
      if (trimmed.length > 0 && !trimmed.includes('=') && !seenEnv.has(trimmed)) {
        seenEnv.add(trimmed);
        requiredEnvNames.push(trimmed);
      }
    }
  }
  for (const node of flow?.nodes ?? []) {
    if ('Agent' in node.kind && node.ui_meta?.enabled === false && !unreviewedCodeNodeIds.includes(node.id) && isUnreviewedCustom(node.kind.Agent.agent_id)) {
      unreviewedCodeNodeIds.push(node.id);
    }
  }
  return {
    unreviewed_code_node_ids: unreviewedCodeNodeIds,
    requested_write_switch_node_ids: requestedWriteSwitchNodeIds,
    required_env_names: requiredEnvNames,
  };
}

export function hasQuarantineItems(report: ImportQuarantineReport | undefined): boolean {
  if (report === undefined) return false;
  return (
    report.unreviewed_code_node_ids.length > 0 ||
    report.requested_write_switch_node_ids.length > 0 ||
    report.required_env_names.length > 0 ||
    (report.unresolved_agent_names?.length ?? 0) > 0
  );
}

function parseExportSecretWarning(value: unknown, field: string): ExportSecretWarning {
  const rec = expectRecord(value, field);
  return {
    location: expectString(rec['location'], `${field}.location`),
    pattern_id: expectString(rec['pattern_id'], `${field}.pattern_id`),
    message: expectString(rec['message'], `${field}.message`),
  };
}

function parseImportQuarantineReport(value: unknown, field: string): ImportQuarantineReport {
  const rec = expectRecord(value, field);
  const rawUnresolved = rec['unresolved_agent_names'];
  return {
    unreviewed_code_node_ids: expectStringArray(rec['unreviewed_code_node_ids'], `${field}.unreviewed_code_node_ids`),
    requested_write_switch_node_ids: expectStringArray(rec['requested_write_switch_node_ids'], `${field}.requested_write_switch_node_ids`),
    required_env_names: expectStringArray(rec['required_env_names'], `${field}.required_env_names`),
    ...(rawUnresolved !== undefined && rawUnresolved !== null
      ? { unresolved_agent_names: expectStringArray(rawUnresolved, `${field}.unresolved_agent_names`) }
      : {}),
  };
}

function parseFlowConsumerRefs(value: unknown, field: string): FlowConsumerRef[] {
  return expectArray(value, field).map((item, idx) => {
    const rec = expectRecord(item, `${field}[${String(idx)}]`);
    return {
      flow_id: expectString(rec['flow_id'], `${field}.flow_id`),
      name: expectString(rec['name'], `${field}.name`),
      is_template: expectBoolean(rec['is_template'], `${field}.is_template`),
      direct: expectBoolean(rec['direct'], `${field}.direct`),
    };
  });
}

function parseFlowTreeBundle(value: unknown, field: string): FlowTreeBundle {
  const rec = expectRecord(value, field);
  const rawWarnings = rec['secret_warnings'];
  return {
    schema_version: expectNumber(rec['schema_version'], `${field}.schema_version`),
    root_flow_id: expectString(rec['root_flow_id'], `${field}.root_flow_id`),
    flows: expectArray(rec['flows'], `${field}.flows`).map((item, idx) => parseFlowConfigFile(item, `${field}.flows[${String(idx)}]`)),
    secret_warnings: rawWarnings === undefined || rawWarnings === null ? [] : expectArray(rawWarnings, `${field}.secret_warnings`).map((item, idx) => parseExportSecretWarning(item, `${field}.secret_warnings[${String(idx)}]`)),
  };
}

function parseBundledFlowImportResponse(value: unknown, field: string): BundledFlowImportResponse {
  const rec = expectRecord(value, field);
  return {
    flow: parseFlowGraph(rec['flow'], `${field}.flow`),
    flows: expectArray(rec['flows'], `${field}.flows`).map((item, idx) => {
      const at = `${field}.flows[${String(idx)}]`;
      const entry = expectRecord(item, at);
      const remap = entry['remap'];
      return {
        flow_id: expectString(entry['flow_id'], `${at}.flow_id`),
        name: expectString(entry['name'], `${at}.name`),
        quarantine: parseImportQuarantineReport(entry['quarantine'], `${at}.quarantine`),
        ...(isRecord(remap)
          ? { remap: { from_flow_id: expectString(remap['from_flow_id'], `${at}.remap.from_flow_id`), to_flow_id: expectString(remap['to_flow_id'], `${at}.remap.to_flow_id`), from_name: expectString(remap['from_name'], `${at}.remap.from_name`), to_name: expectString(remap['to_name'], `${at}.remap.to_name`) } }
          : {}),
      };
    }),
  };
}

function parseImportFlowResult(value: unknown, config: FlowConfigFile): ImportFlowResult {
  if (isRecord(value) && value['flow'] !== undefined) {
    const flow = parseFlowGraph(value['flow'], 'ImportFlowResult.flow');
    const rawQ = value['quarantine'];
    const quarantine = rawQ !== undefined && rawQ !== null
      ? parseImportQuarantineReport(rawQ, 'ImportFlowResult.quarantine')
      : deriveQuarantineReportFromFlowConfig(config, flow);
    const renamedFrom = value['renamed_from'];
    return {
      flow,
      quarantine,
      ...(typeof renamedFrom === 'string' && renamedFrom !== '' ? { renamed_from: renamedFrom } : {}),
    };
  }
  const flow = parseFlowGraph(value, 'FlowGraph');
  return { flow, quarantine: deriveQuarantineReportFromFlowConfig(config, flow) };
}

export function parseFlowConfigFileDocument(
  value: unknown,
  field: string = 'FlowConfigFileDocument',
): FlowConfigFileDocumentWithWarnings {
  const rec = expectRecord(value, field);
  const rawWarnings = rec['secret_warnings'];
  return {
    flow_id: expectString(rec['flow_id'], `${field}.flow_id`),
    is_template: expectBoolean(rec['is_template'], `${field}.is_template`),
    engine_class: expectString(rec['engine_class'], `${field}.engine_class`),
    file_path: expectString(rec['file_path'], `${field}.file_path`),
    config: parseFlowConfigFile(rec['config'], `${field}.config`),
    raw_json: expectString(rec['raw_json'], `${field}.raw_json`),
    ...(rawWarnings !== undefined && rawWarnings !== null
      ? { secret_warnings: expectArray(rawWarnings, `${field}.secret_warnings`).map((item, idx) => parseExportSecretWarning(item, `${field}.secret_warnings[${String(idx)}]`)) }
      : {}),
    ...(rec['source_plugin_id'] !== undefined
      ? { source_plugin_id: expectNullableString(rec['source_plugin_id'], `${field}.source_plugin_id`) }
      : {}),
    ...(rec['update_available_version'] !== undefined
      ? { update_available_version: expectNullableNumber(rec['update_available_version'], `${field}.update_available_version`) }
      : {}),
  };
}

function parseInstantiateTemplateResponse(
  value: unknown,
  field: string,
): InstantiateTemplateResponse {
  const rec = expectRecord(value, field);
  return {
    flow: parseFlowGraph(rec['flow'], `${field}.flow`),
    created_agents: expectArray(
      rec['created_agents'],
      `${field}.created_agents`,
    ).map((item, idx) =>
      parseAgentProfile(item, `${field}.created_agents[${String(idx)}]`),
    ),
    reused_agent_ids: expectStringArray(
      rec['reused_agent_ids'],
      `${field}.reused_agent_ids`,
    ),
  };
}

export function createHarnessConfigApiClient(
  baseUrl: string,
): FullHarnessConfigApiClient {
  const normalizedBase = normalizeBaseUrl(baseUrl);

  return {
    listHarnesses(): Promise<HarnessOverview[]> {
      return fetchJson(
        `${normalizedBase}/api/harnesses`,
        { method: 'GET' },
        (raw) =>
          expectArray(raw, 'HarnessOverview[]').map((item, idx) =>
            parseHarnessOverview(item, `HarnessOverview[${String(idx)}]`),
          ),
      );
    },

    refreshHarnesses(): Promise<HarnessOverview[]> {
      return fetchJson(
        `${normalizedBase}/api/harnesses/refresh`,
        { method: 'POST' },
        (raw) =>
          expectArray(raw, 'HarnessOverview[]').map((item, idx) =>
            parseHarnessOverview(item, `HarnessOverview[${String(idx)}]`),
          ),
      );
    },

    seedDefaultAgents(): Promise<AgentProfile[]> {
      return fetchJson(
        `${normalizedBase}/api/agents/seed-defaults`,
        { method: 'POST' },
        (raw) =>
          expectArray(raw, 'AgentProfile[]').map((item, idx) =>
            parseAgentProfile(item, `AgentProfile[${String(idx)}]`),
          ),
      );
    },

    getAgentConfigFile(agentId: AgentId): Promise<AgentConfigFileDocument> {
      return fetchJson(
        `${normalizedBase}/api/agents/${encodeURIComponent(agentId)}/config-file`,
        { method: 'GET' },
        (raw) =>
          parseAgentConfigFileDocument(raw, 'AgentConfigFileDocument'),
      );
    },

    runHarnessCommand(
      harnessId: HarnessId,
      req: RunHarnessCommandRequest,
    ): Promise<HarnessCommandReport> {
      return fetchJson(
        `${normalizedBase}/api/harnesses/${encodeURIComponent(harnessId)}/commands`,
        {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ command: req.command }),
        },
        (raw) => parseHarnessCommandReport(raw, 'HarnessCommandReport'),
      );
    },

    previewHarnessInvocation(
      harnessId: HarnessId,
      req: InvocationPreviewRequest,
    ): Promise<InvocationPreview> {
      return fetchJson(
        `${normalizedBase}/api/harnesses/${encodeURIComponent(harnessId)}/invocation-preview`,
        {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify(req),
        },
        (raw) => parseInvocationPreview(raw, 'InvocationPreview'),
      );
    },

    listFlowGraphTemplates(): Promise<FlowTemplateListEntry[]> {
      return fetchJson(
        `${normalizedBase}/api/flow-graph-templates`,
        { method: 'GET' },
        (raw) =>
          expectArray(raw, 'FlowTemplateListEntry[]').map((item, idx) =>
            parseFlowTemplateListEntry(item, `FlowTemplateListEntry[${String(idx)}]`),
          ),
      );
    },

    getFlowConfigFile(flowId: FlowId): Promise<FlowConfigFileDocumentWithWarnings> {
      return fetchJson(
        `${normalizedBase}/api/flows/${encodeURIComponent(flowId)}/config-file`,
        { method: 'GET' },
        (raw) => parseFlowConfigFileDocument(raw, 'FlowConfigFileDocument'),
      );
    },

    deleteFlow(flowId: FlowId): Promise<void> {
      return fetchVoid(
        `${normalizedBase}/api/flows/${encodeURIComponent(flowId)}`,
        { method: 'DELETE' },
      );
    },

    duplicateFlow(flowId: FlowId): Promise<FlowGraph> {
      return fetchJson(
        `${normalizedBase}/api/flows/${encodeURIComponent(flowId)}/duplicate`,
        { method: 'POST' },
        (raw) => parseFlowGraph(raw, 'FlowGraph'),
      );
    },

    getFlowTemplateConfigFile(
      templateId: FlowId,
    ): Promise<FlowConfigFileDocumentWithWarnings> {
      return fetchJson(
        `${normalizedBase}/api/flow-graph-templates/${encodeURIComponent(templateId)}/config-file`,
        { method: 'GET' },
        (raw) => parseFlowConfigFileDocument(raw, 'FlowConfigFileDocument'),
      );
    },

    duplicateFlowTemplate(templateId: FlowId): Promise<FlowGraph> {
      return fetchJson(
        `${normalizedBase}/api/flow-graph-templates/${encodeURIComponent(templateId)}/duplicate`,
        { method: 'POST' },
        (raw) => parseFlowGraph(raw, 'FlowGraph'),
      );
    },

    deleteFlowTemplate(templateId: FlowId): Promise<void> {
      return fetchVoid(
        `${normalizedBase}/api/flow-graph-templates/${encodeURIComponent(templateId)}`,
        { method: 'DELETE' },
      );
    },

    instantiateFlowTemplate(
      templateId: FlowId,
      options?: { readonly name?: string | undefined },
    ): Promise<InstantiateTemplateResponse> {
      const trimmedName = options?.name?.trim();
      const body =
        trimmedName !== undefined && trimmedName.length > 0
          ? { name: trimmedName }
          : {};
      return fetchJson(
        `${normalizedBase}/api/flow-graph-templates/${encodeURIComponent(templateId)}/instantiate`,
        {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify(body),
        },
        (raw) =>
          parseInstantiateTemplateResponse(raw, 'InstantiateTemplateResponse'),
      );
    },

    importFlowConfigWithReport(
      config: FlowConfigFile,
      asTemplate?: boolean,
    ): Promise<ImportFlowResult> {
      const targetIsTemplate = asTemplate ?? config.is_template;
      const resolvedConfig: FlowConfigFile = {
        ...config,
        is_template: targetIsTemplate,
      };
      const endpoint = targetIsTemplate
        ? `${normalizedBase}/api/flow-graph-templates/import`
        : `${normalizedBase}/api/flows/import`;
      return fetchJson(
        endpoint,
        {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify(resolvedConfig),
        },
        (raw) => parseImportFlowResult(raw, resolvedConfig),
      );
    },

    importFlowConfig(
      config: FlowConfigFile,
      asTemplate?: boolean,
    ): Promise<FlowGraph> {
      return this.importFlowConfigWithReport(config, asTemplate).then(
        (result) => result.flow,
      );
    },

    exportFlowConfig(
      flowId: FlowId,
      isTemplate?: boolean,
    ): Promise<FlowConfigFile> {
      const endpoint =
        isTemplate === true
          ? `${normalizedBase}/api/flow-graph-templates/${encodeURIComponent(flowId)}/config-file`
          : `${normalizedBase}/api/flows/${encodeURIComponent(flowId)}/config-file`;
      return fetchJson(endpoint, { method: 'GET' }, (raw) =>
        parseFlowConfigFileDocument(raw, 'FlowConfigFileDocument').config,
      );
    },

    getFlowUseCounts(): Promise<FlowUseCountsEntry[]> {
      return fetchJson(`${normalizedBase}/api/flows/use-counts`, { method: 'GET' }, (raw) =>
        expectArray(raw, 'FlowUseCountsEntry[]').map((item, idx) => {
          const field = `FlowUseCountsEntry[${String(idx)}]`;
          const rec = expectRecord(item, field);
          return {
            flow_id: expectString(rec['flow_id'], `${field}.flow_id`),
            uses: parseFlowConsumerRefs(rec['uses'], `${field}.uses`),
            used_by: parseFlowConsumerRefs(rec['used_by'], `${field}.used_by`),
          };
        }),
      );
    },

    archiveFlow(flowId: FlowId, archived: boolean): Promise<ArchiveFlowResponse> {
      return fetchJson(
        `${normalizedBase}/api/flows/${encodeURIComponent(flowId)}/archive`,
        { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ archived }) },
        (raw) => {
          const rec = expectRecord(raw, 'ArchiveFlowResponse');
          return {
            flow_id: expectString(rec['flow_id'], 'ArchiveFlowResponse.flow_id'),
            archived_at_utc_ms: expectNullableNumber(rec['archived_at_utc_ms'], 'ArchiveFlowResponse.archived_at_utc_ms'),
            used_by: parseFlowConsumerRefs(rec['used_by'], 'ArchiveFlowResponse.used_by'),
          };
        },
      );
    },

    exportFlowTreeBundle(flowId: FlowId): Promise<FlowTreeBundle> {
      return fetchJson(
        `${normalizedBase}/api/flows/${encodeURIComponent(flowId)}/export?bundle=true`,
        { method: 'GET' },
        (raw) => parseFlowTreeBundle(raw, 'FlowTreeBundle'),
      );
    },

    importFlowTreeBundle(bundle: FlowTreeBundle): Promise<BundledFlowImportResponse> {
      return fetchJson(
        `${normalizedBase}/api/flows/import`,
        { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(bundle) },
        (raw) => parseBundledFlowImportResponse(raw, 'BundledFlowImportResponse'),
      );
    },

    importAgentConfig(config: AgentConfigFile): Promise<AgentProfile> {
      return fetchJson(
        `${normalizedBase}/api/agents/import`,
        {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify(config),
        },
        (raw) => parseAgentProfile(raw, 'AgentProfile'),
      );
    },

    exportAgentConfig(agentId: AgentId): Promise<AgentConfigFile> {
      return fetchJson(
        `${normalizedBase}/api/agents/${encodeURIComponent(agentId)}/config-file`,
        { method: 'GET' },
        (raw) => {
          const doc = parseAgentConfigFileDocument(
            raw,
            'AgentConfigFileDocument',
          );
          if (doc.config === null || doc.config === undefined) {
            throw new Spec002ApiError(
              404,
              `Agent "${agentId}" does not have an exportable declarative config file.`,
              [],
            );
          }
          return doc.config;
        },
      );
    },

    getDefinitionUpdates(): Promise<DefinitionUpdates> {
      return fetchJson(`${normalizedBase}/api/definition-updates`, { method: 'GET' }, (raw) =>
        parseDefinitionUpdates(raw, 'DefinitionUpdates'),
      );
    },

    installFlowTemplateUpdate(templateId: string): Promise<FlowConfigFileDocument> {
      return fetchJson(
        `${normalizedBase}/api/flow-graph-templates/${encodeURIComponent(templateId)}/install-update`,
        { method: 'POST' },
        (raw) => parseFlowConfigFileDocument(raw, 'FlowConfigFileDocument'),
      );
    },

    installAgentUpdate(agentId: string): Promise<AgentConfigFileDocument> {
      return fetchJson(
        `${normalizedBase}/api/agents/${encodeURIComponent(agentId)}/install-update`,
        { method: 'POST' },
        (raw) => parseAgentConfigFileDocument(raw, 'AgentConfigFileDocument'),
      );
    },

    listFlowTemplateVersions(templateId: string): Promise<EntityVersionSummary[]> {
      return fetchJson(
        `${normalizedBase}/api/flow-graph-templates/${encodeURIComponent(templateId)}/versions`,
        { method: 'GET' },
        (raw) =>
          expectArray(raw, 'EntityVersionSummary[]').map((item, idx) =>
            parseEntityVersionSummary(item, `versions[${String(idx)}]`),
          ),
      );
    },

    restoreFlowTemplateVersion(templateId: string, revision: number): Promise<EntityVersionDetail> {
      return fetchJson(
        `${normalizedBase}/api/flow-graph-templates/${encodeURIComponent(templateId)}/versions/${encodeURIComponent(String(revision))}/restore`,
        { method: 'POST' },
        (raw) => parseEntityVersionDetail(raw, 'EntityVersionDetail'),
      );
    },
  };
}
