import { useMemo } from 'react';
import type { ReactElement } from 'react';
import { describeNodeAgent } from '@prometheon/contracts';
import type {
  AgentProfile,
  FlowGraph,
  FlowId,
  FlowSummary,
  FlowTurnDef,
  OutputKind,
} from '@prometheon/contracts';
import { useAgentRosterStore, useSessionStore } from '@prometheon/domain';
import { getOutputKindBadgeStyle } from '@prometheon/nodes';
import { Badge, Button, Icon, formatNumber, part, useI18n } from '@prometheon/ui';
import { useOfflineBundledFlowTemplates } from '../offlineDefinitions';

export interface FlowsDirectoryShelfProps {
  readonly savedFlows: readonly FlowSummary[];
  readonly createdFlows: readonly FlowGraph[];
  readonly activeFlowId: FlowId;
  readonly activeFlowName: string;
  readonly activeFlowDescription: string;
  readonly activeFlowNodeCount: number;
  readonly activeFlowEdgeCount: number;
  readonly activeFlowTurnCount: number;
  readonly activeFlowIsTemplate: boolean;
  readonly templates?: readonly FlowGraph[] | undefined;
  readonly rosterAgents?: readonly AgentProfile[] | undefined;
  readonly collapsed: boolean;
  readonly onToggleCollapse: () => void;
  readonly onCreateNewFlow: () => void;
  readonly onOpenCreatedFlow: (flow: FlowGraph) => void;
  readonly onDuplicateFlow: (flow: FlowGraph) => void;
  readonly onDuplicateSavedFlow?: ((flowId: FlowId) => void) | undefined;
  readonly onOpenSavedFlow: (flowId: FlowId) => void;
  readonly onUseTemplate: (template: FlowGraph) => void;
}

interface CreatedFlowCardItem {
  readonly id: FlowId;
  readonly name: string;
  readonly description: string;
  readonly nodeCount: number;
  readonly edgeCount: number;
  readonly turnCount: number;
  readonly graph: FlowGraph | null;
}

function extractTemplateOutputKinds(
  template: FlowGraph,
  rosterAgents: readonly AgentProfile[],
): readonly OutputKind[] {
  const seen = new Set<OutputKind>();
  const ordered: OutputKind[] = [];
  for (const node of template.nodes) {
    if (!('Agent' in node.kind) && !('Harness' in node.kind)) {
      continue;
    }
    const kind: OutputKind = describeNodeAgent(node, rosterAgents).outputKind;
    if (!seen.has(kind)) {
      seen.add(kind);
      ordered.push(kind);
    }
  }
  return ordered;
}

function getOrderedTurns(template: FlowGraph): readonly FlowTurnDef[] {
  const turns = template.ui_meta?.turns ?? [];
  return [...turns].sort(
    (left, right) => left.order_index - right.order_index,
  );
}

