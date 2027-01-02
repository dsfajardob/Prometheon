import { useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import {
  describeNodeAgent,
  getNodeKindTag,
} from '@prometheon/contracts';
import type {
  AgentProfile,
  FlowEdge,
  FlowNode,
  NodeId,
  NodeKindTag,
  NodeReplacementMessage,
  OutputKind,
} from '@prometheon/contracts';
import { Badge, Button, Icon, Input, Panel, cn, getLocale, part, translate, useI18n } from '@prometheon/ui';
import type { BadgeTone } from '@prometheon/ui';
import { replacementMessageText } from './nodeReplacementText';
import type { ValidationErrorWords } from './nodeReplacementText';

export interface ReplacementLostConfigView {
  readonly field: string;
  readonly summary: string;
  readonly message?: NodeReplacementMessage;
}

export type ReplacementCandidateKindView = 'agent' | 'node-kind';

export interface ReplacementCandidateView {
  readonly candidateId: string;
  readonly candidateKind: ReplacementCandidateKindView;
  readonly label: string;
  readonly subtitle: string;
  readonly outputKind: OutputKind | null;
  readonly compatible: boolean;
  readonly incompatibilityReasons: readonly string[];
  readonly incompatibilityMessages?: readonly NodeReplacementMessage[];
  readonly labelMessage?: NodeReplacementMessage;
  readonly subtitleMessage?: NodeReplacementMessage;
  readonly lostConfigWarnings: readonly ReplacementLostConfigView[];
  readonly preservedUpstreamCount: number;
  readonly preservedDownstreamCount: number;
  readonly replacementNode: FlowNode;
  readonly remappedEdges: readonly FlowEdge[];
}

export interface NodeReplacementEvaluationView {
  readonly targetNodeId: NodeId;
  readonly isReplaceable: boolean;
  readonly nonReplaceableReason: string | null;
  readonly nonReplaceableMessage?: NodeReplacementMessage | null;
  readonly compatible: readonly ReplacementCandidateView[];
  readonly incompatible: readonly ReplacementCandidateView[];
}

export interface NodeReplacementPanelProps {
  readonly node: FlowNode;
  readonly evaluation: NodeReplacementEvaluationView;
  readonly rosterAgents?: readonly AgentProfile[] | undefined;
  readonly currentTurnTitle?: string | null | undefined;
  readonly incidentUpstreamCount?: number | undefined;
  readonly incidentDownstreamCount?: number | undefined;
  readonly onReplaceNode: (
    replacementNode: FlowNode,
    remappedEdges: readonly FlowEdge[],
  ) => void;
  /** Says the graph errors that refuse a candidate, in the person's language. */
  readonly validationText?: ValidationErrorWords | undefined;
}

type CandidateKindFilter = 'all' | ReplacementCandidateKindView;

interface ConfirmationFeedback {
  readonly nodeId: NodeId;
  readonly label: string;
}

function formatNodeKindDisplayLabel(tag: NodeKindTag): string {
  return translate(getLocale(), `inspector.kind.${tag}`);
}

function getOutputKindBadgeTone(kind: OutputKind): BadgeTone {
  switch (kind) {
    case 'Any':
      return 'neutral';
    case 'Text':
    case 'Code':
      return 'info';
    case 'Data':
      return 'accent';
    case 'Verdict':
      return 'success';
    case 'Asset':
    case 'Cards':
      return 'warning';
    default:
      return kind satisfies never;
  }
}

function formatOutputKindLabel(kind: OutputKind): string {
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

function resolveAssignedTurnLabel(
  node: FlowNode,
  currentTurnTitle: string | null | undefined,
): string {
  if (
    currentTurnTitle !== undefined &&
    currentTurnTitle !== null &&
    currentTurnTitle.trim().length > 0
  ) {
    return currentTurnTitle.trim();
  }
  const turnId = node.ui_meta?.turn_id ?? null;
  if (turnId !== null && turnId.trim().length > 0) {
    return turnId;
  }
  return translate(getLocale(), 'nodeReplace.unassigned');
}

const shownLabel = (c: ReplacementCandidateView): string =>
  c.labelMessage !== undefined ? replacementMessageText(c.labelMessage) : c.label;
const shownSubtitle = (c: ReplacementCandidateView): string =>
  c.subtitleMessage !== undefined ? replacementMessageText(c.subtitleMessage) : c.subtitle;
const shownReasons = (c: ReplacementCandidateView, validationText?: ValidationErrorWords): readonly string[] =>
  c.incompatibilityMessages?.length === c.incompatibilityReasons.length
    ? c.incompatibilityMessages.map((m) => replacementMessageText(m, validationText))
    : c.incompatibilityReasons;

function matchesFilter(
  candidate: ReplacementCandidateView,
  normalizedQuery: string,
  kindFilter: CandidateKindFilter,
): boolean {
  if (kindFilter !== 'all' && candidate.candidateKind !== kindFilter) {
    return false;
  }
  if (normalizedQuery.length === 0) {
    return true;
  }
  const outputText = candidate.outputKind ?? '';
  return (
    candidate.label.toLowerCase().includes(normalizedQuery) ||
    candidate.subtitle.toLowerCase().includes(normalizedQuery) ||
    shownLabel(candidate).toLowerCase().includes(normalizedQuery) ||
    shownSubtitle(candidate).toLowerCase().includes(normalizedQuery) ||
    candidate.candidateId.toLowerCase().includes(normalizedQuery) ||
    outputText.toLowerCase().includes(normalizedQuery)
  );
}

function resolveIncidentCounts(params: {
  readonly evaluation: NodeReplacementEvaluationView;
  readonly incidentUpstreamCount: number | undefined;
  readonly incidentDownstreamCount: number | undefined;
}): { readonly upstream: number; readonly downstream: number } {
  const firstCompatible = params.evaluation.compatible[0];
  return {
    upstream:
      params.incidentUpstreamCount ??
      firstCompatible?.preservedUpstreamCount ??
      0,
    downstream:
      params.incidentDownstreamCount ??
      firstCompatible?.preservedDownstreamCount ??
      0,
  };
}

function NodeReplacementPanelBody(
  props: NodeReplacementPanelProps,
): ReactElement {
  const {
    node,
    evaluation,
    rosterAgents,
    currentTurnTitle,
    incidentUpstreamCount,
    incidentDownstreamCount,
    onReplaceNode,
    validationText,
  } = props;

  const { t } = useI18n();
  const [searchQuery, setSearchQuery] = useState<string>('');
  const [kindFilter, setKindFilter] = useState<CandidateKindFilter>('all');
  const [isIncompatibleOpen, setIsIncompatibleOpen] = useState<boolean>(false);
  const [confirmation, setConfirmation] = useState<ConfirmationFeedback | null>(
    null,
  );

  const nodeKindTag = getNodeKindTag(node.kind);
  const nodeKindLabel = formatNodeKindDisplayLabel(nodeKindTag);
  const assignedTurnLabel = resolveAssignedTurnLabel(node, currentTurnTitle);
  const describedAgent =
    'Agent' in node.kind || 'Harness' in node.kind
      ? describeNodeAgent(node, rosterAgents)
      : null;
  const currentOutputKind: OutputKind | null =
    describedAgent !== null && describedAgent.outputKindKnown
      ? describedAgent.outputKind
      : null;
  const incidentCounts = useMemo(
    () =>
      resolveIncidentCounts({
        evaluation,
        incidentUpstreamCount,
        incidentDownstreamCount,
      }),
    [evaluation, incidentUpstreamCount, incidentDownstreamCount],
  );

  const normalizedQuery = searchQuery.trim().toLowerCase();

  const filteredCompatible = useMemo<readonly ReplacementCandidateView[]>(
    () =>
      evaluation.compatible.filter((candidate) =>
        matchesFilter(candidate, normalizedQuery, kindFilter),
      ),
    [evaluation.compatible, normalizedQuery, kindFilter],
  );

  const filteredIncompatible = useMemo<readonly ReplacementCandidateView[]>(
    () =>
      evaluation.incompatible.filter((candidate) =>
        matchesFilter(candidate, normalizedQuery, kindFilter),
      ),
    [evaluation.incompatible, normalizedQuery, kindFilter],
  );

  const renderSummaryHeader = (): ReactElement => (
    <Panel title={t('nodeReplace.selected')} testId="replace-current-summary">
      <div className="space-y-2">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <span className="truncate text-sm font-semibold text-card-foreground">
            {describedAgent !== null ? describedAgent.title : node.label}
          </span>
          <div className="flex flex-wrap items-center gap-1.5">
            <Badge tone="neutral">{nodeKindLabel}</Badge>
            {currentOutputKind !== null ? (
              <Badge tone={getOutputKindBadgeTone(currentOutputKind)}>
                {formatOutputKindLabel(currentOutputKind)}
              </Badge>
            ) : null}
          </div>
        </div>
        <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-muted-foreground">
          <span>
            {t('nodeReplace.turn')}{' '}
            <span className="font-medium text-card-foreground">
              {assignedTurnLabel}
            </span>
          </span>
          <span aria-hidden="true">·</span>
          <span className="font-mono text-2xs tabular-nums text-foreground">
            {t('nodeReplace.counts', { up: incidentCounts.upstream, down: incidentCounts.downstream })}
          </span>
        </div>
      </div>
    </Panel>
  );

  if (!evaluation.isReplaceable) {
    return (
      <div data-testid="node-replacement-panel" className="space-y-4">
        {renderSummaryHeader()}
        <div
          {...part('alert', { tone: 'neutral' })}
          role="status"
          data-testid="replace-non-replaceable-notice"
          className="flex items-start gap-2.5 rounded-xl border border-border bg-card p-3.5 text-xs text-card-foreground"
        >
          <Icon name="info"
            className="mt-0.5 h-4 w-4 shrink-0 text-status-running"
            aria-hidden="true"
          />
          <div className="space-y-1">
            <p className="font-semibold text-card-foreground">
              {t('nodeReplace.unavailable')}
            </p>
            <p className="leading-5 text-muted-foreground">
              {(evaluation.nonReplaceableMessage != null ? replacementMessageText(evaluation.nonReplaceableMessage) : null) ??
                evaluation.nonReplaceableReason ??
                t('nodeReplace.cannot')}
            </p>
          </div>
        </div>
      </div>
    );
  }

  return (
    <div data-testid="node-replacement-panel" className="space-y-4">
      {renderSummaryHeader()}

      {confirmation !== null && confirmation.nodeId === node.id ? (
        <div
          role="status"
          data-testid="replace-confirmation-banner"
          className="flex items-center justify-between gap-2 rounded-lg bg-status-success/12 px-3 py-2 text-xs text-foreground"
        >
          <div className="flex items-center gap-2">
            <Icon name="check-circle-2"
              className="h-4 w-4 shrink-0 text-status-success"
              aria-hidden="true"
            />
            <span>
              {t('nodeReplace.replacedWith')}{' '}
              <strong className="font-semibold text-foreground">
                {confirmation.label}
              </strong>
              .
            </span>
          </div>
          <button
            {...part('button', { variant: 'link', size: 'xs' })}
            type="button"
            onClick={(): void => {
              setConfirmation(null);
            }}
            className="rounded-sm text-2xs font-medium text-status-success underline-offset-2 hover:underline focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
          >
            {t('nodeReplace.dismiss')}
          </button>
        </div>
      ) : null}

      <div className="space-y-2.5">
        <div className="relative">
          <Icon name="search"
            className="pointer-events-none absolute left-2.5 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-muted-foreground"
            aria-hidden="true"
          />
          <Input
            type="search"
            value={searchQuery}
            onChange={(event): void => {
              setSearchQuery(event.target.value);
            }}
            placeholder={t('nodeReplace.searchPlaceholder')}
            ariaLabel={t('nodeReplace.search')}
            testId="replace-candidate-search"
            className="rounded-lg pl-8 pr-3"
          />
        </div>

        <div
          {...part('toggle-group')}
          role="group"
          aria-label={t('nodeReplace.filter')}
          className="flex items-center gap-1 rounded-lg bg-muted p-0.5"
        >
          <button
            {...part('toggle-item')}
            type="button"
            data-testid="replace-filter-all"
            aria-pressed={kindFilter === 'all'}
            onClick={(): void => {
              setKindFilter('all');
            }}
            className={cn(
              'flex-1 rounded-md px-2.5 py-1 text-xs transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50',
              kindFilter === 'all'
                ? 'bg-card font-semibold text-card-foreground shadow-2xs'
                : 'font-medium text-muted-foreground hover:bg-accent/60 hover:text-foreground',
            )}
          >
            {t('nodeReplace.all')}
          </button>
          <button
            {...part('toggle-item')}
            type="button"
            data-testid="replace-filter-agents"
            aria-pressed={kindFilter === 'agent'}
            onClick={(): void => {
              setKindFilter('agent');
            }}
            className={cn(
              'flex-1 rounded-md px-2.5 py-1 text-xs transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50',
              kindFilter === 'agent'
                ? 'bg-card font-semibold text-card-foreground shadow-2xs'
                : 'font-medium text-muted-foreground hover:bg-accent/60 hover:text-foreground',
            )}
          >
            {t('nodeReplace.agents')}
          </button>
          <button
            {...part('toggle-item')}
            type="button"
            data-testid="replace-filter-nodes"
            aria-pressed={kindFilter === 'node-kind'}
            onClick={(): void => {
              setKindFilter('node-kind');
            }}
            className={cn(
              'flex-1 rounded-md px-2.5 py-1 text-xs transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50',
              kindFilter === 'node-kind'
                ? 'bg-card font-semibold text-card-foreground shadow-2xs'
                : 'font-medium text-muted-foreground hover:bg-accent/60 hover:text-foreground',
            )}
          >
            {t('nodeReplace.nodes')}
          </button>
        </div>
      </div>

      <section
        aria-label={t('nodeReplace.compatibleAria')}
        data-testid="replace-compatible-list"
        className="space-y-2.5"
      >
        <div className="flex items-center justify-between gap-2">
          <h3 className="text-xs font-medium text-muted-foreground">
            {t('nodeReplace.compatible')}
          </h3>
          <Badge
            tone={filteredCompatible.length > 0 ? 'success' : 'neutral'}
            className="tabular-nums"
            testId="replace-compatible-count"
          >
            {String(filteredCompatible.length)}
          </Badge>
        </div>

        {filteredCompatible.length === 0 ? (
          <div
            {...part('empty')}
            data-testid="replace-compatible-empty"
            className="rounded-xl border border-border bg-card p-4 text-xs text-muted-foreground"
          >
            {normalizedQuery.length > 0 || kindFilter !== 'all'
              ? t('nodeReplace.noMatch')
              : t('nodeReplace.noneCompatible')}
          </div>
        ) : (
          <ul className="space-y-2.5">
            {filteredCompatible.map((candidate) => (
              <li
                {...part('card')}
                key={candidate.candidateId}
                data-testid={`replace-candidate-${candidate.candidateId}`}
                className="space-y-2.5 rounded-xl border border-border bg-card p-3 text-card-foreground"
              >
                <div className="flex items-start justify-between gap-2.5">
                  <div className="min-w-0 flex-1 space-y-1">
                    <div className="flex flex-wrap items-center gap-1.5">
                      <span className="truncate text-xs font-semibold text-card-foreground">
                        {shownLabel(candidate)}
                      </span>
                      <Badge tone="neutral">
                        {t(candidate.candidateKind === 'agent' ? 'inspector.kind.Agent' : 'nodeReplace.node')}
                      </Badge>
                      {candidate.outputKind !== null ? (
                        <Badge
                          tone={getOutputKindBadgeTone(candidate.outputKind)}
                        >
                          {formatOutputKindLabel(candidate.outputKind)}
                        </Badge>
                      ) : null}
                    </div>
                    <p className="truncate text-2xs text-muted-foreground">
                      {shownSubtitle(candidate)}
                    </p>
                  </div>

                  <Button
                    variant="primary"
                    size="sm"
                    testId={`replace-apply-${candidate.candidateId}`}
                    onClick={(): void => {
                      onReplaceNode(
                        candidate.replacementNode,
                        candidate.remappedEdges,
                      );
                      setConfirmation({
                        nodeId: node.id,
                        label: shownLabel(candidate),
                      });
                    }}
                  >
                    <Icon name="arrow-left-right" className="h-3 w-3" aria-hidden="true" />
                    <span>{t('nodeReplace.replace')}</span>
                  </Button>
                </div>

                <div className="flex items-center gap-1.5 text-2xs text-status-running">
                  <span className="font-mono tabular-nums">
                    {t('nodeReplace.preserved', { up: candidate.preservedUpstreamCount, down: candidate.preservedDownstreamCount })}
                  </span>
                </div>

                {candidate.lostConfigWarnings.length > 0 ? (
                  <div
                    data-testid={`replace-lost-config-${candidate.candidateId}`}
                    className="space-y-1 rounded-lg bg-status-warning/12 p-2.5 text-2xs text-foreground"
                  >
                    <div className="flex items-center gap-1.5 font-semibold text-status-warning">
                      <Icon name="alert-triangle"
                        className="h-3.5 w-3.5 shrink-0"
                        aria-hidden="true"
                      />
                      <span>{t('nodeReplace.configLost')}</span>
                    </div>
                    <ul className="list-disc space-y-0.5 pl-5 text-foreground/90">
                      {candidate.lostConfigWarnings.map((warning, index) => (
                        <li key={`${warning.field}-${String(index)}`}>
                          {warning.message !== undefined ? replacementMessageText(warning.message) : warning.summary}
                        </li>
                      ))}
                    </ul>
                  </div>
                ) : null}
              </li>
            ))}
          </ul>
        )}
      </section>

      <section
        aria-label={t('nodeReplace.incompatibleAria')}
        data-testid="replace-incompatible-section"
        className="border-t border-border pt-3"
      >
        <button
          {...part('row')}
          type="button"
          data-testid="replace-incompatible-toggle"
          aria-expanded={isIncompatibleOpen}
          onClick={(): void => {
            setIsIncompatibleOpen((prev) => !prev);
          }}
          className="flex w-full items-center justify-between gap-2 rounded-lg border border-border bg-card px-3 py-2 text-left text-xs font-medium text-card-foreground transition-colors hover:border-border-strong hover:bg-accent/50 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
        >
          <span className="flex items-center gap-2">
            {isIncompatibleOpen ? (
              <Icon name="chevron-down"
                className="h-3.5 w-3.5 text-muted-foreground"
                aria-hidden="true"
              />
            ) : (
              <Icon name="chevron-right"
                className="h-3.5 w-3.5 text-muted-foreground"
                aria-hidden="true"
              />
            )}
            <span className="tabular-nums">
              {t('nodeReplace.incompatibleCount', { count: filteredIncompatible.length })}
            </span>
          </span>
          <Badge
            tone={filteredIncompatible.length > 0 ? 'danger' : 'neutral'}
            className="tabular-nums"
          >
            {String(filteredIncompatible.length)}
          </Badge>
        </button>

        {isIncompatibleOpen ? (
          <div className="mt-2.5 space-y-2.5">
            {filteredIncompatible.length === 0 ? (
              <p {...part('empty')} className="rounded-xl border border-border bg-card p-3 text-xs text-muted-foreground">
                {t('nodeReplace.noIncompatibleMatch')}
              </p>
            ) : (
              <ul className="space-y-2.5">
                {filteredIncompatible.map((candidate) => (
                  <li
                    {...part('card')}
                    key={candidate.candidateId}
                    data-testid={`replace-incompatible-${candidate.candidateId}`}
                    className="space-y-2 rounded-xl bg-muted/50 p-3"
                  >
                    <div className="flex items-start justify-between gap-2.5">
                      <div className="min-w-0 flex-1 space-y-1">
                        <div className="flex flex-wrap items-center gap-1.5">
                          <span className="truncate text-xs font-semibold text-card-foreground">
                            {shownLabel(candidate)}
                          </span>
                          <Badge tone="neutral">
                            {t(candidate.candidateKind === 'agent' ? 'inspector.kind.Agent' : 'nodeReplace.node')}
                          </Badge>
                          {candidate.outputKind !== null ? (
                            <Badge
                              tone={getOutputKindBadgeTone(
                                candidate.outputKind,
                              )}
                            >
                              {formatOutputKindLabel(candidate.outputKind)}
                            </Badge>
                          ) : null}
                        </div>
                        <p className="truncate text-2xs text-muted-foreground">
                          {shownSubtitle(candidate)}
                        </p>
                      </div>

                      <button
                        {...part('button', { variant: 'danger', size: 'sm' })}
                        type="button"
                        disabled
                        aria-disabled="true"
                        data-testid={`replace-disabled-${candidate.candidateId}`}
                        className="inline-flex h-7 shrink-0 cursor-not-allowed items-center justify-center rounded-lg bg-status-error/12 px-2.5 text-xs font-medium text-status-error opacity-70"
                      >
                        {t('nodeReplace.incompatible')}
                      </button>
                    </div>

                    <div className="space-y-1 rounded-lg bg-status-error/12 p-2.5 text-2xs text-foreground">
                      <div className="flex items-center gap-1.5 font-semibold text-status-error">
                        <Icon name="shield-alert"
                          className="h-3.5 w-3.5 shrink-0"
                          aria-hidden="true"
                        />
                        <span>{t('nodeReplace.connectionIssues')}</span>
                      </div>
                      <ul className="list-disc space-y-0.5 pl-5 text-foreground/90">
                        {shownReasons(candidate, validationText).map(
                          (reason, index) => (
                            <li
                              key={`${candidate.candidateId}-reason-${String(index)}`}
                            >
                              {reason}
                            </li>
                          ),
                        )}
                      </ul>
                    </div>
                  </li>
                ))}
              </ul>
            )}
          </div>
        ) : null}
      </section>
    </div>
  );
}

export function NodeReplacementPanel(
  props: NodeReplacementPanelProps,
): ReactElement {
  return <NodeReplacementPanelBody key={props.node.id} {...props} />;
}
