import type {
  AgentBackingKind,
  AgentConfigFile,
  AgentProfile,
  CommitAuthorMode,
  DeliveryPolicy,
  FlowConfigFile,
  FlowGraph,
  HarnessCommandDef,
  HarnessCommandSpec,
  HarnessDefinitionFile,
  HarnessId,
  HarnessModelDef,
  ModelPrice,
  OutputContract,
  SessionTemplateConfigFile,
  SessionTemplateDocument,
  SessionTemplateTurnDef,
  TurnOutputRequirement,
  TurnOutputSpec,
  Value,
} from '@prometheon/contracts';
import { turnRoundFlowEngine } from './flowEngineClass';
import {
  BUNDLED_AGENT_DEFINITION_FILES,
  BUNDLED_FLOW_DEFINITION_FILES,
  BUNDLED_HARNESS_DEFINITION_FILES,
  BUNDLED_SESSION_DEFINITION_FILES,
} from './generatedDefinitions';
import { parseAgentConfigFile, parseFlowConfigFile } from './harnessApiClient';
import { getHarnessClass } from './harnessClasses';
import { isFlowCardProducing } from './kanbanRules';
import { formatValidationError, validateFlowGraph } from './validation';
import {
  expectArray,
  expectBoolean,
  expectNullableNumber,
  expectNullableString,
  expectNumber,
  expectRecord,
  expectString,
  expectStringArray,
  isRecord,
  parseNullableOutputKind,
} from './wireHelpers';

export type ParseAgentConfigResult =
  | {
      readonly ok: true;
      readonly config: AgentConfigFile;
      readonly profile: AgentProfile;
    }
  | { readonly ok: false; readonly errors: readonly string[] };

export type ParseFlowConfigResult =
  | {
      readonly ok: true;
      readonly config: FlowConfigFile;
      readonly graph: FlowGraph;
    }
  | { readonly ok: false; readonly errors: readonly string[] };

export type ParseSessionTemplateResult =
  | { readonly ok: true; readonly document: SessionTemplateDocument }
  | { readonly ok: false; readonly errors: readonly string[] };

export type ParseHarnessDefinitionResult =
  | {
      readonly ok: true;
      readonly definition: HarnessDefinitionFile;
      readonly rawJson: string;
    }
  | { readonly ok: false; readonly errors: readonly string[] };

export interface ParseFlowConfigOptions {
  readonly knownAgents?: readonly AgentProfile[] | undefined;
}

export interface RegisterFlowOptions {
  readonly asTemplate?: boolean | undefined;
}

export interface ExportFlowOptions {
  readonly isTemplate?: boolean | undefined;
}

export interface DefinitionRegistry {
  listHarnesses(): readonly HarnessDefinitionFile[];
  getHarness(harnessId: HarnessId): HarnessDefinitionFile | undefined;
  listHarnessCommands(harnessId: HarnessId): readonly HarnessCommandSpec[];
  listAgents(nowUtcMs?: number): readonly AgentProfile[];
  listFlowTemplates(repoPath?: string): readonly FlowGraph[];
  listCreatedFlows(repoPath?: string): readonly FlowGraph[];
  listSessionTemplates(): readonly SessionTemplateDocument[];
  registerHarnessJson(
    rawJson: string,
    harnessId?: HarnessId,
  ): ParseHarnessDefinitionResult;
  registerAgentJson(rawJson: string, tsMs?: number): ParseAgentConfigResult;
  registerFlowJson(
    rawJson: string,
    options?: RegisterFlowOptions,
  ): ParseFlowConfigResult;
  registerSessionTemplateJson(rawJson: string): ParseSessionTemplateResult;
  exportHarnessJson(harnessId: HarnessId): string | null;
  exportAgentJson(agent: AgentProfile): string | null;
  exportFlowJson(graph: FlowGraph, options?: ExportFlowOptions): string;
  exportSessionTemplateJson(templateId: string): string | null;
  reset(): void;
}

const SECRET_PATTERNS: readonly string[] = [
  'sk-ant-',
  'sk-proj-',
  'OPENAI_API_KEY',
  'ANTHROPIC_API_KEY',
  'GEMINI_API_KEY',
];

const GENERIC_SK_KEY_REGEX = /(?:^|[^A-Za-z0-9])sk-[A-Za-z0-9_-]{8,}/;
const SAFE_DEFINITION_ID_REGEX = /^[A-Za-z0-9][A-Za-z0-9_-]*$/;

function findSecretPatternMatches(rawText: string): readonly string[] {
  const hits: string[] = [];
  for (const pattern of SECRET_PATTERNS) {
    if (rawText.includes(pattern)) {
      hits.push(pattern);
    }
  }
  if (GENERIC_SK_KEY_REGEX.test(rawText) && !hits.includes('sk-*')) {
    hits.push('sk-*');
  }
  return hits;
}

function isSafeDefinitionId(id: string): boolean {
  const trimmed = id.trim();
  if (trimmed.length === 0 || trimmed !== id) {
    return false;
  }
  return SAFE_DEFINITION_ID_REGEX.test(trimmed);
}

function parseJsonUnknown(rawJson: string): unknown {
  const parsed: unknown = JSON.parse(rawJson);
  return parsed;
}

function deriveIconGlyph(name: string): string {
  const words = name
    .trim()
    .split(/\s+/)
    .filter((w) => w.length > 0);
  if (words.length >= 2) {
    const a = words[0]?.[0] ?? 'A';
    const b = words[1]?.[0] ?? 'G';
    return `${a}${b}`.toUpperCase();
  }
  const single = words[0] ?? 'AG';
  return single.slice(0, 2).toUpperCase();
}

function cloneJsonValue(value: Value): Value {
  if (
    value === null ||
    typeof value === 'boolean' ||
    typeof value === 'number' ||
    typeof value === 'string'
  ) {
    return value;
  }
  if (Array.isArray(value)) {
    return value.map((item) => cloneJsonValue(item));
  }
  const cloned: Record<string, Value> = {};
  for (const [key, entry] of Object.entries(value)) {
    if (entry !== undefined) {
      cloned[key] = cloneJsonValue(entry);
    }
  }
  return cloned;
}

