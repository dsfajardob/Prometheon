import { useState } from 'react';
import type { ReactElement } from 'react';
import {
  CANONICAL_PORTS,
  createDefaultPortsForKind,
} from '@prometheon/contracts';
import type {
  DataPredicate,
  FlowNode,
  LoopPolicy,
  NodeCardProps,
  NodeConfigEditorProps,
  NodeId,
  NodeKind,
  NodePlugin,
  NodePosition,
  PortSchema,
} from '@prometheon/contracts';
import { Badge, Button } from '@prometheon/ui';
import { Clock, Plus, Repeat, Shield, X } from 'lucide-react';
import { parseContractJson } from './jsonValue';
import { NodeCardShell } from './NodeCardShell';
import { formatDurationMs } from './telemetry';

const LOOP_ACCENT_CLASS: string =
  'border-violet-500/40 bg-violet-500/15 text-violet-300';

const NUMBER_FORMATTER: Intl.NumberFormat = new Intl.NumberFormat('en-US');

type PredicateKindTag = 'JsonPointerTruthy' | 'Equals' | 'NumberAtLeast';

const PREDICATE_KINDS: readonly PredicateKindTag[] = [
  'JsonPointerTruthy',
  'Equals',
  'NumberAtLeast',
];

function getPredicateKindTag(predicate: DataPredicate): PredicateKindTag {
  if ('JsonPointerTruthy' in predicate) {
    return 'JsonPointerTruthy';
  }
  if ('Equals' in predicate) {
    return 'Equals';
  }
  if ('NumberAtLeast' in predicate) {
    return 'NumberAtLeast';
  }
  return predicate satisfies never;
}

function parsePredicateKindTag(raw: string): PredicateKindTag | null {
  switch (raw) {
    case 'JsonPointerTruthy':
    case 'Equals':
    case 'NumberAtLeast':
      return raw;
    default:
      return null;
  }
}

function getPredicatePort(predicate: DataPredicate): string {
  if ('JsonPointerTruthy' in predicate) {
    return predicate.JsonPointerTruthy.port;
  }
  if ('Equals' in predicate) {
    return predicate.Equals.port;
  }
  if ('NumberAtLeast' in predicate) {
    return predicate.NumberAtLeast.port;
  }
  return predicate satisfies never;
}

function getPredicatePointer(predicate: DataPredicate): string {
  if ('JsonPointerTruthy' in predicate) {
    return predicate.JsonPointerTruthy.pointer;
  }
  if ('NumberAtLeast' in predicate) {
    return predicate.NumberAtLeast.pointer;
  }
  if ('Equals' in predicate) {
    return '/value';
  }
  return predicate satisfies never;
}

function convertPredicateKind(
  predicate: DataPredicate,
  nextKind: PredicateKindTag,
): DataPredicate {
  const port = getPredicatePort(predicate);
  const pointer = getPredicatePointer(predicate);

  switch (nextKind) {
    case 'JsonPointerTruthy':
      return {
        JsonPointerTruthy: {
          port,
          pointer,
        },
      };
    case 'Equals':
      return {
        Equals: {
          port,
          expected: true,
        },
      };
    case 'NumberAtLeast':
      return {
        NumberAtLeast: {
          port,
          pointer,
          min: 0.9,
        },
      };
    default:
      return nextKind satisfies never;
  }
}

function formatPredicateSummary(predicate: DataPredicate): string {
  if ('JsonPointerTruthy' in predicate) {
    return `${predicate.JsonPointerTruthy.port}:${predicate.JsonPointerTruthy.pointer} truthy`;
  }
  if ('Equals' in predicate) {
    return `${predicate.Equals.port} == ${JSON.stringify(predicate.Equals.expected)}`;
  }
  if ('NumberAtLeast' in predicate) {
    return `${predicate.NumberAtLeast.port}:${predicate.NumberAtLeast.pointer} >= ${String(predicate.NumberAtLeast.min)}`;
  }
  return predicate satisfies never;
}

function clampMaxIterations(raw: string): number {
  const parsed = Number.parseInt(raw, 10);
  if (!Number.isFinite(parsed) || parsed < 1) {
    return 1;
  }
  return Math.floor(parsed);
}

