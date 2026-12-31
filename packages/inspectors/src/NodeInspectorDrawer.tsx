import { useContext, useId, useRef, useState } from 'react';
import type { KeyboardEvent, ReactElement } from 'react';
import {
  PlanWindowsContext,
  describeNodeAgent,
  flowNodeHarnessId,
  getNodeKindTag,
  windowShare,
  windowTone,
} from '@prometheon/contracts';
import type {
  AgentPerformanceCardPayload,
  AgentProfile,
  AssetCatalogId,
  AssetCatalogRecord,
  BreakReason,
  ComposedPromptBundle,
  ComposedSystemPrompt,
  DataPredicate,
  FlowNode,
  FlowNodeTurnTask,
  InspectorPanelProps,
  InvocationRecord,
  NodeExecutionSnapshot,
  NodeKindTag,
  NodeRuntimeState,
  OutputKind,
  QuotaStatus,
  StuckDetails,
} from '@prometheon/contracts';
import {
  AgentPerformanceCardPreview,
  Badge,
  Button,
  DrawerShell,
  ErrorBanner,
  FIELD_CLASS,
  NodeStatusBadge,
  Panel,
  PortPill,
  QuotaStatusBadge,
  TokenChip,
  cn,
  formatDateTime,
  formatNumber,
  getLocale,
  part,
  translate,
  useI18n,
  useInvocationRecord,
} from '@prometheon/ui';
import type { Locale, UiQuotaKind, UseI18nResult } from '@prometheon/ui';
import {
  AssetAndDiffPanel,
  buildAssetUrl,
  extractAssetHandles,
  extractWorkspaceSnapshots,
} from './AssetAndDiffPanel';
import { XtermLogViewer } from './XtermLogViewer';
import { UnknownEventsNotice } from './UnknownEventsNotice';
import { CustomMetricsSection } from './CustomMetricsSection';
import type { PluginTraceEntry } from './CustomMetricsSection';
import { countAgentTurnsInGraph } from './agentTurns';
import { PromptPartsBreakdown, PromptSourcesPanel, isComposedPromptPart, usePromptParts } from './PromptSourcesPanel';
import { ToolCallsPanel } from './ToolCallsPanel';
import { NodeAssetThumbnails } from './NodeAssetThumbnails';
import { RunFailureSummary } from './outputs/RunFailureSummary';

export interface NodeInspectorDrawerProps extends InspectorPanelProps {
  readonly invocation?: InvocationRecord | null | undefined;
  readonly pluginTraceEntries?: readonly PluginTraceEntry[] | undefined;
  readonly agentCard?: AgentPerformanceCardPayload | null | undefined;
  readonly agentCardPayload?: AgentPerformanceCardPayload | null | undefined;
  readonly nodeSnapshot?: NodeExecutionSnapshot | null | undefined;
  /** Both prompts of the latest invocation; without it the run's composed system prompt is shown. */
  readonly promptBundle?: ComposedPromptBundle | null | undefined;
  /** Optional catalog records for passive-image thumbnails with descriptions. */
  readonly catalogAssets?: readonly AssetCatalogRecord[] | undefined;
  /** Optional session asset content URL resolver for `catalogAssets`. */
  readonly assetContentUrl?: ((assetId: AssetCatalogId) => string) | undefined;
  /** Opens the full InvocationInspectorDrawer for an invocation id when supplied by the host. */
  readonly onInspectInvocation?: ((invocationId: string) => void) | undefined;
  /** Where a node inside other flows sits, from the top session down to the node itself. */
  readonly treePath?: readonly string[] | undefined;
}

type InspectorTab = 'logs' | 'assets' | 'details';

const INSPECTOR_TAB_ORDER: readonly InspectorTab[] = [
  'logs',
  'assets',
  'details',
];

const TURN_TASK_OUTPUT_KINDS: readonly OutputKind[] = [
  'Text',
  'Code',
  'Asset',
  'Cards',
  'Verdict',
  'Data',
  'Any',
];

interface QuotaPresentation {
  readonly kind: UiQuotaKind;
  readonly detail: string | undefined;
}

/** One invocation's own record: its time and tokens, "not reported" when an incomplete record counted none. */
export function invocationFacts(inv: InvocationRecord, locale: Locale = getLocale()): string {
  const reported = inv.reported_tokens;
  // A count is "not reported" when the run counted none and its usage record left it out; a
  // record kept before usage records were says so only as a whole, when it is incomplete.
  const old = reported === undefined && inv.incomplete_metrics && inv.input_tokens + inv.output_tokens === 0;
  const missing = (counted: number, value: number | null | undefined): boolean =>
    old || (counted === 0 && reported != null && value == null);
  const inputMissing = missing(inv.input_tokens, reported?.input_tokens);
  const outputMissing = missing(inv.output_tokens, reported?.output_tokens);
  const tokenPart = (counted: number, gone: boolean, side: 'in' | 'out'): string => {
    const name = translate(locale, `inspector.facts.${side}`);
    return gone ? translate(locale, 'inspector.facts.notReported', { name }) : `${formatNumber(counted, locale)} ${name}`;
  };
  const tokens = inputMissing && outputMissing
    ? translate(locale, 'inspector.facts.tokensNotReported')
    : `${tokenPart(inv.input_tokens, inputMissing, 'in')} · ${tokenPart(inv.output_tokens, outputMissing, 'out')}`;
  const seconds = formatNumber(inv.duration_ms / 1000, locale, { minimumFractionDigits: 1, maximumFractionDigits: 1 });
  return translate(locale, 'inspector.facts.thisRun', { seconds, tokens });
}