function cloneOutputContract(contract: OutputContract): OutputContract {
  switch (contract.kind) {
    case 'any':
      return { kind: 'any' };
    case 'text':
      return { kind: 'text', expected_files: [...contract.expected_files] };
    case 'code':
      return { kind: 'code', check_command: contract.check_command ?? null };
    case 'data':
      return {
        kind: 'data',
        json_schema:
          contract.json_schema !== undefined && contract.json_schema !== null
            ? cloneJsonValue(contract.json_schema)
            : null,
      };
    case 'verdict':
      return { kind: 'verdict' };
    case 'asset':
      return { kind: 'asset', accepted_mimes: [...contract.accepted_mimes] };
    case 'cards':
      return {
        kind: 'cards',
        placeholder_note: contract.placeholder_note ?? null,
      };
    default: {
      const unreachable: never = contract;
      return unreachable;
    }
  }
}

export function agentConfigFileToProfile(
  config: AgentConfigFile,
  tsMs: number = Date.now(),
): AgentProfile {
  const backingKind: AgentBackingKind = config.backing_kind ?? 'ConfigFile';
  const isRawCli = backingKind === 'CliHarnessClass';

  return {
    id: config.agent_id,
    project_id: null,
    name: config.name,
    role: config.role,
    avatar_cas_hash: null,
    runtime: {
      runtime_kind: 'cli_harness',
      provider: config.provider,
      model: config.model,
      effort: config.effort ?? null,
      system_prompt: config.system_prompt,
      main_prompt: config.main_prompt,
      tools: {
        read: config.tools.read,
        edit: config.tools.edit,
        shell: config.tools.shell,
        web: config.tools.web,
        library_item_ids: [...config.tools.library_item_ids],
      },
    },
    output_contract: cloneOutputContract(config.output_contract),
    budgets: {
      timeout_secs: config.budgets.timeout_secs,
      max_turns: config.budgets.max_turns ?? null,
      max_consults: config.budgets.max_consults ?? null,
    },
    ui_meta: {
      category: config.category,
      archived: false,
      icon_glyph: config.icon_glyph ?? deriveIconGlyph(config.name),
      icon_color: config.icon_color ?? null,
      brain_write: config.category === 'Dev' || config.category === 'Product',
      stop_on_repeat: true,
      fallback_models: [...config.fallback_models],
      fallback_when_judging: config.fallback_when_judging,
      quota_windows: [],
      backing_kind: backingKind,
      harness_class: config.harness_class,
      config_file_path: isRawCli ? null : `agents/${config.agent_id}.json`,
      capabilities: [...config.capabilities],
    },
    created_at_utc_ms: tsMs,
    updated_at_utc_ms: tsMs,
  };
}

export function parseAndValidateAgentConfigJson(
  rawJson: string,
  tsMs: number = Date.now(),
): ParseAgentConfigResult {
  const secretHits = findSecretPatternMatches(rawJson);
  if (secretHits.length > 0) {
    return {
      ok: false,
      errors: [
        `Agent definition must not contain credentials or API key patterns (${secretHits.join(', ')}).`,
      ],
    };
  }

  let parsed: unknown;
  try {
    parsed = parseJsonUnknown(rawJson);
  } catch (err: unknown) {
    return {
      ok: false,
      errors: [
        err instanceof Error
          ? `Invalid JSON in agent definition: ${err.message}`
          : 'Invalid JSON in agent definition.',
      ],
    };
  }

  let config: AgentConfigFile;
  try {
    config = parseAgentConfigFile(parsed, 'AgentConfigFile');
  } catch (err: unknown) {
    return {
      ok: false,
      errors: [
        err instanceof Error ? err.message : 'Invalid AgentConfigFile schema.',
      ],
    };
  }

  const errors: string[] = [];
  if (config.schema_version !== 1) {
    errors.push(
      `Unsupported agent schema_version ${String(config.schema_version)} (expected 1).`,
    );
  }
  if (!isSafeDefinitionId(config.agent_id)) {
    errors.push(
      `Invalid agent_id "${config.agent_id}": must be a non-empty safe identifier without path separators.`,
    );
  }
  if (config.name.trim().length === 0) {
    errors.push('Agent name must not be empty.');
  }
  if (config.role.trim().length === 0) {
    errors.push('Agent role must not be empty.');
  }
  if (config.model.trim().length === 0) {
    errors.push('Agent model must not be empty.');
  }

  const expectedHarnessClass = getHarnessClass(config.provider).className;
  if (config.harness_class !== expectedHarnessClass) {
    errors.push(
      `harness_class "${config.harness_class}" does not match provider "${config.provider}" (expected "${expectedHarnessClass}").`,
    );
  }

  if (config.budgets.timeout_secs <= 0) {
    errors.push('Agent budgets.timeout_secs must be greater than 0.');
  }

  if (errors.length > 0) {
    return { ok: false, errors };
  }

  return {
    ok: true,
    config,
    profile: agentConfigFileToProfile(config, tsMs),
  };
}

