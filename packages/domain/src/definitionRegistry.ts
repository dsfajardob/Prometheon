import type {
  AgentBackingKind,
  AgentConfigFile,
  AgentProfile,
  CommitAuthorMode,
  DeliveryPolicy,
  FallbackEntry,
  FlowConfigFile,
  FlowGraph,
  FlowTreeBundle,
  HarnessCommandDef,
  HarnessCommandSpec,
  HarnessDefinitionFile,
  HarnessEstimateDefaults,
  HarnessId,
  HarnessModelDef,
  EstimateRange,
  LoopGuardConfig,
  SizeEstimateDefault,
  OutputContract,
  PluginListEntry,
  PluginOverride,
  SessionTemplateConfigFile,
  SessionTemplateDocument,
  SessionTemplateTurnDef,
  SubAgentTokenAccounting,
  TurnOutputRequirement,
  TurnOutputSpec,
  Value,
} from '@prometheon/contracts';
import {
  KNOWN_AGENT_CONFIG_KEYS,
  MAX_CHILD_DEPTH,
  extractLegacySwitchBooleans,
  isSafeRelativePath,
  migrateLegacySwitchBooleans,
  validateAssetWorker,
  validateDataFields,
} from '@prometheon/contracts';
import { turnRoundFlowEngine } from './flowEngineClass';
import {
  BUNDLED_AGENT_DEFINITION_FILES,
  BUNDLED_FLOW_DEFINITION_FILES,
  BUNDLED_HARNESS_DEFINITION_FILES,
  BUNDLED_SESSION_DEFINITION_FILES,
} from './generatedDefinitions';
import { parseAgentConfigFile, parseFlowConfigFile } from './harnessApiClient';
import { isFlowCardProducing } from './kanbanRules';
import { findSecretPatternMatches, hasBearerToken } from './secretScan';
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
  parseHarnessModelDef,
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

export type ParseFlowTreeBundleResult =
  | { readonly ok: true; readonly bundle: FlowTreeBundle; readonly graphs: readonly FlowGraph[] }
  | { readonly ok: false; readonly errors: readonly string[] };

export type ParseSessionTemplateResult =
  | { readonly ok: true; readonly document: SessionTemplateDocument }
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
  getHarness(harnessId: HarnessId): HarnessDefinitionFile | undefined;
  listHarnesses(): readonly HarnessDefinitionFile[];
  listHarnessCommands(harnessId: HarnessId): readonly HarnessCommandSpec[];
  listAgents(nowUtcMs?: number): readonly AgentProfile[];
  listFlowTemplates(repoPath?: string): readonly FlowGraph[];
  listCreatedFlows(repoPath?: string): readonly FlowGraph[];
  listSessionTemplates(): readonly SessionTemplateDocument[];
  registerAgentJson(rawJson: string, tsMs?: number): ParseAgentConfigResult;
  registerFlowJson(
    rawJson: string,
    options?: RegisterFlowOptions,
  ): ParseFlowConfigResult;
  registerSessionTemplateJson(rawJson: string): ParseSessionTemplateResult;
  exportAgentJson(agent: AgentProfile): string | null;
  exportFlowJson(graph: FlowGraph, options?: ExportFlowOptions): string;
  exportSessionTemplateJson(templateId: string): string | null;
  reset(): void;
}

export { findSecretPatternMatches };

function scanDefinitionSecrets(rawText: string): readonly string[] {
  const hits = [...findSecretPatternMatches(rawText)];
  if (hasBearerToken(rawText) && !hits.includes('bearer-token')) {
    hits.push('bearer-token');
  }
  return hits;
}

const SAFE_DEFINITION_ID_REGEX = /^[A-Za-z0-9][A-Za-z0-9_-]*$/;

function isSafeDefinitionId(id: string): boolean {
  const trimmed = id.trim();
  if (trimmed.length === 0 || trimmed !== id) {
    return false;
  }
  return SAFE_DEFINITION_ID_REGEX.test(trimmed);
}

/**
 * The `definition_version` rule for flow and agent files (the same in the daemon and in
 * `scripts/sync-definitions.mjs`): missing or null means version 1, anything else must be an
 * integer of 1 or more.
 */
