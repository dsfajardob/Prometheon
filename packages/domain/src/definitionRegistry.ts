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
  BUNDLED_SECRET_PATTERNS,
  BUNDLED_SESSION_DEFINITION_FILES,
  type SecretKeyShapePattern,
  type SecretLineMarkerPattern,
  type SecretPatternCharset,
} from './generatedDefinitions';
import { parseAgentConfigFile, parseFlowConfigFile } from './harnessApiClient';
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

const MIN_VARIABLE_VALUE_LEN = 16;
const SAFE_DEFINITION_ID_REGEX = /^[A-Za-z0-9][A-Za-z0-9_-]*$/;

function isKeyCode(c: number): boolean {
  return (c >= 65 && c <= 90) || (c >= 97 && c <= 122) || (c >= 48 && c <= 57) || c === 95 || c === 45;
}

function matchesSecretCharset(c: number, charset: SecretPatternCharset): boolean {
  switch (charset) {
    case 'key':
      return isKeyCode(c);
    case 'upper_alnum':
      return (c >= 65 && c <= 90) || (c >= 48 && c <= 57);
    default: {
      const unreachable: never = charset;
      return unreachable;
    }
  }
}

function hasOddBackslashesBefore(text: string, idx: number): boolean {
  let cursor = idx;
  while (cursor > 0 && text.charCodeAt(cursor - 1) === 92) cursor -= 1;
  return (idx - cursor) % 2 === 1;
}

function isWordStart(text: string, idx: number): boolean {
  if (idx === 0) return true;
  const prev = text.charCodeAt(idx - 1);
  return !isKeyCode(prev) || ((prev === 110 || prev === 114 || prev === 116) && hasOddBackslashesBefore(text, idx - 1));
}

function skipHSpace(text: string, pos: number): number {
  let i = pos;
  while (i < text.length && (text.charCodeAt(i) === 32 || text.charCodeAt(i) === 9)) i += 1;
  return i;
}

function consumeOptionalQuote(text: string, pos: number): number {
  if (text.startsWith('\\"', pos)) return pos + 2;
  const c = pos < text.length ? text.charCodeAt(pos) : -1;
  return c === 34 || c === 39 ? pos + 1 : pos;
}

function consumeLineBreak(text: string, pos: number): number | null {
  if (text.startsWith('\r\n', pos)) return pos + 2;
  const c = pos < text.length ? text.charCodeAt(pos) : -1;
  if (c === 10 || c === 13) return pos + 1;
  if (text.startsWith('\\r\\n', pos)) return pos + 4;
  if (text.startsWith('\\n', pos) || text.startsWith('\\r', pos)) return pos + 2;
  return null;
}

function countKeyRun(text: string, start: number): number {
  let len = 0;
  while (start + len < text.length && isKeyCode(text.charCodeAt(start + len))) len += 1;
  return len;
}

function hasSecretValueAt(text: string, start: number): boolean {
  const pos = skipHSpace(text, consumeOptionalQuote(text, skipHSpace(text, start)));
  if (countKeyRun(text, pos) >= MIN_VARIABLE_VALUE_LEN) return true;
  const nextLine = consumeLineBreak(text, pos);
  if (nextLine === null) return false;
  const next = skipHSpace(text, consumeOptionalQuote(text, skipHSpace(text, nextLine)));
  return countKeyRun(text, next) >= MIN_VARIABLE_VALUE_LEN;
}

function consumeMatchingKeyCloseQuote(text: string, start: number, end: number): number {
  if (start >= 2 && text.charCodeAt(start - 1) === 34 && hasOddBackslashesBefore(text, start - 1) && text.startsWith('\\"', end)) {
    return end + 2;
  }
  if (start >= 1 && end < text.length) {
    const prev = text.charCodeAt(start - 1);
    if ((prev === 34 || prev === 39) && text.charCodeAt(end) === prev) return end + 1;
  }
  return end;
}

function matchesKeyShape(text: string, shape: SecretKeyShapePattern): boolean {
  let offset = 0;
  while (offset < text.length) {
    const start = text.indexOf(shape.prefix, offset);
    if (start === -1) return false;
    offset = start + 1;
    if (!isWordStart(text, start)) continue;
    let len = 0;
    let hasDigit = false;
    for (let i = start + shape.prefix.length; i < text.length; i += 1) {
      const c = text.charCodeAt(i);
      if (!matchesSecretCharset(c, shape.charset)) break;
      len += 1;
      if (c >= 48 && c <= 57) hasDigit = true;
    }
    if (len >= shape.min_length && (shape.requires_digit !== true || hasDigit)) return true;
  }
  return false;
}

function matchesLineMarker(text: string, marker: SecretLineMarkerPattern): boolean {
  let lineStart = 0;
  while (lineStart <= text.length) {
    let lineEnd = lineStart;
    let step = 1;
    while (lineEnd < text.length) {
      const c = text.charCodeAt(lineEnd);
      if (c === 10 || c === 13) break;
      if (c === 92 && lineEnd + 1 < text.length) {
        const next = text.charCodeAt(lineEnd + 1);
        if (next === 110 || next === 114) {
          step = 2;
          break;
        }
      }
      lineEnd += 1;
    }
    const line = text.slice(lineStart, lineEnd);
    const idx = line.indexOf(marker.starts);
    if (idx !== -1 && line.indexOf(marker.ends, idx + marker.starts.length) !== -1) return true;
    lineStart = lineEnd + step;
  }
  return false;
}

function hasAssignedVariable(text: string, name: string): boolean {
  let offset = 0;
  while (offset < text.length) {
    const start = text.indexOf(name, offset);
    if (start === -1) return false;
    const end = start + name.length;
    offset = end;
    if (!isWordStart(text, start)) continue;
    const sepPos = skipHSpace(text, consumeMatchingKeyCloseQuote(text, start, end));
    const sep = sepPos < text.length ? text.charCodeAt(sepPos) : -1;
    if ((sep === 61 || sep === 58) && hasSecretValueAt(text, sepPos + 1)) return true;
  }
  return false;
}

export function findSecretPatternMatches(rawText: string): readonly string[] {
  const hits: string[] = [];
  for (const shape of BUNDLED_SECRET_PATTERNS.key_shapes) {
    if (matchesKeyShape(rawText, shape) && !hits.includes(shape.id)) hits.push(shape.id);
  }
  for (const marker of BUNDLED_SECRET_PATTERNS.line_markers) {
    if (matchesLineMarker(rawText, marker) && !hits.includes(marker.id)) hits.push(marker.id);
  }
  for (const name of BUNDLED_SECRET_PATTERNS.key_variables) {
    if (hasAssignedVariable(rawText, name) && !hits.includes(name)) hits.push(name);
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

  const harnessDef = defaultDefinitionRegistry.getHarness(config.provider);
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
      errors: validationErrors.map((err) => formatValidationError(err)),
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