export function parseAndValidateFlowConfigJson(
  rawJson: string,
  options?: ParseFlowConfigOptions,
): ParseFlowConfigResult {
  const secretHits = findSecretPatternMatches(rawJson);
  if (secretHits.length > 0) {
    return {
      ok: false,
      errors: [
        `Flow definition must not contain credentials or API key patterns (${secretHits.join(', ')}).`,
      ],
    };
  }

  let parsed: unknown;
  try {
    parsed = parseJsonUnknown(rawJson);
  } catch (err: unknown) {
    return {
      ok: false,
      errors: [
        err instanceof Error
          ? `Invalid JSON in flow definition: ${err.message}`
          : 'Invalid JSON in flow definition.',
      ],
    };
  }

  let config: FlowConfigFile;
  try {
    config = parseFlowConfigFile(parsed, 'FlowConfigFile');
  } catch (err: unknown) {
    return {
      ok: false,
      errors: [
        err instanceof Error ? err.message : 'Invalid FlowConfigFile schema.',
      ],
    };
  }

  const errors: string[] = [];
  if (config.schema_version !== 1) {
    errors.push(
      `Unsupported flow schema_version ${String(config.schema_version)} (expected 1).`,
    );
  }
  if (!isSafeDefinitionId(config.flow_id)) {
    errors.push(
      `Invalid flow_id "${config.flow_id}": must be a non-empty safe identifier without path separators.`,
    );
  }
  if (config.name.trim().length === 0) {
    errors.push('Flow name must not be empty.');
  }
  if (config.engine_class !== turnRoundFlowEngine.className) {
    errors.push(
      `Unsupported engine_class "${config.engine_class}" (expected "${turnRoundFlowEngine.className}").`,
    );
  }
  if (config.start_node.node_id.trim().length === 0) {
    errors.push('Flow start_node.node_id must not be empty.');
  }
  if (config.end_node.node_id.trim().length === 0) {
    errors.push('Flow end_node.node_id must not be empty.');
  }

  const turnIds = new Set<string>();
  for (let i = 0; i < config.turns.length; i += 1) {
    const turn = config.turns[i];
    if (turn === undefined) {
      continue;
    }
    if (turn.id.trim().length === 0) {
      errors.push(`turns[${String(i)}].id must not be empty.`);
    } else if (turnIds.has(turn.id)) {
      errors.push(`Duplicate turn id "${turn.id}" in flow definition.`);
    } else {
      turnIds.add(turn.id);
    }
    if (!Number.isFinite(turn.order_index) || turn.order_index < 1) {
      errors.push(`turns[${String(i)}].order_index must be >= 1.`);
    }
    if (turn.title.trim().length === 0) {
      errors.push(`turns[${String(i)}].title must not be empty.`);
    }
  }

  const roundIds = new Set<string>();
  const configRounds = config.rounds ?? [];
  for (let i = 0; i < configRounds.length; i += 1) {
    const round = configRounds[i];
    if (round === undefined) {
      continue;
    }
    if (round.id.trim().length === 0) {
      errors.push(`rounds[${String(i)}].id must not be empty.`);
    } else if (roundIds.has(round.id)) {
      errors.push(`Duplicate round id "${round.id}" in flow definition.`);
    } else {
      roundIds.add(round.id);
    }
    if (!Number.isFinite(round.order_index) || round.order_index < 1) {
      errors.push(`rounds[${String(i)}].order_index must be >= 1.`);
    }
    if (round.title.trim().length === 0) {
      errors.push(`rounds[${String(i)}].title must not be empty.`);
    }
    for (const turnId of round.turn_ids) {
      if (!turnIds.has(turnId)) {
        errors.push(
          `Round "${round.id}" references unknown turn_id "${turnId}".`,
        );
      }
    }
  }

  const agentNodeIds = new Set<string>(
    config.agents.map((agentDef) => agentDef.node_id),
  );
  const loopNodeIds = new Set<string>(
    config.loops.map((loopDef) => loopDef.node_id),
  );

  for (const inputDef of config.inputs) {
    if (
      inputDef.turn_id !== undefined &&
      inputDef.turn_id !== null &&
      !turnIds.has(inputDef.turn_id)
    ) {
      errors.push(
        `Input node "${inputDef.node_id}" references unknown turn_id "${inputDef.turn_id}".`,
      );
    }
  }

  for (const loopDef of config.loops) {
    if (
      loopDef.turn_id !== undefined &&
      loopDef.turn_id !== null &&
      !turnIds.has(loopDef.turn_id)
    ) {
      errors.push(
        `Loop node "${loopDef.node_id}" references unknown turn_id "${loopDef.turn_id}".`,
      );
    }
    if (
      loopDef.round_id !== undefined &&
      loopDef.round_id !== null &&
      !roundIds.has(loopDef.round_id)
    ) {
      errors.push(
        `Loop node "${loopDef.node_id}" references unknown round_id "${loopDef.round_id}".`,
      );
    }
    for (const memberNodeId of loopDef.member_node_ids) {
      if (!agentNodeIds.has(memberNodeId)) {
        errors.push(
          `Loop node "${loopDef.node_id}" references unknown agent node "${memberNodeId}" in member_node_ids.`,
        );
      }
    }
  }

  const knownAgentIds =
    options?.knownAgents !== undefined
      ? new Set<string>(options.knownAgents.map((agent) => agent.id))
      : null;

  for (const agentDef of config.agents) {
    if (
      agentDef.turn_id !== undefined &&
      agentDef.turn_id !== null &&
      !turnIds.has(agentDef.turn_id)
    ) {
      errors.push(
        `Agent node "${agentDef.node_id}" references unknown turn_id "${agentDef.turn_id}".`,
      );
    }
    if (
      agentDef.round_id !== undefined &&
      agentDef.round_id !== null &&
      !roundIds.has(agentDef.round_id)
    ) {
      errors.push(
        `Agent node "${agentDef.node_id}" references unknown round_id "${agentDef.round_id}".`,
      );
    }
    if (
      agentDef.parent_loop_id !== undefined &&
      agentDef.parent_loop_id !== null &&
      !loopNodeIds.has(agentDef.parent_loop_id)
    ) {
      errors.push(
        `Agent node "${agentDef.node_id}" references unknown parent_loop_id "${agentDef.parent_loop_id}".`,
      );
    }
    if (
      knownAgentIds !== null &&
      agentDef.agent_id !== undefined &&
      agentDef.agent_id !== null &&
      !knownAgentIds.has(agentDef.agent_id)
    ) {
      errors.push(
        `Agent node "${agentDef.node_id}" references unknown agent_id "${agentDef.agent_id}".`,
      );
    }
  }

  for (const conn of config.connections) {
    if (
      conn.from_node === config.end_node.node_id ||
      conn.to_node === config.end_node.node_id
    ) {
      errors.push(
        `Connection "${conn.id}" cannot connect to/from End node "${config.end_node.node_id}". End is a non-executable visual termination anchor derived from the final turn.`,
      );
    }
  }

  if (errors.length > 0) {
    return { ok: false, errors };
  }

  const graph = turnRoundFlowEngine.compileConfigToGraph(config);
  const validationErrors = validateFlowGraph(graph);
  if (validationErrors.length > 0) {
    return {
      ok: false,
      errors: validationErrors.map(formatValidationError),
    };
  }

  return { ok: true, config, graph };
}

function parseDeliveryPolicy(value: unknown, field: string): DeliveryPolicy {
  switch (value) {
    case 'AfterEachRoundIntegration':
    case 'AfterFinalTurn':
    case 'Manual':
      return value;
    default:
      throw new Error(`Invalid DeliveryPolicy for ${field}`);
  }
}

function parseCommitAuthorMode(
  value: unknown,
  field: string,
): CommitAuthorMode {
  switch (value) {
    case 'KeepAgentName':
    case 'UseGitConfig':
      return value;
    default:
      throw new Error(`Invalid CommitAuthorMode for ${field}`);
  }
}

function parseTurnOutputRequirement(
  value: unknown,
  field: string,
): TurnOutputRequirement {
  switch (value) {
    case 'None':
    case 'Optional':
    case 'Required':
      return value;
    default:
      throw new Error(`Invalid TurnOutputRequirement for ${field}`);
  }
}

function parseTurnOutputSpec(value: unknown, field: string): TurnOutputSpec {
  const rec = expectRecord(value, field);
  return {
    requirement: parseTurnOutputRequirement(
      rec['requirement'],
      `${field}.requirement`,
    ),
    expected_kind: parseNullableOutputKind(
      rec['expected_kind'],
      `${field}.expected_kind`,
    ),
    description: expectString(rec['description'], `${field}.description`),
  };
}