function parseOptionalPositiveInt(raw: string): number | null {
  const trimmed = raw.trim();
  if (trimmed.length === 0) {
    return null;
  }
  const parsed = Number.parseInt(trimmed, 10);
  if (!Number.isFinite(parsed) || parsed < 1) {
    return null;
  }
  return Math.floor(parsed);
}

function createInitialRowIds(count: number, startSeq: number): string[] {
  const ids: string[] = [];
  for (let offset = 0; offset < count; offset += 1) {
    ids.push(`pred-${String(startSeq + offset)}`);
  }
  return ids;
}

function formatTokenBudgetSummary(policy: LoopPolicy): string {
  const parts: string[] = [];
  if (
    policy.max_loop_tokens !== null &&
    policy.max_loop_tokens !== undefined
  ) {
    parts.push(`${NUMBER_FORMATTER.format(policy.max_loop_tokens)} loop tok`);
  }
  if (policy.max_run_tokens !== null && policy.max_run_tokens !== undefined) {
    parts.push(`${NUMBER_FORMATTER.format(policy.max_run_tokens)} run tok`);
  }
  return parts.length > 0 ? parts.join(' · ') : 'Unlimited tokens';
}

function LoopControllerNodeCard(props: NodeCardProps): ReactElement {
  const { node, selected, runtime } = props;
  const ports = loopControllerNodePlugin.getPorts(node);

  if (!('LoopController' in node.kind)) {
    return (
      <NodeCardShell
        nodeId={node.id}
        title={node.label}
        kindLabel="Loop Guard"
        kindBadgeTone="accent"
        accentClass={LOOP_ACCENT_CLASS}
        icon={<Repeat className="h-3.5 w-3.5" aria-hidden="true" />}
        selected={selected}
        runtime={runtime}
        inputs={ports.inputs}
        outputs={ports.outputs}
      >
        <p className="text-rose-300">
          Mismatched node kind for LoopController plugin.
        </p>
      </NodeCardShell>
    );
  }

  const policy = node.kind.LoopController.policy;
  const predicateCount = policy.until_data.length;
  const firstPredicate = policy.until_data[0];
  const timeoutText =
    policy.max_duration_ms !== null && policy.max_duration_ms !== undefined
      ? formatDurationMs(policy.max_duration_ms)
      : 'No timeout';
  const tokenBudgetText = formatTokenBudgetSummary(policy);

  return (
    <NodeCardShell
      nodeId={node.id}
      title={node.label}
      kindLabel="Loop Guard"
      kindBadgeTone="accent"
      accentClass={LOOP_ACCENT_CLASS}
      icon={<Repeat className="h-3.5 w-3.5" aria-hidden="true" />}
      selected={selected}
      runtime={runtime}
      inputs={ports.inputs}
      outputs={ports.outputs}
      maxIterations={policy.max_iterations}
    >
      <div className="space-y-2">
        <div className="flex flex-wrap items-center gap-1.5">
          <Badge tone="accent" testId={`loop-max-iters-${node.id}`}>
            <span className="font-mono tabular-nums">
              max {String(policy.max_iterations)} iters
            </span>
          </Badge>
          <Badge tone="neutral" testId={`loop-timeout-${node.id}`}>
            <Clock className="h-3 w-3 shrink-0 text-slate-400" aria-hidden="true" />
            <span className="font-mono tabular-nums">{timeoutText}</span>
          </Badge>
        </div>

        <div className="space-y-1 text-[11px] text-slate-300">
          <div
            data-testid={`loop-token-budget-${node.id}`}
            className="truncate font-mono text-[10px] text-slate-400"
          >
            {tokenBudgetText}
          </div>
          <div className="flex items-center justify-between gap-2">
            <span
              data-testid={`loop-predicate-count-${node.id}`}
              className="font-mono text-[11px] text-slate-300"
            >
              {String(predicateCount)}{' '}
              {predicateCount === 1 ? 'predicate' : 'predicates'}
            </span>
            <Badge
              tone={policy.break_on_quota_warning ? 'warning' : 'neutral'}
              testId={`loop-quota-warn-policy-${node.id}`}
            >
              <Shield className="h-2.5 w-2.5 shrink-0" aria-hidden="true" />
              <span>
                {policy.break_on_quota_warning
                  ? 'Break on quota warn'
                  : 'Quota warn: continue'}
              </span>
            </Badge>
          </div>
          {firstPredicate !== undefined ? (
            <p
              data-testid={`loop-predicate-preview-${node.id}`}
              title={formatPredicateSummary(firstPredicate)}
              className="truncate rounded border border-slate-800 bg-slate-950/70 px-1.5 py-0.5 font-mono text-[10px] text-slate-400"
            >
              {formatPredicateSummary(firstPredicate)}
            </p>
          ) : null}
        </div>
      </div>
    </NodeCardShell>
  );
}

