import { ALL_DATA_FIELD_TYPES } from '@prometheon/contracts';
import type {
  CodeInputDef,
  CodeProgramDef,
  CodeRunner,
  DataFieldDef,
  DataFieldType,
  DeliveryPolicy,
  DiffFileStatus,
  EffortId,
  FallbackEntry,
  GateKind,
  GitIdentitySource,
  HarnessId,
  InvocationBudgets,
  LiveLimitKind,
  LiveToolCall,
  LiveWorkerState,
  LoopGuardConfig,
  MediaCommentAnchor,
  MoneyBreakdown,
  OpenGate,
  OutputContract,
  PluginOverride,
  ReviewComment,
  SpecDiffLineKind,
  ToolPermissions,
  Value,
} from '@prometheon/contracts';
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
} from './wireHelpers';

export type WebSocketConnectionState =
  | 'disconnected'
  | 'connecting'
  | 'connected'
  | 'error';

export interface BuilderWebSocketLike {
  readonly readyState: number;
  close(): void;
  addEventListener(type: string, listener: (event: unknown) => void): void;
}

export function toWebSocketBaseUrl(normalizedBaseUrl: string): string {
  if (normalizedBaseUrl.startsWith('https://')) {
    return `wss://${normalizedBaseUrl.slice('https://'.length)}`;
  }
  if (normalizedBaseUrl.startsWith('http://')) {
    return `ws://${normalizedBaseUrl.slice('http://'.length)}`;
  }
  if (
    normalizedBaseUrl.startsWith('ws://') ||
    normalizedBaseUrl.startsWith('wss://')
  ) {
    return normalizedBaseUrl;
  }
  if (typeof window !== 'undefined' && window.location.host.length > 0) {
    const protocol = window.location.protocol === 'https:' ? 'wss:' : 'ws:';
    const prefix =
      normalizedBaseUrl.length === 0 || normalizedBaseUrl.startsWith('/')
        ? normalizedBaseUrl
        : `/${normalizedBaseUrl}`;
    return `${protocol}//${window.location.host}${prefix}`;
  }
  return `ws://127.0.0.1${normalizedBaseUrl.startsWith('/') || normalizedBaseUrl.length === 0 ? normalizedBaseUrl : `/${normalizedBaseUrl}`}`;
}