export function parseSessionTemplateTurnDef(
  value: unknown,
  field: string = 'SessionTemplateTurnDef',
): SessionTemplateTurnDef {
  const rec = expectRecord(value, field);
  const rawAgentIds = rec['agent_ids'];
  const base: SessionTemplateTurnDef = {
    id: expectString(rec['id'], `${field}.id`),
    order_index: expectNumber(rec['order_index'], `${field}.order_index`),
    round: expectNumber(rec['round'], `${field}.round`),
    title: expectString(rec['title'], `${field}.title`),
    requires: expectString(rec['requires'], `${field}.requires`),
    output_spec: parseTurnOutputSpec(
      rec['output_spec'],
      `${field}.output_spec`,
    ),
    human_gate: expectBoolean(rec['human_gate'], `${field}.human_gate`),
    loop_label: expectNullableString(rec['loop_label'], `${field}.loop_label`),
  };
  if (rawAgentIds !== undefined && rawAgentIds !== null) {
    return {
      ...base,
      agent_ids: expectStringArray(rawAgentIds, `${field}.agent_ids`),
    };
  }
  return base;
}

export function parseSessionTemplateConfigFile(
  value: unknown,
  field: string = 'SessionTemplateConfigFile',
): SessionTemplateConfigFile {
  const rec = expectRecord(value, field);
  const rawFlowId = rec['flow_id'];
  return {
    schema_version: expectNumber(
      rec['schema_version'],
      `${field}.schema_version`,
    ),
    template_id: expectString(rec['template_id'], `${field}.template_id`),
    name: expectString(rec['name'], `${field}.name`),
    description: expectString(rec['description'], `${field}.description`),
    ...(rawFlowId !== undefined
      ? { flow_id: expectNullableString(rawFlowId, `${field}.flow_id`) }
      : {}),
    delivery_policy: parseDeliveryPolicy(
      rec['delivery_policy'],
      `${field}.delivery_policy`,
    ),
    commit_author_mode: parseCommitAuthorMode(
      rec['commit_author_mode'],
      `${field}.commit_author_mode`,
    ),
    yolo_default: expectBoolean(rec['yolo_default'], `${field}.yolo_default`),
    turns: expectArray(rec['turns'], `${field}.turns`).map((item, idx) =>
      parseSessionTemplateTurnDef(item, `${field}.turns[${String(idx)}]`),
    ),
  };
}

export function parseSessionTemplateDocument(
  value: unknown,
  field: string = 'SessionTemplateDocument',
): SessionTemplateDocument {
  const rec = expectRecord(value, field);
  return {
    template_id: expectString(rec['template_id'], `${field}.template_id`),
    file_path: expectString(rec['file_path'], `${field}.file_path`),
    has_cards_contract: expectBoolean(
      rec['has_cards_contract'],
      `${field}.has_cards_contract`,
    ),
    config: parseSessionTemplateConfigFile(rec['config'], `${field}.config`),
    raw_json: expectString(rec['raw_json'], `${field}.raw_json`),
  };
}

export function computeSessionTemplateHasCardsContract(
  config: SessionTemplateConfigFile,
  agents?: readonly AgentProfile[],
  flows?: readonly FlowGraph[],
): boolean {
  if (
    config.turns.some((turn) => turn.output_spec.expected_kind === 'Cards')
  ) {
    return true;
  }

  if (agents !== undefined) {
    const agentById = new Map<string, AgentProfile>();
    for (const agent of agents) {
      agentById.set(agent.id, agent);
    }
    for (const turn of config.turns) {
      for (const agentId of turn.agent_ids ?? []) {
        const profile = agentById.get(agentId);
        if (profile !== undefined && profile.output_contract.kind === 'cards') {
          return true;
        }
      }
    }
  }

  if (
    config.flow_id !== undefined &&
    config.flow_id !== null &&
    flows !== undefined
  ) {
    const linkedFlow = flows.find((flow) => flow.id === config.flow_id);
    if (linkedFlow !== undefined && isFlowCardProducing(linkedFlow, agents)) {
      return true;
    }
  }

  return false;
}

export function parseAndValidateSessionTemplateJson(
  rawJson: string,
  agents?: readonly AgentProfile[],
  flows?: readonly FlowGraph[],
): ParseSessionTemplateResult {
  const secretHits = findSecretPatternMatches(rawJson);
  if (secretHits.length > 0) {
    return {
      ok: false,
      errors: [
        `Session template must not contain credentials or API key patterns (${secretHits.join(', ')}).`,
      ],
    };
  }

  let parsed: unknown;
  try {
    parsed = parseJsonUnknown(rawJson);
  } catch (err: unknown) {
    return {
      ok: false,
      errors: [
        err instanceof Error
          ? `Invalid JSON in session template: ${err.message}`
          : 'Invalid JSON in session template.',
      ],
    };
  }

  let config: SessionTemplateConfigFile;
  try {
    config = parseSessionTemplateConfigFile(
      parsed,
      'SessionTemplateConfigFile',
    );
  } catch (err: unknown) {
    return {
      ok: false,
      errors: [
        err instanceof Error
          ? err.message
          : 'Invalid SessionTemplateConfigFile schema.',
      ],
    };
  }

  const errors: string[] = [];
  if (config.schema_version !== 1) {
    errors.push(
      `Unsupported session template schema_version ${String(config.schema_version)} (expected 1).`,
    );
  }
  if (!isSafeDefinitionId(config.template_id)) {
    errors.push(
      `Invalid template_id "${config.template_id}": must be a non-empty safe identifier without path separators.`,
    );
  }
  if (config.name.trim().length === 0) {
    errors.push('Session template name must not be empty.');
  }
  if (config.turns.length === 0) {
    errors.push('Session template turns must contain at least one turn.');
  }

  const seenTurnIds = new Set<string>();
  for (let i = 0; i < config.turns.length; i += 1) {
    const turn = config.turns[i];
    if (turn === undefined) {
      continue;
    }
    if (turn.id.trim().length === 0) {
      errors.push(`turns[${String(i)}].id must not be empty.`);
    } else if (seenTurnIds.has(turn.id)) {
      errors.push(`Duplicate turn id "${turn.id}" in session template.`);
    } else {
      seenTurnIds.add(turn.id);
    }
    if (turn.title.trim().length === 0) {
      errors.push(`turns[${String(i)}].title must not be empty.`);
    }
    if (turn.round < 1) {
      errors.push(`turns[${String(i)}].round must be >= 1.`);
    }
  }

  if (errors.length > 0) {
    return { ok: false, errors };
  }

  const hasCardsContract = computeSessionTemplateHasCardsContract(
    config,
    agents,
    flows,
  );
  const document: SessionTemplateDocument = {
    template_id: config.template_id,
    file_path: `sessions/${config.template_id}.json`,
    has_cards_contract: hasCardsContract,
    config,
    raw_json: JSON.stringify(config, null, 2),
  };

  return { ok: true, document };
}

