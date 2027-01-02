import { useRef, useState } from 'react';
import type { ReactElement, RefObject } from 'react';
import {
  CANONICAL_PORTS,
  CHECKER_APPROVED_EXIT_WHEN,
  createDefaultPortsForKind,
  describeLoopEndCondition,
  exitWhenOutputFields,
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
import { Button, FIELD_CLASS, FieldDescription, Icon, getLocale, joinClassNames, part, translate, useI18n } from '@prometheon/ui';
import { parseContractJson } from './jsonValue';
import { LoopPackageContainer } from './LoopPackageContainer';
import { loopConditionLooksBroken } from './loopConditionCheck';
import { loopEndConditionText } from './loopEndConditionText';

const LOOP_ACCENT_CLASS: string =
  'border-status-accent/40 bg-status-accent/12 text-status-accent';

const COMPACT_MONO_INPUT_CLASS: string =
  'w-full rounded-sm border border-input bg-muted px-2 py-1 font-mono text-xs text-foreground placeholder:text-muted-foreground transition-colors focus:border-primary focus:outline-none focus:ring-1 focus:ring-ring';

const POLICY_NUM_INPUT_CLASS: string =
  'w-full rounded-md border border-input bg-muted px-2.5 py-1.5 font-mono text-xs tabular-nums text-foreground placeholder:text-muted-foreground transition-colors focus:border-primary focus:outline-none focus:ring-1 focus:ring-ring';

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

function LoopControllerNodeCard(props: NodeCardProps): ReactElement {
  return (
    <LoopPackageContainer
      node={props.node}
      selected={props.selected}
      runtime={props.runtime}
    />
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
  const { t } = useI18n();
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
              className="block text-3xs font-medium uppercase tracking-wider text-muted-foreground"
            >
              {t('nodes.pred.port')}
            </label>
            <input
              {...part('field', { size: 'sm' })}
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
              className={COMPACT_MONO_INPUT_CLASS}
            />
          </div>
          <div className="space-y-1">
            <label
              htmlFor={`pred-pointer-${nodeId}-${String(rowIndex)}`}
              className="block text-3xs font-medium uppercase tracking-wider text-muted-foreground"
            >
              {t('nodes.pred.pointer')}
            </label>
            <input
              {...part('field', { size: 'sm' })}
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
              className={COMPACT_MONO_INPUT_CLASS}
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
                className="block text-3xs font-medium uppercase tracking-wider text-muted-foreground"
              >
                {t('nodes.pred.port')}
              </label>
              <input
                {...part('field', { size: 'sm' })}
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
                className={COMPACT_MONO_INPUT_CLASS}
              />
            </div>
            <div className="space-y-1">
              <label
                htmlFor={`pred-expected-${nodeId}-${String(rowIndex)}`}
                className="block text-3xs font-medium uppercase tracking-wider text-muted-foreground"
              >
                {t('nodes.pred.expected')}
              </label>
              <input
                {...part('field', { size: 'sm', state: { invalid: expectedError !== null } })}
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
                className={COMPACT_MONO_INPUT_CLASS}
              />
            </div>
          </div>
          {expectedError !== null ? (
            <p role="alert" className="text-3xs text-status-error">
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
              className="block text-3xs font-medium uppercase tracking-wider text-muted-foreground"
            >
              {t('nodes.pred.port')}
            </label>
            <input
              {...part('field', { size: 'sm' })}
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
              className={COMPACT_MONO_INPUT_CLASS}
            />
          </div>
          <div className="space-y-1">
            <label
              htmlFor={`pred-pointer-${nodeId}-${String(rowIndex)}`}
              className="block text-3xs font-medium uppercase tracking-wider text-muted-foreground"
            >
              {t('nodes.pred.pointer')}
            </label>
            <input
              {...part('field', { size: 'sm' })}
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
              className={COMPACT_MONO_INPUT_CLASS}
            />
          </div>
          <div className="space-y-1">
            <label
              htmlFor={`pred-min-${nodeId}-${String(rowIndex)}`}
              className="block text-3xs font-medium uppercase tracking-wider text-muted-foreground"
            >
              {t('nodes.pred.min')}
            </label>
            <input
              {...part('field', { size: 'sm' })}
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
              className={`${COMPACT_MONO_INPUT_CLASS} tabular-nums`}
            />
          </div>
        </div>
      );
    }

    return current satisfies never;
  }

  return (
    <div
      {...part('well')}
      data-testid={`loop-predicate-row-${String(rowIndex)}`}
      className="space-y-2 rounded-md border border-border bg-card p-2.5"
    >
      <div className="flex items-center justify-between gap-2">
        <select
          {...part('field', { size: 'sm' })}
          aria-label={t('nodes.pred.kind', { n: rowIndex + 1 })}
          value={kindTag}
          onChange={(event) => {
            const parsedKind = parsePredicateKindTag(event.target.value);
            if (parsedKind !== null && parsedKind !== kindTag) {
              onUpdate(convertPredicateKind(predicate, parsedKind));
            }
          }}
          className="rounded-sm border border-input bg-muted px-2 py-1 text-xs text-foreground transition-colors focus:border-primary focus:outline-none focus:ring-1 focus:ring-ring"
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
          ariaLabel={t('nodes.pred.remove', { n: rowIndex + 1 })}
          testId={`loop-remove-predicate-${String(rowIndex)}`}
          className="px-1.5 text-muted-foreground hover:text-status-error"
        >
          <Icon name="x" className="h-3.5 w-3.5" aria-hidden="true" />
        </Button>
      </div>
      {renderPredicateFields(predicate)}
    </div>
  );
}

/**
 * A loop's own stop condition, typed: `output.step > 5` reads the round's result. One chip per
 * field of the Code node whose result comes back to the loop writes `output.<field>` for the
 * person. A field the save check would warn on (`loop_field_unknown`) is named quietly, and a
 * condition that cannot be read is named once the person leaves the field.
 */
function StopWhenField(props: {
  readonly nodeId: NodeId;
  readonly value: string;
  readonly fields: readonly string[];
  readonly checkedFields: readonly string[] | null;
  readonly inputRef: RefObject<HTMLInputElement | null>;
  readonly onChange: (next: string) => void;
}): ReactElement {
  const { nodeId, value, fields, checkedFields, inputRef, onChange } = props;
  const { t } = useI18n();
  const [left, setLeft] = useState(false);
  const unknown = checkedFields !== null ? exitWhenOutputFields(value).filter((field) => !checkedFields.includes(field)) : [];
  const broken = left && loopConditionLooksBroken(value);
  const insert = (field: string): void => {
    const word = `output.${field}`;
    const input = inputRef.current;
    const at = input !== null && input.selectionStart !== null ? input.selectionStart : value.length;
    const before = value.slice(0, at), after = value.slice(at);
    const lead = before.length > 0 && !before.endsWith(' ') ? ' ' : '';
    const trail = after.length > 0 && !after.startsWith(' ') ? ' ' : '';
    const next = `${before}${lead}${word}${trail}${after}`;
    onChange(next);
    const caret = before.length + lead.length + word.length;
    requestAnimationFrame(() => { input?.focus(); input?.setSelectionRange(caret, caret); });
  };
  return (
    <div className="space-y-1.5 pl-5.5">
      <label htmlFor={`loop-exit-when-input-${nodeId}`} className="block text-2xs font-medium text-muted-foreground">{t('nodes.loopEdit.stopWhen')}</label>
      <input
        {...part('field')}
        ref={inputRef}
        id={`loop-exit-when-input-${nodeId}`}
        data-testid="loop-exit-when-input"
        type="text"
        spellCheck={false}
        value={value}
        placeholder="output.step > 5"
        aria-invalid={broken}
        onChange={(event): void => { setLeft(false); onChange(event.target.value); }}
        onBlur={(): void => { setLeft(true); }}
        className={joinClassNames(FIELD_CLASS, 'w-full font-mono')}
      />
      {fields.length > 0 ? (
        <div className="flex flex-wrap gap-1" data-testid="loop-exit-when-fields">
          {fields.map((field) => (
            <button
              key={field}
              {...part('chip')}
              type="button"
              data-testid={`loop-exit-when-field-${field}`}
              aria-label={t('nodes.loopEdit.insertField', { field })}
              onClick={(): void => { insert(field); }}
              className="rounded-sm bg-muted px-1.5 py-0.5 font-mono text-2xs text-foreground transition-colors hover:bg-accent hover:text-accent-foreground"
            >{`output.${field}`}</button>
          ))}
        </div>
      ) : null}
      {broken ? (
        <p data-testid="loop-exit-when-broken" className="text-2xs text-status-warning">{t('nodes.loopEdit.conditionBroken')}</p>
      ) : unknown.length > 0 ? (
        <p data-testid="loop-exit-when-unknown" className="text-2xs text-status-warning">
          {t('nodes.loopEdit.unknownField', { field: unknown.join(', ') })}
        </p>
      ) : (
        <p className="text-2xs text-muted-foreground">{t('nodes.loopEdit.stopWhenHelp')}</p>
      )}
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
  readonly exit_when?: string | null;
}

function LoopControllerNodeConfigEditor(
  props: NodeConfigEditorProps,
): ReactElement {
  const { node, onChange, loopFields = [], loopCheckedFields = null } = props;
  const { t } = useI18n();
  const exitInputRef = useRef<HTMLInputElement | null>(null);
  // The loop this editor opened its own condition for (kept while the field is emptied).
  const [ownFor, setOwnFor] = useState<NodeId | null>(null);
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
      <p className="text-xs text-status-error">
        Mismatched node kind for LoopController config editor.
      </p>
    );
  }

  const currentPolicy = loopKind.policy;
  const endCondition = describeLoopEndCondition(currentPolicy);
  const ownCondition = (endCondition.hasExitWhen && !endCondition.isCheckerApproval) || ownFor === node.id;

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
      exit_when:
        'exit_when' in patch
          ? (patch.exit_when ?? null)
          : (currentPolicy.exit_when ?? null),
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
          className="block text-2xs font-medium uppercase tracking-wider text-muted-foreground"
        >
          {t('nodes.nodeLabel')}
        </label>
        <input
          {...part('field', { size: 'md' })}
          id={`loop-label-${node.id}`}
          type="text"
          value={node.label}
          onChange={(event) => {
            onChange({
              ...node,
              label: event.target.value,
            });
          }}
          className="w-full rounded-md border border-input bg-muted px-2.5 py-1.5 text-xs text-foreground transition-colors focus:border-primary focus:outline-none focus:ring-1 focus:ring-ring"
        />
      </div>

      <div className="grid grid-cols-2 gap-3">
        <div className="space-y-1">
          <label
            htmlFor={`loop-max-iterations-${node.id}`}
            className="block text-2xs font-medium uppercase tracking-wider text-muted-foreground"
          >
            {t('nodes.loopEdit.maxIterations')}
          </label>
          <input
            {...part('field', { size: 'md' })}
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
            className={POLICY_NUM_INPUT_CLASS}
          />
        </div>

        <div className="space-y-1">
          <label
            htmlFor={`loop-max-duration-${node.id}`}
            className="block text-2xs font-medium uppercase tracking-wider text-muted-foreground"
          >
            {t('nodes.loopEdit.maxDuration')}
          </label>
          <input
            {...part('field', { size: 'md' })}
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
            placeholder={t('agentDialogs.limits.unlimited')}
            className={POLICY_NUM_INPUT_CLASS}
          />
        </div>

        <div className="space-y-1">
          <label
            htmlFor={`loop-max-loop-tokens-${node.id}`}
            className="block text-2xs font-medium uppercase tracking-wider text-muted-foreground"
          >
            {t('nodes.loopEdit.maxLoopTokens')}
          </label>
          <input
            {...part('field', { size: 'md' })}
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
            placeholder={t('agentDialogs.limits.unlimited')}
            className={POLICY_NUM_INPUT_CLASS}
          />
        </div>

        <div className="space-y-1">
          <label
            htmlFor={`loop-max-run-tokens-${node.id}`}
            className="block text-2xs font-medium uppercase tracking-wider text-muted-foreground"
          >
            {t('nodes.loopEdit.maxRunTokens')}
          </label>
          <input
            {...part('field', { size: 'md' })}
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
            placeholder={t('agentDialogs.limits.unlimited')}
            className={POLICY_NUM_INPUT_CLASS}
          />
        </div>
      </div>

      <label
        {...part('row')}
        htmlFor={`loop-break-quota-warn-${node.id}`}
        className="flex cursor-pointer items-center gap-2 rounded-md border border-border bg-card px-3 py-2 text-xs text-foreground"
      >
        <input
          {...part('checkbox', { state: { checked: currentPolicy.break_on_quota_warning } })}
          id={`loop-break-quota-warn-${node.id}`}
          type="checkbox"
          checked={currentPolicy.break_on_quota_warning}
          onChange={(event) => {
            emitPolicyUpdate({
              break_on_quota_warning: event.target.checked,
            });
          }}
          className="h-3.5 w-3.5 rounded-sm border-input bg-muted accent-primary focus:ring-ring"
        />
        <span>{t('nodes.loopEdit.quotaBreak')}</span>
      </label>

      <div {...part('well')} className="space-y-1.5 rounded-md border border-border bg-card px-3 py-2">
        <label
          htmlFor={`loop-exit-when-approve-${node.id}`}
          className="flex cursor-pointer items-center gap-2 text-xs text-foreground"
        >
          <input
            {...part('switch', { state: { checked: endCondition.hasExitWhen || ownCondition } })}
            id={`loop-exit-when-approve-${node.id}`}
            data-testid="loop-exit-when-toggle"
            type="checkbox"
            role="switch"
            aria-checked={endCondition.hasExitWhen || ownCondition}
            checked={endCondition.hasExitWhen || ownCondition}
            onChange={(event) => {
              setOwnFor(null);
              emitPolicyUpdate({
                exit_when: event.target.checked
                  ? CHECKER_APPROVED_EXIT_WHEN
                  : null,
              });
            }}
            className="h-3.5 w-3.5 rounded-sm border-input bg-muted accent-primary focus:ring-ring"
          />
          <span>
            {ownCondition ? t('nodes.loopEdit.ownCondition') : t('nodes.loopEdit.checker')}
          </span>
        </label>
        {ownCondition ? (
          <StopWhenField
            nodeId={node.id}
            value={currentPolicy.exit_when ?? ''}
            fields={loopFields}
            checkedFields={loopCheckedFields}
            inputRef={exitInputRef}
            onChange={(next): void => {
              setOwnFor(node.id);
              emitPolicyUpdate({ exit_when: next.trim().length > 0 ? next : null });
            }}
          />
        ) : endCondition.isCheckerApproval ? (
          <button
            {...part('button', { variant: 'ghost', size: 'xs' })}
            type="button"
            data-testid="loop-exit-when-write-own"
            onClick={(): void => {
              setOwnFor(node.id);
              emitPolicyUpdate({ exit_when: null });
              requestAnimationFrame(() => { exitInputRef.current?.focus(); });
            }}
            className="ml-5.5 rounded-sm text-2xs text-muted-foreground underline-offset-2 transition-colors hover:text-foreground hover:underline"
          >{t('nodes.loopEdit.writeOwn')}</button>
        ) : null}
      </div>

      <div className="space-y-2">
        <div className="flex items-center justify-between gap-2">
          <span className="text-2xs font-medium uppercase tracking-wider tabular-nums text-muted-foreground">
            {t('nodes.loopEdit.predicates', { count: currentPolicy.until_data.length })}
          </span>
          <Button
            variant="secondary"
            size="sm"
            onClick={handleAddPredicate}
            testId="loop-add-predicate"
          >
            <Icon name="plus" className="h-3.5 w-3.5" aria-hidden="true" />
            <span>{t('nodes.loopEdit.addPredicate')}</span>
          </Button>
        </div>

        <FieldDescription>
          {t('nodes.loopEdit.predicateHint')}
        </FieldDescription>

        {endCondition.count === 0 ? (
          <p
            data-testid="loop-no-end-condition"
            className="rounded-md border border-dashed border-border px-3 py-2 text-xs text-muted-foreground"
          >
            {t('nodes.loopEdit.hasCondition', { text: loopEndConditionText(endCondition) })}
          </p>
        ) : currentPolicy.until_data.length > 0 ? (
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
        ) : null}
      </div>
    </div>
  );
}

export const loopControllerNodePlugin: NodePlugin = {
  kind: 'LoopController',
  get displayName(): string { return translate(getLocale(), 'glossary.loop.label'); },
  get description(): string { return translate(getLocale(), 'nodes.palette.loop'); },
  accentClass: LOOP_ACCENT_CLASS,
  createDefaultNode(id: NodeId, position: NodePosition): FlowNode {
    const policy: LoopPolicy = {
      max_iterations: 5,
      max_duration_ms: 120000,
      max_loop_tokens: 50000,
      max_run_tokens: null,
      break_on_quota_warning: false,
      until_data: [],
      exit_when: CHECKER_APPROVED_EXIT_WHEN,
    };
    const kind: NodeKind = {
      LoopController: {
        policy,
      },
    };
    const ports = createDefaultPortsForKind(kind);
    return {
      id,
      label: 'Loop',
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
