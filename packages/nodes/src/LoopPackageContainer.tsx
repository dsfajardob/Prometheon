import type { ReactElement } from 'react';
import {
  CANONICAL_PORTS,
  createDefaultPortsForKind,
  describeLoopEndCondition,
} from '@prometheon/contracts';
import type {
  DataPredicate,
  FlowNode,
  LoopPolicy,
  NodeId,
  NodeRunStatus,
  NodeRuntimeState,
  PortSpec,
  ThemePartVariant,
} from '@prometheon/contracts';
import {
  Badge,
  Icon,
  NodeStatusBadge,
  QuotaStatusBadge,
  Segments,
  TokenChip,
  formatNumber,
  getLocale,
  part,
  translate,
  useI18n,
} from '@prometheon/ui';
import type { UiQuotaKind } from '@prometheon/ui';
import { Handle, NodeResizer, Position } from '@xyflow/react';
import { DEFAULT_PORT_SHAPE, resolveNodePartStatus } from './NodeCardShell';
import { joinClassNames } from './classNames';
import { loopEndConditionText } from './loopEndConditionText';
import {
  extractQuotaUiProps,
  formatBreakReason,
  formatDurationMs,
  getBreakReasonTone,
} from './telemetry';

export interface LoopPackageContainerProps {
  readonly node: FlowNode;
  readonly selected: boolean;
  readonly runtime: NodeRuntimeState | undefined;
  readonly packagedStepCount?: number;
  readonly minWidth?: number | undefined;
  readonly minHeight?: number | undefined;
  readonly onAddStepInsideLoop?: (loopNodeId: NodeId) => void;
  /** How many of the loop's members are flow steps: with any, the box frames them and counts passes. */
  readonly subflowMemberCount?: number | undefined;
  readonly portShape?: ThemePartVariant<'port'> | undefined;
}

interface PositionedPort {
  readonly port: PortSpec;
  readonly topPercent: number;
}

