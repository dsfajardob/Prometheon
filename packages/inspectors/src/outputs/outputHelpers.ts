import type {
  AssetHandle,
  FlowValue,
  GitSnapshot,
  OutputCheckResult,
  OutputKind,
  Value,
} from '@prometheon/contracts';
import type { BadgeTone } from '@prometheon/ui';
import { formatBytes } from '../AssetAndDiffPanel';

export type OutputCheckStatus = 'unchecked' | 'passed' | 'warning' | 'failed';

export interface OutputCheckSummary {
  readonly status: OutputCheckStatus;
  readonly errorCount: number;
  readonly warningCount: number;
}

export type VerdictOutcome =
  | 'approved'
  | 'rejected'
  | 'changes_requested'
  | 'unknown';

export interface VerdictCriterionItem {
  readonly label: string;
  readonly passed?: boolean | undefined;
  readonly detail?: string | undefined;
}

export interface VerdictExtraField {
  readonly key: string;
  readonly value: Value;
}

export interface ParsedVerdict {
  readonly outcome: VerdictOutcome;
  readonly rawLabel: string;
  readonly summary: string | null;
  readonly notes: readonly string[];
  readonly criteria: readonly VerdictCriterionItem[];
  readonly extras: readonly VerdictExtraField[];
}

export interface ExtractedJsonValue {
  readonly parsed: Value;
  readonly source: 'json' | 'parsed-text';
}

export function getOutputKindLabel(kind: OutputKind): string {
  switch (kind) {
    case 'Any':
      return 'Any';
    case 'Text':
      return 'Text';
    case 'Code':
      return 'Code';
    case 'Data':
      return 'Data';
    case 'Verdict':
      return 'Verdict';
    case 'Asset':
      return 'Asset';
    case 'Cards':
      return 'Cards';
    default:
      return kind satisfies never;
  }
}

export function getOutputKindTone(kind: OutputKind): BadgeTone {
  switch (kind) {
    case 'Text':
    case 'Code':
    case 'Cards':
      return 'info';
    case 'Verdict':
      return 'success';
    case 'Data':
      return 'accent';
    case 'Asset':
      return 'warning';
    case 'Any':
      return 'neutral';
    default:
      return kind satisfies never;
  }
}

export function summarizeOutputCheck(
  check: OutputCheckResult | null,
): OutputCheckSummary {
  if (check === null) {
    return { status: 'unchecked', errorCount: 0, warningCount: 0 };
  }
  let errorCount = 0;
  let warningCount = 0;
  for (const finding of check.findings) {
    switch (finding.severity) {
      case 'error':
        errorCount += 1;
        break;
      case 'warning':
        warningCount += 1;
        break;
      default:
        return finding.severity satisfies never;
    }
  }
  if (errorCount > 0) {
    return { status: 'failed', errorCount, warningCount };
  }
  if (warningCount > 0) {
    return { status: 'warning', errorCount, warningCount };
  }
  return { status: 'passed', errorCount: 0, warningCount: 0 };
}

export function buildAssetDownloadUrl(
  apiBaseUrl: string,
  hash: string,
): string {
  const trimmedBase = apiBaseUrl.replace(/\/+$/, '');
  return `${trimmedBase}/api/assets/${encodeURIComponent(hash)}`;
}

export function formatShortSha(sha: string): string {
  return sha.length > 12 ? sha.slice(0, 12) : sha;
}

export function isJsonObject(
  value: Value,
): value is { [key in string]: Value } {
  return value !== null && typeof value === 'object' && !Array.isArray(value);
}

function toJsonValue(raw: unknown): Value | undefined {
  if (raw === null) {
    return null;
  }
  if (typeof raw === 'boolean' || typeof raw === 'string') {
    return raw;
  }
  if (typeof raw === 'number') {
    return Number.isFinite(raw) ? raw : undefined;
  }
  if (Array.isArray(raw)) {
    const items: Value[] = [];
    for (const entry of raw) {
      const converted = toJsonValue(entry);
      if (converted === undefined) {
        return undefined;
      }
      items.push(converted);
    }
    return items;
  }
  if (typeof raw === 'object') {
    const record: { [key in string]: Value } = {};
    for (const [key, entry] of Object.entries(raw)) {
      const converted = toJsonValue(entry);
      if (converted === undefined) {
        return undefined;
      }
      record[key] = converted;
    }
    return record;
  }
  return undefined;
}

