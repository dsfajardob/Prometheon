import { FAILURE_KINDS } from '@prometheon/contracts';
import type { FailureInfo, FailureKind } from '@prometheon/contracts';

function isRecord(value: unknown): value is Readonly<Record<string, unknown>> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function kindOf(value: unknown): FailureKind {
  // A kind a newer daemon added reads as "something went wrong": still shown, never dropped.
  return FAILURE_KINDS.find((kind) => kind === value) ?? 'internal';
}

function text(value: unknown): string | null {
  return typeof value === 'string' && value.length > 0 ? value : null;
}

function int(value: unknown): number | null {
  return typeof value === 'number' && Number.isFinite(value) ? value : null;
}

/**
 * Why something failed, as the daemon wrote it. It explains, it never decides anything, so a
 * malformed one is left out rather than failing the read of the session or row that carries it.
 */
export function parseFailureInfo(value: unknown): FailureInfo | null {
  if (!isRecord(value)) return null;
  const summary = text(value['summary']);
  const at = int(value['at_utc_ms']);
  if (summary === null || at === null) return null;
  const tail = Array.isArray(value['log_tail']) ? value['log_tail'].filter((l): l is string => typeof l === 'string') : [];
  const detail = text(value['detail']);
  const exitCode = int(value['exit_code']);
  const hint = text(value['hint']);
  const reset = int(value['reset_at_utc_ms']);
  const runId = text(value['run_id']);
  const nodeId = text(value['node_id']);
  const agentName = text(value['agent_name']);
  return {
    kind: kindOf(value['kind']),
    summary,
    retryable: value['retryable'] !== false,
    at_utc_ms: at,
    ...(detail !== null ? { detail } : {}),
    ...(exitCode !== null ? { exit_code: exitCode } : {}),
    ...(tail.length > 0 ? { log_tail: tail } : {}),
    ...(hint !== null ? { hint } : {}),
    ...(reset !== null ? { reset_at_utc_ms: reset } : {}),
    ...(runId !== null ? { run_id: runId } : {}),
    ...(nodeId !== null ? { node_id: nodeId } : {}),
    ...(agentName !== null ? { agent_name: agentName } : {}),
  };
}

/** `{ failure }` when the record carries a readable one, else nothing: for spreading into a parse. */
export function failureField(value: unknown): { readonly failure?: FailureInfo } {
  const failure = parseFailureInfo(value);
  return failure === null ? {} : { failure };
}

/** The session's failed cards' failures, by card id, when the daemon sent any. */
export function parseCardFailures(value: unknown): { readonly card_failures?: Readonly<Record<string, FailureInfo>> } {
  if (!isRecord(value)) return {};
  const out: Record<string, FailureInfo> = {};
  for (const [card, raw] of Object.entries(value)) {
    const failure = parseFailureInfo(raw);
    if (failure !== null) out[card] = failure;
  }
  return Object.keys(out).length > 0 ? { card_failures: out } : {};
}