function formatNodeKindDisplayLabel(tag: NodeKindTag, locale: Locale): string {
  return translate(locale, `inspector.kind.${tag}`);
}

function presentQuotaStatus(quota: QuotaStatus, locale: Locale): QuotaPresentation {
  if (quota === 'Healthy') {
    return { kind: 'Healthy', detail: undefined };
  }
  if ('Warning' in quota) {
    return { kind: 'Warning', detail: quota.Warning.message };
  }
  if ('Exhausted' in quota) {
    const resetMs = quota.Exhausted.reset_unix_ms;
    if (resetMs !== undefined && resetMs !== null) {
      return {
        kind: 'Exhausted',
        detail: translate(locale, 'inspector.quotaResets', { provider: quota.Exhausted.provider, when: formatDateTime(resetMs, locale) }),
      };
    }
    return { kind: 'Exhausted', detail: quota.Exhausted.provider };
  }
  return quota satisfies never;
}

export function formatBreakReason(reason: BreakReason, locale: Locale = getLocale()): string {
  if (typeof reason === 'string') {
    switch (reason) {
      case 'MaxIterationsReached':
      case 'TimeoutReached':
      case 'LoopTokenBudgetReached':
      case 'RunTokenBudgetReached':
        return translate(locale, `inspector.break.${reason}`);
      default:
        return reason satisfies never;
    }
  }
  if ('DataConditionMet' in reason) {
    return translate(locale, 'inspector.break.data', { index: reason.DataConditionMet.predicate_index });
  }
  if ('QuotaTriggered' in reason) {
    const quota = presentQuotaStatus(reason.QuotaTriggered.status, locale);
    if (quota.detail !== undefined && quota.detail.length > 0) {
      return translate(locale, 'inspector.break.quotaDetail', { kind: quota.kind, detail: quota.detail });
    }
    return translate(locale, 'inspector.break.quota', { kind: quota.kind });
  }
  return reason satisfies never;
}

function formatDataPredicate(predicate: DataPredicate): string {
  if ('Equals' in predicate) {
    return `${predicate.Equals.port} === ${JSON.stringify(predicate.Equals.expected)}`;
  }
  if ('JsonPointerTruthy' in predicate) {
    return `${predicate.JsonPointerTruthy.port}:${predicate.JsonPointerTruthy.pointer} is truthy`;
  }
  if ('NumberAtLeast' in predicate) {
    return `${predicate.NumberAtLeast.port}:${predicate.NumberAtLeast.pointer} >= ${String(predicate.NumberAtLeast.min)}`;
  }
  return predicate satisfies never;
}

function renderOutputGlobsRow(outputGlobs: readonly string[], t: UseI18nResult['t']): ReactElement {
  return (
    <div>
      <dt className="text-muted-foreground">{t('inspector.outputGlobs')}</dt>
      <dd className="mt-1 flex flex-wrap gap-1.5">
        {outputGlobs.length > 0 ? (
          outputGlobs.map((glob, index) => (
            <Badge
              key={`glob-${String(index)}-${glob}`}
              tone="neutral"
              className="font-mono"
            >
              {glob}
            </Badge>
          ))
        ) : (
          <span className="font-mono text-muted-foreground">{t('inspector.noneParen')}</span>
        )}
      </dd>
    </div>
  );
}

function resolveComposedPrompt(runtime: NodeRuntimeState | undefined, nodeSnapshot: NodeExecutionSnapshot | null | undefined): ComposedSystemPrompt | null {
  if (
    runtime !== undefined && 'composed_prompt' in runtime &&
    typeof runtime.composed_prompt === 'object' && runtime.composed_prompt !== null && !Array.isArray(runtime.composed_prompt) &&
    'parts' in runtime.composed_prompt && Array.isArray(runtime.composed_prompt.parts) &&
    'rendered' in runtime.composed_prompt && typeof runtime.composed_prompt.rendered === 'string' &&
    runtime.composed_prompt.parts.every(isComposedPromptPart)
  ) {
    return { parts: runtime.composed_prompt.parts, rendered: runtime.composed_prompt.rendered };
  }
  return nodeSnapshot?.composed_prompt ?? null;
}