export function definitionVersionError(version: number | null | undefined): string | null {
  if (version === undefined || version === null) {
    return null;
  }
  return Number.isInteger(version) && version >= 1 && version <= 4294967295
    ? null
    : `definition_version must be an integer of 1 or more, got ${String(version)}.`;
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
        ...(contract.fields !== undefined
          ? {
              fields:
                contract.fields !== null
                  ? contract.fields.map((field) => ({
                      name: field.name,
                      field_type: field.field_type,
                      ...(field.required !== undefined ? { required: field.required } : {}),
                      ...(field.description !== undefined ? { description: field.description } : {}),
                    }))
                  : null,
            }
          : {}),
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

function cloneFallbackEntry(entry: FallbackEntry): FallbackEntry {
  return {
    harness_id: entry.harness_id,
    model: entry.model,
    ...(entry.effort != null ? { effort: entry.effort } : {}),
  };
}

function clonePluginOverride(override: PluginOverride): PluginOverride {
  let settings: Record<string, Value> | undefined;
  if (override.settings != null) {
    settings = {};
    for (const [key, entry] of Object.entries(override.settings)) {
      settings[key] = cloneJsonValue(entry);
    }
  }
  return {
    ...(override.enabled != null ? { enabled: override.enabled } : {}),
    ...(settings !== undefined ? { settings } : {}),
    ...(override.context_providers != null
      ? { context_providers: [...override.context_providers] }
      : {}),
    ...(override.switches != null
      ? { switches: { ...override.switches } }
      : {}),
  };
}

function clonePluginOverrides(
  plugins: Readonly<Record<string, PluginOverride>>,
): Record<string, PluginOverride> {
  const cloned: Record<string, PluginOverride> = {};
  for (const [id, override] of Object.entries(plugins)) {
    cloned[id] = clonePluginOverride(override);
  }
  return cloned;
}

function cloneLoopGuard(loopGuard: LoopGuardConfig): LoopGuardConfig {
  return {
    ...(loopGuard.enabled !== undefined ? { enabled: loopGuard.enabled } : {}),
    ...(loopGuard.repeat_threshold !== undefined
      ? { repeat_threshold: loopGuard.repeat_threshold }
      : {}),
  };
}

export function agentConfigFileToProfile(
  config: AgentConfigFile,
  tsMs: number = Date.now(),
  installedPlugins?: readonly PluginListEntry[],
): AgentProfile {
  const backingKind: AgentBackingKind = config.backing_kind ?? 'ConfigFile';
  const isRawCli = backingKind === 'CliHarnessClass';
  const legacySwitches =
    installedPlugins !== undefined && installedPlugins.length > 0
      ? extractLegacySwitchBooleans(config, KNOWN_AGENT_CONFIG_KEYS)
      : {};
  const basePlugins = config.plugins != null ? clonePluginOverrides(config.plugins) : undefined;
  const resolvedPlugins =
    installedPlugins !== undefined && Object.keys(legacySwitches).length > 0
      ? migrateLegacySwitchBooleans(legacySwitches, basePlugins, installedPlugins)
      : basePlugins;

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
      ...(config.asset_worker != null
        ? { asset_worker: { ...config.asset_worker, ways: [...config.asset_worker.ways] } }
        : {}),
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
      stop_on_repeat: true,
      fallback_models: [...config.fallback_models],
      fallback_when_judging: config.fallback_when_judging,
      ...(config.fallbacks != null
        ? { fallbacks: config.fallbacks.map(cloneFallbackEntry) }
        : {}),
      quota_windows: [],
      backing_kind: backingKind,
      harness_class: config.harness_class,
      config_file_path: isRawCli ? null : `agents/${config.agent_id}.json`,
      capabilities: [...config.capabilities],
      ...(config.context_mode != null ? { context_mode: config.context_mode } : {}),
      ...(config.env_names != null ? { env_names: [...config.env_names] } : {}),
      ...(config.sort_index != null ? { sort_index: config.sort_index } : {}),
      ...(resolvedPlugins != null ? { plugins: resolvedPlugins } : {}),
      ...(config.coordinator_commands != null ? { coordinator_commands: [...config.coordinator_commands] } : {}),
    },
    ...(config.loop_guard != null ? { loop_guard: cloneLoopGuard(config.loop_guard) } : {}),
    created_at_utc_ms: tsMs,
    updated_at_utc_ms: tsMs,
  };
}