export function parseJsonValue(text: string): Value | undefined {
  const trimmed = text.trim();
  if (trimmed.length === 0) {
    return undefined;
  }
  try {
    const parsed: unknown = JSON.parse(trimmed);
    return toJsonValue(parsed);
  } catch {
    return undefined;
  }
}

export function extractJsonValue(
  value: FlowValue | null,
): ExtractedJsonValue | null {
  if (value === null || value === 'Skip') {
    return null;
  }
  if ('Json' in value) {
    return { parsed: value.Json, source: 'json' };
  }
  if ('Text' in value) {
    const parsed = parseJsonValue(value.Text);
    if (parsed !== undefined) {
      return { parsed, source: 'parsed-text' };
    }
    return null;
  }
  if ('Asset' in value || 'Workspace' in value) {
    return null;
  }
  return value satisfies never;
}

export function isScalarJsonValue(
  value: Value,
): value is null | boolean | number | string {
  return (
    value === null ||
    typeof value === 'boolean' ||
    typeof value === 'number' ||
    typeof value === 'string'
  );
}

export function formatScalarValue(
  value: null | boolean | number | string,
): string {
  if (value === null) {
    return 'null';
  }
  if (typeof value === 'boolean') {
    return value ? 'true' : 'false';
  }
  if (typeof value === 'number') {
    return Number.isInteger(value) ? value.toLocaleString() : String(value);
  }
  return value;
}

export function formatCompactValue(value: Value): string {
  if (isScalarJsonValue(value)) {
    return formatScalarValue(value);
  }
  return JSON.stringify(value);
}

const MAX_TABLE_COLUMNS = 8;
const MAX_TABLE_ROWS = 100;

/**
 * Returns column names when an array consists of plain objects suited for a compact table.
 */
export function getUniformTableColumns(
  items: readonly Value[],
): readonly string[] | null {
  if (items.length === 0 || items.length > MAX_TABLE_ROWS) {
    return null;
  }
  const seen = new Set<string>();
  const columns: string[] = [];
  for (const item of items) {
    if (!isJsonObject(item)) {
      return null;
    }
    const keys = Object.keys(item);
    if (keys.length === 0) {
      return null;
    }
    for (const key of keys) {
      const cell = item[key];
      if (cell !== undefined && !isScalarJsonValue(cell)) {
        return null;
      }
      if (!seen.has(key)) {
        seen.add(key);
        columns.push(key);
        if (columns.length > MAX_TABLE_COLUMNS) {
          return null;
        }
      }
    }
  }
  return columns.length > 0 ? columns : null;
}

export function classifyVerdictToken(raw: string): VerdictOutcome {
  const normalized = raw
    .trim()
    .toLowerCase()
    .replace(/[\s-]+/g, '_');
  switch (normalized) {
    case 'approve':
    case 'approved':
    case 'pass':
    case 'passed':
    case 'accept':
    case 'accepted':
    case 'ok':
    case 'ship':
    case 'lgtm':
    case 'yes':
    case 'true':
      return 'approved';
    case 'reject':
    case 'rejected':
    case 'fail':
    case 'failed':
    case 'deny':
    case 'denied':
    case 'block':
    case 'blocked':
    case 'no':
    case 'false':
      return 'rejected';
    case 'revise':
    case 'revision':
    case 'needs_changes':
    case 'changes_requested':
    case 'request_changes':
    case 'send_back':
    case 'warn':
    case 'warning':
    case 'conditional':
    case 'hold':
      return 'changes_requested';
    default:
      return 'unknown';
  }
}

export function getVerdictOutcomeLabel(outcome: VerdictOutcome): string {
  switch (outcome) {
    case 'approved':
      return 'Approved';
    case 'rejected':
      return 'Rejected';
    case 'changes_requested':
      return 'Changes requested';
    case 'unknown':
      return 'Unclassified';
    default:
      return outcome satisfies never;
  }
}

export function getVerdictOutcomeTone(outcome: VerdictOutcome): BadgeTone {
  switch (outcome) {
    case 'approved':
      return 'success';
    case 'rejected':
      return 'danger';
    case 'changes_requested':
      return 'warning';
    case 'unknown':
      return 'neutral';
    default:
      return outcome satisfies never;
  }
}