function renderNodeKindMetadata(
  node: FlowNode,
  rosterAgents: readonly AgentProfile[] | undefined,
  t: UseI18nResult['t'],
): ReactElement {
  const { kind } = node;
  if ('Start' in kind) {
    return (
      <p className="text-xs text-muted-foreground">
        {t('inspector.startNote')}
      </p>
    );
  }

  if ('End' in kind) {
    return (
      <p className="text-xs text-muted-foreground">
        {t('inspector.endNote')}
      </p>
    );
  }

  if ('Input' in kind) {
    return (
      <div className="space-y-2">
        <p className="text-xs text-muted-foreground">
          {t('inspector.inputPayload')}
        </p>
        <pre {...part('code')} className="max-h-48 overflow-auto rounded-md bg-muted p-2.5 font-mono text-2xs leading-5 text-foreground">
          {JSON.stringify(kind.Input.value, null, 2)}
        </pre>
      </div>
    );
  }

  if ('Agent' in kind || 'Harness' in kind) {
    const described = describeNodeAgent(node, rosterAgents);
    const outputGlobs =
      'Agent' in kind && kind.Agent !== undefined
        ? kind.Agent.output_globs
        : (kind.Harness?.output_globs ?? []);

    return (
      <dl className="space-y-2 text-xs">
        <div>
          <dt className="text-muted-foreground">{t('inspector.kind.Agent')}</dt>
          <dd
            data-testid="inspector-agent-name"
            className="mt-0.5 font-medium text-card-foreground"
          >
            {described.agentName}
            {described.state === 'unknown' && described.agentId !== null ? (
              <span
                data-testid="inspector-agent-unknown-id"
                className="ml-1.5 font-mono font-normal text-muted-foreground"
              >
                {described.agentId}
              </span>
            ) : null}
          </dd>
        </div>
        {renderOutputGlobsRow(outputGlobs, t)}
      </dl>
    );
  }

  if ('LoopController' in kind) {
    const { policy } = kind.LoopController;
    return (
      <div className="space-y-2.5 text-xs">
        <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1.5">
          <dt className="text-muted-foreground">{t('inspector.maxIterations')}</dt>
          <dd className="font-mono tabular-nums text-card-foreground">
            {String(policy.max_iterations)}
          </dd>
          <dt className="text-muted-foreground">{t('inspector.maxDuration')}</dt>
          <dd className="font-mono tabular-nums text-card-foreground">
            {policy.max_duration_ms !== undefined &&
            policy.max_duration_ms !== null
              ? `${String(policy.max_duration_ms)} ms`
              : t('inspector.unlimited')}
          </dd>
          <dt className="text-muted-foreground">{t('inspector.maxLoopTokens')}</dt>
          <dd className="font-mono tabular-nums text-card-foreground">
            {policy.max_loop_tokens !== undefined &&
            policy.max_loop_tokens !== null
              ? String(policy.max_loop_tokens)
              : t('inspector.unlimited')}
          </dd>
          <dt className="text-muted-foreground">{t('inspector.maxRunTokens')}</dt>
          <dd className="font-mono tabular-nums text-card-foreground">
            {policy.max_run_tokens !== undefined &&
            policy.max_run_tokens !== null
              ? String(policy.max_run_tokens)
              : t('inspector.unlimited')}
          </dd>
          <dt className="text-muted-foreground">{t('inspector.breakOnQuota')}</dt>
          <dd className="font-mono text-card-foreground">
            {t(policy.break_on_quota_warning ? 'inspector.yes' : 'inspector.no')}
          </dd>
        </dl>

        <div className="border-t border-border pt-2">
          <p className="tabular-nums text-muted-foreground">
            {t('inspector.dataPredicates', { n: policy.until_data.length })}
          </p>
          {policy.until_data.length === 0 ? (
            <p className="mt-1 font-mono text-muted-foreground">
              {t('inspector.noneConfigured')}
            </p>
          ) : (
            <ul className="mt-1 space-y-1">
              {policy.until_data.map((predicate, index) => (
                <li
                  {...part('well')}
                  key={`predicate-${String(index)}`}
                  className="rounded-sm bg-muted px-2 py-1 font-mono text-2xs tabular-nums text-foreground"
                >
                  #{String(index)}: {formatDataPredicate(predicate)}
                </li>
              ))}
            </ul>
          )}
        </div>
      </div>
    );
  }

  if ('Router' in kind) {
    const routes = kind.Router.routes ?? [];
    return (
      <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1.5 text-xs">
        <dt className="text-muted-foreground">{t('inspector.routeField')}</dt>
        <dd className="font-mono text-card-foreground">
          {kind.Router.route_field ?? t('inspector.auto')}
        </dd>
        <dt className="text-muted-foreground">{t('inspector.branches')}</dt>
        <dd className="font-mono tabular-nums text-card-foreground">
          {String(routes.length)}
        </dd>
      </dl>
    );
  }

  if ('Code' in kind) {
    return (
      <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1.5 text-xs">
        <dt className="text-muted-foreground">{t('inspector.language')}</dt>
        <dd className="font-mono text-card-foreground">{kind.Code.language}</dd>
        <dt className="text-muted-foreground">{t('inspector.output')}</dt>
        <dd className="font-mono text-card-foreground">{kind.Code.output_kind}</dd>
      </dl>
    );
  }

  if ('SubFlow' in kind) {
    return (
      <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1.5 text-xs">
        <dt className="text-muted-foreground">{t('inspector.kind.SubFlow')}</dt>
        <dd className="font-mono text-card-foreground">{kind.SubFlow.flow_id}</dd>
        <dt className="text-muted-foreground">{t('inspector.output')}</dt>
        <dd className="font-mono text-card-foreground">{kind.SubFlow.output_kind}</dd>
      </dl>
    );
  }

  return kind satisfies never;
}

