import { useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import { getNodeKindTag } from '@prometheon/contracts';
import type {
  FlowEdge,
  FlowNode,
  NodeId,
  OutputKind,
} from '@prometheon/contracts';
import { Badge, Button, Panel } from '@prometheon/ui';
import type { BadgeTone } from '@prometheon/ui';
import {
  AlertTriangle,
  ArrowLeftRight,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  Info,
  Search,
  ShieldAlert,
} from 'lucide-react';

export interface ReplacementLostConfigView {
  readonly field: string;
  readonly summary: string;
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
  readonly compatible: readonly ReplacementCandidateView[];
  readonly incompatible: readonly ReplacementCandidateView[];
}

export interface NodeReplacementPanelProps {
  readonly node: FlowNode;
  readonly evaluation: NodeReplacementEvaluationView;
  readonly currentTurnTitle?: string | null | undefined;
  readonly incidentUpstreamCount?: number | undefined;
  readonly incidentDownstreamCount?: number | undefined;
  readonly onReplaceNode: (
    replacementNode: FlowNode,
    remappedEdges: readonly FlowEdge[],
  ) => void;
}

type CandidateKindFilter = 'all' | ReplacementCandidateKindView;

interface ConfirmationFeedback {
  readonly nodeId: NodeId;
  readonly label: string;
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
  return 'Unassigned';
}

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

function NodeReplacementPanelBody(props: NodeReplacementPanelProps): ReactElement {
  const {
    node,
    evaluation,
    currentTurnTitle,
    incidentUpstreamCount,
    incidentDownstreamCount,
    onReplaceNode,
  } = props;

  const [searchQuery, setSearchQuery] = useState<string>('');
  const [kindFilter, setKindFilter] = useState<CandidateKindFilter>('all');
  const [isIncompatibleOpen, setIsIncompatibleOpen] = useState<boolean>(false);
  const [confirmation, setConfirmation] = useState<ConfirmationFeedback | null>(
    null,
  );

  const nodeKindTag = getNodeKindTag(node.kind);
  const assignedTurnLabel = resolveAssignedTurnLabel(node, currentTurnTitle);
  const currentOutputKind = node.ui_meta?.agent_output_kind ?? null;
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
    <Panel title="Selected Node" testId="replace-current-summary">
      <div className="space-y-2">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <span className="truncate text-sm font-semibold text-zinc-100">
            {node.label}
          </span>
          <div className="flex flex-wrap items-center gap-1.5">
            <Badge tone="neutral">{nodeKindTag}</Badge>
            {currentOutputKind !== null ? (
              <Badge tone={getOutputKindBadgeTone(currentOutputKind)}>
                {formatOutputKindLabel(currentOutputKind)}
              </Badge>
            ) : null}
          </div>
        </div>
        <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-zinc-400">
          <span>
            Turn:{' '}
            <span className="font-medium text-zinc-200">
              {assignedTurnLabel}
            </span>
          </span>
          <span aria-hidden="true">·</span>
          <span className="font-mono text-[11px] text-zinc-300">
            {`${String(incidentCounts.upstream)} upstream · ${String(incidentCounts.downstream)} downstream`}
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
          role="status"
          data-testid="replace-non-replaceable-notice"
          className="flex items-start gap-2.5 rounded-xl border border-zinc-800 bg-[#121215] p-3.5 text-xs text-zinc-300"
        >
          <Info
            className="mt-0.5 h-4 w-4 shrink-0 text-sky-400"
            aria-hidden="true"
          />
          <div className="space-y-1">
            <p className="font-semibold text-zinc-100">
              Replacement unavailable
            </p>
            <p className="leading-5 text-zinc-400">
              {evaluation.nonReplaceableReason ??
                'This node cannot be replaced.'}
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
          className="flex items-center justify-between gap-2 rounded-lg border border-emerald-500/35 bg-emerald-500/10 px-3 py-2 text-xs text-emerald-200"
        >
          <div className="flex items-center gap-2">
            <CheckCircle2
              className="h-4 w-4 shrink-0 text-emerald-400"
              aria-hidden="true"
            />
            <span>
              Replaced node with{' '}
              <strong className="font-semibold text-emerald-100">
                {confirmation.label}
              </strong>
              .
            </span>
          </div>
          <button
            type="button"
            onClick={(): void => {
              setConfirmation(null);
            }}
            className="text-[11px] text-emerald-300 underline-offset-2 hover:underline"
          >
            Dismiss
          </button>
        </div>
      ) : null}

      <div className="space-y-2.5">
        <div className="relative">
          <Search
            className="pointer-events-none absolute left-2.5 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-zinc-500"
            aria-hidden="true"
          />
          <input
            type="search"
            value={searchQuery}
            onChange={(event): void => {
              setSearchQuery(event.target.value);
            }}
            placeholder="Search compatible agents or nodes..."
            aria-label="Search compatible agents or nodes"
            data-testid="replace-candidate-search"
            className="h-8 w-full rounded-lg border border-zinc-800 bg-[#121215] pl-8 pr-3 text-xs text-zinc-100 placeholder:text-zinc-500 focus:border-zinc-600 focus:outline-none"
          />
        </div>

        <div
          role="group"
          aria-label="Filter replacement candidates by kind"
          className="flex items-center gap-1 rounded-lg border border-zinc-800 bg-[#121215] p-1"
        >
          <button
            type="button"
            data-testid="replace-filter-all"
            aria-pressed={kindFilter === 'all'}
            onClick={(): void => {
              setKindFilter('all');
            }}
            className={
              kindFilter === 'all'
                ? 'flex-1 rounded-md bg-zinc-800 px-2.5 py-1 text-xs font-semibold text-zinc-100 transition-colors'
                : 'flex-1 rounded-md px-2.5 py-1 text-xs font-medium text-zinc-400 transition-colors hover:bg-zinc-800/50 hover:text-zinc-200'
            }
          >
            All
          </button>
          <button
            type="button"
            data-testid="replace-filter-agents"
            aria-pressed={kindFilter === 'agent'}
            onClick={(): void => {
              setKindFilter('agent');
            }}
            className={
              kindFilter === 'agent'
                ? 'flex-1 rounded-md bg-zinc-800 px-2.5 py-1 text-xs font-semibold text-zinc-100 transition-colors'
                : 'flex-1 rounded-md px-2.5 py-1 text-xs font-medium text-zinc-400 transition-colors hover:bg-zinc-800/50 hover:text-zinc-200'
            }
          >
            Agents
          </button>
          <button
            type="button"
            data-testid="replace-filter-nodes"
            aria-pressed={kindFilter === 'node-kind'}
            onClick={(): void => {
              setKindFilter('node-kind');
            }}
            className={
              kindFilter === 'node-kind'
                ? 'flex-1 rounded-md bg-zinc-800 px-2.5 py-1 text-xs font-semibold text-zinc-100 transition-colors'
                : 'flex-1 rounded-md px-2.5 py-1 text-xs font-medium text-zinc-400 transition-colors hover:bg-zinc-800/50 hover:text-zinc-200'
            }
          >
            Nodes
          </button>
        </div>
      </div>

      <section
        aria-label="Compatible replacement candidates"
        data-testid="replace-compatible-list"
        className="space-y-2.5"
      >
        <div className="flex items-center justify-between gap-2">
          <h3 className="text-[11px] font-semibold uppercase tracking-wider text-zinc-400">
            Compatible Candidates
          </h3>
          <Badge
            tone={filteredCompatible.length > 0 ? 'success' : 'neutral'}
            testId="replace-compatible-count"
          >
            {String(filteredCompatible.length)}
          </Badge>
        </div>

        {filteredCompatible.length === 0 ? (
          <div
            data-testid="replace-compatible-empty"
            className="rounded-xl border border-zinc-800 bg-[#121215] p-4 text-xs text-zinc-400"
          >
            {normalizedQuery.length > 0 || kindFilter !== 'all'
              ? 'No compatible replacements match the current search or filter.'
              : 'No compatible agents or node kinds satisfy all upstream and downstream port contracts.'}
          </div>
        ) : (
          <ul className="space-y-2.5">
            {filteredCompatible.map((candidate) => (
              <li
                key={candidate.candidateId}
                data-testid={`replace-candidate-${candidate.candidateId}`}
                className="space-y-2.5 rounded-xl border border-zinc-800 bg-[#121215] p-3"
              >
                <div className="flex items-start justify-between gap-2.5">
                  <div className="min-w-0 flex-1 space-y-1">
                    <div className="flex flex-wrap items-center gap-1.5">
                      <span className="truncate text-xs font-semibold text-zinc-100">
                        {candidate.label}
                      </span>
                      <Badge tone="neutral">
                        {candidate.candidateKind === 'agent' ? 'Agent' : 'Node'}
                      </Badge>
                      {candidate.outputKind !== null ? (
                        <Badge
                          tone={getOutputKindBadgeTone(candidate.outputKind)}
                        >
                          {formatOutputKindLabel(candidate.outputKind)}
                        </Badge>
                      ) : null}
                    </div>
                    <p className="truncate text-[11px] text-zinc-400">
                      {candidate.subtitle}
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
                        label: candidate.label,
                      });
                    }}
                  >
                    <ArrowLeftRight className="h-3 w-3" aria-hidden="true" />
                    <span>Replace</span>
                  </Button>
                </div>

                <div className="flex items-center gap-1.5 text-[11px] text-sky-300">
                  <span className="font-mono">
                    {`${String(candidate.preservedUpstreamCount)} upstream · ${String(candidate.preservedDownstreamCount)} downstream preserved`}
                  </span>
                </div>

                {candidate.lostConfigWarnings.length > 0 ? (
                  <div
                    data-testid={`replace-lost-config-${candidate.candidateId}`}
                    className="space-y-1 rounded-lg border border-amber-500/35 bg-amber-500/10 p-2.5 text-[11px] text-amber-200"
                  >
                    <div className="flex items-center gap-1.5 font-semibold text-amber-300">
                      <AlertTriangle
                        className="h-3.5 w-3.5 shrink-0"
                        aria-hidden="true"
                      />
                      <span>Configuration not preserved</span>
                    </div>
                    <ul className="space-y-0.5 pl-5 list-disc text-amber-200/95">
                      {candidate.lostConfigWarnings.map((warning, index) => (
                        <li key={`${warning.field}-${String(index)}`}>
                          {warning.summary}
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
        aria-label="Incompatible replacement candidates"
        data-testid="replace-incompatible-section"
        className="border-t border-zinc-800 pt-3"
      >
        <button
          type="button"
          data-testid="replace-incompatible-toggle"
          aria-expanded={isIncompatibleOpen}
          onClick={(): void => {
            setIsIncompatibleOpen((prev) => !prev);
          }}
          className="flex w-full items-center justify-between gap-2 rounded-lg border border-zinc-800 bg-[#121215] px-3 py-2 text-left text-xs font-medium text-zinc-300 transition-colors hover:border-zinc-700 hover:text-zinc-100"
        >
          <span className="flex items-center gap-2">
            {isIncompatibleOpen ? (
              <ChevronDown
                className="h-3.5 w-3.5 text-zinc-400"
                aria-hidden="true"
              />
            ) : (
              <ChevronRight
                className="h-3.5 w-3.5 text-zinc-400"
                aria-hidden="true"
              />
            )}
            <span>
              {`Incompatible candidates (${String(filteredIncompatible.length)})`}
            </span>
          </span>
          <Badge tone={filteredIncompatible.length > 0 ? 'danger' : 'neutral'}>
            {String(filteredIncompatible.length)}
          </Badge>
        </button>

        {isIncompatibleOpen ? (
          <div className="mt-2.5 space-y-2.5">
            {filteredIncompatible.length === 0 ? (
              <p className="rounded-xl border border-zinc-800 bg-[#121215] p-3 text-xs text-zinc-400">
                No incompatible candidates match the current search or filter.
              </p>
            ) : (
              <ul className="space-y-2.5">
                {filteredIncompatible.map((candidate) => (
                  <li
                    key={candidate.candidateId}
                    data-testid={`replace-incompatible-${candidate.candidateId}`}
                    className="space-y-2 rounded-xl border border-zinc-800/90 bg-[#121215]/75 p-3"
                  >
                    <div className="flex items-start justify-between gap-2.5">
                      <div className="min-w-0 flex-1 space-y-1">
                        <div className="flex flex-wrap items-center gap-1.5">
                          <span className="truncate text-xs font-semibold text-zinc-200">
                            {candidate.label}
                          </span>
                          <Badge tone="neutral">
                            {candidate.candidateKind === 'agent'
                              ? 'Agent'
                              : 'Node'}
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
                        <p className="truncate text-[11px] text-zinc-400">
                          {candidate.subtitle}
                        </p>
                      </div>

                      <button
                        type="button"
                        disabled
                        aria-disabled="true"
                        data-testid={`replace-disabled-${candidate.candidateId}`}
                        className="inline-flex h-7 shrink-0 cursor-not-allowed items-center justify-center rounded-lg border border-rose-500/30 bg-rose-500/10 px-2.5 text-xs font-medium text-rose-300 opacity-65"
                      >
                        Incompatible
                      </button>
                    </div>

                    <div className="space-y-1 rounded-lg border border-rose-500/30 bg-rose-500/10 p-2.5 text-[11px] text-rose-200">
                      <div className="flex items-center gap-1.5 font-semibold text-rose-300">
                        <ShieldAlert
                          className="h-3.5 w-3.5 shrink-0"
                          aria-hidden="true"
                        />
                        <span>Connection incompatibilities</span>
                      </div>
                      <ul className="list-disc space-y-0.5 pl-5 text-rose-200/95">
                        {candidate.incompatibilityReasons.map(
                          (reason, index) => (
                            <li key={`${candidate.candidateId}-reason-${String(index)}`}>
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