function readStringField(
  obj: { readonly [key in string]: Value },
  keys: readonly string[],
): { readonly key: string; readonly value: string } | null {
  for (const key of keys) {
    const candidate = obj[key];
    if (typeof candidate === 'string' && candidate.trim().length > 0) {
      return { key, value: candidate.trim() };
    }
  }
  return null;
}

function readBooleanField(
  obj: { readonly [key in string]: Value },
  keys: readonly string[],
): { readonly key: string; readonly value: boolean } | null {
  for (const key of keys) {
    const candidate = obj[key];
    if (typeof candidate === 'boolean') {
      return { key, value: candidate };
    }
  }
  return null;
}

function extractNoteLines(
  obj: { readonly [key in string]: Value },
  consumed: Set<string>,
): readonly string[] {
  const notes: string[] = [];
  const noteKeys = [
    'issues',
    'reasons',
    'notes',
    'comments',
    'findings',
    'blockers',
    'suggestions',
  ];
  for (const key of noteKeys) {
    const candidate = obj[key];
    if (candidate === undefined || !Array.isArray(candidate)) {
      continue;
    }
    consumed.add(key);
    for (const item of candidate) {
      if (typeof item === 'string' && item.trim().length > 0) {
        notes.push(item.trim());
      } else if (isJsonObject(item)) {
        const messageField = readStringField(item, [
          'message',
          'detail',
          'summary',
          'title',
          'description',
          'reason',
        ]);
        if (messageField !== null) {
          notes.push(messageField.value);
        } else {
          notes.push(JSON.stringify(item));
        }
      } else if (item !== null) {
        notes.push(formatCompactValue(item));
      }
    }
  }
  return notes;
}

function extractCriteriaItems(
  obj: { readonly [key in string]: Value },
  consumed: Set<string>,
): readonly VerdictCriterionItem[] {
  const criteria: VerdictCriterionItem[] = [];
  for (const key of ['criteria', 'checks']) {
    const candidate = obj[key];
    if (candidate === undefined || !Array.isArray(candidate)) {
      continue;
    }
    consumed.add(key);
    for (const item of candidate) {
      if (typeof item === 'string' && item.trim().length > 0) {
        criteria.push({ label: item.trim() });
      } else if (isJsonObject(item)) {
        const labelField = readStringField(item, [
          'label',
          'name',
          'title',
          'criterion',
          'check',
          'id',
        ]);
        const passedField = readBooleanField(item, [
          'passed',
          'ok',
          'approved',
          'met',
        ]);
        const detailField = readStringField(item, [
          'detail',
          'message',
          'note',
          'reason',
        ]);
        criteria.push({
          label: labelField?.value ?? JSON.stringify(item),
          ...(passedField !== null ? { passed: passedField.value } : {}),
          ...(detailField !== null ? { detail: detailField.value } : {}),
        });
      }
    }
  }
  return criteria;
}

function parseVerdictFromObject(
  obj: { readonly [key in string]: Value },
): ParsedVerdict {
  const consumed = new Set<string>();
  const statusField = readStringField(obj, [
    'verdict',
    'decision',
    'outcome',
    'status',
    'result',
  ]);
  const boolField =
    statusField === null
      ? readBooleanField(obj, ['approved', 'passed', 'ok'])
      : null;

  let outcome: VerdictOutcome = 'unknown';
  let rawLabel = 'Unclassified';

  if (statusField !== null) {
    consumed.add(statusField.key);
    outcome = classifyVerdictToken(statusField.value);
    rawLabel = statusField.value;
  } else if (boolField !== null) {
    consumed.add(boolField.key);
    outcome = boolField.value ? 'approved' : 'rejected';
    rawLabel = boolField.value ? 'Approved' : 'Rejected';
  }

  const summaryField = readStringField(obj, [
    'summary',
    'reason',
    'rationale',
    'message',
    'explanation',
    'comment',
    'details',
  ]);
  if (summaryField !== null) {
    consumed.add(summaryField.key);
  }

  const criteria = extractCriteriaItems(obj, consumed);
  const notes = extractNoteLines(obj, consumed);

  const extras: VerdictExtraField[] = [];
  for (const [key, fieldValue] of Object.entries(obj)) {
    if (!consumed.has(key)) {
      extras.push({ key, value: fieldValue });
    }
  }

  return {
    outcome,
    rawLabel,
    summary: summaryField?.value ?? null,
    notes,
    criteria,
    extras,
  };
}

