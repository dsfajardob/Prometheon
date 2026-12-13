import type {
  AgentConfigFile,
  AgentConfigFileDocument,
  AgentId,
  AgentProfile,
  ExecuteHarnessCommandRequest,
  ExecuteHarnessCommandResponse,
  FlowGraph,
  HarnessClassDescriptor,
  HarnessCommandSpec,
} from '@prometheon/contracts';
import { parseFlowGraph } from './apiClient';
import {
  parseAgentBackingKind,
  parseAgentCategory,
  parseAgentProfile,
  parseCliProviderId,
  parseInvocationBudgets,
  parseNullableEffortLevel,
  parseOutputContract,
  parseToolPermissions,
} from './spec002ApiClient';
import {
  expectArray,
  expectBoolean,
  expectNullableString,
  expectNumber,
  expectRecord,
  expectString,
  expectStringArray,
  fetchJson,
  normalizeBaseUrl,
} from './wireHelpers';

export interface HarnessConfigApiClient {
  listHarnesses(): Promise<HarnessClassDescriptor[]>;
  seedDefaultAgents(): Promise<AgentProfile[]>;
  getAgentConfigFile(agentId: AgentId): Promise<AgentConfigFileDocument>;
  executeAgentCommand(
    agentId: AgentId,
    req: ExecuteHarnessCommandRequest,
  ): Promise<ExecuteHarnessCommandResponse>;
  listFlowGraphTemplates(): Promise<FlowGraph[]>;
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
    cli_args_preview: expectString(
      rec['cli_args_preview'],
      `${field}.cli_args_preview`,
    ),
    supports_inline_run: expectBoolean(
      rec['supports_inline_run'],
      `${field}.supports_inline_run`,
    ),
  };
}

function parseHarnessClassDescriptor(
  value: unknown,
  field: string,
): HarnessClassDescriptor {
  const rec = expectRecord(value, field);
  return {
    provider: parseCliProviderId(rec['provider'], `${field}.provider`),
    class_name: expectString(rec['class_name'], `${field}.class_name`),
    display_name: expectString(rec['display_name'], `${field}.display_name`),
    binary_name: expectString(rec['binary_name'], `${field}.binary_name`),
    capabilities: expectStringArray(
      rec['capabilities'],
      `${field}.capabilities`,
    ),
    commands: expectArray(rec['commands'], `${field}.commands`).map(
      (item, idx) =>
        parseHarnessCommandSpec(item, `${field}.commands[${String(idx)}]`),
    ),
  };
}

function parseAgentConfigFile(value: unknown, field: string): AgentConfigFile {
  const rec = expectRecord(value, field);
  return {
    schema_version: expectNumber(
      rec['schema_version'],
      `${field}.schema_version`,
    ),
    agent_id: expectString(rec['agent_id'], `${field}.agent_id`),
    name: expectString(rec['name'], `${field}.name`),
    role: expectString(rec['role'], `${field}.role`),
    category: parseAgentCategory(rec['category'], `${field}.category`),
    harness_class: expectString(rec['harness_class'], `${field}.harness_class`),
    provider: parseCliProviderId(rec['provider'], `${field}.provider`),
    model: expectString(rec['model'], `${field}.model`),
    effort: parseNullableEffortLevel(rec['effort'], `${field}.effort`),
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

function parseExecuteHarnessCommandResponse(
  value: unknown,
  field: string,
): ExecuteHarnessCommandResponse {
  const rec = expectRecord(value, field);
  return {
    agent_id: expectString(rec['agent_id'], `${field}.agent_id`),
    provider: parseCliProviderId(rec['provider'], `${field}.provider`),
    harness_class: expectString(rec['harness_class'], `${field}.harness_class`),
    command: expectString(rec['command'], `${field}.command`),
    invoked_cli: expectString(rec['invoked_cli'], `${field}.invoked_cli`),
    live_host_output: expectBoolean(
      rec['live_host_output'],
      `${field}.live_host_output`,
    ),
    exit_code: expectNumber(rec['exit_code'], `${field}.exit_code`),
    stdout: expectString(rec['stdout'], `${field}.stdout`),
    executed_at_utc_ms: expectNumber(
      rec['executed_at_utc_ms'],
      `${field}.executed_at_utc_ms`,
    ),
  };
}

export function createHarnessConfigApiClient(
  baseUrl: string,
): HarnessConfigApiClient {
  const normalizedBase = normalizeBaseUrl(baseUrl);

  return {
    listHarnesses(): Promise<HarnessClassDescriptor[]> {
      return fetchJson(
        `${normalizedBase}/api/harnesses`,
        { method: 'GET' },
        (raw) =>
          expectArray(raw, 'HarnessClassDescriptor[]').map((item, idx) =>
            parseHarnessClassDescriptor(
              item,
              `HarnessClassDescriptor[${String(idx)}]`,
            ),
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

    executeAgentCommand(
      agentId: AgentId,
      req: ExecuteHarnessCommandRequest,
    ): Promise<ExecuteHarnessCommandResponse> {
      return fetchJson(
        `${normalizedBase}/api/agents/${encodeURIComponent(agentId)}/commands`,
        {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({
            command: req.command,
            extra_args: req.extra_args ?? null,
          }),
        },
        (raw) =>
          parseExecuteHarnessCommandResponse(
            raw,
            'ExecuteHarnessCommandResponse',
          ),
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
  };
}
