import type {
  AgentConfigFile,
  AgentConfigFileDocument,
  AgentId,
  AgentProfile,
  FlowAgentBindingDef,
  FlowConfigFile,
  FlowConfigFileDocument,
  FlowConnectionDef,
  FlowEndpointNodeDef,
  FlowGraph,
  FlowId,
  FlowInputBindingDef,
  FlowLoopBindingDef,
  FlowRouterBindingDef,
  HarnessCapabilities,
  HarnessCommandReport,
  HarnessCommandSpec,
  HarnessDescriptor,
  HarnessDetection,
  HarnessId,
  HarnessOverview,
  HarnessReportSection,
  InvocationPreview,
  InvocationPreviewRequest,
  LoginState,
  ReportFact,
  ReportMeter,
  ReportTone,
  RunHarnessCommandRequest,
} from '@prometheon/contracts';
import {
  parseAgentOverride,
  parseEdgeInteraction,
  parseEdgeKind,
  parseFlowGraph,
  parseFlowInputMediaKind,
  parseFlowNodeTurnTask,
  parseFlowRoundDef,
  parseFlowTalkLineDef,
  parseFlowTurnDef,
  parseFlowValue,
  parseHandoffMode,
  parseLoopPolicy,
  parseNodePosition,
  parseNullableFlowGateRole,
  parseRouterBranchRule,
} from './apiClient';
import {
  parseAgentBackingKind,
  parseAgentCategory,
  parseAgentProfile,
  parseHarnessId,
  parseInvocationBudgets,
  parseNullableAgentBackingKind,
  parseNullableEffortId,
  parseOutputContract,
  parseToolPermissions,
} from './spec002ApiClient';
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
  normalizeBaseUrl,
  parseHarnessModelDef,
  parseNullableOutputKind,
  Spec002ApiError,
} from './wireHelpers';

export interface InstantiateTemplateResponse {
  readonly flow: FlowGraph;
  readonly created_agents: readonly AgentProfile[];
  readonly reused_agent_ids: readonly AgentId[];
}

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
  listFlowGraphTemplates(): Promise<FlowGraph[]>;
  readonly getFlowConfigFile?: (
    flowId: FlowId,
  ) => Promise<FlowConfigFileDocument>;
  readonly deleteFlow?: (flowId: FlowId) => Promise<void>;
  readonly duplicateFlow?: (flowId: FlowId) => Promise<FlowGraph>;
  readonly getFlowTemplateConfigFile?: (
    templateId: FlowId,
  ) => Promise<FlowConfigFileDocument>;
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
  readonly exportFlowConfig?: (
    flowId: FlowId,
    isTemplate?: boolean,
  ) => Promise<FlowConfigFile>;
  readonly importAgentConfig?: (config: AgentConfigFile) => Promise<AgentProfile>;
  readonly exportAgentConfig?: (agentId: AgentId) => Promise<AgentConfigFile>;
}

export interface FullHarnessConfigApiClient extends HarnessConfigApiClient {
  previewHarnessInvocation(
    harnessId: HarnessId,
    req: InvocationPreviewRequest,
  ): Promise<InvocationPreview>;
  getFlowConfigFile(flowId: FlowId): Promise<FlowConfigFileDocument>;
  deleteFlow(flowId: FlowId): Promise<void>;
  duplicateFlow(flowId: FlowId): Promise<FlowGraph>;
  getFlowTemplateConfigFile(
    templateId: FlowId,
  ): Promise<FlowConfigFileDocument>;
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
  exportFlowConfig(
    flowId: FlowId,
    isTemplate?: boolean,
  ): Promise<FlowConfigFile>;
  importAgentConfig(config: AgentConfigFile): Promise<AgentProfile>;
  exportAgentConfig(agentId: AgentId): Promise<AgentConfigFile>;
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

  return {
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
  };
}

function parseAgentConfigFileDocument(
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

function parseFlowInputBindingDef(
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

export function parseFlowConfigFile(
  value: unknown,
  field: string = 'FlowConfigFile',
): FlowConfigFile {
  const rec = expectRecord(value, field);
  const rawRouters = rec['routers'];
  const rawTalkLines = rec['talk_lines'];
  const rawPrerequisites = rec['prerequisites'];
  const rawSortIndex = rec['sort_index'];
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
  };
}

export function parseFlowConfigFileDocument(
  value: unknown,
  field: string = 'FlowConfigFileDocument',
): FlowConfigFileDocument {
  const rec = expectRecord(value, field);
  return {
    flow_id: expectString(rec['flow_id'], `${field}.flow_id`),
    is_template: expectBoolean(rec['is_template'], `${field}.is_template`),
    engine_class: expectString(rec['engine_class'], `${field}.engine_class`),
    file_path: expectString(rec['file_path'], `${field}.file_path`),
    config: parseFlowConfigFile(rec['config'], `${field}.config`),
    raw_json: expectString(rec['raw_json'], `${field}.raw_json`),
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

    listFlowGraphTemplates(): Promise<FlowGraph[]> {
      return fetchJson(
        `${normalizedBase}/api/flow-graph-templates`,
        { method: 'GET' },
        (raw) =>
          expectArray(raw, 'FlowGraph[]').map((item, idx) =>
            parseFlowGraph(item, `FlowGraph[${String(idx)}]`),
          ),
      );
    },

    getFlowConfigFile(flowId: FlowId): Promise<FlowConfigFileDocument> {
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
    ): Promise<FlowConfigFileDocument> {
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

    importFlowConfig(
      config: FlowConfigFile,
      asTemplate?: boolean,
    ): Promise<FlowGraph> {
      const targetIsTemplate = asTemplate ?? config.is_template;
      const endpoint = targetIsTemplate
        ? `${normalizedBase}/api/flow-graph-templates/import`
        : `${normalizedBase}/api/flows/import`;
      return fetchJson(
        endpoint,
        {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ ...config, is_template: targetIsTemplate }),
        },
        (raw) => parseFlowGraph(raw, 'FlowGraph'),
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
  };
}