function parseVerdictFromText(text: string): ParsedVerdict {
  const trimmed = text.trim();
  if (trimmed.length === 0) {
    return {
      outcome: 'unknown',
      rawLabel: 'Empty',
      summary: null,
      notes: [],
      criteria: [],
      extras: [],
    };
  }

  const parsedJson = parseJsonValue(trimmed);
  if (parsedJson !== undefined && isJsonObject(parsedJson)) {
    return parseVerdictFromObject(parsedJson);
  }

  const lines = trimmed.split(/\r?\n/);
  const firstLine = (lines[0] ?? '').trim();
  const prefixMatch =
    /^(approve|approved|pass|passed|accept|accepted|ship|lgtm|reject|rejected|fail|failed|deny|denied|block|blocked|revise|revision|needs[\s_-]+changes|changes[\s_-]+requested|request[\s_-]+changes|send[\s_-]+back|conditional|hold)(?:\s*[:-]\s*(.*))?$/i.exec(
      firstLine,
    );

  if (prefixMatch !== null && prefixMatch[1] !== undefined) {
    const token = prefixMatch[1];
    const inlineRest = (prefixMatch[2] ?? '').trim();
    const trailingBody = lines.slice(1).join('\n').trim();
    const combinedSummary = [inlineRest, trailingBody]
      .filter((part) => part.length > 0)
      .join('\n');
    return {
      outcome: classifyVerdictToken(token),
      rawLabel: token,
      summary: combinedSummary.length > 0 ? combinedSummary : null,
      notes: [],
      criteria: [],
      extras: [],
    };
  }

  return {
    outcome: 'unknown',
    rawLabel: 'Unclassified',
    summary: trimmed,
    notes: [],
    criteria: [],
    extras: [],
  };
}

export function parseVerdictOutput(
  value: FlowValue | null,
): ParsedVerdict | null {
  if (value === null || value === 'Skip') {
    return null;
  }
  if ('Json' in value) {
    if (isJsonObject(value.Json)) {
      return parseVerdictFromObject(value.Json);
    }
    if (typeof value.Json === 'string') {
      return parseVerdictFromText(value.Json);
    }
    if (typeof value.Json === 'boolean') {
      return {
        outcome: value.Json ? 'approved' : 'rejected',
        rawLabel: value.Json ? 'true' : 'false',
        summary: null,
        notes: [],
        criteria: [],
        extras: [],
      };
    }
    return {
      outcome: 'unknown',
      rawLabel: 'Unclassified',
      summary: JSON.stringify(value.Json, null, 2),
      notes: [],
      criteria: [],
      extras: [],
    };
  }
  if ('Text' in value) {
    return parseVerdictFromText(value.Text);
  }
  if ('Asset' in value || 'Workspace' in value) {
    return null;
  }
  return value satisfies never;
}

export function formatAssetSummaryLine(asset: AssetHandle): string {
  return `${asset.filename} (${asset.mime}, ${formatBytes(asset.size_bytes)})`;
}

export function formatWorkspaceSummaryLine(snapshot: GitSnapshot): string {
  return `${snapshot.repo_root} @ ${formatShortSha(snapshot.commit_sha)} (${snapshot.hidden_ref})`;
}

export function formatFlowValueForCopy(value: FlowValue | null): string | null {
  if (value === null || value === 'Skip') {
    return null;
  }
  if ('Text' in value) {
    return value.Text;
  }
  if ('Json' in value) {
    return JSON.stringify(value.Json, null, 2);
  }
  if ('Asset' in value) {
    return `${formatAssetSummaryLine(value.Asset)}\n${value.Asset.hash}`;
  }
  if ('Workspace' in value) {
    return formatWorkspaceSummaryLine(value.Workspace);
  }
  return value satisfies never;
}

export function countTextStats(text: string): {
  readonly lines: number;
  readonly chars: number;
} {
  if (text.length === 0) {
    return { lines: 0, chars: 0 };
  }
  return {
    lines: text.split(/\r?\n/).length,
    chars: text.length,
  };
}