export function parseAndValidateAgentConfigJson(
  rawJson: string,
  tsMs: number = Date.now(),
  installedPlugins?: readonly PluginListEntry[],
): ParseAgentConfigResult {
  const secretHits = scanDefinitionSecrets(rawJson);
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
  const agentVersionError = definitionVersionError(config.definition_version);
  if (agentVersionError !== null) {
    errors.push(agentVersionError);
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
  const harnessDef = defaultDefinitionRegistry.getHarness(config.provider);
  // An empty model means the CLI's own default, for a harness that ships no model list.
  if (config.model.trim().length === 0 && (harnessDef?.models.length ?? 1) > 0) {
    errors.push('Agent model must not be empty.');
  }
  if (harnessDef === undefined) {
    const known = defaultDefinitionRegistry
      .listHarnesses()
      .map((item) => item.harness_id)
      .join(', ');
    errors.push(
      `Unknown harness "${config.provider}" (known harnesses: ${known}).`,
    );
  } else if (config.harness_class !== harnessDef.harness_class) {
    errors.push(
      `harness_class "${config.harness_class}" does not match provider "${config.provider}" (expected "${harnessDef.harness_class}").`,
    );
  }

  if (config.budgets.timeout_secs <= 0) {
    errors.push('Agent budgets.timeout_secs must be greater than 0.');
  }
  // The asset settings as the daemon reads and checks them; the CLI's capabilities are not
  // known here, so the Picture way is judged by the daemon only.
  if (config.asset_worker != null) {
    if (config.runtime_kind === 'custom_program') {
      errors.push('asset_worker: A custom program cannot be an asset worker.');
    }
    for (const problem of validateAssetWorker(config.asset_worker, config.tools, config.output_contract, null)) {
      errors.push(`${problem.field.replace(/^runtime\./, '')}: ${problem.message}`);
    }
  }
  // As the daemon refuses it: a custom program runs no CLI, so it cannot answer a session's chat.
  if (config.runtime_kind === 'custom_program' && (config.coordinator_commands?.length ?? 0) > 0) {
    errors.push('A custom program agent cannot declare coordinator_commands.');
  }
  // An imported agent's data fields keep the agent form's rule; data with no field list takes any fields.
  const contract = config.output_contract;
  if (contract.kind === 'data' && contract.fields != null) {
    for (const [field, why] of Object.entries(validateDataFields(contract.fields))) errors.push(`${field}: ${why}`);
  }

  if (errors.length > 0) {
    return { ok: false, errors };
  }

  return {
    ok: true,
    config,
    profile: agentConfigFileToProfile(config, tsMs, installedPlugins),
  };
}

/**
 * The most questions a flow's `max_questions_per_asking` may allow in one asking; the same cap
 * as Rust `QUESTIONS_PER_ASKING_MAX`.
 */
const QUESTIONS_PER_ASKING_MAX = 8;

export function parseAndValidateFlowConfigJson(
  rawJson: string,
  options?: ParseFlowConfigOptions,
): ParseFlowConfigResult {
  const secretHits = scanDefinitionSecrets(rawJson);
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
  const flowVersionError = definitionVersionError(config.definition_version);
  if (flowVersionError !== null) {
    errors.push(flowVersionError);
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
  // `question_policy` (on the flow and on each step) is carried by the parser, which refuses a
  // name that is not a policy; the cap is checked here.
  const questionCap = config.max_questions_per_asking;
  if (
    questionCap !== undefined &&
    questionCap !== null &&
    (!Number.isInteger(questionCap) || questionCap < 1 || questionCap > QUESTIONS_PER_ASKING_MAX)
  ) {
    errors.push(`Flow max_questions_per_asking must be an integer from 1 to ${String(QUESTIONS_PER_ASKING_MAX)}.`);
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

  const agentNodeIds = new Set<string>(config.agents.map((a) => a.node_id));
  const loopNodeIds = new Set<string>(config.loops.map((l) => l.node_id));
  const allConnectableNodeIds = new Set<string>([
    config.start_node.node_id,
    ...config.inputs.map((i) => i.node_id),
    ...agentNodeIds,
    ...loopNodeIds,
    ...(config.routers ?? []).map((r) => r.node_id),
  ]);
  const checkScopeRefs = (
    kind: string,
    nodeId: string,
    turnId?: string | null,
    roundId?: string | null,
    parentLoopId?: string | null,
  ): void => {
    if (turnId !== undefined && turnId !== null && !turnIds.has(turnId)) {
      errors.push(`${kind} node "${nodeId}" references unknown turn_id "${turnId}".`);
    }
    if (roundId !== undefined && roundId !== null && !roundIds.has(roundId)) {
      errors.push(`${kind} node "${nodeId}" references unknown round_id "${roundId}".`);
    }
    if (parentLoopId !== undefined && parentLoopId !== null && !loopNodeIds.has(parentLoopId)) {
      errors.push(`${kind} node "${nodeId}" references unknown parent_loop_id "${parentLoopId}".`);
    }
  };

  for (const inputDef of config.inputs) {
    checkScopeRefs('Input', inputDef.node_id, inputDef.turn_id);
  }
  for (const loopDef of config.loops) {
    checkScopeRefs('Loop', loopDef.node_id, loopDef.turn_id, loopDef.round_id);
    if (!Number.isInteger(loopDef.policy.max_iterations) || loopDef.policy.max_iterations < 1) {
      errors.push(`Loop node "${loopDef.node_id}" policy.max_iterations must be a positive integer.`);
    }
    for (const memberNodeId of loopDef.member_node_ids) {
      if (!agentNodeIds.has(memberNodeId)) {
        errors.push(`Loop node "${loopDef.node_id}" references unknown agent node "${memberNodeId}" in member_node_ids.`);
      }
    }
  }

  const knownAgentIds =
    options?.knownAgents !== undefined
      ? new Set<string>(options.knownAgents.map((agent) => agent.id))
      : null;

  for (const agentDef of config.agents) {
    checkScopeRefs('Agent', agentDef.node_id, agentDef.turn_id, agentDef.round_id, agentDef.parent_loop_id);
    if (knownAgentIds !== null && agentDef.agent_id !== undefined && agentDef.agent_id !== null && !knownAgentIds.has(agentDef.agent_id)) {
      errors.push(`Agent node "${agentDef.node_id}" references unknown agent_id "${agentDef.agent_id}".`);
    }
    for (const task of agentDef.turn_tasks ?? []) {
      checkScopeRefs('Agent', `${agentDef.node_id} (turn_tasks)`, task.turn_id, undefined, task.parent_loop_id);
    }
  }

  for (const routerDef of config.routers ?? []) {
    checkScopeRefs('Router', routerDef.node_id, routerDef.turn_id, routerDef.round_id, routerDef.parent_loop_id);
    const routeIds = new Set<string>();
    let defaultRouteCount = 0;
    for (const rule of routerDef.routes ?? []) {
      if (rule.id.trim().length === 0) errors.push(`Router node "${routerDef.node_id}" contains a route with an empty id.`);
      else if (routeIds.has(rule.id)) errors.push(`Router node "${routerDef.node_id}" has duplicate route id "${rule.id}".`);
      else routeIds.add(rule.id);
      if (rule.is_default) defaultRouteCount += 1;
    }
    if (defaultRouteCount > 1) {
      errors.push(`Router node "${routerDef.node_id}" cannot declare more than one default branch.`);
    }
  }

  for (const sub of config.subflow_nodes ?? []) {
    checkScopeRefs('SubFlow', sub.node_id, sub.turn_id, sub.round_id, sub.parent_loop_id);
  }

  const talkLineIds = new Set<string>();
  for (const talk of config.talk_lines ?? []) {
    if (talk.id.trim().length === 0) errors.push('talk_lines entry id must not be empty.');
    else if (talkLineIds.has(talk.id)) errors.push(`Duplicate talk_line id "${talk.id}" in flow definition.`);
    else talkLineIds.add(talk.id);
    if (!allConnectableNodeIds.has(talk.from_node)) errors.push(`Talk line "${talk.id}" references unknown from_node "${talk.from_node}".`);
    if (!allConnectableNodeIds.has(talk.to_node)) errors.push(`Talk line "${talk.id}" references unknown to_node "${talk.to_node}".`);
    if (talk.turn_id !== undefined && talk.turn_id !== null && !turnIds.has(talk.turn_id)) {
      errors.push(`Talk line "${talk.id}" references unknown turn_id "${talk.turn_id}".`);
    }
  }

  for (const [idx, prereq] of (config.prerequisites ?? []).entries()) {
    if (prereq.trim().length === 0) errors.push(`prerequisites[${String(idx)}] must not be empty.`);
  }
  // What a flow takes follows the rule of a data output's fields; a flow may take nothing.
  const takes = config.interface?.takes ?? [];
  if (takes.length > 0) for (const why of Object.values(validateDataFields(takes))) errors.push(`Takes: ${why}`);

  errors.push(...validateDefaultPins(config, turnIds));
  // Whether the agent exists is not checked: a flow may be imported before its agents.
  const responder = config.default_responder_agent_id;
  if (responder !== undefined && responder !== null && !isSafeDefinitionId(responder)) {
    errors.push(
      `Invalid default_responder_agent_id "${responder}": must be a non-empty safe identifier without path separators.`,
    );
  }
  errors.push(...validateStepTransitionFields(parsed));
  // Like the agent ids above: with no agent list, which documents a step declares is not checked here.
  errors.push(...validateStepCheckFields(parsed, options?.knownAgents ?? null));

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
      errors: validationErrors.map((err) => formatValidationError(err)),
    };
  }

  return { ok: true, config, graph };
}

/** `FlowTreeBundle::schema_version` this build reads (`FLOW_TREE_BUNDLE_SCHEMA_VERSION`). */
export const FLOW_TREE_BUNDLE_SCHEMA_VERSION: number = 1;
/** The most flows one bundle holds, the root counted (`MAX_BUNDLE_FLOWS`). */
export const MAX_BUNDLE_FLOWS: number = 32;

/**
 * Twin of the daemon's check of a bundled import (`FlowTreeBundle`), made before any flow is
 * written: every flow passes `parseAndValidateFlowConfigJson`, each flow is there once and before
 * the flows that run it (so none runs itself), the root is last, and there are at most
 * `MAX_BUNDLE_FLOWS` flows and `MAX_CHILD_DEPTH` levels of flows below any of them.
 */
export function parseAndValidateFlowTreeBundleJson(rawJson: string, options?: ParseFlowConfigOptions): ParseFlowTreeBundleResult {
  const secretHits = scanDefinitionSecrets(rawJson);
  if (secretHits.length > 0) {
    return { ok: false, errors: [`Flow bundle must not contain credentials or API key patterns (${secretHits.join(', ')}).`] };
  }
  let parsed: unknown;
  try {
    parsed = parseJsonUnknown(rawJson);
  } catch (err: unknown) {
    return { ok: false, errors: [err instanceof Error ? `Invalid JSON in flow bundle: ${err.message}` : 'Invalid JSON in flow bundle.'] };
  }
  if (!isRecord(parsed)) return { ok: false, errors: ['A flow bundle must be a JSON object.'] };
  const errors: string[] = [];
  if (parsed['schema_version'] !== FLOW_TREE_BUNDLE_SCHEMA_VERSION) {
    errors.push(`Unsupported flow bundle schema_version ${String(parsed['schema_version'])} (expected ${String(FLOW_TREE_BUNDLE_SCHEMA_VERSION)}).`);
  }
  const rootFlowId = typeof parsed['root_flow_id'] === 'string' ? parsed['root_flow_id'] : '';
  const rawFlows = Array.isArray(parsed['flows']) ? parsed['flows'] : [];
  if (rawFlows.length === 0 || rawFlows.length > MAX_BUNDLE_FLOWS) {
    errors.push(`A flow bundle holds 1 to ${String(MAX_BUNDLE_FLOWS)} flows, got ${String(rawFlows.length)}.`);
  }
  let secretWarnings: NonNullable<FlowTreeBundle['secret_warnings']> = [];
  try {
    secretWarnings = parsed['secret_warnings'] === undefined ? [] : expectArray(parsed['secret_warnings'], 'secret_warnings').map((item, idx) => {
      const rec = expectRecord(item, `secret_warnings[${String(idx)}]`);
      return { location: expectString(rec['location'], 'location'), pattern_id: expectString(rec['pattern_id'], 'pattern_id'), message: expectString(rec['message'], 'message') };
    });
  } catch (err: unknown) {
    errors.push(err instanceof Error ? err.message : 'Invalid secret_warnings in flow bundle.');
  }
  if (errors.length > 0) return { ok: false, errors };

  const bundled = new Set(rawFlows.map((raw) => (isRecord(raw) && typeof raw['flow_id'] === 'string' ? raw['flow_id'] : '')));
  // How many levels of flows of the bundle each flow runs below it; a flow from outside counts one.
  const levels = new Map<string, number>();
  const flows: FlowConfigFile[] = [];
  const graphs: FlowGraph[] = [];
  for (const [idx, raw] of rawFlows.entries()) {
    const at = `flows[${String(idx)}]`;
    const result = parseAndValidateFlowConfigJson(JSON.stringify(raw), options);
    if (!result.ok) {
      errors.push(...result.errors.map((why) => `${at}: ${why}`));
      continue;
    }
    const { config } = result;
    if (levels.has(config.flow_id)) errors.push(`${at}: flow "${config.flow_id}" is in the bundle twice.`);
    let level = 0;
    for (const step of config.subflow_nodes ?? []) {
      const below = levels.get(step.flow_id);
      if (below === undefined && bundled.has(step.flow_id)) errors.push(`${at}: "${config.flow_id}" runs "${step.flow_id}", which must come before it.`);
      level = Math.max(level, (below ?? 0) + 1);
    }
    if (level > MAX_CHILD_DEPTH) errors.push(`${at}: "${config.flow_id}" nests ${String(level)} levels of flows; at most ${String(MAX_CHILD_DEPTH)} are allowed.`);
    levels.set(config.flow_id, level);
    flows.push(config);
    graphs.push(result.graph);
  }
  if (errors.length === 0 && flows.at(-1)?.flow_id !== rootFlowId) errors.push(`The root flow "${rootFlowId}" must be the last flow of the bundle.`);
  if (errors.length > 0) return { ok: false, errors };
  return { ok: true, bundle: { schema_version: FLOW_TREE_BUNDLE_SCHEMA_VERSION, root_flow_id: rootFlowId, flows, secret_warnings: secretWarnings }, graphs };
}

function validateDefaultPins(
  config: FlowConfigFile,
  turnIds: ReadonlySet<string>,
): string[] {
  const pins = config.default_pins;
  if (pins === undefined || pins === null) {
    return [];
  }
  const producingNodeIds = new Set<string>([
    ...config.agents.map((a) => a.node_id),
    ...config.loops.map((l) => l.node_id),
    ...(config.routers ?? []).map((r) => r.node_id),
    ...(config.code_nodes ?? []).map((c) => c.node_id),
  ]);
  const seenNames = new Set<string>();
  const errors: string[] = [];
  for (let i = 0; i < pins.length; i += 1) {
    const pin = pins[i];
    if (pin === undefined) continue;
    const name = pin.name.trim();
    if (name.length === 0) {
      errors.push(`default_pins[${String(i)}].name must not be empty.`);
      continue;
    }
    if (seenNames.has(name)) {
      errors.push(`Duplicate default_pins name "${name}".`);
    } else {
      seenNames.add(name);
    }
    if (pin.label !== undefined && pin.label !== null && pin.label.trim().length === 0) {
      errors.push(`default_pins "${name}" label must not be empty.`);
    }
    if (pin.unit !== undefined && pin.unit !== null && pin.unit.trim().length === 0) {
      errors.push(`default_pins "${name}" unit must not be empty.`);
    }
    switch (pin.source.kind) {
      case 'kpi':
        if (pin.source.kpi_name.trim().length === 0) {
          errors.push(`default_pins "${name}" source.kpi_name must not be empty.`);
        }
        break;
      case 'step_output':
        if (!turnIds.has(pin.source.step_id)) {
          errors.push(`default_pins "${name}" references unknown step_id "${pin.source.step_id}".`);
        }
        if (pin.source.field_path.trim().length === 0) {
          errors.push(`default_pins "${name}" source.field_path must not be empty.`);
        }
        break;
      case 'node_output':
        if (!producingNodeIds.has(pin.source.node_id)) {
          errors.push(`default_pins "${name}" references unknown node_id "${pin.source.node_id}".`);
        }
        if (pin.source.field_path.trim().length === 0) {
          errors.push(`default_pins "${name}" source.field_path must not be empty.`);
        }
        break;
      default:
        throw new Error(`Unexpected default_pins source: ${String(pin.source satisfies never)}`);
    }
  }
  return errors;
}

// Step transition fields. These rules match `scripts/sync-definitions.mjs` and the
// whitelist of `crates/flow-engine/src/conditions.rs`.
const STEP_SKIP_CONDITIONS: ReadonlySet<unknown> = new Set(['input_is_spec', 'user_authored_cards']);
const STEP_MODES: ReadonlySet<unknown> = new Set(['standard', 'per_card_loop']);
const STEP_SEGMENTS: ReadonlySet<unknown> = new Set(['before', 'main', 'after']);
const AFTER_CADENCES: ReadonlySet<unknown> = new Set(['each_round', 'session_end']);
const MAX_CONDITION_LEN = 512;
const CONDITION_WORDS: ReadonlySet<string> = new Set([
  'output', 'card', 'tag', 'iteration', 'context', 'verdict', 'approved', 'given', 'true', 'false', 'null',
]);
const CONDITION_KEYWORDS: ReadonlySet<string> = new Set(['and', 'or', 'not', 'in', 'contains']);
const CONDITION_OPERATORS: ReadonlySet<string> = new Set(['==', '!=', '<', '<=', '>', '>=', '&&', '||', '!']);

/** Names the first word or operator of a step condition that is not on the whitelist. */
export function findConditionProblem(raw: string): string | null {
  const text = raw.trim();
  const chars = Array.from(text); // code points, as Rust `chars()`
  if (chars.length > MAX_CONDITION_LEN) {
    return `is ${String(chars.length)} characters long; at most ${String(MAX_CONDITION_LEN)}`;
  }
  const isDigit = (c: string | undefined): boolean => c !== undefined && c >= '0' && c <= '9';
  const isWord = (c: string | undefined): boolean => c !== undefined && /[A-Za-z0-9_-]/.test(c);
  let i = 0;
  let afterOperand = false;
  let afterDot = false;
  while (i < chars.length) {
    const start = i;
    const ch = chars[i] ?? '';
    i += 1;
    if (/\s/.test(ch)) continue;
    if (ch === '"' || ch === "'") {
      while (i < chars.length) {
        const c = chars[i];
        i += c === '\\' ? 2 : 1;
        if (c === ch) break;
      }
      afterOperand = true;
    } else if (isDigit(ch) || (ch === '-' && !afterOperand && isDigit(chars[i]))) {
      while (isDigit(chars[i]) || chars[i] === '.') i += 1;
      afterOperand = true;
      afterDot = false;
    } else if (/[A-Za-z_]/.test(ch)) {
      while (isWord(chars[i])) i += 1;
      const word = chars.slice(start, i).join('');
      const isOperand = afterDot || CONDITION_WORDS.has(word);
      if (!isOperand && !CONDITION_KEYWORDS.has(word)) {
        return afterOperand ? `uses unknown operator '${word}'` : `uses unknown name '${word}'`;
      }
      afterOperand = isOperand;
      afterDot = false;
    } else if ('=!<>&|'.includes(ch)) {
      while ('=!<>&|'.includes(chars[i] ?? 'x')) i += 1;
      const op = chars.slice(start, i).join('');
      if (!CONDITION_OPERATORS.has(op)) return `uses unknown operator '${op}'`;
      afterOperand = false;
    } else if (ch === '.') {
      afterDot = true;
    } else if (ch === ')' || ch === ']') {
      afterOperand = true;
    } else if (ch === '(' || ch === '[' || ch === ',') {
      afterOperand = false;
    } else {
      return `uses unknown operator '${ch}'`;
    }
  }
  return null;
}

/**
 * Checks the optional step fields `skippable_when`, `step_mode`, `segment`, `after_cadence`,
 * `prerequisite_outputs` and `max_parallel_cards`, the edge field `when` and router route
 * conditions, on a raw flow definition.
 */
export function validateStepTransitionFields(raw: unknown): string[] {
  const errors: string[] = [];
  const flow = isRecord(raw) ? raw : {};
  const turns = (Array.isArray(flow['turns']) ? flow['turns'] : []).filter(isRecord);
  for (const turn of turns) {
    const id = String(turn['id']);
    const skip = turn['skippable_when'];
    if (skip !== undefined && skip !== null && !STEP_SKIP_CONDITIONS.has(skip)) {
      errors.push(`Turn "${id}" skippable_when must be input_is_spec or user_authored_cards.`);
    }
    const mode = turn['step_mode'];
    if (mode !== undefined && mode !== null && !STEP_MODES.has(mode)) {
      errors.push(`Turn "${id}" step_mode must be standard or per_card_loop.`);
    }
    const segment = turn['segment'];
    if (segment !== undefined && segment !== null && !STEP_SEGMENTS.has(segment)) {
      errors.push(`Turn "${id}" segment must be before, main or after.`);
    }
    const cadence = turn['after_cadence'];
    if (cadence !== undefined && cadence !== null && !AFTER_CADENCES.has(cadence)) {
      errors.push(`Turn "${id}" after_cadence must be each_round or session_end.`);
    }
    const maxCards = turn['max_parallel_cards'];
    if (
      maxCards !== undefined &&
      maxCards !== null &&
      (typeof maxCards !== 'number' || !Number.isInteger(maxCards) || maxCards < 1 || maxCards > 0xffff_ffff)
    ) {
      errors.push(`Turn "${id}" max_parallel_cards must be an integer >= 1.`);
    }
    const prerequisites = turn['prerequisite_outputs'];
    if (prerequisites === undefined || prerequisites === null) continue;
    if (!Array.isArray(prerequisites)) {
      errors.push(`Turn "${id}" prerequisite_outputs must be an array of output names.`);
      continue;
    }
    const upstream = new Set(
      turns
        .filter((other) => Number(other['order_index']) < Number(turn['order_index']))
        .map((other) => other['output_name']),
    );
    for (const name of prerequisites) {
      if (typeof name !== 'string' || !upstream.has(name)) {
        errors.push(`Turn "${id}" prerequisite_outputs names "${String(name)}", which no earlier step outputs.`);
      }
    }
  }
  for (const conn of (Array.isArray(flow['connections']) ? flow['connections'] : []).filter(isRecord)) {
    const when = conn['when'];
    if (when === undefined || when === null) continue;
    const problem = typeof when === 'string' ? findConditionProblem(when) : 'must be a string';
    if (problem !== null) {
      errors.push(`Connection "${String(conn['id'])}" condition ${problem}.`);
    }
  }
  for (const router of (Array.isArray(flow['routers']) ? flow['routers'] : []).filter(isRecord)) {
    for (const route of (Array.isArray(router['routes']) ? router['routes'] : []).filter(isRecord)) {
      const when = route['when'];
      if (when === undefined || when === null) continue;
      // The prefix and whitelist text of Rust `check_router_routes`. An owner route reads a card
      // as the router reads an output: `tag` is the card's tag and `card.folder_id` its folder.
      const problem = typeof when === 'string' ? findConditionProblem(when) : 'must be a string';
      if (problem !== null) {
        errors.push(`Router '${String(router['node_id'])}' route '${String(route['id'])}' condition ${problem}`);
      }
    }
  }
  return errors;
}

/** The most revisions a step check may ask for; the same cap as Rust `MAX_CHECK_RETRIES`. */
const MAX_CHECK_RETRIES = 5;

/**
 * Whether `path` is one document of record: a concrete file (no `* ? [ {` pattern) inside the
 * documents folder; the rule of Rust `documents_of_record_paths`.
 */
function isDocumentOfRecordPath(path: string): boolean {
  return !/[*?[{]/.test(path) && isSafeRelativePath(path);
}

/**
 * A protected document is a safe relative file path that an agent bound to the step declares
 * in its Text contract's expected files, or that an agent node of the step lists in its
 * `output_globs` as an exact path (no `*`, `?`, `[` or `{`).
 *
 * The documents a step may protect; the rule of Rust `protectable_documents`.
 */
function stepProtectableDocuments(
  stepId: unknown,
  bindings: readonly Record<string, unknown>[],
  agents: readonly AgentProfile[],
): Set<string> {
  const may = new Set<string>();
  for (const binding of bindings.filter((b) => b['turn_id'] === stepId)) {
    const contract = agents.find((a) => a.id === binding['agent_id'])?.output_contract;
    const declared = contract?.kind === 'text' ? contract.expected_files : [];
    const globs = binding['output_globs'];
    const captured = Array.isArray(globs) ? globs.filter((g): g is string => typeof g === 'string') : [];
    for (const file of [...declared, ...captured].map((f) => f.trim())) {
      if (isDocumentOfRecordPath(file)) may.add(file);
    }
  }
  return may;
}

/**
 * Checks the optional step fields `check_by`, `max_check_retries`, `protected_documents` and
 * `forbid_protected_doc_edits` on a raw flow definition: the checker must be an agent node of the
 * flow that outputs a Verdict, the other fields need it, and a protected document must be one
 * file (relative to the session's documents folder) that the step's own agents declare or
 * capture by an exact path (`stepProtectableDocuments`).
 * `agents` gives the known agents, read only when a step protects documents.
 */
export function validateStepCheckFields(raw: unknown, agents: readonly AgentProfile[] | null): string[] {
  const errors: string[] = [];
  const flow = isRecord(raw) ? raw : {};
  const turns = (Array.isArray(flow['turns']) ? flow['turns'] : []).filter(isRecord);
  const bindings = (Array.isArray(flow['agents']) ? flow['agents'] : []).filter(isRecord);
  const isSet = (value: unknown): boolean => value !== undefined && value !== null;
  for (const turn of turns) {
    const id = String(turn['id']);
    const checkBy = turn['check_by'];
    if (isSet(checkBy)) {
      const agent = bindings.find((a) => a['node_id'] === checkBy);
      const step = turns.find((t) => agent !== undefined && t['id'] === agent['turn_id']);
      const kind = agent?.['output_kind'] ?? step?.['output_kind'];
      if (agent === undefined) {
        errors.push(`Turn "${id}" check_by names unknown agent node ${JSON.stringify(checkBy)}.`);
      } else if (kind !== 'Verdict') {
        errors.push(`Turn "${id}" check_by names ${JSON.stringify(checkBy)}, which outputs no Verdict.`);
      }
    }
    for (const field of ['max_check_retries', 'protected_documents', 'forbid_protected_doc_edits']) {
      if (isSet(turn[field]) && !isSet(checkBy)) errors.push(`Turn "${id}" ${field} needs check_by.`);
    }
    const cap = turn['max_check_retries'];
    if (isSet(cap) && (typeof cap !== 'number' || !Number.isInteger(cap) || cap < 1 || cap > MAX_CHECK_RETRIES)) {
      errors.push(`Turn "${id}" max_check_retries must be an integer from 1 to ${String(MAX_CHECK_RETRIES)}.`);
    }
    const docs = turn['protected_documents'];
    if (isSet(docs) && !Array.isArray(docs)) {
      errors.push(`Turn "${id}" protected_documents must be a list of paths.`);
    } else if (Array.isArray(docs)) {
      const declared = agents === null ? null : stepProtectableDocuments(turn['id'], bindings, agents);
      for (const doc of docs) {
        const path = typeof doc === 'string' ? doc.trim() : null;
        if (path === null || !isDocumentOfRecordPath(path)) {
          errors.push(`Turn "${id}" protected_documents path ${JSON.stringify(doc)} must name one file inside the documents folder, not a pattern.`);
        } else if (declared !== null && !declared.has(path)) {
          errors.push(`Turn "${id}" protected_documents path "${path}" is not a document of record this step declares or captures by an exact path.`);
        }
      }
    }
    const forbid = turn['forbid_protected_doc_edits'];
    if (isSet(forbid) && typeof forbid !== 'boolean') {
      errors.push(`Turn "${id}" forbid_protected_doc_edits must be true or false.`);
    }
  }
  return errors;
}

function parseDeliveryPolicy(value: unknown, field: string): DeliveryPolicy {
  switch (value) {
    case 'AfterEachCard':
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
    ...(rec['sort_index'] !== undefined
      ? { sort_index: expectNullableNumber(rec['sort_index'], `${field}.sort_index`) }
      : {}),
  };
}

export function parseSessionTemplateDocument(
  value: unknown,
  field: string = 'SessionTemplateDocument',
): SessionTemplateDocument {
  const rec = expectRecord(value, field);
  const doc: SessionTemplateDocument = {
    template_id: expectString(rec['template_id'], `${field}.template_id`),
    file_path: expectString(rec['file_path'], `${field}.file_path`),
    has_cards_contract: expectBoolean(
      rec['has_cards_contract'],
      `${field}.has_cards_contract`,
    ),
    config: parseSessionTemplateConfigFile(rec['config'], `${field}.config`),
    raw_json: expectString(rec['raw_json'], `${field}.raw_json`),
  };
  // The plugin a contributed template comes from; missing for shipped and user templates.
  const pluginId = rec['source_plugin_id'];
  if (pluginId === undefined || pluginId === null) return doc;
  return { ...doc, source_plugin_id: expectString(pluginId, `${field}.source_plugin_id`) };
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
  const secretHits = scanDefinitionSecrets(rawJson);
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

function parseEstimateRange(value: unknown, field: string): EstimateRange {
  const rec = expectRecord(value, field);
  const count = (key: 'min' | 'max'): number => {
    const n = expectNumber(rec[key], `${field}.${key}`);
    if (!Number.isSafeInteger(n) || n < 0) {
      throw new Error(`Expected a whole number of 0 or more for ${field}.${key}`);
    }
    return n;
  };
  const range = { min: count('min'), max: count('max') };
  if (range.min > range.max) {
    throw new Error(`${field}: min ${String(range.min)} is above max ${String(range.max)}`);
  }
  return range;
}

function parseSizeEstimateDefault(value: unknown, field: string): SizeEstimateDefault {
  const rec = expectRecord(value, field);
  return {
    duration_secs: parseEstimateRange(rec['duration_secs'], `${field}.duration_secs`),
    tokens: parseEstimateRange(rec['tokens'], `${field}.tokens`),
  };
}

/**
 * Reads a harness file's `estimate_defaults` as the daemon does (`HarnessEstimateDefaults`):
 * every `min` at most its `max`, `cache_read_ratio` between 0 and 1, unknown keys ignored.
 * Throws with the field named.
 */
export function parseHarnessEstimateDefaults(value: unknown): HarnessEstimateDefaults {
  const field = 'estimate_defaults';
  const rec = expectRecord(value, field);
  const ratio = expectNumber(rec['cache_read_ratio'], `${field}.cache_read_ratio`);
  if (ratio < 0 || ratio > 1) {
    throw new Error(`${field}.cache_read_ratio: ${String(ratio)} is not between 0 and 1`);
  }
  return {
    s: parseSizeEstimateDefault(rec['s'], `${field}.s`),
    m: parseSizeEstimateDefault(rec['m'], `${field}.m`),
    l: parseSizeEstimateDefault(rec['l'], `${field}.l`),
    integration: parseSizeEstimateDefault(rec['integration'], `${field}.integration`),
    cache_read_ratio: ratio,
  };
}

/** Reads a harness file's `sub_agent_token_accounting`: one of the three values the daemon reads. */
export function parseSubAgentTokenAccounting(value: unknown): SubAgentTokenAccounting {
  switch (value) {
    case 'included_in_parent':
    case 'added_separately':
    case 'not_reported':
      return value;
    default:
      throw new Error('Invalid sub_agent_token_accounting');
  }
}

function parseHarnessDefinitionObject(
  rec: Readonly<Record<string, unknown>>,
): HarnessDefinitionFile {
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
    (item, idx) => parseHarnessModelDef(item, `models[${String(idx)}]`),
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
    ...(rec['polling_tools'] !== undefined
      ? { polling_tools: expectStringArray(rec['polling_tools'], 'polling_tools') }
      : {}),
    ...(rec['estimate_defaults'] !== undefined && rec['estimate_defaults'] !== null
      ? { estimate_defaults: parseHarnessEstimateDefaults(rec['estimate_defaults']) }
      : {}),
    ...(rec['sub_agent_token_accounting'] !== undefined && rec['sub_agent_token_accounting'] !== null
      ? { sub_agent_token_accounting: parseSubAgentTokenAccounting(rec['sub_agent_token_accounting']) }
      : {}),
  };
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
    ...(cmd.args !== undefined ? { args: cmdArgs !== null ? [...cmdArgs] : null } : {}),
    ...(cmd.output_parser !== undefined ? { output_parser: cmd.output_parser } : {}),
  };
}

interface RegisteredAgentEntry {
  readonly config: AgentConfigFile;
  readonly profile: AgentProfile;
  readonly isBuiltIn: boolean;
}

function formatUnknownHarnessLabel(provider: HarnessId): string {
  const trimmed = provider.trim();
  return trimmed.length > 0 ? `Unknown harness (${trimmed})` : 'Unknown harness';
}

function buildExportableAgentConfigFile(
  agent: AgentProfile,
  harnessDef?: { readonly harness_class: string },
): AgentConfigFile | null {
  if (agent.ui_meta?.backing_kind === 'CliHarnessClass') {
    return null;
  }
  if (agent.runtime.runtime_kind !== 'cli_harness') {
    return null;
  }

  const harnessClass =
    agent.ui_meta?.harness_class ??
    harnessDef?.harness_class ??
    formatUnknownHarnessLabel(agent.runtime.provider);
  const capabilities = [...(agent.ui_meta?.capabilities ?? [])];

  return {
    schema_version: 1,
    agent_id: agent.id,
    name: agent.name,
    role: agent.role,
    category: agent.ui_meta?.category ?? 'None',
    backing_kind: 'ConfigFile',
    harness_class: harnessClass,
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
    ...(agent.ui_meta?.fallbacks != null
      ? { fallbacks: agent.ui_meta.fallbacks.map(cloneFallbackEntry) }
      : {}),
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
    // As the daemon's export writes them: each only when set, `env_names` as variable names only.
    ...(agent.ui_meta?.context_mode != null ? { context_mode: agent.ui_meta.context_mode } : {}),
    ...(agent.ui_meta?.env_names != null ? { env_names: [...agent.ui_meta.env_names] } : {}),
    ...(agent.ui_meta?.sort_index != null ? { sort_index: agent.ui_meta.sort_index } : {}),
    ...(agent.loop_guard != null ? { loop_guard: cloneLoopGuard(agent.loop_guard) } : {}),
    ...(agent.runtime.asset_worker != null
      ? { asset_worker: { ...agent.runtime.asset_worker, ways: [...agent.runtime.asset_worker.ways] } }
      : {}),
    ...(agent.ui_meta?.plugins != null
      ? { plugins: clonePluginOverrides(agent.ui_meta.plugins) }
      : {}),
    ...(agent.ui_meta?.coordinator_commands != null
      ? { coordinator_commands: [...agent.ui_meta.coordinator_commands] }
      : {}),
  };
}

export function createDefinitionRegistry(): DefinitionRegistry {
  let harnessesInitialized = false;
  let agentsInitialized = false;
  let flowsInitialized = false;
  let sessionsInitialized = false;

  const harnessesById = new Map<string, HarnessDefinitionFile>();
  const agentsById = new Map<string, RegisteredAgentEntry>();
  const flowTemplatesById = new Map<string, FlowConfigFile>();
  const createdFlowsById = new Map<string, FlowConfigFile>();
  const sessionTemplatesById = new Map<string, SessionTemplateDocument>();

  const ensureHarnessesLoaded = (): void => {
    if (harnessesInitialized) {
      return;
    }
    harnessesInitialized = true;
    for (const entry of BUNDLED_HARNESS_DEFINITION_FILES) {
      const parsed = expectRecord(
        parseJsonUnknown(entry.rawJson),
        entry.fileName,
      );
      const definition = parseHarnessDefinitionObject(parsed);
      harnessesById.set(definition.harness_id, definition);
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
    getHarness(harnessId: HarnessId): HarnessDefinitionFile | undefined {
      ensureHarnessesLoaded();
      return harnessesById.get(harnessId);
    },

    listHarnesses(): readonly HarnessDefinitionFile[] {
      ensureHarnessesLoaded();
      return [...harnessesById.values()];
    },

    listHarnessCommands(harnessId: HarnessId): readonly HarnessCommandSpec[] {
      ensureHarnessesLoaded();
      const def = harnessesById.get(harnessId);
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

    exportAgentJson(agent: AgentProfile): string | null {
      ensureHarnessesLoaded();
      const harnessDef =
        agent.runtime.runtime_kind === 'cli_harness'
          ? harnessesById.get(agent.runtime.provider)
          : undefined;
      const config = buildExportableAgentConfigFile(agent, harnessDef);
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

export function exportAgentProfileJson(
  agent: AgentProfile,
  harnessClass?: string | null,
): string | null {
  const config = buildExportableAgentConfigFile(
    agent,
    harnessClass !== undefined && harnessClass !== null
      ? { harness_class: harnessClass }
      : undefined,
  );
  return config !== null ? JSON.stringify(config, null, 2) : null;
}

export const defaultDefinitionRegistry: DefinitionRegistry =
  createDefinitionRegistry();