/** Why the guard stopped the node's latest invocation, and the calls it kept repeating. */
function StuckDetailsNotice(props: { readonly stuck: StuckDetails }): ReactElement {
  const { stuck } = props;
  const calls = stuck.repeated_calls ?? [];
  const { t } = useI18n();
  return (
    <div data-testid="inspector-stuck-details" className="space-y-1.5 rounded-md bg-status-warning/12 px-2.5 py-1.5 text-xs text-foreground">
      <p className="flex flex-wrap items-center gap-2">
        <span className="text-2xs font-medium text-status-warning">{t('inspector.stuck')}</span>
        <span data-testid="inspector-stuck-reason">
          {t(stuck.reason === 'silence' ? 'inspector.stuckSilence' : 'inspector.stuckRepeat')}
        </span>
      </p>
      {calls.length > 0 ? (
        <ul className="space-y-0.5">
          {calls.map((call, index) => (
            <li key={`${call.name}-${String(index)}`} data-testid="inspector-stuck-call" className="flex min-w-0 items-center gap-2">
              <span className="font-mono">{call.name}</span>
              <span className="min-w-0 truncate text-muted-foreground" title={call.summary}>{call.summary}</span>
              <span className="ml-auto tabular-nums text-muted-foreground">{t('inspector.times', { n: call.count })}</span>
            </li>
          ))}
        </ul>
      ) : null}
    </div>
  );
}

const PLAN_FILL = { calm: 'bg-status-success', amber: 'bg-status-warning', red: 'bg-status-error', none: 'bg-muted-foreground/30' } as const;

/** The plan windows of the node's CLI as it printed them, beside the run's other limits; "not
 *  reported" for a share never printed (or no longer true after a reset); nothing for a CLI that
 *  never printed one, or before the windows are read. */
function PlanWindowBars(props: { readonly harnessId: string | null }): ReactElement | null {
  const view = useContext(PlanWindowsContext);
  const { t } = useI18n();
  const own = (view?.windows ?? []).filter((w) => w.harness_id === props.harnessId);
  if (own.length === 0) return null;
  return (
    <ul data-testid="inspector-plan-windows" aria-label={t('inspector.planWindows')} className="space-y-1.5">
      {own.map((w) => {
        const share = windowShare(w);
        const tone = windowTone(w);
        const shown = share === null ? t('plans.text.notReported') : t('plans.used', { percent: Math.round(share) });
        return (
          <li key={w.sample.window_key} className="space-y-1">
            <div className="flex items-baseline justify-between gap-2 text-xs">
              <span className="text-muted-foreground">{t('inspector.planWindow', { label: w.sample.label })}</span>
              <span className="tabular-nums text-foreground">{shown}</span>
            </div>
            <div className="h-1 w-full overflow-hidden rounded-full bg-muted-foreground/15">
              {share === null ? null : <div className={`h-full rounded-full ${PLAN_FILL[tone]}`} style={{ width: `${String(share)}%` }} />}
            </div>
          </li>
        );
      })}
    </ul>
  );
}