export function loadBuiltInStarterAgents(
  nowUtcMs: number = Date.now(),
): readonly AgentProfile[] {
  const cliAgents: AgentProfile[] = [];
  const configAgents: AgentProfile[] = [];

  for (const entry of BUNDLED_AGENT_DEFINITION_FILES) {
    const result = parseAndValidateAgentConfigJson(entry.rawJson, nowUtcMs);
    if (!result.ok) {
      throw new Error(
        `Invalid bundled agent definition "${entry.fileName}": ${result.errors.join('; ')}`,
      );
    }
    if (result.profile.ui_meta?.backing_kind === 'CliHarnessClass') {
      cliAgents.push(result.profile);
    } else {
      configAgents.push(result.profile);
    }
  }

  return [...cliAgents, ...configAgents];
}

function applyWorkspaceRepoPathOverride(
  config: FlowConfigFile,
  repoPath?: string,
): FlowConfigFile {
  const trimmed = repoPath?.trim();
  if (trimmed === undefined || trimmed.length === 0) {
    return config;
  }
  return {
    ...config,
    inputs: config.inputs.map((inputDef) => {
      if (
        inputDef.value === 'Skip' ||
        !('Workspace' in inputDef.value)
      ) {
        return inputDef;
      }
      return {
        ...inputDef,
        value: {
          Workspace: {
            ...inputDef.value.Workspace,
            repo_root: trimmed,
          },
        },
      };
    }),
  };
}

export function loadBuiltInFlowConfigDefinitions(
  repoPath?: string,
): readonly FlowConfigFile[] {
  const configs: FlowConfigFile[] = [];

  for (const entry of BUNDLED_FLOW_DEFINITION_FILES) {
    const result = parseAndValidateFlowConfigJson(entry.rawJson);
    if (!result.ok) {
      throw new Error(
        `Invalid bundled flow definition "${entry.fileName}": ${result.errors.join('; ')}`,
      );
    }
    configs.push(applyWorkspaceRepoPathOverride(result.config, repoPath));
  }

  return configs;
}

export function loadBuiltInFlowGraphTemplates(
  repoPath?: string,
): readonly FlowGraph[] {
  return loadBuiltInFlowConfigDefinitions(repoPath).map((config) =>
    turnRoundFlowEngine.compileConfigToGraph(config),
  );
}

export function listBuiltInSessionTemplates(
  agents?: readonly AgentProfile[],
  flows?: readonly FlowGraph[],
): readonly SessionTemplateDocument[] {
  const resolvedAgents = agents ?? loadBuiltInStarterAgents();
  const resolvedFlows = flows ?? loadBuiltInFlowGraphTemplates();
  const docs: SessionTemplateDocument[] = [];

  for (const entry of BUNDLED_SESSION_DEFINITION_FILES) {
    const result = parseAndValidateSessionTemplateJson(
      entry.rawJson,
      resolvedAgents,
      resolvedFlows,
    );
    if (!result.ok) {
      throw new Error(
        `Invalid bundled session template "${entry.fileName}": ${result.errors.join('; ')}`,
      );
    }
    docs.push(result.document);
  }

  return docs;
}

function mergeArrayByKey(
  baseItems: readonly unknown[],
  overlayItems: readonly unknown[],
  keyField: string,
): unknown[] {
  const result: unknown[] = structuredClone([...baseItems]);
  for (const ovItem of overlayItems) {
    if (isRecord(ovItem) && typeof ovItem[keyField] === 'string') {
      const idx = result.findIndex(
        (item) => isRecord(item) && item[keyField] === ovItem[keyField],
      );
      const existing = idx >= 0 ? result[idx] : undefined;
      if (isRecord(existing)) {
        result[idx] = mergeHarnessObjects(existing, ovItem, false);
        continue;
      }
    }
    result.push(structuredClone(ovItem));
  }
  return result;
}

function mergeHarnessObjects(
  base: Readonly<Record<string, unknown>>,
  overlay: Readonly<Record<string, unknown>>,
  rootLevel: boolean,
): Record<string, unknown> {
  const merged: Record<string, unknown> = structuredClone({ ...base });
  for (const [key, ovVal] of Object.entries(overlay)) {
    if (ovVal === undefined) continue;
    const baseVal = merged[key];
    if (
      rootLevel &&
      (key === 'models' || key === 'commands') &&
      Array.isArray(baseVal) &&
      Array.isArray(ovVal)
    ) {
      merged[key] = mergeArrayByKey(baseVal, ovVal, key === 'models' ? 'id' : 'command');
    } else if (isRecord(baseVal) && isRecord(ovVal)) {
      merged[key] = mergeHarnessObjects(baseVal, ovVal, false);
    } else {
      merged[key] = structuredClone(ovVal);
    }
  }
  return merged;
}