interface PredicateRowEditorProps {
  readonly nodeId: NodeId;
  readonly rowIndex: number;
  readonly predicate: DataPredicate;
  readonly onUpdate: (next: DataPredicate) => void;
  readonly onRemove: () => void;
}

function PredicateRowEditor(props: PredicateRowEditorProps): ReactElement {
  const { nodeId, rowIndex, predicate, onUpdate, onRemove } = props;
  const kindTag = getPredicateKindTag(predicate);
  const incomingExpectedJson =
    'Equals' in predicate ? JSON.stringify(predicate.Equals.expected) : 'true';

  const [lastPropExpectedJson, setLastPropExpectedJson] =
    useState<string>(incomingExpectedJson);
  const [expectedDraft, setExpectedDraft] =
    useState<string>(incomingExpectedJson);
  const [expectedError, setExpectedError] = useState<string | null>(null);

  if (incomingExpectedJson !== lastPropExpectedJson) {
    setLastPropExpectedJson(incomingExpectedJson);
    const parsedDraft = parseContractJson(expectedDraft);
    if (
      !parsedDraft.ok ||
      JSON.stringify(parsedDraft.value) !== incomingExpectedJson
    ) {
      setExpectedDraft(incomingExpectedJson);
      setExpectedError(null);
    }
  }

  function renderPredicateFields(current: DataPredicate): ReactElement {
    if ('JsonPointerTruthy' in current) {
      const config = current.JsonPointerTruthy;
      return (
        <div className="grid grid-cols-2 gap-2">
          <div className="space-y-1">
            <label
              htmlFor={`pred-port-${nodeId}-${String(rowIndex)}`}
              className="block text-[10px] font-medium uppercase tracking-wider text-slate-400"
            >
              Port
            </label>
            <input
              id={`pred-port-${nodeId}-${String(rowIndex)}`}
              type="text"
              value={config.port}
              onChange={(event) => {
                onUpdate({
                  JsonPointerTruthy: {
                    ...config,
                    port: event.target.value,
                  },
                });
              }}
              className="w-full rounded border border-slate-700 bg-slate-950 px-2 py-1 font-mono text-xs text-slate-100 focus:border-cyan-400 focus:outline-none"
            />
          </div>
          <div className="space-y-1">
            <label
              htmlFor={`pred-pointer-${nodeId}-${String(rowIndex)}`}
              className="block text-[10px] font-medium uppercase tracking-wider text-slate-400"
            >
              JSON Pointer
            </label>
            <input
              id={`pred-pointer-${nodeId}-${String(rowIndex)}`}
              type="text"
              value={config.pointer}
              onChange={(event) => {
                onUpdate({
                  JsonPointerTruthy: {
                    ...config,
                    pointer: event.target.value,
                  },
                });
              }}
              placeholder="/tests_passed"
              className="w-full rounded border border-slate-700 bg-slate-950 px-2 py-1 font-mono text-xs text-slate-100 focus:border-cyan-400 focus:outline-none"
            />
          </div>
        </div>
      );
    }

    if ('Equals' in current) {
      const config = current.Equals;
      return (
        <div className="space-y-2">
          <div className="grid grid-cols-2 gap-2">
            <div className="space-y-1">
              <label
                htmlFor={`pred-port-${nodeId}-${String(rowIndex)}`}
                className="block text-[10px] font-medium uppercase tracking-wider text-slate-400"
              >
                Port
              </label>
              <input
                id={`pred-port-${nodeId}-${String(rowIndex)}`}
                type="text"
                value={config.port}
                onChange={(event) => {
                  onUpdate({
                    Equals: {
                      ...config,
                      port: event.target.value,
                    },
                  });
                }}
                className="w-full rounded border border-slate-700 bg-slate-950 px-2 py-1 font-mono text-xs text-slate-100 focus:border-cyan-400 focus:outline-none"
              />
            </div>
            <div className="space-y-1">
              <label
                htmlFor={`pred-expected-${nodeId}-${String(rowIndex)}`}
                className="block text-[10px] font-medium uppercase tracking-wider text-slate-400"
              >
                Expected JSON
              </label>
              <input
                id={`pred-expected-${nodeId}-${String(rowIndex)}`}
                type="text"
                value={expectedDraft}
                onChange={(event) => {
                  const nextText = event.target.value;
                  setExpectedDraft(nextText);
                  const parsed = parseContractJson(nextText);
                  if (parsed.ok) {
                    setExpectedError(null);
                    onUpdate({
                      Equals: {
                        ...config,
                        expected: parsed.value,
                      },
                    });
                  } else {
                    setExpectedError(parsed.error);
                  }
                }}
                placeholder="true"
                className="w-full rounded border border-slate-700 bg-slate-950 px-2 py-1 font-mono text-xs text-slate-100 focus:border-cyan-400 focus:outline-none"
              />
            </div>
          </div>
          {expectedError !== null ? (
            <p role="alert" className="text-[10px] text-rose-300">
              {expectedError}
            </p>
          ) : null}
        </div>
      );
    }

    if ('NumberAtLeast' in current) {
      const config = current.NumberAtLeast;
      return (
        <div className="grid grid-cols-3 gap-2">
          <div className="space-y-1">
            <label
              htmlFor={`pred-port-${nodeId}-${String(rowIndex)}`}
              className="block text-[10px] font-medium uppercase tracking-wider text-slate-400"
            >
              Port
            </label>
            <input
              id={`pred-port-${nodeId}-${String(rowIndex)}`}
              type="text"
              value={config.port}
              onChange={(event) => {
                onUpdate({
                  NumberAtLeast: {
                    ...config,
                    port: event.target.value,
                  },
                });
              }}
              className="w-full rounded border border-slate-700 bg-slate-950 px-2 py-1 font-mono text-xs text-slate-100 focus:border-cyan-400 focus:outline-none"
            />
          </div>
          <div className="space-y-1">
            <label
              htmlFor={`pred-pointer-${nodeId}-${String(rowIndex)}`}
              className="block text-[10px] font-medium uppercase tracking-wider text-slate-400"
            >
              JSON Pointer
            </label>
            <input
              id={`pred-pointer-${nodeId}-${String(rowIndex)}`}
              type="text"
              value={config.pointer}
              onChange={(event) => {
                onUpdate({
                  NumberAtLeast: {
                    ...config,
                    pointer: event.target.value,
                  },
                });
              }}
              placeholder="/score"
              className="w-full rounded border border-slate-700 bg-slate-950 px-2 py-1 font-mono text-xs text-slate-100 focus:border-cyan-400 focus:outline-none"
            />
          </div>
          <div className="space-y-1">
            <label
              htmlFor={`pred-min-${nodeId}-${String(rowIndex)}`}
              className="block text-[10px] font-medium uppercase tracking-wider text-slate-400"
            >
              Min
            </label>
            <input
              id={`pred-min-${nodeId}-${String(rowIndex)}`}
              type="number"
              step="any"
              value={config.min}
              onChange={(event) => {
                const parsed = Number.parseFloat(event.target.value);
                onUpdate({
                  NumberAtLeast: {
                    ...config,
                    min: Number.isFinite(parsed) ? parsed : 0,
                  },
                });
              }}
              className="w-full rounded border border-slate-700 bg-slate-950 px-2 py-1 font-mono text-xs text-slate-100 focus:border-cyan-400 focus:outline-none"
            />
          </div>
        </div>
      );
    }

    return current satisfies never;
  }

  return (
    <div
      data-testid={`loop-predicate-row-${String(rowIndex)}`}
      className="space-y-2 rounded-md border border-slate-800 bg-slate-900/70 p-2.5"
    >
      <div className="flex items-center justify-between gap-2">
        <select
          aria-label={`Predicate ${String(rowIndex + 1)} kind`}
          value={kindTag}
          onChange={(event) => {
            const parsedKind = parsePredicateKindTag(event.target.value);
            if (parsedKind !== null && parsedKind !== kindTag) {
              onUpdate(convertPredicateKind(predicate, parsedKind));
            }
          }}
          className="rounded border border-slate-700 bg-slate-950 px-2 py-1 text-xs text-slate-100 focus:border-cyan-400 focus:outline-none"
        >
          {PREDICATE_KINDS.map((option) => (
            <option key={option} value={option}>
              {option}
            </option>
          ))}
        </select>
        <Button
          variant="ghost"
          size="sm"
          onClick={onRemove}
          ariaLabel={`Remove predicate ${String(rowIndex + 1)}`}
          testId={`loop-remove-predicate-${String(rowIndex)}`}
          className="px-1.5 text-slate-400 hover:text-rose-300"
        >
          <X className="h-3.5 w-3.5" aria-hidden="true" />
        </Button>
      </div>
      {renderPredicateFields(predicate)}
    </div>
  );
}