export function FlowsDirectoryShelf(
  props: FlowsDirectoryShelfProps,
): ReactElement {
  const { locale, t } = useI18n();
  const plural = (n: number, one: 'flowCanvas.nodes.one' | 'flowGraph.toolbar.edges.one' | 'flowShelf.turns.one', other: 'flowCanvas.nodes.other' | 'flowGraph.toolbar.edges.other' | 'flowShelf.turns.other'): string =>
    t(n === 1 ? one : other, { n: formatNumber(n, locale), count: formatNumber(n, locale) });
  const nodesText = (n: number): string => plural(n, 'flowCanvas.nodes.one', 'flowCanvas.nodes.other');
  const edgesText = (n: number): string => plural(n, 'flowGraph.toolbar.edges.one', 'flowGraph.toolbar.edges.other');
  const {
    savedFlows,
    createdFlows,
    activeFlowId,
    activeFlowName,
    activeFlowDescription,
    activeFlowNodeCount,
    activeFlowEdgeCount,
    activeFlowTurnCount,
    activeFlowIsTemplate,
    templates,
    rosterAgents: rosterAgentsProp,
    collapsed,
    onToggleCollapse,
    onCreateNewFlow,
    onOpenCreatedFlow,
    onDuplicateFlow,
    onDuplicateSavedFlow,
    onOpenSavedFlow,
    onUseTemplate,
  } = props;

  const storeAgents = useAgentRosterStore((state) => state.agents);
  const sessionClient = useSessionStore((state) => state.client);
  const rosterAgents = rosterAgentsProp ?? storeAgents;

  const offlineTemplates = useOfflineBundledFlowTemplates(
    sessionClient,
    templates === undefined,
  );
  const resolvedTemplates = useMemo<readonly FlowGraph[]>(
    () => templates ?? offlineTemplates,
    [offlineTemplates, templates],
  );

  const createdItems = useMemo<readonly CreatedFlowCardItem[]>(() => {
    const byId = new Map<FlowId, CreatedFlowCardItem>();

    for (const flow of createdFlows) {
      const isActive = flow.id === activeFlowId;
      byId.set(flow.id, {
        id: flow.id,
        name: isActive ? activeFlowName : flow.name,
        description: isActive ? activeFlowDescription : flow.description,
        nodeCount: isActive ? activeFlowNodeCount : flow.nodes.length,
        edgeCount: isActive ? activeFlowEdgeCount : flow.edges.length,
        turnCount: isActive
          ? activeFlowTurnCount
          : (flow.ui_meta?.turns.length ?? 0),
        graph: flow,
      });
    }

    for (const summary of savedFlows) {
      const existing = byId.get(summary.id);
      if (existing !== undefined) {
        continue;
      }
      const isActive = summary.id === activeFlowId;
      byId.set(summary.id, {
        id: summary.id,
        name: isActive ? activeFlowName : summary.name,
        description: isActive ? activeFlowDescription : summary.description,
        nodeCount: isActive ? activeFlowNodeCount : summary.node_count,
        edgeCount: isActive ? activeFlowEdgeCount : summary.edge_count,
        turnCount: isActive ? activeFlowTurnCount : 0,
        graph: null,
      });
    }

    if (!byId.has(activeFlowId) && !activeFlowIsTemplate) {
      byId.set(activeFlowId, {
        id: activeFlowId,
        name: activeFlowName,
        description: activeFlowDescription,
        nodeCount: activeFlowNodeCount,
        edgeCount: activeFlowEdgeCount,
        turnCount: activeFlowTurnCount,
        graph: null,
      });
    }

    return [...byId.values()];
  }, [
    createdFlows,
    savedFlows,
    activeFlowId,
    activeFlowName,
    activeFlowDescription,
    activeFlowNodeCount,
    activeFlowEdgeCount,
    activeFlowTurnCount,
    activeFlowIsTemplate,
  ]);

  if (collapsed) {
    return (
      <section
        {...part('toolbar')}
        data-testid="flows-directory-shelf"
        aria-label={t('flowShelf.directory')}
        className="flex shrink-0 items-center justify-between gap-3 border-b border-border bg-sidebar px-3 py-1.5 text-xs text-sidebar-foreground"
      >
        <div className="flex items-center gap-2.5">
          <span className="inline-flex items-center gap-1.5 font-medium text-sidebar-foreground">
            <Icon name="layers"
              className="h-3.5 w-3.5 text-muted-foreground"
              aria-hidden="true"
            />
            <span>{t('palette.kind.flow')}</span>
          </span>
          <Badge tone="neutral">{t('flowShelf.created', { n: formatNumber(createdItems.length, locale) })}</Badge>
          <Badge tone="neutral">{t('flowShelf.templates', { n: formatNumber(resolvedTemplates.length, locale) })}</Badge>
        </div>
        <div className="flex items-center gap-2">
          <Button
            variant="primary"
            size="sm"
            onClick={onCreateNewFlow}
            testId="flows-create-new"
          >
            <span>{`+ ${t('flowShelf.newFlow')}`}</span>
          </Button>
          <Button
            variant="ghost"
            size="sm"
            onClick={onToggleCollapse}
            testId="flows-shelf-toggle"
            ariaLabel={t('flowShelf.expand')}
          >
            <Icon name="chevron-down" className="h-3.5 w-3.5" aria-hidden="true" />
            <span>{t('flowGraph.toolbar.catalog')}</span>
          </Button>
        </div>
      </section>
    );
  }

  return (
    <section
      {...part('panel')}
      data-testid="flows-directory-shelf"
      aria-label={t('flowShelf.directory')}
      className="prometheon-sidebar-scroll max-h-[260px] shrink-0 space-y-4 overflow-y-auto border-b border-border bg-sidebar px-4 py-3 text-sidebar-foreground"
    >
      {/* Section 1 (Beginning): Created Flows */}
      <div data-testid="flows-created-section" className="space-y-2">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-2">
            <h2 className="text-sm font-semibold tracking-tight text-sidebar-foreground">
              {t('flowShelf.createdFlows')}
            </h2>
            <Badge tone="neutral" testId="flows-created-count">
              {String(createdItems.length)}
            </Badge>
          </div>
          <div className="flex items-center gap-2">
            <Button
              variant="primary"
              size="sm"
              onClick={onCreateNewFlow}
              testId="flows-create-new"
            >
              <span>{`+ ${t('flowShelf.newFlow')}`}</span>
            </Button>
            <Button
              variant="ghost"
              size="sm"
              onClick={onToggleCollapse}
              testId="flows-shelf-toggle"
              ariaLabel={t('flowShelf.collapseTitle')}
            >
              <Icon name="chevron-up" className="h-3.5 w-3.5" aria-hidden="true" />
              <span>{t('flowShelf.collapse')}</span>
            </Button>
          </div>
        </div>

        {createdItems.length === 0 ? (
          <p className="text-mid text-muted-foreground">
            {t('flowShelf.emptyBefore')}{' '}
            <span className="font-medium text-foreground">{`+ ${t('flowShelf.newFlow')}`}</span>{' '}
            {t('flowShelf.emptyAfter')}
          </p>
        ) : (
          <div className="grid grid-cols-1 gap-2 md:grid-cols-2 xl:grid-cols-4">
            {createdItems.map((item) => {
              const isActive = item.id === activeFlowId;
              return (
                <article
                  {...part('card', { state: { selected: isActive } })}
                  key={item.id}
                  data-testid={`created-flow-card-${item.id}`}
                  className={
                    isActive
                      ? 'flex flex-col justify-between gap-2 rounded-lg border border-border bg-card p-3 text-card-foreground shadow-card ring-1 ring-primary/50'
                      : 'flex flex-col justify-between gap-2 rounded-lg border border-border bg-card p-3 text-card-foreground shadow-card transition-colors hover:border-border-strong'
                  }
                >
                  <div className="space-y-1">
                    <div className="flex items-center justify-between gap-2">
                      <span className="truncate text-xs font-semibold text-card-foreground">
                        {item.name}
                      </span>
                      {isActive ? (
                        <Badge
                          tone="success"
                          testId={`created-flow-active-${item.id}`}
                        >
                          {t('flowShelf.active')}
                        </Badge>
                      ) : null}
                    </div>
                    <p className="text-2xs tabular-nums text-muted-foreground">
                      {`${nodesText(item.nodeCount)} · ${edgesText(item.edgeCount)} · ${plural(item.turnCount, 'flowShelf.turns.one', 'flowShelf.turns.other')}`}
                    </p>
                  </div>

                  <div className="flex items-center gap-1.5 pt-1">
                    <Button
                      variant="secondary"
                      size="sm"
                      onClick={(): void => {
                        if (item.graph !== null) {
                          onOpenCreatedFlow(item.graph);
                        } else {
                          onOpenSavedFlow(item.id);
                        }
                      }}
                      testId={`open-created-flow-${item.id}`}
                    >
                      <Icon name="folder-open" className="h-3 w-3" aria-hidden="true" />
                      <span>{t('flowShelf.open')}</span>
                    </Button>
                    <Button
                      variant="ghost"
                      size="sm"
                      onClick={(): void => {
                        if (item.graph !== null) {
                          onDuplicateFlow(item.graph);
                        } else {
                          onDuplicateSavedFlow?.(item.id);
                        }
                      }}
                      testId={`duplicate-created-flow-${item.id}`}
                    >
                      <Icon name="copy" className="h-3 w-3" aria-hidden="true" />
                      <span>{t('flowShelf.duplicate')}</span>
                    </Button>
                  </div>
                </article>
              );
            })}
          </div>
        )}
      </div>

      {/* Section 2 (End): Templates */}
      <div data-testid="flows-templates-section" className="space-y-2 pt-1">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex flex-wrap items-center gap-2">
            <Icon name="sparkles"
              className="h-3.5 w-3.5 text-muted-foreground"
              aria-hidden="true"
            />
            <h2 className="text-sm font-semibold tracking-tight text-sidebar-foreground">
              {t('palette.templates')}
            </h2>
            <span className="text-xs text-muted-foreground">
              Pre-configured turn-based multi-agent flows
            </span>
          </div>
        </div>

        <div className="grid grid-cols-1 gap-2.5 md:grid-cols-2 xl:grid-cols-4">
          {resolvedTemplates.map((tpl) => {
            const orderedTurns = getOrderedTurns(tpl);
            const outputKinds = extractTemplateOutputKinds(tpl, rosterAgents);
            const templateBadge = tpl.ui_meta?.template_badge ?? null;

            return (
              <article
                {...part('card')}
                key={tpl.id}
                data-testid={`flow-template-card-${tpl.id}`}
                className="flex flex-col justify-between gap-2.5 rounded-lg border border-border bg-card p-3 text-card-foreground shadow-card transition-colors hover:border-border-strong"
              >
                <div className="space-y-2">
                  <div className="flex items-start justify-between gap-2">
                    <h3 className="text-xs font-semibold text-card-foreground">
                      {tpl.name}
                    </h3>
                    {templateBadge !== null ? (
                      <Badge tone="neutral">{templateBadge}</Badge>
                    ) : null}
                  </div>

                  <p className="line-clamp-2 text-2xs leading-relaxed text-muted-foreground">
                    {tpl.description}
                  </p>

                  {orderedTurns.length > 0 ? (
                    <div className="flex flex-wrap gap-1">
                      {orderedTurns.map((turn) => (
                        <span
                          {...part('pill', { tone: 'neutral' })}
                          key={turn.id}
                          className="rounded-sm bg-secondary px-1.5 py-0.5 text-2xs font-medium text-secondary-foreground"
                        >
                          {turn.title}
                        </span>
                      ))}
                    </div>
                  ) : null}

                  {outputKinds.length > 0 ? (
                    <div className="flex flex-wrap gap-1">
                      {outputKinds.map((kind) => {
                        const style = getOutputKindBadgeStyle(kind);
                        return (
                          <span
                            key={kind}
                            className={`inline-flex items-center rounded-sm px-1.5 py-0.5 text-2xs font-medium leading-none ${style.className}`}
                          >
                            {style.label}
                          </span>
                        );
                      })}
                    </div>
                  ) : null}
                </div>

                <div className="flex items-center justify-between gap-2 pt-1">
                  <span className="text-2xs tabular-nums text-muted-foreground">
                    {`${nodesText(tpl.nodes.length)} · ${edgesText(tpl.edges.length)}`}
                  </span>
                  <Button
                    variant="secondary"
                    size="sm"
                    onClick={(): void => {
                      onUseTemplate(tpl);
                    }}
                    testId={`use-flow-template-${tpl.id}`}
                  >
                    <span>{t('flowShelf.useTemplate')}</span>
                  </Button>
                </div>
              </article>
            );
          })}
        </div>
      </div>
    </section>
  );
}