function parseHarnessDefinitionObject(
  rec: Readonly<Record<string, unknown>>,
): HarnessDefinitionFile {
  const parsePrice = (v: unknown, f: string): ModelPrice => {
    const r = expectRecord(v, f);
    return {
      input: expectNumber(r['input'], `${f}.input`),
      output: expectNumber(r['output'], `${f}.output`),
      ...(r['cached_input'] !== undefined
        ? { cached_input: expectNullableNumber(r['cached_input'], `${f}.cached_input`) }
        : {}),
    };
  };
  const commands: HarnessCommandDef[] = expectArray(rec['commands'], 'commands').map(
    (item, idx) => {
      const r = expectRecord(item, `commands[${String(idx)}]`);
      const args = r['args'];
      return {
        command: expectString(r['command'], `commands[${String(idx)}].command`),
        label: expectString(r['label'], `commands[${String(idx)}].label`),
        description: expectString(r['description'], `commands[${String(idx)}].description`),
        ...(args !== undefined
          ? { args: args === null ? null : expectStringArray(args, `commands[${String(idx)}].args`) }
          : {}),
        ...(r['output_parser'] !== undefined
          ? { output_parser: expectNullableString(r['output_parser'], `commands[${String(idx)}].output_parser`) }
          : {}),
      };
    },
  );
  const models: HarnessModelDef[] = expectArray(rec['models'], 'models').map(
    (item, idx) => {
      const r = expectRecord(item, `models[${String(idx)}]`);
      const price = r['price_per_mtok'];
      return {
        id: expectString(r['id'], `models[${String(idx)}].id`),
        label: expectString(r['label'], `models[${String(idx)}].label`),
        efforts: expectStringArray(r['efforts'], `models[${String(idx)}].efforts`),
        ...(r['default_effort'] !== undefined
          ? { default_effort: expectNullableString(r['default_effort'], `models[${String(idx)}].default_effort`) }
          : {}),
        ...(price !== undefined
          ? { price_per_mtok: price === null ? null : parsePrice(price, `models[${String(idx)}].price_per_mtok`) }
          : {}),
      };
    },
  );
  return {
    schema_version: expectNumber(rec['schema_version'], 'schema_version'),
    harness_id: expectString(rec['harness_id'], 'harness_id'),
    harness_class: expectString(rec['harness_class'], 'harness_class'),
    display_name: expectString(rec['display_name'], 'display_name'),
    binary_name: expectString(rec['binary_name'], 'binary_name'),
    ...(rec['install_hint'] !== undefined
      ? { install_hint: expectNullableString(rec['install_hint'], 'install_hint') }
      : {}),
    ...(rec['checked_versions'] !== undefined
      ? { checked_versions: expectNullableString(rec['checked_versions'], 'checked_versions') }
      : {}),
    commands,
    models,
    ...(rec['default_model'] !== undefined
      ? { default_model: expectNullableString(rec['default_model'], 'default_model') }
      : {}),
    ...(rec['sort_index'] !== undefined
      ? { sort_index: expectNullableNumber(rec['sort_index'], 'sort_index') }
      : {}),
  };
}

function validateHarnessDefinition(def: HarnessDefinitionFile): readonly string[] {
  const errors: string[] = [];
  if (def.schema_version !== 1) errors.push(`Unsupported harness schema_version ${String(def.schema_version)}.`);
  if (!isSafeDefinitionId(def.harness_id)) errors.push(`Invalid harness_id "${def.harness_id}".`);
  if (
    def.harness_class.trim().length === 0 ||
    def.display_name.trim().length === 0 ||
    def.binary_name.trim().length === 0 ||
    (def.default_model !== undefined && def.default_model !== null && def.default_model.trim().length === 0)
  ) {
    errors.push('Harness class, display_name, binary_name, and default_model must be non-empty.');
  }
  const seenCmds = new Set<string>();
  for (const cmd of def.commands) {
    const name = cmd.command.trim();
    if (!name.startsWith('/') || name.length < 2 || seenCmds.has(name) || cmd.label.trim().length === 0 || cmd.description.trim().length === 0) {
      errors.push(`Invalid or duplicate harness command "${cmd.command}".`);
    }
    seenCmds.add(name);
  }
  const seenModels = new Set<string>();
  for (const m of def.models) {
    const id = m.id.trim();
    if (id.length === 0 || seenModels.has(id) || m.label.trim().length === 0) {
      errors.push(`Invalid or duplicate model "${m.id}".`);
    }
    seenModels.add(id);
    if (m.default_effort !== undefined && m.default_effort !== null && !m.efforts.includes(m.default_effort)) {
      errors.push(`Model "${id}" default_effort "${m.default_effort}" is not in efforts.`);
    }
    const p = m.price_per_mtok;
    if (p !== undefined && p !== null && (p.input < 0 || p.output < 0 || (p.cached_input !== undefined && p.cached_input !== null && p.cached_input < 0))) {
      errors.push(`Model "${id}" price_per_mtok values must be non-negative.`);
    }
  }
  return errors;
}

function harnessCommandDefToSpec(
  binaryName: string,
  cmd: HarnessCommandDef,
): HarnessCommandSpec {
  const cmdArgs = cmd.args ?? null;
  return {
    command: cmd.command,
    label: cmd.label,
    description: cmd.description,
    cli_args_preview:
      cmdArgs !== null
        ? cmdArgs.length > 0
          ? `${binaryName} ${cmdArgs.join(' ')}`
          : binaryName
        : cmd.command,
    supports_inline_run: cmdArgs !== null,
    ...(cmd.args !== undefined ? { args: cmdArgs !== null ? [...cmdArgs] : null } : {}),
    ...(cmd.output_parser !== undefined ? { output_parser: cmd.output_parser } : {}),
  };
}

function compareHarnessEntries(a: HarnessDefinitionFile, b: HarnessDefinitionFile): number {
  const sortA = a.sort_index ?? null;
  const sortB = b.sort_index ?? null;
  if (sortA !== null && sortB === null) return -1;
  if (sortA === null && sortB !== null) return 1;
  if (sortA !== null && sortB !== null && sortA !== sortB) return sortA - sortB;
  return a.harness_id < b.harness_id ? -1 : a.harness_id > b.harness_id ? 1 : 0;
}

interface RegisteredHarnessEntry {
  readonly definition: HarnessDefinitionFile;
  readonly rawObject: Record<string, unknown>;
}

interface RegisteredAgentEntry {
  readonly config: AgentConfigFile;
  readonly profile: AgentProfile;
  readonly isBuiltIn: boolean;
}

function buildExportableAgentConfigFile(
  agent: AgentProfile,
): AgentConfigFile | null {
  if (agent.ui_meta?.backing_kind === 'CliHarnessClass') {
    return null;
  }
  if (agent.runtime.runtime_kind !== 'cli_harness') {
    return null;
  }

  const harness = getHarnessClass(agent.runtime.provider);
  const capabilities =
    agent.ui_meta?.capabilities !== undefined &&
    agent.ui_meta.capabilities !== null
      ? [...agent.ui_meta.capabilities]
      : [...harness.capabilities];

  return {
    schema_version: 1,
    agent_id: agent.id,
    name: agent.name,
    role: agent.role,
    category: agent.ui_meta?.category ?? 'None',
    backing_kind: 'ConfigFile',
    harness_class: harness.className,
    provider: agent.runtime.provider,
    model: agent.runtime.model,
    effort: agent.runtime.effort ?? null,
    system_prompt: agent.runtime.system_prompt,
    main_prompt: agent.runtime.main_prompt,
    output_contract: cloneOutputContract(agent.output_contract),
    tools: {
      read: agent.runtime.tools.read,
      edit: agent.runtime.tools.edit,
      shell: agent.runtime.tools.shell,
      web: agent.runtime.tools.web,
      library_item_ids: [...agent.runtime.tools.library_item_ids],
    },
    fallback_models: [...(agent.ui_meta?.fallback_models ?? [])],
    fallback_when_judging: agent.ui_meta?.fallback_when_judging ?? false,
    capabilities,
    budgets: {
      timeout_secs: agent.budgets.timeout_secs,
      max_turns: agent.budgets.max_turns ?? null,
      max_consults: agent.budgets.max_consults ?? null,
    },
    ...(agent.ui_meta?.icon_glyph !== undefined
      ? { icon_glyph: agent.ui_meta.icon_glyph }
      : {}),
    ...(agent.ui_meta?.icon_color !== undefined
      ? { icon_color: agent.ui_meta.icon_color }
      : {}),
  };
}