interface LoopPolicyPatch {
  readonly max_iterations?: number;
  readonly max_duration_ms?: number | null;
  readonly max_loop_tokens?: number | null;
  readonly max_run_tokens?: number | null;
  readonly break_on_quota_warning?: boolean;
  readonly until_data?: DataPredicate[];
}

function LoopControllerNodeConfigEditor(
  props: NodeConfigEditorProps,
): ReactElement {
  const { node, onChange } = props;
  const loopKind =
    'LoopController' in node.kind ? node.kind.LoopController : null;
  const predicateCount = loopKind !== null ? loopKind.policy.until_data.length : 0;

  const [trackedNodeId, setTrackedNodeId] = useState<NodeId>(node.id);
  const [rowIds, setRowIds] = useState<string[]>(() =>
    createInitialRowIds(predicateCount, 0),
  );
  const [nextRowSeq, setNextRowSeq] = useState<number>(() => predicateCount);

  if (trackedNodeId !== node.id) {
    setTrackedNodeId(node.id);
    setRowIds(createInitialRowIds(predicateCount, nextRowSeq));
    setNextRowSeq(nextRowSeq + predicateCount);
  } else if (rowIds.length < predicateCount) {
    const missing = predicateCount - rowIds.length;
    setRowIds([...rowIds, ...createInitialRowIds(missing, nextRowSeq)]);
    setNextRowSeq(nextRowSeq + missing);
  } else if (rowIds.length > predicateCount) {
    setRowIds(rowIds.slice(0, predicateCount));
  }

  if (loopKind === null) {
    return (
      <p className="text-xs text-rose-300">
        Mismatched node kind for LoopController config editor.
      </p>
    );
  }

  const currentPolicy = loopKind.policy;

  function emitPolicyUpdate(patch: LoopPolicyPatch): void {
    const nextPolicy: LoopPolicy = {
      max_iterations: patch.max_iterations ?? currentPolicy.max_iterations,
      max_duration_ms:
        'max_duration_ms' in patch
          ? (patch.max_duration_ms ?? null)
          : (currentPolicy.max_duration_ms ?? null),
      max_loop_tokens:
        'max_loop_tokens' in patch
          ? (patch.max_loop_tokens ?? null)
          : (currentPolicy.max_loop_tokens ?? null),
      max_run_tokens:
        'max_run_tokens' in patch
          ? (patch.max_run_tokens ?? null)
          : (currentPolicy.max_run_tokens ?? null),
      break_on_quota_warning:
        patch.break_on_quota_warning ?? currentPolicy.break_on_quota_warning,
      until_data: patch.until_data ?? currentPolicy.until_data,
    };

    const nextKind: NodeKind = {
      LoopController: {
        policy: nextPolicy,
      },
    };

    onChange({
      ...node,
      kind: nextKind,
    });
  }

  function handleAddPredicate(): void {
    const nextPredicate: DataPredicate = {
      JsonPointerTruthy: {
        port: CANONICAL_PORTS.HARNESS_OUT_RESULT,
        pointer: '/tests_passed',
      },
    };
    setRowIds([...rowIds, `pred-${String(nextRowSeq)}`]);
    setNextRowSeq(nextRowSeq + 1);
    emitPolicyUpdate({
      until_data: [...currentPolicy.until_data, nextPredicate],
    });
  }

  function handleUpdatePredicate(index: number, next: DataPredicate): void {
    const nextPredicates = currentPolicy.until_data.map((existing, idx) =>
      idx === index ? next : existing,
    );
    emitPolicyUpdate({ until_data: nextPredicates });
  }

  function handleRemovePredicate(index: number): void {
    setRowIds(rowIds.filter((_id, idx) => idx !== index));
    emitPolicyUpdate({
      until_data: currentPolicy.until_data.filter((_pred, idx) => idx !== index),
    });
  }

  return (
    <div className="space-y-4">
      <div className="space-y-1">
        <label
          htmlFor={`loop-label-${node.id}`}
          className="block text-[11px] font-medium uppercase tracking-wider text-slate-400"
        >
          Node Label
        </label>
        <input
          id={`loop-label-${node.id}`}
          type="text"
          value={node.label}
          onChange={(event) => {
            onChange({
              ...node,
              label: event.target.value,
            });
          }}
          className="w-full rounded-md border border-slate-700 bg-slate-950 px-2.5 py-1.5 text-xs text-slate-100 focus:border-cyan-400 focus:outline-none"
        />
      </div>

      <div className="grid grid-cols-2 gap-3">
        <div className="space-y-1">
          <label
            htmlFor={`loop-max-iterations-${node.id}`}
            className="block text-[11px] font-medium uppercase tracking-wider text-slate-400"
          >
            Max Iterations
          </label>
          <input
            id={`loop-max-iterations-${node.id}`}
            type="number"
            min={1}
            step={1}
            value={currentPolicy.max_iterations}
            onChange={(event) => {
              emitPolicyUpdate({
                max_iterations: clampMaxIterations(event.target.value),
              });
            }}
            className="w-full rounded-md border border-slate-700 bg-slate-950 px-2.5 py-1.5 font-mono text-xs text-slate-100 focus:border-cyan-400 focus:outline-none"
          />
        </div>

        <div className="space-y-1">
          <label
            htmlFor={`loop-max-duration-${node.id}`}
            className="block text-[11px] font-medium uppercase tracking-wider text-slate-400"
          >
            Max Duration (ms)
          </label>
          <input
            id={`loop-max-duration-${node.id}`}
            type="number"
            min={1}
            step={1000}
            value={
              currentPolicy.max_duration_ms !== null &&
              currentPolicy.max_duration_ms !== undefined
                ? String(currentPolicy.max_duration_ms)
                : ''
            }
            onChange={(event) => {
              emitPolicyUpdate({
                max_duration_ms: parseOptionalPositiveInt(event.target.value),
              });
            }}
            placeholder="Unlimited"
            className="w-full rounded-md border border-slate-700 bg-slate-950 px-2.5 py-1.5 font-mono text-xs text-slate-100 placeholder:text-slate-500 focus:border-cyan-400 focus:outline-none"
          />
        </div>

        <div className="space-y-1">
          <label
            htmlFor={`loop-max-loop-tokens-${node.id}`}
            className="block text-[11px] font-medium uppercase tracking-wider text-slate-400"
          >
            Max Loop Tokens
          </label>
          <input
            id={`loop-max-loop-tokens-${node.id}`}
            type="number"
            min={1}
            step={1000}
            value={
              currentPolicy.max_loop_tokens !== null &&
              currentPolicy.max_loop_tokens !== undefined
                ? String(currentPolicy.max_loop_tokens)
                : ''
            }
            onChange={(event) => {
              emitPolicyUpdate({
                max_loop_tokens: parseOptionalPositiveInt(event.target.value),
              });
            }}
            placeholder="Unlimited"
            className="w-full rounded-md border border-slate-700 bg-slate-950 px-2.5 py-1.5 font-mono text-xs text-slate-100 placeholder:text-slate-500 focus:border-cyan-400 focus:outline-none"
          />
        </div>

        <div className="space-y-1">
          <label
            htmlFor={`loop-max-run-tokens-${node.id}`}
            className="block text-[11px] font-medium uppercase tracking-wider text-slate-400"
          >
            Max Run Tokens
          </label>
          <input
            id={`loop-max-run-tokens-${node.id}`}
            type="number"
            min={1}
            step={1000}
            value={
              currentPolicy.max_run_tokens !== null &&
              currentPolicy.max_run_tokens !== undefined
                ? String(currentPolicy.max_run_tokens)
                : ''
            }
            onChange={(event) => {
              emitPolicyUpdate({
                max_run_tokens: parseOptionalPositiveInt(event.target.value),
              });
            }}
            placeholder="Unlimited"
            className="w-full rounded-md border border-slate-700 bg-slate-950 px-2.5 py-1.5 font-mono text-xs text-slate-100 placeholder:text-slate-500 focus:border-cyan-400 focus:outline-none"
          />
        </div>
      </div>

      <label
        htmlFor={`loop-break-quota-warn-${node.id}`}
        className="flex cursor-pointer items-center gap-2 rounded-md border border-slate-800 bg-slate-900/60 px-3 py-2 text-xs text-slate-200"
      >
        <input
          id={`loop-break-quota-warn-${node.id}`}
          type="checkbox"
          checked={currentPolicy.break_on_quota_warning}
          onChange={(event) => {
            emitPolicyUpdate({
              break_on_quota_warning: event.target.checked,
            });
          }}
          className="h-3.5 w-3.5 rounded border-slate-600 bg-slate-950 text-cyan-400 focus:ring-cyan-400"
        />
        <span>Break immediately on CLI quota warning</span>
      </label>

      <div className="space-y-2">
        <div className="flex items-center justify-between gap-2">
          <span className="text-[11px] font-medium uppercase tracking-wider text-slate-400">
            Data Predicates ({String(currentPolicy.until_data.length)})
          </span>
          <Button
            variant="secondary"
            size="sm"
            onClick={handleAddPredicate}
            testId="loop-add-predicate"
          >
            <Plus className="h-3.5 w-3.5" aria-hidden="true" />
            <span>Add Predicate</span>
          </Button>
        </div>

        {currentPolicy.until_data.length === 0 ? (
          <p className="rounded-md border border-dashed border-slate-800 px-3 py-2 text-xs text-slate-400">
            No data predicates configured. Loop stops on iteration, timeout,
            token, or quota caps.
          </p>
        ) : (
          <div className="space-y-2">
            {currentPolicy.until_data.map((predicate, idx) => {
              const rowKey = rowIds[idx] ?? `pred-fallback-${String(idx)}`;
              return (
                <PredicateRowEditor
                  key={rowKey}
                  nodeId={node.id}
                  rowIndex={idx}
                  predicate={predicate}
                  onUpdate={(next) => {
                    handleUpdatePredicate(idx, next);
                  }}
                  onRemove={() => {
                    handleRemovePredicate(idx);
                  }}
                />
              );
            })}
          </div>
        )}
      </div>
    </div>
  );
}