function formatTokenBudgetSummary(policy: LoopPolicy): string {
  const locale = getLocale();
  const parts: string[] = [];
  if (
    policy.max_loop_tokens !== null &&
    policy.max_loop_tokens !== undefined
  ) {
    parts.push(translate(locale, 'nodes.loop.loopTokens', { count: formatNumber(policy.max_loop_tokens, locale) }));
  }
  if (policy.max_run_tokens !== null && policy.max_run_tokens !== undefined) {
    parts.push(translate(locale, 'nodes.loop.runTokens', { count: formatNumber(policy.max_run_tokens, locale) }));
  }
  return parts.length > 0 ? parts.join(' · ') : translate(locale, 'nodes.loop.unlimitedTokens');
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

function formatPackagedStepLabel(count: number): string {
  if (count <= 0) {
    return translate(getLocale(), 'nodes.loop.emptyGrid');
  }
  return translate(getLocale(), count === 1 ? 'nodes.loop.steps.one' : 'nodes.loop.steps.other', { count });
}

function sanitizeStepCount(raw: number | undefined): number {
  if (raw === undefined || !Number.isFinite(raw) || raw <= 0) {
    return 0;
  }
  return Math.floor(raw);
}

function distributePortsEvenly(
  ports: readonly PortSpec[],
): readonly PositionedPort[] {
  const count = ports.length;
  return ports.map((port, index) => {
    const topPercent =
      count <= 1 ? 50 : Math.round((22 + (index / (count - 1)) * 60) * 10) / 10;
    return { port, topPercent };
  });
}

function positionInputPorts(
  inputs: readonly PortSpec[],
): readonly PositionedPort[] {
  const seen = new Set<string>();
  const allCanonical = inputs.every((port) => {
    if (seen.has(port.id)) {
      return false;
    }
    seen.add(port.id);
    return (
      port.id === CANONICAL_PORTS.LOOP_IN ||
      port.id === CANONICAL_PORTS.LOOP_FEEDBACK
    );
  });

  if (allCanonical) {
    return inputs.map((port) => ({
      port,
      topPercent: port.id === CANONICAL_PORTS.LOOP_FEEDBACK ? 72 : 28,
    }));
  }

  return distributePortsEvenly(inputs);
}

function positionOutputPorts(
  outputs: readonly PortSpec[],
): {
  readonly innerLeftOutputs: readonly PositionedPort[];
  readonly outerRightOutputs: readonly PositionedPort[];
} {
  const innerLeftOutputs: PositionedPort[] = [];
  const rightCandidates: PortSpec[] = [];

  for (const port of outputs) {
    if (port.id === CANONICAL_PORTS.LOOP_CONTINUE) {
      innerLeftOutputs.push({ port, topPercent: 42 });
    } else {
      rightCandidates.push(port);
    }
  }

  const seen = new Set<string>();
  const allRightCanonical = rightCandidates.every((port) => {
    if (seen.has(port.id)) {
      return false;
    }
    seen.add(port.id);
    return (
      port.id === CANONICAL_PORTS.LOOP_EXIT ||
      port.id === CANONICAL_PORTS.LOOP_BREAK_REASON
    );
  });

  if (allRightCanonical) {
    const outerRightOutputs = rightCandidates.map((port) => ({
      port,
      topPercent: port.id === CANONICAL_PORTS.LOOP_EXIT ? 38 : 68,
    }));
    return { innerLeftOutputs, outerRightOutputs };
  }

  return {
    innerLeftOutputs,
    outerRightOutputs: distributePortsEvenly(rightCandidates),
  };
}

function getLoopProgressFillClass(
  status: NodeRunStatus | undefined,
  quotaKind: UiQuotaKind | undefined,
): string {
  if (status === 'Failed' || quotaKind === 'Exhausted') {
    return 'bg-status-error';
  }
  if (status === 'RolledBack' || quotaKind === 'Warning') {
    return 'bg-status-warning';
  }
  if (status === 'Running') {
    return 'bg-status-running';
  }
  return 'bg-status-success';
}

function getLoopStatusDotClass(
  status: NodeRunStatus | undefined,
  quotaKind: UiQuotaKind | undefined,
): string {
  if (status === 'Failed' || quotaKind === 'Exhausted') {
    return 'bg-status-error';
  }
  if (status === 'RolledBack' || quotaKind === 'Warning') {
    return 'bg-status-warning';
  }
  if (status === 'Running') {
    return 'bg-status-running ring-2 ring-status-running/30 animate-pulse';
  }
  if (status === 'Succeeded') {
    return 'bg-status-success';
  }
  return 'bg-status-idle';
}

export function LoopPackageContainer(
  props: LoopPackageContainerProps,
): ReactElement {
  const {
    node,
    selected,
    runtime,
    packagedStepCount,
    minWidth,
    minHeight,
    onAddStepInsideLoop,
    subflowMemberCount,
    portShape = DEFAULT_PORT_SHAPE,
  } = props;
  const { t } = useI18n();
  const partStatus = resolveNodePartStatus(runtime?.status);

  const resolvedPorts =
    node.inputs.length === 0 && node.outputs.length === 0
      ? createDefaultPortsForKind(node.kind)
      : { inputs: node.inputs, outputs: node.outputs };

  const positionedInputs = positionInputPorts(resolvedPorts.inputs);
  const { innerLeftOutputs, outerRightOutputs } = positionOutputPorts(
    resolvedPorts.outputs,
  );

  const policy =
    'LoopController' in node.kind ? node.kind.LoopController.policy : null;
  const endCondition =
    policy !== null ? describeLoopEndCondition(policy) : null;
  const stepCount = sanitizeStepCount(packagedStepCount);
  const loopMemberIds = node.ui_meta?.loop_member_ids ?? [];
  const loopMemberCount = loopMemberIds.length;
  const flowMemberCount = sanitizeStepCount(subflowMemberCount);
  const passWord = t(flowMemberCount > 0 ? 'nodes.loop.pass' : 'nodes.loop.round');

  const activeBreakGuards: string[] = [];
  if (policy !== null && endCondition !== null) {
    activeBreakGuards.push(
      t(flowMemberCount > 0 ? 'nodes.loop.passes' : 'nodes.loop.rounds', { count: policy.max_iterations }),
    );
    if (
      policy.max_duration_ms !== null &&
      policy.max_duration_ms !== undefined
    ) {
      activeBreakGuards.push(t('nodes.loop.guard.timeout'));
    }
    if (
      (policy.max_loop_tokens !== null &&
        policy.max_loop_tokens !== undefined) ||
      (policy.max_run_tokens !== null && policy.max_run_tokens !== undefined)
    ) {
      activeBreakGuards.push(t('nodes.loop.guard.tokens'));
    }
    if (endCondition.count > 0) {
      activeBreakGuards.push(loopEndConditionText(endCondition));
    }
    if (policy.break_on_quota_warning) {
      activeBreakGuards.push(t('nodes.loop.guard.quota'));
    }
  }

  const quotaUi =
    runtime !== undefined
      ? extractQuotaUiProps(runtime.quotaStatus)
      : undefined;

  const borderClass = selected
    ? 'border-primary'
    : runtime?.status === 'Failed' || quotaUi?.kind === 'Exhausted'
      ? 'border-status-error/65'
      : runtime?.status === 'RolledBack' || quotaUi?.kind === 'Warning'
        ? 'border-status-warning/60'
        : runtime?.status === 'Running'
          ? 'border-status-running'
          : runtime?.status === 'Succeeded'
            ? 'border-status-success/55'
            : 'border-border hover:border-border-strong';

  const isLoopSucceeded = runtime?.status === 'Succeeded';

  const trimmedError =
    runtime !== undefined && runtime.error !== null ? runtime.error.trim() : '';

  const maxIterations =
    policy !== null ? Math.max(1, policy.max_iterations) : undefined;
  const currentIteration =
    runtime !== undefined ? Math.max(0, runtime.iteration) : 0;
  // The edge back of a loop of flow steps is lit while it is taken: a later pass runs on the
  // work that came back. A loop of agents keeps the calm "round X / Y" alone (DESIGN.md §5.2).
  const feedbackActive = flowMemberCount > 0 && runtime?.status === 'Running' && currentIteration > 1;
  const progressPercent =
    maxIterations !== undefined
      ? Math.min(
          100,
          Math.max(0, Math.round((currentIteration / maxIterations) * 100)),
        )
      : 0;

  const predicateCount = endCondition !== null ? endCondition.count : 0;
  const firstPredicate = policy !== null ? policy.until_data[0] : undefined;
  const timeoutText =
    policy !== null &&
    policy.max_duration_ms !== null &&
    policy.max_duration_ms !== undefined
      ? formatDurationMs(policy.max_duration_ms)
      : t('nodes.loop.noTimeout');
  const tokenBudgetText =
    policy !== null ? formatTokenBudgetSummary(policy) : t('nodes.loop.unlimitedTokens');

  const containerMinStyle =
    minWidth !== undefined || minHeight !== undefined
      ? {
          ...(minWidth !== undefined ? { minWidth } : {}),
          ...(minHeight !== undefined ? { minHeight } : {}),
        }
      : undefined;

  return (
    <div
      {...part('loop-frame', { state: { selected } })}
      data-node-id={node.id}
      data-selected={selected ? 'true' : 'false'}
      data-feedback-active={feedbackActive ? 'true' : undefined}
      data-testid={`node-card-${node.id}`}
      style={containerMinStyle}
      className={joinClassNames(
        'prometheon-node-card group/loop relative flex h-full w-full flex-col rounded-xl border border-dashed bg-card/55 text-card-foreground transition-[border-color,box-shadow,background-color]',
        borderClass,
      )}
    >
      <NodeResizer
        isVisible={selected}
        {...(minWidth !== undefined ? { minWidth } : {})}
        {...(minHeight !== undefined ? { minHeight } : {})}
        color="var(--border-strong)"
        handleClassName="!h-2 !w-2 !rounded-sm !border-border-strong !bg-card"
        lineClassName="!border-border-strong/60"
      />

      {/* Compact Single-Row 40px Header */}
      <header
        {...part('node-header', {
          variant: 'standard',
          kind: 'loop',
          status: partStatus,
        })}
        className="flex h-[40px] shrink-0 items-center justify-between gap-2 overflow-hidden rounded-t-xl border-b border-border px-3"
      >
        <div className="flex min-w-0 items-center gap-1.5 overflow-hidden">
          <Icon name="arrow-left-right"
            className="h-3.5 w-3.5 shrink-0 text-muted-foreground"
            aria-hidden="true"
          />
          <span className="truncate text-xs font-semibold leading-4 tracking-tight text-card-foreground">
            {node.label}
          </span>
          {isLoopSucceeded ? (
            <span
              aria-hidden="true"
              className="shrink-0 text-xs font-semibold text-status-success"
            >
              ✓
            </span>
          ) : null}
          {flowMemberCount > 0 ? (
            <span
              data-testid={`loop-flow-count-${node.id}`}
              className="shrink-0 text-3xs leading-4 tabular-nums text-muted-foreground"
            >
              {t(flowMemberCount === 1 ? 'nodes.loop.flows.one' : 'nodes.loop.flows.other', { count: flowMemberCount })}
            </span>
          ) : null}
        </div>

        <div className="flex shrink-0 items-center gap-2">
          {activeBreakGuards.length > 0 ? (
            <span
              data-testid={`loop-guards-summary-${node.id}`}
              className="truncate font-mono text-3xs leading-4 tabular-nums text-muted-foreground"
            >
              {activeBreakGuards.join(' · ')}
            </span>
          ) : null}

          {runtime !== undefined ? (
            <div className="flex shrink-0 items-center gap-1.5">
              {maxIterations !== undefined ? (
                <div className="inline-flex items-center gap-1.5 rounded-sm border border-border bg-muted px-1.5 py-0.5">
                  <span
                    data-testid={`node-iteration-${node.id}`}
                    className="font-mono text-3xs font-medium leading-4 whitespace-nowrap tabular-nums text-foreground"
                  >
                    {`${passWord} ${String(currentIteration)} / ${String(maxIterations)}`}
                  </span>
                  <Segments
                    total={maxIterations}
                    completed={
                      runtime.status === 'Running' && currentIteration > 0
                        ? Math.min(currentIteration - 1, maxIterations)
                        : Math.min(currentIteration, maxIterations)
                    }
                    currentIndex={
                      runtime.status === 'Running' && currentIteration > 0 && currentIteration <= maxIterations
                        ? currentIteration - 1
                        : undefined
                    }
                    valueNow={Math.min(currentIteration, maxIterations)}
                    valueMax={maxIterations}
                    progressPercent={progressPercent}
                    ariaLabel={t('nodes.loop.progress')}
                    testId={`loop-iteration-progress-${node.id}`}
                    className="h-1 w-10"
                    trackClassName="bg-secondary"
                    fillClassName={joinClassNames(
                      'transition-[width] duration-300',
                      getLoopProgressFillClass(runtime.status, quotaUi?.kind),
                    )}
                  />
                </div>
              ) : (
                <span
                  data-testid={`node-iteration-${node.id}`}
                  className="rounded-sm border border-border bg-muted px-1.5 py-0.5 font-mono text-3xs leading-4 tabular-nums text-foreground"
                >
                  {`${passWord} ${String(currentIteration)}`}
                </span>
              )}

              <NodeStatusBadge
                status={runtime.status}
                testId={`node-status-${node.id}`}
              />
              <TokenChip
                inputTokens={runtime.tokenUsage.input_tokens}
                outputTokens={runtime.tokenUsage.output_tokens}
                compact
                testId={`node-tokens-${node.id}`}
              />
              {quotaUi !== undefined && quotaUi.kind !== 'Healthy' ? (
                <QuotaStatusBadge
                  kind={quotaUi.kind}
                  testId={`node-quota-${node.id}`}
                  {...(quotaUi.detail !== undefined
                    ? { detail: quotaUi.detail }
                    : {})}
                />
              ) : null}
            </div>
          ) : null}

          {onAddStepInsideLoop !== undefined ? (
            <button
              type="button"
              data-testid={`loop-add-step-${node.id}`}
              onMouseDown={(event) => {
                event.stopPropagation();
              }}
              onClick={(event) => {
                event.stopPropagation();
                onAddStepInsideLoop(node.id);
              }}
              className="nodrag nopan inline-flex shrink-0 cursor-pointer items-center gap-1 rounded-sm border border-border bg-secondary px-2 py-0.5 text-3xs font-medium leading-4 text-secondary-foreground transition-colors hover:border-border-strong hover:bg-accent hover:text-accent-foreground"
            >
              <Icon name="plus" className="h-2.5 w-2.5 shrink-0" aria-hidden="true" />
              <span>{t('nodes.loop.agent')}</span>
            </button>
          ) : null}

          <span
            {...part('status-glyph', { variant: 'dot', status: partStatus })}
            aria-hidden="true"
            data-testid={`node-status-dot-${node.id}`}
            className={joinClassNames(
              'size-2 shrink-0 rounded-full',
              getLoopStatusDotClass(runtime?.status, quotaUi?.kind),
            )}
          />
        </div>

        {/* Accessible screen-reader metadata preserving full policy & contract selectors */}
        <div className="sr-only">
          <span data-testid={`loop-step-count-${node.id}`}>
            {formatPackagedStepLabel(stepCount)}
          </span>
          {loopMemberCount > 0 ? (
            <span data-testid={`loop-member-count-${node.id}`}>
              {t(loopMemberCount === 1 ? 'nodes.loop.agents.one' : 'nodes.loop.agents.other', { count: loopMemberCount })}
            </span>
          ) : null}
          {runtime === undefined && maxIterations !== undefined ? (
            <>
              <span data-testid={`node-iteration-${node.id}`}>
                {`${passWord} ${String(currentIteration)} / ${String(maxIterations)}`}
              </span>
              <div
                role="progressbar"
                aria-label={t('nodes.loop.progress')}
                aria-valuemin={0}
                aria-valuemax={maxIterations}
                aria-valuenow={Math.min(currentIteration, maxIterations)}
                data-testid={`loop-iteration-progress-${node.id}`}
              />
            </>
          ) : null}
          {runtime !== undefined && runtime.breakReason !== null ? (
            <Badge
              tone={getBreakReasonTone(runtime.breakReason)}
              testId={`node-break-reason-${node.id}`}
            >
              {formatBreakReason(runtime.breakReason)}
            </Badge>
          ) : null}
          {policy !== null ? (
            <>
              <span data-testid={`loop-max-iters-${node.id}`}>
                {t(policy.max_iterations === 1 ? 'nodes.loop.maxRounds.one' : 'nodes.loop.maxRounds.other', { count: policy.max_iterations })}
              </span>
              <span data-testid={`loop-timeout-${node.id}`}>{timeoutText}</span>
              <span data-testid={`loop-token-budget-${node.id}`}>
                {tokenBudgetText}
              </span>
              <span data-testid={`loop-predicate-count-${node.id}`}>
                {t(predicateCount === 1 ? 'nodes.loop.predicates.one' : 'nodes.loop.predicates.other', { count: predicateCount })}
              </span>
              <span data-testid={`loop-quota-warn-policy-${node.id}`}>
                {policy.break_on_quota_warning
                  ? t('nodes.loop.quotaBreak')
                  : t('nodes.loop.quotaContinue')}
              </span>
              {firstPredicate !== undefined ? (
                <span data-testid={`loop-predicate-preview-${node.id}`}>
                  {formatPredicateSummary(firstPredicate)}
                </span>
              ) : endCondition !== null && endCondition.hasExitWhen ? (
                <span data-testid={`loop-predicate-preview-${node.id}`}>
                  {loopEndConditionText(endCondition)}
                </span>
              ) : null}
            </>
          ) : (
            <span>Mismatched node kind for LoopController plugin.</span>
          )}
        </div>
      </header>

      {/* Inner Execution Well & Accessible 14px Port Handle Rails */}
      <div className="relative flex min-h-0 flex-1">
        <div
          data-testid={`loop-package-grid-${node.id}`}
          className="relative flex-1 overflow-hidden rounded-b-xl bg-card/40"
        >
          {stepCount === 0 ? (
            <div
              data-testid={`loop-empty-grid-hint-${node.id}`}
              className="pointer-events-none absolute inset-0 flex items-center justify-center px-16 py-10"
            >
              <div className="max-w-sm rounded-xl border border-dashed border-border bg-card/90 px-4 py-3 text-center text-xs leading-relaxed text-muted-foreground">
                {t('nodes.loop.emptyHint')}
              </div>
            </div>
          ) : null}

          {trimmedError.length > 0 ? (
            <p
              data-testid={`node-error-${node.id}`}
              title={trimmedError}
              className="pointer-events-none absolute bottom-1.5 left-3 z-10 max-w-[320px] truncate rounded-sm border border-status-error/40 bg-status-error/12 px-2 py-0.5 font-mono text-3xs leading-4 text-status-error"
            >
              {trimmedError}
            </p>
          ) : null}
        </div>

        {/* Outer Left Input Handles */}
        {positionedInputs.map(({ port: portSpec, topPercent }) => {
          const portTitle = `${portSpec.label} (${portSpec.data_type})`;
          const isFeedback =
            portSpec.is_loop_feedback || portSpec.id === CANONICAL_PORTS.LOOP_FEEDBACK;
          const isLit = isFeedback && feedbackActive;
          return (
            <div
              key={portSpec.id}
              data-testid={`port-row-in-${portSpec.id}`}
              data-port-rail="outer-left"
              data-feedback-active={isLit ? 'true' : undefined}
              style={{ top: `${String(topPercent)}%` }}
              className={joinClassNames(
                'pointer-events-none absolute left-0 z-20 flex h-3.5 w-3.5 -translate-y-1/2 items-center',
                isLit && 'rounded-full ring-2 ring-status-running/45',
              )}
            >
              <Handle
                {...part('port', { variant: portShape, kind: 'input' })}
                type="target"
                position={Position.Left}
                id={portSpec.id}
                title={portTitle}
                data-port-type={portSpec.data_type}
                data-port-direction="Input"
                data-port-node-id={node.id}
                data-port-id={portSpec.id}
                {...(isFeedback ? { 'data-port-feedback': 'true' } : {})}
                className="prometheon-port-handle !pointer-events-auto"
              />
              <span
                className="sr-only"
                data-port-type={portSpec.data_type}
                data-direction="Input"
                data-loop-feedback={portSpec.is_loop_feedback ? 'true' : 'false'}
              >
                {portTitle}
              </span>
            </div>
          );
        })}

        {/* Inner Left Dispatch Output Handle (continue -> leftmost packaged step) */}
        {innerLeftOutputs.map(({ port: portSpec, topPercent }) => {
          const portTitle = `${portSpec.label} (${portSpec.data_type})`;
          return (
            <div
              key={portSpec.id}
              data-testid={`port-row-out-${portSpec.id}`}
              data-port-rail="inner-left"
              style={{ top: `${String(topPercent)}%` }}
              className="pointer-events-none absolute left-2 z-20 flex h-3.5 w-3.5 -translate-y-1/2 items-center"
            >
              <Handle
                {...part('port', { variant: portShape, kind: 'output' })}
                type="source"
                position={Position.Right}
                id={portSpec.id}
                title={portTitle}
                data-port-type={portSpec.data_type}
                data-port-direction="Output"
                data-port-node-id={node.id}
                data-port-id={portSpec.id}
                className="prometheon-port-handle !pointer-events-auto"
              />
              <span
                className="sr-only"
                data-port-type={portSpec.data_type}
                data-direction="Output"
                data-loop-feedback={portSpec.is_loop_feedback ? 'true' : 'false'}
              >
                {portTitle}
              </span>
            </div>
          );
        })}

        {/* Outer Right Output Handles */}
        {outerRightOutputs.map(({ port: portSpec, topPercent }) => {
          const portTitle = `${portSpec.label} (${portSpec.data_type})`;
          const isExit = portSpec.id === CANONICAL_PORTS.LOOP_EXIT;
          return (
            <div
              key={portSpec.id}
              data-testid={`port-row-out-${portSpec.id}`}
              data-port-rail="outer-right"
              style={{ top: `${String(topPercent)}%` }}
              className="pointer-events-none absolute right-0 z-20 flex h-3.5 w-3.5 -translate-y-1/2 items-center justify-end"
            >
              <Handle
                {...part('port', { variant: portShape, kind: 'output' })}
                type="source"
                position={Position.Right}
                id={portSpec.id}
                title={portTitle}
                data-port-type={portSpec.data_type}
                data-port-direction="Output"
                data-port-node-id={node.id}
                data-port-id={portSpec.id}
                {...(isExit ? { 'data-port-exit': 'true' } : {})}
                className="prometheon-port-handle !pointer-events-auto"
              />
              <span
                className="sr-only"
                data-port-type={portSpec.data_type}
                data-direction="Output"
                data-loop-feedback={portSpec.is_loop_feedback ? 'true' : 'false'}
              >
                {portTitle}
              </span>
            </div>
          );
        })}
      </div>
    </div>
  );
}