export function NodeInspectorDrawer(
  props: NodeInspectorDrawerProps,
): ReactElement {
  const {
    node,
    runtime,
    logs,
    apiBaseUrl,
    onClose,
    onUpdateNode,
    graph,
    rosterAgents,
    invocation: givenInvocation,
    pluginTraceEntries,
    agentCard,
    agentCardPayload,
    nodeSnapshot,
    promptBundle,
    catalogAssets,
    assetContentUrl,
    loadToolCalls,
    invocationId,
    loadInvocation,
    loadPromptParts,
    onInspectInvocation,
    treePath,
  } = props;
  const loadedInvocation = useInvocationRecord(
    givenInvocation != null ? null : invocationId ?? runtime?.invocationId ?? null,
    loadInvocation ?? null,
    runtime?.status,
  );
  const invocation = givenInvocation ?? loadedInvocation;
  // The invocation the node ran; none for a node that never ran, which has no prompt to count.
  const ranInvocationId = invocation?.id ?? invocationId ?? runtime?.invocationId ?? null;
  const promptParts = usePromptParts(loadPromptParts, ranInvocationId, runtime?.status);
  const resolvedAgentCard = agentCard ?? agentCardPayload ?? null;
  const composedPrompt = resolveComposedPrompt(runtime, nodeSnapshot);
  const promptSources: ComposedPromptBundle | null = promptBundle ?? (composedPrompt !== null ? { system_parts: composedPrompt.parts, main_parts: [] } : null);
  const isAgentNode = 'Agent' in node.kind || 'Harness' in node.kind;
  const { t, locale } = useI18n();
  const [activeTab, setActiveTab] = useState<InspectorTab>('logs');
  const instanceId = useId();
  const tabRefs = useRef<Record<InspectorTab, HTMLButtonElement | null>>({
    logs: null,
    assets: null,
    details: null,
  });

  const nodeKindTag = getNodeKindTag(node.kind);
  const nodeKindLabel = formatNodeKindDisplayLabel(nodeKindTag, locale);
  const drawerTitle =
    'Agent' in node.kind || 'Harness' in node.kind
      ? describeNodeAgent(node, rosterAgents).title
      : node.label;
  const snapshots = extractWorkspaceSnapshots(runtime);
  const assets = extractAssetHandles(runtime);
  const artifactCount = snapshots.length + assets.length;

  const getTabId = (tab: InspectorTab): string => `${instanceId}-tab-${tab}`;
  const getPanelId = (tab: InspectorTab): string =>
    `${instanceId}-panel-${tab}`;

  const handleTabKeyDown = (
    event: KeyboardEvent<HTMLButtonElement>,
    currentTab: InspectorTab,
  ): void => {
    const currentIndex = INSPECTOR_TAB_ORDER.indexOf(currentTab);
    if (currentIndex < 0) {
      return;
    }

    let nextIndex: number | null = null;
    if (event.key === 'ArrowRight') {
      nextIndex = (currentIndex + 1) % INSPECTOR_TAB_ORDER.length;
    } else if (event.key === 'ArrowLeft') {
      nextIndex =
        (currentIndex - 1 + INSPECTOR_TAB_ORDER.length) %
        INSPECTOR_TAB_ORDER.length;
    } else if (event.key === 'Home') {
      nextIndex = 0;
    } else if (event.key === 'End') {
      nextIndex = INSPECTOR_TAB_ORDER.length - 1;
    }

    if (nextIndex === null) {
      return;
    }

    const nextTab = INSPECTOR_TAB_ORDER[nextIndex];
    if (nextTab === undefined) {
      return;
    }

    event.preventDefault();
    setActiveTab(nextTab);
    tabRefs.current[nextTab]?.focus();
  };

  const sameAgentTurnCount = countAgentTurnsInGraph(node, graph, rosterAgents);
  const inspectableInvocationId = invocation?.id ?? invocationId ?? runtime?.invocationId ?? null;
  const headerActions: ReactElement = (
    <>
      {onInspectInvocation !== undefined && inspectableInvocationId !== null ? (
        <Button variant="secondary" size="xs" onClick={(): void => { onInspectInvocation(inspectableInvocationId); }} testId="node-inspector-open-invocation">
          {t('inspector.inspectInvocation')}
        </Button>
      ) : null}
      {sameAgentTurnCount >= 2 ? (
        <span
          data-testid="same-agent-multi-turn-badge"
          className="inline-flex h-5 items-center rounded-sm bg-status-warning/14 px-1.5 text-2xs font-medium tabular-nums text-status-warning"
        >
          {t('inspector.sameAgent', { n: sameAgentTurnCount })}
        </span>
      ) : null}
      {runtime !== undefined ? (
        <NodeStatusBadge status={runtime.status} />
      ) : (
        <Badge tone="neutral">{t('inspector.idle')}</Badge>
      )}
    </>
  );

  const renderTelemetryHeader = (): ReactElement => {
    if (runtime === undefined) {
      return (
        <Panel title={t('inspector.telemetry')} testId="inspector-telemetry-panel">
          <div className="flex flex-wrap items-center gap-2">
            <Badge tone="neutral" testId="inspector-node-status">
              {t('inspector.idle')}
            </Badge>
            <span className="text-xs text-muted-foreground">
              {t('inspector.idleHint')}
            </span>
          </div>
          {isAgentNode ? <div className="pt-2.5"><PlanWindowBars harnessId={flowNodeHarnessId(node, rosterAgents ?? [])} /></div> : null}
        </Panel>
      );
    }

    const quotaPresentation = presentQuotaStatus(runtime.quotaStatus, locale);

    return (
      <Panel title={t('inspector.telemetry')} testId="inspector-telemetry-panel">
        <div className="space-y-2.5">
          <div className="flex flex-wrap items-center gap-2">
            <NodeStatusBadge
              status={runtime.status}
              testId="inspector-node-status"
            />
            <QuotaStatusBadge
              kind={quotaPresentation.kind}
              {...(quotaPresentation.detail !== undefined
                ? { detail: quotaPresentation.detail }
                : {})}
              testId="inspector-quota-status"
            />
            <Badge
              tone="info"
              className="tabular-nums"
              testId="inspector-iteration"
            >
              {t('inspector.iteration', { n: runtime.iteration })}
            </Badge>
            <TokenChip
              inputTokens={runtime.tokenUsage.input_tokens}
              outputTokens={runtime.tokenUsage.output_tokens}
              testId="inspector-token-chip"
            />
          </div>
          {invocation != null ? (
            <p data-testid="inspector-invocation-facts" className="text-xs tabular-nums text-muted-foreground">
              {invocationFacts(invocation, locale)}
            </p>
          ) : null}

          {isAgentNode ? <PlanWindowBars harnessId={flowNodeHarnessId(node, rosterAgents ?? [])} /> : null}

          {runtime.status === 'Running' && runtime.guardWarning != null ? (
            <p data-testid="inspector-guard-warning" className="text-xs tabular-nums text-status-warning">
              {runtime.guardWarning.reason === 'silence'
                ? t('inspector.guardQuiet', { count: runtime.guardWarning.count, limit: runtime.guardWarning.limit })
                : t('inspector.guardRepeat', { count: runtime.guardWarning.count, limit: runtime.guardWarning.limit })}
            </p>
          ) : null}

          {runtime.breakReason !== null ? (
            <div
              data-testid="inspector-break-reason"
              className="flex flex-wrap items-center gap-2 rounded-md bg-status-warning/12 px-2.5 py-1.5 text-xs text-foreground"
            >
              <span className="text-2xs font-medium text-status-warning">
                {t('inspector.breakReason')}
              </span>
              <span className="font-mono tabular-nums">
                {formatBreakReason(runtime.breakReason, locale)}
              </span>
            </div>
          ) : null}
        </div>
      </Panel>
    );
  };

  const renderTabContent = (): ReactElement => {
    switch (activeTab) {
      case 'logs':
        return (
          <div
            id={getPanelId('logs')}
            role="tabpanel"
            aria-labelledby={getTabId('logs')}
            className="space-y-3"
          >
            {renderTelemetryHeader()}
            {(invocation?.sub_agent_count ?? 0) > 0 ? (
              <div data-testid="inspector-sub-agents" className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
                <span className="tabular-nums">{t('inspector.subAgents', { n: invocation?.sub_agent_count ?? 0 })}</span>
                {onInspectInvocation !== undefined && inspectableInvocationId !== null ? (
                  <Button variant="secondary" size="xs" testId="inspector-sub-agents-open" onClick={(): void => { onInspectInvocation(inspectableInvocationId); }}>{t('inspector.seeThem')}</Button>
                ) : null}
              </div>
            ) : null}
            {runtime !== undefined ? (
              <RunFailureSummary
                status={runtime.status}
                error={runtime.error ?? invocation?.error_message ?? null}
                errorClass={invocation?.error_class}
                breakReason={runtime.breakReason}
                quotaStatus={runtime.quotaStatus}
                stuckReason={invocation?.stuck?.reason}
              />
            ) : null}
            {runtime !== undefined &&
            runtime.error !== null &&
            runtime.error.length > 0 ? (
              <ErrorBanner
                title={t('inspector.executionError')}
                messages={[runtime.error]}
                testId="inspector-error-banner"
              />
            ) : null}
            {invocation?.stuck != null ? <StuckDetailsNotice stuck={invocation.stuck} /> : null}
            {invocation?.moved != null ? (
              <p data-testid="inspector-invocation-move" className="text-xs text-muted-foreground">
                {t('inspector.moved', { from: invocation.moved.meant_model || invocation.moved.meant_harness_id, to: invocation.moved.model || invocation.moved.harness_id })}
              </p>
            ) : null}
            <UnknownEventsNotice logs={logs} />
            <XtermLogViewer
              nodeId={node.id}
              logs={logs}
              testId="inspector-xterm-logs"
            />
          </div>
        );

      case 'assets':
        return (
          <div
            id={getPanelId('assets')}
            role="tabpanel"
            aria-labelledby={getTabId('assets')}
          >
            <AssetAndDiffPanel runtime={runtime} apiBaseUrl={apiBaseUrl} />
          </div>
        );

      case 'details': {
        const outputsJson =
          runtime !== undefined && Object.keys(runtime.outputs).length > 0
            ? JSON.stringify(runtime.outputs, null, 2)
            : null;
        return (
          <div
            id={getPanelId('details')}
            role="tabpanel"
            aria-labelledby={getTabId('details')}
            className="space-y-3"
          >
            <Panel title={t('inspector.nodeMetadata')} testId="inspector-node-metadata">
              <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1.5 text-xs">
                <dt className="text-muted-foreground">{t('inspector.nodeId')}</dt>
                <dd className="truncate font-mono text-card-foreground">
                  {node.id}
                </dd>
                <dt className="text-muted-foreground">{t('inspector.label')}</dt>
                <dd className="truncate text-card-foreground">{node.label}</dd>
                <dt className="text-muted-foreground">{t('inspector.kindLabel')}</dt>
                <dd>
                  <Badge tone="accent">{nodeKindLabel}</Badge>
                </dd>
                <dt className="text-muted-foreground">{t('inspector.position')}</dt>
                <dd className="font-mono tabular-nums text-muted-foreground">
                  {`(${String(Math.round(node.position.x))}, ${String(Math.round(node.position.y))})`}
                </dd>
              </dl>
            </Panel>

            <CustomMetricsSection
              invocation={invocation}
              partialTotals={
                runtime !== undefined &&
                (runtime.tokenUsage.input_tokens > 0 ||
                  runtime.tokenUsage.output_tokens > 0)
                  ? {
                      inputTokens: runtime.tokenUsage.input_tokens,
                      outputTokens: runtime.tokenUsage.output_tokens,
                    }
                  : undefined
              }
              pluginTraceEntries={pluginTraceEntries}
              onViewStderrLogs={(): void => {
                setActiveTab('logs');
              }}
            />

            <Panel
              title={t('inspector.kindConfig', { kind: nodeKindLabel })}
              testId="inspector-kind-metadata"
            >
              {renderNodeKindMetadata(node, rosterAgents, t)}
            </Panel>

            {isAgentNode ? (
              <ToolCallsPanel
                invocationId={invocation?.id ?? runtime?.invocationId ?? null}
                loadToolCalls={loadToolCalls ?? null}
                blobUrl={(hash): string => buildAssetUrl(apiBaseUrl, hash)}
              />
            ) : null}

            {promptSources !== null ? <PromptSourcesPanel bundle={promptSources} mainRecorded={promptBundle != null} /> : null}
            {isAgentNode && loadPromptParts != null && ranInvocationId !== null ? <PromptPartsBreakdown response={promptParts} /> : null}

            {isAgentNode && onUpdateNode !== undefined && (node.ui_meta?.turn_tasks?.length ?? 0) > 0 ? (
              <Panel title={t('inspector.turnTasks')} testId="inspector-turn-tasks-panel">
                <div className="space-y-2.5 text-xs">
                  {(node.ui_meta?.turn_tasks ?? []).map((task) => {
                    const stepTitle = graph?.ui_meta?.turns.find((turn) => turn.id === task.turn_id)?.title ?? task.turn_id;
                    const updateTask = (patch: Partial<FlowNodeTurnTask>): void => {
                      const nextTasks = (node.ui_meta?.turn_tasks ?? []).map((e) => (e.turn_id === task.turn_id ? { ...e, ...patch } : e));
                      onUpdateNode({ ...node, ui_meta: { ...(node.ui_meta ?? {}), turn_tasks: nextTasks } });
                    };
                    return (
                      <div {...part('well')} key={task.turn_id} data-testid={`inspector-turn-task-row-${task.turn_id}`} className="space-y-1.5 rounded-md border border-border bg-muted/40 p-2">
                        <div className="flex items-center justify-between gap-2">
                          <span className="font-medium text-card-foreground">{stepTitle}</span>
                          <select
                            {...part('field', { size: 'xs' })}
                            aria-label={t('inspector.outputTypeFor', { step: stepTitle })}
                            data-testid={`inspector-turn-task-output-${task.turn_id}`}
                            value={task.output_kind ?? ''}
                            onChange={(e): void => { updateTask({ output_kind: TURN_TASK_OUTPUT_KINDS.find((k) => k === e.currentTarget.value) ?? null }); }}
                            className={`${FIELD_CLASS} h-7 w-28 text-2xs`}
                          >
                            <option value="">{t('inspector.default')}</option>
                            {TURN_TASK_OUTPUT_KINDS.map((kind) => (<option key={kind} value={kind}>{kind}</option>))}
                          </select>
                        </div>
                        <textarea
                          {...part('field')}
                          rows={2}
                          aria-label={t('inspector.taskPromptFor', { step: stepTitle })}
                          data-testid={`inspector-turn-task-prompt-${task.turn_id}`}
                          value={task.task_prompt ?? ''}
                          placeholder={t('inspector.overrideTaskFor', { step: stepTitle })}
                          onChange={(e): void => { updateTask({ task_prompt: e.currentTarget.value.length > 0 ? e.currentTarget.value : null }); }}
                          className={`${FIELD_CLASS} h-auto w-full py-1.5 font-mono text-2xs`}
                        />
                      </div>
                    );
                  })}
                </div>
              </Panel>
            ) : null}

            <Panel title={t('inspector.ports')} testId="inspector-ports-panel">
              <div className="space-y-2.5 text-xs">
                <div>
                  <p className="mb-1.5 tabular-nums text-muted-foreground">
                    {t('inspector.inputs', { n: node.inputs.length })}
                  </p>
                  {node.inputs.length === 0 ? (
                    <p className="font-mono text-muted-foreground">{t('inspector.none')}</p>
                  ) : (
                    <div className="flex flex-wrap gap-1.5">
                      {node.inputs.map((port) => (
                        <PortPill
                          key={`in-${port.id}`}
                          label={port.label}
                          dataType={port.data_type}
                          direction="Input"
                          isLoopFeedback={port.is_loop_feedback}
                        />
                      ))}
                    </div>
                  )}
                </div>
                <div className="border-t border-border pt-2">
                  <p className="mb-1.5 tabular-nums text-muted-foreground">
                    {t('inspector.outputs', { n: node.outputs.length })}
                  </p>
                  {node.outputs.length === 0 ? (
                    <p className="font-mono text-muted-foreground">{t('inspector.none')}</p>
                  ) : (
                    <div className="flex flex-wrap gap-1.5">
                      {node.outputs.map((port) => (
                        <PortPill
                          key={`out-${port.id}`}
                          label={port.label}
                          dataType={port.data_type}
                          direction="Output"
                          isLoopFeedback={port.is_loop_feedback}
                        />
                      ))}
                    </div>
                  )}
                </div>
              </div>
            </Panel>

            <Panel title={t('inspector.rawOutputs')} testId="inspector-raw-outputs-panel">
              {outputsJson !== null ? (
                <pre
                  {...part('code')}
                  data-testid="inspector-raw-outputs"
                  className="max-h-64 overflow-auto rounded-md bg-muted p-2.5 font-mono text-2xs leading-5 text-foreground"
                >
                  {outputsJson}
                </pre>
              ) : (
                <p className="text-xs text-muted-foreground">
                  {t('inspector.noOutputs')}
                </p>
              )}
            </Panel>
          </div>
        );
      }

      default:
        return activeTab satisfies never;
    }
  };

  return (
    <DrawerShell
      title={drawerTitle}
      subtitle={`${nodeKindLabel} · ${node.id}`}
      onClose={onClose}
      headerActions={headerActions}
      testId="node-inspector-drawer"
      // The same remembered width as the editor's other node drawers (LazyInspectorHost).
      storageKey="prometheon.node-inspector.drawer-width.v1"
    >
      <div className="space-y-4">
        {treePath !== undefined && treePath.length > 0 ? (
          <nav aria-label={t('inspector.treePath')} data-testid="inspector-tree-path" className="truncate text-2xs text-muted-foreground">
            {treePath.join(' › ')}
          </nav>
        ) : null}
        {isAgentNode && resolvedAgentCard !== null ? (
          <AgentPerformanceCardPreview
            card={resolvedAgentCard}
            compact
            testId="inspector-agent-card-preview"
          />
        ) : null}
        <NodeAssetThumbnails node={node} runtime={runtime} apiBaseUrl={apiBaseUrl} catalogAssets={catalogAssets} assetContentUrl={assetContentUrl} promptText={composedPrompt?.rendered ?? null} onOpenAssets={(): void => { setActiveTab('assets'); }} />
        <div
          {...part('tabs')}
          role="tablist"
          aria-label={t('inspector.sections')}
          className="flex items-center gap-0.5 rounded-md bg-muted p-0.5"
        >
          <button
            {...part('tab')}
            ref={(element): void => {
              tabRefs.current.logs = element;
            }}
            id={getTabId('logs')}
            type="button"
            role="tab"
            tabIndex={activeTab === 'logs' ? 0 : -1}
            aria-selected={activeTab === 'logs'}
            aria-controls={getPanelId('logs')}
            data-testid="inspector-tab-logs"
            onClick={(): void => {
              setActiveTab('logs');
            }}
            onKeyDown={(event): void => {
              handleTabKeyDown(event, 'logs');
            }}
            className={cn(
              'flex-1 rounded-md px-2.5 py-1.5 text-xs transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/45',
              activeTab === 'logs'
                ? 'bg-card font-semibold text-card-foreground shadow-2xs'
                : 'font-medium text-muted-foreground hover:bg-accent/60 hover:text-foreground',
            )}
          >
            {t('inspector.tab.logs')}
          </button>

          <button
            {...part('tab')}
            ref={(element): void => {
              tabRefs.current.assets = element;
            }}
            id={getTabId('assets')}
            type="button"
            role="tab"
            tabIndex={activeTab === 'assets' ? 0 : -1}
            aria-selected={activeTab === 'assets'}
            aria-controls={getPanelId('assets')}
            data-testid="inspector-tab-assets"
            onClick={(): void => {
              setActiveTab('assets');
            }}
            onKeyDown={(event): void => {
              handleTabKeyDown(event, 'assets');
            }}
            className={cn(
              'inline-flex flex-1 items-center justify-center gap-1.5 rounded-md px-2.5 py-1.5 text-xs transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/45',
              activeTab === 'assets'
                ? 'bg-card font-semibold text-card-foreground shadow-2xs'
                : 'font-medium text-muted-foreground hover:bg-accent/60 hover:text-foreground',
            )}
          >
            <span>{t('inspector.tab.assets')}</span>
            <Badge
              tone={artifactCount > 0 ? 'info' : 'neutral'}
              className="tabular-nums"
              testId="inspector-assets-count"
            >
              {String(artifactCount)}
            </Badge>
          </button>

          <button
            {...part('tab')}
            ref={(element): void => {
              tabRefs.current.details = element;
            }}
            id={getTabId('details')}
            type="button"
            role="tab"
            tabIndex={activeTab === 'details' ? 0 : -1}
            aria-selected={activeTab === 'details'}
            aria-controls={getPanelId('details')}
            data-testid="inspector-tab-details"
            onClick={(): void => {
              setActiveTab('details');
            }}
            onKeyDown={(event): void => {
              handleTabKeyDown(event, 'details');
            }}
            className={cn(
              'flex-1 rounded-md px-2.5 py-1.5 text-xs transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/45',
              activeTab === 'details'
                ? 'bg-card font-semibold text-card-foreground shadow-2xs'
                : 'font-medium text-muted-foreground hover:bg-accent/60 hover:text-foreground',
            )}
          >
            {t('inspector.tab.details')}
          </button>
        </div>

        {renderTabContent()}
      </div>
    </DrawerShell>
  );
}

export default NodeInspectorDrawer;