export const loopControllerNodePlugin: NodePlugin = {
  kind: 'LoopController',
  displayName: 'Loop Guard',
  description:
    'Guards bounded cycle iterations via data predicates, timeouts, token budgets, and quota breaks.',
  accentClass: LOOP_ACCENT_CLASS,
  createDefaultNode(id: NodeId, position: NodePosition): FlowNode {
    const policy: LoopPolicy = {
      max_iterations: 5,
      max_duration_ms: 120000,
      max_loop_tokens: 50000,
      max_run_tokens: null,
      break_on_quota_warning: false,
      until_data: [
        {
          JsonPointerTruthy: {
            port: CANONICAL_PORTS.HARNESS_OUT_RESULT,
            pointer: '/tests_passed',
          },
        },
      ],
    };
    const kind: NodeKind = {
      LoopController: {
        policy,
      },
    };
    const ports = createDefaultPortsForKind(kind);
    return {
      id,
      label: 'Loop Guard',
      position,
      kind,
      inputs: ports.inputs,
      outputs: ports.outputs,
    };
  },
  getPorts(node: FlowNode): {
    readonly inputs: readonly PortSchema[];
    readonly outputs: readonly PortSchema[];
  } {
    if (node.inputs.length === 0 && node.outputs.length === 0) {
      return createDefaultPortsForKind(node.kind);
    }
    return {
      inputs: node.inputs,
      outputs: node.outputs,
    };
  },
  CardComponent: LoopControllerNodeCard,
  ConfigEditorComponent: LoopControllerNodeConfigEditor,
};