export function createDefinitionRegistry(): DefinitionRegistry {
  let harnessesInitialized = false;
  let agentsInitialized = false;
  let flowsInitialized = false;
  let sessionsInitialized = false;

  const harnessesById = new Map<string, RegisteredHarnessEntry>();
  const agentsById = new Map<string, RegisteredAgentEntry>();
  const flowTemplatesById = new Map<string, FlowConfigFile>();
  const createdFlowsById = new Map<string, FlowConfigFile>();
  const sessionTemplatesById = new Map<string, SessionTemplateDocument>();

  const validateAndBuildHarnessEntry = (
    rawObject: Record<string, unknown>,
  ): ParseHarnessDefinitionResult & {
    readonly rawObject?: Record<string, unknown>;
  } => {
    let definition: HarnessDefinitionFile;
    try {
      definition = parseHarnessDefinitionObject(rawObject);
    } catch (err: unknown) {
      return {
        ok: false,
        errors: [
          err instanceof Error
            ? err.message
            : 'Invalid HarnessDefinitionFile schema.',
        ],
      };
    }
    const validationErrors = validateHarnessDefinition(definition);
    if (validationErrors.length > 0) {
      return { ok: false, errors: validationErrors };
    }
    return {
      ok: true,
      definition,
      rawJson: JSON.stringify(rawObject, null, 2),
      rawObject,
    };
  };

  const ensureHarnessesLoaded = (): void => {
    if (harnessesInitialized) {
      return;
    }
    harnessesInitialized = true;
    for (const entry of BUNDLED_HARNESS_DEFINITION_FILES) {
      const secretHits = findSecretPatternMatches(entry.rawJson);
      if (secretHits.length > 0) {
        throw new Error(
          `Bundled harness definition "${entry.fileName}" contains forbidden secret pattern (${secretHits.join(', ')}).`,
        );
      }
      const parsed = expectRecord(
        parseJsonUnknown(entry.rawJson),
        entry.fileName,
      );
      const result = validateAndBuildHarnessEntry(parsed);
      if (!result.ok || result.rawObject === undefined) {
        throw new Error(
          `Invalid bundled harness definition "${entry.fileName}": ${result.ok ? 'missing object' : result.errors.join('; ')}`,
        );
      }
      harnessesById.set(result.definition.harness_id, {
        definition: result.definition,
        rawObject: result.rawObject,
      });
    }
  };

  const ensureAgentsLoaded = (nowUtcMs?: number): void => {
    if (agentsInitialized) {
      return;
    }
    agentsInitialized = true;
    const cliEntries: RegisteredAgentEntry[] = [];
    const configEntries: RegisteredAgentEntry[] = [];

    for (const entry of BUNDLED_AGENT_DEFINITION_FILES) {
      const result = parseAndValidateAgentConfigJson(entry.rawJson, nowUtcMs);
      if (!result.ok) {
        throw new Error(
          `Invalid bundled agent definition "${entry.fileName}": ${result.errors.join('; ')}`,
        );
      }
      const record: RegisteredAgentEntry = {
        config: result.config,
        profile: result.profile,
        isBuiltIn: true,
      };
      if (result.profile.ui_meta?.backing_kind === 'CliHarnessClass') {
        cliEntries.push(record);
      } else {
        configEntries.push(record);
      }
    }

    for (const item of [...cliEntries, ...configEntries]) {
      agentsById.set(item.config.agent_id, item);
    }
  };

  const ensureFlowsLoaded = (): void => {
    if (flowsInitialized) {
      return;
    }
    flowsInitialized = true;
    for (const config of loadBuiltInFlowConfigDefinitions()) {
      if (config.is_template) {
        flowTemplatesById.set(config.flow_id, config);
      } else {
        createdFlowsById.set(config.flow_id, config);
      }
    }
  };

  const listAgents = (nowUtcMs?: number): readonly AgentProfile[] => {
    ensureAgentsLoaded(nowUtcMs);
    const profiles: AgentProfile[] = [];
    for (const entry of agentsById.values()) {
      profiles.push(
        entry.isBuiltIn && nowUtcMs !== undefined
          ? agentConfigFileToProfile(entry.config, nowUtcMs)
          : entry.profile,
      );
    }
    return profiles;
  };

  const listFlowTemplates = (repoPath?: string): readonly FlowGraph[] => {
    ensureFlowsLoaded();
    const graphs: FlowGraph[] = [];
    for (const config of flowTemplatesById.values()) {
      const resolved = applyWorkspaceRepoPathOverride(config, repoPath);
      graphs.push(turnRoundFlowEngine.compileConfigToGraph(resolved));
    }
    return graphs;
  };

  const listCreatedFlows = (repoPath?: string): readonly FlowGraph[] => {
    ensureFlowsLoaded();
    const graphs: FlowGraph[] = [];
    for (const config of createdFlowsById.values()) {
      const resolved = applyWorkspaceRepoPathOverride(config, repoPath);
      graphs.push(turnRoundFlowEngine.compileConfigToGraph(resolved));
    }
    return graphs;
  };

  const ensureSessionsLoaded = (): void => {
    if (sessionsInitialized) {
      return;
    }
    sessionsInitialized = true;
    const currentAgents = listAgents();
    const currentFlows = [...listFlowTemplates(), ...listCreatedFlows()];

    for (const entry of BUNDLED_SESSION_DEFINITION_FILES) {
      const result = parseAndValidateSessionTemplateJson(
        entry.rawJson,
        currentAgents,
        currentFlows,
      );
      if (!result.ok) {
        throw new Error(
          `Invalid bundled session template "${entry.fileName}": ${result.errors.join('; ')}`,
        );
      }
      sessionTemplatesById.set(result.document.template_id, result.document);
    }
  };

  return {
    listHarnesses(): readonly HarnessDefinitionFile[] {
      ensureHarnessesLoaded();
      return Array.from(harnessesById.values(), (entry) => entry.definition).sort(
        compareHarnessEntries,
      );
    },

    getHarness(harnessId: HarnessId): HarnessDefinitionFile | undefined {
      ensureHarnessesLoaded();
      return harnessesById.get(harnessId)?.definition;
    },

    listHarnessCommands(harnessId: HarnessId): readonly HarnessCommandSpec[] {
      ensureHarnessesLoaded();
      const def = harnessesById.get(harnessId)?.definition;
      return def !== undefined
        ? def.commands.map((cmd) => harnessCommandDefToSpec(def.binary_name, cmd))
        : [];
    },

    listAgents,
    listFlowTemplates,
    listCreatedFlows,

    listSessionTemplates(): readonly SessionTemplateDocument[] {
      ensureSessionsLoaded();
      const currentAgents = listAgents();
      const currentFlows = [...listFlowTemplates(), ...listCreatedFlows()];
      const docs: SessionTemplateDocument[] = [];
      for (const doc of sessionTemplatesById.values()) {
        docs.push({
          ...doc,
          has_cards_contract: computeSessionTemplateHasCardsContract(
            doc.config,
            currentAgents,
            currentFlows,
          ),
        });
      }
      return docs;
    },

    registerHarnessJson(
      rawJson: string,
      harnessId?: HarnessId,
    ): ParseHarnessDefinitionResult {
      ensureHarnessesLoaded();
      const secretHits = findSecretPatternMatches(rawJson);
      if (secretHits.length > 0) {
        return {
          ok: false,
          errors: [
            `Harness definition must not contain credentials or API key patterns (${secretHits.join(', ')}).`,
          ],
        };
      }
      let parsedUnknown: unknown;
      try {
        parsedUnknown = parseJsonUnknown(rawJson);
      } catch (err: unknown) {
        return {
          ok: false,
          errors: [
            err instanceof Error
              ? `Invalid JSON in harness definition: ${err.message}`
              : 'Invalid JSON in harness definition.',
          ],
        };
      }
      if (!isRecord(parsedUnknown)) {
        return {
          ok: false,
          errors: ['Harness definition root must be a JSON object.'],
        };
      }
      const explicitId = parsedUnknown['harness_id'];
      const targetId =
        harnessId ?? (typeof explicitId === 'string' ? explicitId : undefined);
      if (
        harnessId !== undefined &&
        typeof explicitId === 'string' &&
        explicitId !== harnessId
      ) {
        return {
          ok: false,
          errors: [
            `Harness harness_id "${explicitId}" does not match target "${harnessId}".`,
          ],
        };
      }
      const existing =
        targetId !== undefined ? harnessesById.get(targetId) : undefined;
      const mergedObject =
        existing !== undefined
          ? mergeHarnessObjects(existing.rawObject, parsedUnknown, true)
          : mergeHarnessObjects({}, parsedUnknown, true);

      const validated = validateAndBuildHarnessEntry(mergedObject);
      if (!validated.ok || validated.rawObject === undefined) {
        return validated.ok
          ? { ok: false, errors: ['Failed to build harness entry.'] }
          : validated;
      }
      harnessesById.set(validated.definition.harness_id, {
        definition: validated.definition,
        rawObject: validated.rawObject,
      });
      return {
        ok: true,
        definition: validated.definition,
        rawJson: validated.rawJson,
      };
    },

    registerAgentJson(rawJson: string, tsMs?: number): ParseAgentConfigResult {
      ensureAgentsLoaded(tsMs);
      const result = parseAndValidateAgentConfigJson(rawJson, tsMs);
      if (!result.ok) {
        return result;
      }
      agentsById.set(result.config.agent_id, {
        config: result.config,
        profile: result.profile,
        isBuiltIn: false,
      });
      return result;
    },

    registerFlowJson(
      rawJson: string,
      options?: RegisterFlowOptions,
    ): ParseFlowConfigResult {
      ensureFlowsLoaded();
      const result = parseAndValidateFlowConfigJson(rawJson);
      if (!result.ok) {
        return result;
      }
      const targetIsTemplate = options?.asTemplate ?? result.config.is_template;
      const resolvedConfig: FlowConfigFile =
        targetIsTemplate === result.config.is_template
          ? result.config
          : {
              ...result.config,
              is_template: targetIsTemplate,
            };
      const resolvedGraph: FlowGraph =
        targetIsTemplate === result.config.is_template
          ? result.graph
          : turnRoundFlowEngine.compileConfigToGraph(resolvedConfig);

      if (targetIsTemplate) {
        flowTemplatesById.set(resolvedConfig.flow_id, resolvedConfig);
      } else {
        createdFlowsById.set(resolvedConfig.flow_id, resolvedConfig);
      }

      return {
        ok: true,
        config: resolvedConfig,
        graph: resolvedGraph,
      };
    },

    registerSessionTemplateJson(rawJson: string): ParseSessionTemplateResult {
      ensureSessionsLoaded();
      const currentAgents = listAgents();
      const currentFlows = [...listFlowTemplates(), ...listCreatedFlows()];
      const result = parseAndValidateSessionTemplateJson(
        rawJson,
        currentAgents,
        currentFlows,
      );
      if (!result.ok) {
        return result;
      }
      sessionTemplatesById.set(result.document.template_id, result.document);
      return result;
    },

    exportHarnessJson(harnessId: HarnessId): string | null {
      ensureHarnessesLoaded();
      const entry = harnessesById.get(harnessId);
      if (entry === undefined) {
        return null;
      }
      return JSON.stringify(entry.rawObject, null, 2);
    },

    exportAgentJson(agent: AgentProfile): string | null {
      const config = buildExportableAgentConfigFile(agent);
      if (config === null) {
        return null;
      }
      return JSON.stringify(config, null, 2);
    },

    exportFlowJson(graph: FlowGraph, options?: ExportFlowOptions): string {
      return turnRoundFlowEngine.buildConfigFileDocument(graph, options)
        .raw_json;
    },

    exportSessionTemplateJson(templateId: string): string | null {
      ensureSessionsLoaded();
      const doc = sessionTemplatesById.get(templateId);
      if (doc === undefined) {
        return null;
      }
      return doc.raw_json;
    },

    reset(): void {
      harnessesInitialized = false;
      agentsInitialized = false;
      flowsInitialized = false;
      sessionsInitialized = false;
      harnessesById.clear();
      agentsById.clear();
      flowTemplatesById.clear();
      createdFlowsById.clear();
      sessionTemplatesById.clear();
    },
  };
}

export const defaultDefinitionRegistry: DefinitionRegistry =
  createDefinitionRegistry();