export function parseJsonValue(value: unknown, field: string): Value {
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

export function parseDeliveryPolicy(
  value: unknown,
  field: string,
): DeliveryPolicy {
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

export function parseDiffStatus(v: unknown, f: string): DiffFileStatus {
  if (v === 'added' || v === 'modified' || v === 'deleted' || v === 'renamed') {
    return v;
  }
  throw new Error(`Invalid DiffFileStatus for ${f}`);
}

export function parseDiffKind(v: unknown, f: string): SpecDiffLineKind {
  if (v === 'context' || v === 'added' || v === 'removed') {
    return v;
  }
  throw new Error(`Invalid SpecDiffLineKind for ${f}`);
}

export function parseToolPermissions(
  value: unknown,
  field: string,
): ToolPermissions {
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

export function parseDataFieldType(
  value: unknown,
  field: string,
): DataFieldType {
  const matched = ALL_DATA_FIELD_TYPES.find((item) => item === value);
  if (matched !== undefined) return matched;
  throw new Error(`Invalid DataFieldType for ${field}`);
}

export function parseDataFieldDef(value: unknown, field: string): DataFieldDef {
  const rec = expectRecord(value, field);
  return {
    name: expectString(rec['name'], `${field}.name`),
    field_type: parseDataFieldType(rec['field_type'], `${field}.field_type`),
    ...(rec['required'] !== undefined
      ? { required: expectBoolean(rec['required'], `${field}.required`) }
      : {}),
    ...(rec['description'] !== undefined
      ? {
          description: expectNullableString(
            rec['description'],
            `${field}.description`,
          ),
        }
      : {}),
  };
}

const CODE_RUNNERS: readonly CodeRunner[] = ['Python', 'Uv', 'Node', 'Shell', 'Direct'];

function parseCodeInputDef(value: unknown, field: string): CodeInputDef {
  const rec = expectRecord(value, field);
  const required = rec['required'];
  return {
    name: expectString(rec['name'], `${field}.name`),
    ...(rec['value'] !== undefined ? { value: parseJsonValue(rec['value'], `${field}.value`) } : {}),
    ...(required !== undefined ? { required: required === null ? null : expectBoolean(required, `${field}.required`) } : {}),
  };
}

/** The program of a Code node (`CodeProgramDef`), on the node and on its flow file binding. */
export function parseCodeProgramDef(value: unknown, field: string): CodeProgramDef {
  const rec = expectRecord(value, field);
  const runner = rec['runner'];
  const known = CODE_RUNNERS.find((r) => r === runner);
  if (runner !== undefined && runner !== null && known === undefined) throw new Error(`Invalid CodeRunner for ${field}.runner`);
  return {
    ...(rec['file'] !== undefined ? { file: expectNullableString(rec['file'], `${field}.file`) } : {}),
    ...(runner !== undefined ? { runner: known ?? null } : {}),
    ...(rec['args'] !== undefined && rec['args'] !== null ? { args: expectStringArray(rec['args'], `${field}.args`) } : {}),
    ...(rec['inputs'] !== undefined && rec['inputs'] !== null
      ? { inputs: expectArray(rec['inputs'], `${field}.inputs`).map((item, idx) => parseCodeInputDef(item, `${field}.inputs[${String(idx)}]`)) }
      : {}),
  };
}

export function parseOutputContract(
  value: unknown,
  field: string,
): OutputContract {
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
          ? {
              fields:
                rec['fields'] === null
                  ? null
                  : expectArray(rec['fields'], `${field}.fields`).map(
                      (item, idx) =>
                        parseDataFieldDef(
                          item,
                          `${field}.fields[${String(idx)}]`,
                        ),
                    ),
            }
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

export function parseLoopGuard(value: unknown, field: string): LoopGuardConfig {
  const rec = expectRecord(value, field);
  return {
    ...(rec['enabled'] !== undefined
      ? { enabled: expectBoolean(rec['enabled'], `${field}.enabled`) }
      : {}),
    ...(rec['repeat_threshold'] !== undefined
      ? {
          repeat_threshold: expectNumber(
            rec['repeat_threshold'],
            `${field}.repeat_threshold`,
          ),
        }
      : {}),
  };
}

export function parseFallbackEntry(
  value: unknown,
  field: string,
): FallbackEntry {
  const rec = expectRecord(value, field);
  return {
    harness_id: parseHarnessId(rec['harness_id'], `${field}.harness_id`),
    model: expectString(rec['model'], `${field}.model`),
    ...(rec['effort'] !== undefined
      ? { effort: parseNullableEffortId(rec['effort'], `${field}.effort`) }
      : {}),
  };
}

function expectNullableBoolean(
  value: unknown,
  field: string,
): boolean | null {
  if (value === undefined || value === null) {
    return null;
  }
  return expectBoolean(value, field);
}

function parsePluginOverride(value: unknown, field: string): PluginOverride {
  const rec = expectRecord(value, field);
  const out: PluginOverride = {};
  if (rec['enabled'] !== undefined) {
    out.enabled = expectNullableBoolean(rec['enabled'], `${field}.enabled`);
  }
  if (rec['settings'] !== undefined) {
    out.settings =
      rec['settings'] === null
        ? null
        : Object.fromEntries(
            Object.entries(
              expectRecord(rec['settings'], `${field}.settings`),
            ).map(([k, v]) => [k, parseJsonValue(v, `${field}.settings.${k}`)]),
          );
  }
  if (rec['context_providers'] !== undefined) {
    out.context_providers =
      rec['context_providers'] === null
        ? null
        : expectStringArray(
            rec['context_providers'],
            `${field}.context_providers`,
          );
  }
  if (rec['switches'] !== undefined) {
    out.switches =
      rec['switches'] === null
        ? null
        : Object.fromEntries(
            Object.entries(
              expectRecord(rec['switches'], `${field}.switches`),
            ).map(([k, v]) => [k, expectBoolean(v, `${field}.switches.${k}`)]),
          );
  }
  return out;
}

/** An agent's or a node's `plugins` map (plugin id to its change); `null` stays `null`. */
export function parsePluginOverrides(
  value: unknown,
  field: string,
): Record<string, PluginOverride> | null {
  if (value === null) return null;
  return Object.fromEntries(
    Object.entries(expectRecord(value, field)).map(([id, v]) => [
      id,
      parsePluginOverride(v, `${field}.${id}`),
    ]),
  );
}

export function parseGateKind(value: unknown, field: string): GateKind {
  if (
    value === 'approve_output' ||
    value === 'select_items' ||
    value === 'approve_card' ||
    value === 'approve_fix' ||
    value === 'confirm_delivery' ||
    value === 'limit_decision' ||
    value === 'pre_turn_wait_for_me' ||
    value === 'node_human_review'
  ) {
    return value;
  }
  throw new Error(`Invalid GateKind for ${field}`);
}

export function parseOpenGate(value: unknown, field: string): OpenGate {
  const rec = expectRecord(value, field);
  return {
    gate_id: expectString(rec['gate_id'], `${field}.gate_id`),
    session_id: expectString(rec['session_id'], `${field}.session_id`),
    kind: parseGateKind(rec['kind'], `${field}.kind`),
    version: expectNumber(rec['version'], `${field}.version`),
    prompt: expectString(rec['prompt'], `${field}.prompt`),
    turn_id: expectNullableString(rec['turn_id'], `${field}.turn_id`),
    card_id: expectNullableString(rec['card_id'], `${field}.card_id`),
    node_id: expectNullableString(rec['node_id'], `${field}.node_id`),
    opened_at_utc_ms: expectNumber(
      rec['opened_at_utc_ms'],
      `${field}.opened_at_utc_ms`,
    ),
    closed_note: expectNullableString(rec['closed_note'], `${field}.closed_note`),
    run_id: expectNullableString(rec['run_id'], `${field}.run_id`),
    ...(rec['sends_back'] === undefined || rec['sends_back'] === null
      ? {}
      : { sends_back: expectBoolean(rec['sends_back'], `${field}.sends_back`) }),
  };
}

/** A totals row's money, as the daemon sums it; a row from an older daemon has none. */
export function parseMoney(
  value: unknown,
  field: string,
): MoneyBreakdown | undefined {
  if (value == null) return undefined;
  const rec = expectRecord(value, field);
  const count = (
    key:
      | 'billed_priced_runs'
      | 'billed_unpriced_runs'
      | 'plan_priced_runs'
      | 'plan_unpriced_runs',
  ): number =>
    rec[key] == null ? 0 : expectNumber(rec[key], `${field}.${key}`);
  return {
    billed_usd: expectNumber(rec['billed_usd'], `${field}.billed_usd`),
    plan_api_equivalent_usd: expectNumber(
      rec['plan_api_equivalent_usd'],
      `${field}.plan_api_equivalent_usd`,
    ),
    unpriced_runs: expectNumber(rec['unpriced_runs'], `${field}.unpriced_runs`),
    billed_priced_runs: count('billed_priced_runs'),
    billed_unpriced_runs: count('billed_unpriced_runs'),
    plan_priced_runs: count('plan_priced_runs'),
    plan_unpriced_runs: count('plan_unpriced_runs'),
  };
}

// A state, telemetry or limit word a newer daemon added is read as not known (`null`), like a missing field.
export function parseWorkerState(
  value: unknown,
  field: string,
): LiveWorkerState | null {
  if (value === undefined || value === null) return null;
  const rec = expectRecord(value, field);
  const kind = rec['kind'];
  switch (kind) {
    case 'starting':
    case 'thinking':
    case 'writing':
    case 'waiting_answer':
    case 'waiting_plan':
    case 'checking_output':
    case 'stuck':
      return { kind };
    case 'tool_call':
      return {
        kind,
        tool_name: expectString(rec['tool_name'], `${field}.tool_name`),
      };
    default:
      return null;
  }
}

export const LIMIT_KINDS: Readonly<Record<LiveLimitKind, true>> = {
  time: true,
  turns: true,
  questions: true,
  plan_window: true,
};

/** The word of `words` that `value` is; `null`: a word this client does not know (a newer daemon's). */
export function knownWord<T extends string>(
  words: Readonly<Record<T, unknown>>,
  value: unknown,
): T | null {
  return Object.keys(words).find((word): word is T => word === value) ?? null;
}

export function parseLiveToolCall(value: unknown, field: string): LiveToolCall {
  const rec = expectRecord(value, field);
  const ok = rec['ok'];
  return {
    seq: expectNumber(rec['seq'], `${field}.seq`),
    name: expectString(rec['name'], `${field}.name`),
    summary: expectNullableString(rec['summary'], `${field}.summary`),
    ok: ok === undefined || ok === null ? null : expectBoolean(ok, `${field}.ok`),
  };
}

const GIT_IDENTITY_SOURCES: readonly GitIdentitySource[] = [
  'environment',
  'worktree',
  'local',
  'global',
  'system',
];

export function parseGitIdentitySource(
  value: unknown,
  field: string,
): GitIdentitySource {
  const found = GIT_IDENTITY_SOURCES.find((s) => s === value);
  if (found === undefined) {
    throw new Error(`${field} is not a known Git identity source`);
  }
  return found;
}

/** `folder_id` and `source` of a `git_identity_changed` session event; null for any other event. */
export function parseIdentityChanged(
  type: string,
  event: unknown,
): { readonly folderId: string; readonly source: GitIdentitySource } | null {
  if (type !== 'git_identity_changed' || !isRecord(event)) return null;
  return {
    folderId: expectString(
      event['folder_id'],
      'git_identity_changed.folder_id',
    ),
    source: parseGitIdentitySource(
      event['source'],
      'git_identity_changed.source',
    ),
  };
}

type ParseFn<T> = (value: unknown, field: string) => T;

function optionalNullable<K extends string, T>(
  rec: Record<string, unknown>,
  key: K,
  field: string,
  parse: ParseFn<T>,
): { [P in K]?: T | null } {
  const out: { [P in K]?: T | null } = {};
  const raw = rec[key];
  if (raw !== undefined) {
    out[key] = raw === null ? null : parse(raw, `${field}.${key}`);
  }
  return out;
}

function expectNonNegInt(value: unknown, field: string): number {
  const n = expectNumber(value, field);
  if (!Number.isInteger(n) || n < 0) {
    throw new Error(`Expected non-negative integer for ${field}`);
  }
  return n;
}

export function parseMediaCommentAnchor(
  value: unknown,
  field: string = 'MediaCommentAnchor',
): MediaCommentAnchor {
  const rec = expectRecord(value, field);
  switch (rec['kind']) {
    case 'image_point':
      return {
        kind: 'image_point',
        x_norm: expectNumber(rec['x_norm'], `${field}.x_norm`),
        y_norm: expectNumber(rec['y_norm'], `${field}.y_norm`),
      };
    case 'image_box':
      return {
        kind: 'image_box',
        x_norm: expectNumber(rec['x_norm'], `${field}.x_norm`),
        y_norm: expectNumber(rec['y_norm'], `${field}.y_norm`),
        width_norm: expectNumber(rec['width_norm'], `${field}.width_norm`),
        height_norm: expectNumber(rec['height_norm'], `${field}.height_norm`),
      };
    case 'media_timestamp':
      return {
        kind: 'media_timestamp',
        start_ms: expectNonNegInt(rec['start_ms'], `${field}.start_ms`),
        ...optionalNullable(rec, 'end_ms', field, expectNonNegInt),
      };
    case 'candidate_choice':
      return {
        kind: 'candidate_choice',
        try_id: expectString(rec['try_id'], `${field}.try_id`),
        candidate_index: expectNonNegInt(
          rec['candidate_index'],
          `${field}.candidate_index`,
        ),
      };
    default:
      throw new Error(`Invalid MediaCommentAnchor.kind for ${field}`);
  }
}

/** Parses optional `asset_id` and `media_anchor` fields on a `ReviewComment` wire record. */
export function parseReviewCommentMediaFields(
  rec: Record<string, unknown>,
  field: string,
): Pick<ReviewComment, 'asset_id' | 'media_anchor'> {
  return {
    ...optionalNullable(rec, 'asset_id', field, expectString),
    ...optionalNullable(rec, 'media_anchor', field, parseMediaCommentAnchor),
  };
}
