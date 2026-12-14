import { useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  FlowConfigFile,
  FlowGraph,
  FlowId,
  FlowRoundDef,
  FlowSummary,
  FlowTurnDef,
  OutputKind,
} from '@prometheon/contracts';
import { turnRoundFlowEngine } from '@prometheon/domain';
import { getOutputKindBadgeStyle } from '@prometheon/nodes';
import { Badge, Button } from '@prometheon/ui';
import {
  ArrowUpRight,
  Copy,
  FileCode2,
  FolderOpen,
  Layers,
  Sparkles,
  Trash2,
  Upload,
} from 'lucide-react';
import { FlowConfigModal } from './FlowConfigModal';
import { FlowConfirmModal } from './FlowConfirmModal';
import type {
  FlowConfirmAction,
  FlowConfirmTargetKind,
} from './FlowConfirmModal';
import { FlowImportModal } from './FlowImportModal';
import { MiniFlowGraphPreview } from './MiniFlowGraphPreview';

export interface FlowsOverviewPageProps {
  readonly savedFlows: readonly FlowSummary[];
  readonly createdFlows: readonly FlowGraph[];
  readonly deletedFlowIds: ReadonlySet<FlowId>;
  readonly activeFlowGraph: FlowGraph;
  readonly templates: readonly FlowGraph[];
  readonly onOpenActiveGraph: () => void;
  readonly onCreateNewFlow: () => void;
  readonly onOpenCreatedFlow: (flow: FlowGraph) => void;
  readonly onOpenSavedFlow: (flowId: FlowId) => void;
  readonly onDuplicateFlow: (
    flow: FlowGraph | null,
    flowId: FlowId,
  ) => void | Promise<void>;
  readonly onDeleteFlow: (flowId: FlowId) => void | Promise<void>;
  readonly onUseTemplate: (template: FlowGraph) => void;
  readonly onDuplicateTemplate: (
    template: FlowGraph,
  ) => void | Promise<void>;
  readonly onDeleteTemplate: (templateId: FlowId) => void | Promise<void>;
  readonly onImportFlow?:
    | ((
        config: FlowConfigFile,
        graph: FlowGraph,
        asTemplate: boolean,
      ) => void | Promise<void>)
    | undefined;
}

interface CreatedFlowCardItem {
  readonly id: FlowId;
  readonly name: string;
  readonly description: string;
  readonly nodeCount: number;
  readonly edgeCount: number;
  readonly turnCount: number;
  readonly roundCount: number;
  readonly graph: FlowGraph | null;
}

type PendingConfirmState =
  | { readonly open: false }
  | {
      readonly open: true;
      readonly action: FlowConfirmAction;
      readonly targetKind: 'flow';
      readonly item: CreatedFlowCardItem;
    }
  | {
      readonly open: true;
      readonly action: FlowConfirmAction;
      readonly targetKind: 'template';
      readonly template: FlowGraph;
    };

function extractTemplateOutputKinds(
  template: FlowGraph,
): readonly OutputKind[] {
  const seen = new Set<OutputKind>();
  const ordered: OutputKind[] = [];
  for (const node of template.nodes) {
    if (!('Harness' in node.kind)) {
      continue;
    }
    const kind: OutputKind = node.ui_meta?.agent_output_kind ?? 'Any';
    if (!seen.has(kind)) {
      seen.add(kind);
      ordered.push(kind);
    }
  }
  return ordered;
}

function getOrderedTurns(graph: FlowGraph): readonly FlowTurnDef[] {
  const turns = graph.ui_meta?.turns ?? [];
  return [...turns].sort(
    (left, right) => left.order_index - right.order_index,
  );
}

function getOrderedRounds(graph: FlowGraph): readonly FlowRoundDef[] {
  const rounds = graph.ui_meta?.rounds ?? [];
  return [...rounds].sort(
    (left, right) => left.order_index - right.order_index,
  );
}

export function FlowsOverviewPage(props: FlowsOverviewPageProps): ReactElement {
  const {
    savedFlows,
    createdFlows,
    deletedFlowIds,
    activeFlowGraph,
    templates,
    onOpenActiveGraph,
    onCreateNewFlow,
    onOpenCreatedFlow,
    onOpenSavedFlow,
    onDuplicateFlow,
    onDeleteFlow,
    onUseTemplate,
    onDuplicateTemplate,
    onDeleteTemplate,
    onImportFlow,
  } = props;

  const [confirmState, setConfirmState] = useState<PendingConfirmState>({
    open: false,
  });
  const [isConfirmPending, setIsConfirmPending] = useState<boolean>(false);
  const [isImportModalOpen, setIsImportModalOpen] = useState<boolean>(false);
  const [exportModalGraph, setExportModalGraph] = useState<FlowGraph | null>(
    null,
  );

  const activeFlowId = activeFlowGraph.id;
  const activeFlowIsTemplate = activeFlowGraph.ui_meta?.is_template === true;

  const createdItems = useMemo<readonly CreatedFlowCardItem[]>(() => {
    const byId = new Map<FlowId, CreatedFlowCardItem>();

    for (const flow of createdFlows) {
      if (deletedFlowIds.has(flow.id)) {
        continue;
      }
      const isActive = flow.id === activeFlowId;
      const source = isActive ? activeFlowGraph : flow;
      byId.set(flow.id, {
        id: source.id,
        name: source.name,
        description: source.description,
        nodeCount: source.nodes.length,
        edgeCount: source.edges.length,
        turnCount: source.ui_meta?.turns.length ?? 0,
        roundCount: source.ui_meta?.rounds?.length ?? 0,
        graph: source,
      });
    }

    for (const summary of savedFlows) {
      if (deletedFlowIds.has(summary.id) || byId.has(summary.id)) {
        continue;
      }
      const isActive = summary.id === activeFlowId;
      if (isActive) {
        byId.set(summary.id, {
          id: activeFlowGraph.id,
          name: activeFlowGraph.name,
          description: activeFlowGraph.description,
          nodeCount: activeFlowGraph.nodes.length,
          edgeCount: activeFlowGraph.edges.length,
          turnCount: activeFlowGraph.ui_meta?.turns.length ?? 0,
          roundCount: activeFlowGraph.ui_meta?.rounds?.length ?? 0,
          graph: activeFlowGraph,
        });
      } else {
        byId.set(summary.id, {
          id: summary.id,
          name: summary.name,
          description: summary.description,
          nodeCount: summary.node_count,
          edgeCount: summary.edge_count,
          turnCount: 0,
          roundCount: 0,
          graph: null,
        });
      }
    }

    if (
      !byId.has(activeFlowId) &&
      !activeFlowIsTemplate &&
      !deletedFlowIds.has(activeFlowId)
    ) {
      byId.set(activeFlowId, {
        id: activeFlowGraph.id,
        name: activeFlowGraph.name,
        description: activeFlowGraph.description,
        nodeCount: activeFlowGraph.nodes.length,
        edgeCount: activeFlowGraph.edges.length,
        turnCount: activeFlowGraph.ui_meta?.turns.length ?? 0,
        roundCount: activeFlowGraph.ui_meta?.rounds?.length ?? 0,
        graph: activeFlowGraph,
      });
    }

    return [...byId.values()];
  }, [
    createdFlows,
    savedFlows,
    deletedFlowIds,
    activeFlowId,
    activeFlowGraph,
    activeFlowIsTemplate,
  ]);

  const handleConfirmAccept = async (): Promise<void> => {
    if (!confirmState.open) {
      return;
    }
    setIsConfirmPending(true);
    try {
      if (confirmState.targetKind === 'flow') {
        if (confirmState.action === 'duplicate') {
          await onDuplicateFlow(confirmState.item.graph, confirmState.item.id);
        } else {
          await onDeleteFlow(confirmState.item.id);
        }
      } else if (confirmState.action === 'duplicate') {
        await onDuplicateTemplate(confirmState.template);
      } else {
        await onDeleteTemplate(confirmState.template.id);
      }
      setConfirmState({ open: false });
    } finally {
      setIsConfirmPending(false);
    }
  };

  const modalAction: FlowConfirmAction = confirmState.open
    ? confirmState.action
    : 'duplicate';
  const modalTargetKind: FlowConfirmTargetKind = confirmState.open
    ? confirmState.targetKind
    : 'flow';
  const modalTargetName = confirmState.open
    ? confirmState.targetKind === 'flow'
      ? confirmState.item.name
      : confirmState.template.name
    : '';
  const modalTargetId = confirmState.open
    ? confirmState.targetKind === 'flow'
      ? confirmState.item.id
      : confirmState.template.id
    : '';

  return (
    <div
      data-testid="flows-overview-page"
      className="flex min-h-0 flex-1 flex-col overflow-y-auto bg-background text-foreground"
    >
      <div className="mx-auto w-full max-w-7xl space-y-8 px-6 py-6">
        {/* Page Header */}
        <header className="flex flex-wrap items-center justify-between gap-4 border-b border-border pb-5">
          <div className="space-y-1">
            <div className="flex items-center gap-2">
              <Layers
                className="h-4 w-4 text-muted-foreground"
                aria-hidden="true"
              />
              <h1 className="text-lg font-semibold tracking-tight text-foreground">
                Flows
              </h1>
            </div>
            <p className="text-xs text-muted-foreground">
              Open a created flow or instantiate a pre-configured multi-turn
              template into the dedicated graph editor.
            </p>
          </div>

          <div className="flex items-center gap-2">
            <Button
              variant="secondary"
              size="sm"
              onClick={onOpenActiveGraph}
              testId="flows-open-active-graph"
            >
              <ArrowUpRight className="h-3.5 w-3.5" aria-hidden="true" />
              <span>{`Open Active Graph (${activeFlowGraph.name})`}</span>
            </Button>
          </div>
        </header>

        {/* Section 1 (Beginning): Created Flows */}
        <section
          data-testid="flows-created-section"
          aria-label="Created flows"
          className="space-y-3"
        >
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex items-center gap-2">
              <h2 className="text-xs font-semibold uppercase tracking-wider text-foreground">
                Created Flows
              </h2>
              <Badge tone="neutral" testId="flows-created-count">
                {String(createdItems.length)}
              </Badge>
            </div>

            <div className="flex items-center gap-2">
              <Button
                variant="secondary"
                size="sm"
                onClick={(): void => {
                  setIsImportModalOpen(true);
                }}
                testId="flows-import-json-button"
              >
                <Upload className="h-3.5 w-3.5" aria-hidden="true" />
                <span>Import JSON</span>
              </Button>

              <Button
                variant="primary"
                size="sm"
                onClick={onCreateNewFlow}
                testId="flows-create-new"
              >
                <span>+ New Flow</span>
              </Button>
            </div>
          </div>

          {createdItems.length === 0 ? (
            <div className="rounded-xl border border-dashed border-border bg-card/70 px-4 py-6 text-center text-xs text-muted-foreground">
              No created or saved flows yet. Click{' '}
              <span className="font-semibold text-foreground">+ New Flow</span>{' '}
              or instantiate a template below.
            </div>
          ) : (
            <div className="grid grid-cols-1 gap-3 md:grid-cols-2 xl:grid-cols-3">
              {createdItems.map((item) => {
                const isActive = item.id === activeFlowId;
                const configBadge = `flows/${item.id}.json -> ${turnRoundFlowEngine.className}`;
                return (
                  <article
                    key={item.id}
                    data-testid={`created-flow-card-${item.id}`}
                    className={
                      isActive
                        ? 'flex flex-col justify-between gap-3 rounded-xl border border-primary/50 bg-card p-4 text-card-foreground shadow-xs ring-1 ring-primary/15'
                        : 'flex flex-col justify-between gap-3 rounded-xl border border-border bg-card p-4 text-card-foreground shadow-2xs transition-colors hover:border-border-strong'
                    }
                  >
                    <div className="space-y-2.5">
                      <div className="flex items-start justify-between gap-2">
                        <div className="min-w-0 space-y-0.5">
                          <h3 className="truncate text-sm font-semibold text-card-foreground">
                            {item.name}
                          </h3>
                          <p className="line-clamp-2 text-xs leading-relaxed text-muted-foreground">
                            {item.description.trim().length > 0
                              ? item.description
                              : 'Turn-aware flow graph definition.'}
                          </p>
                        </div>
                        {isActive ? (
                          <Badge
                            tone="success"
                            testId={`created-flow-active-${item.id}`}
                          >
                            Active
                          </Badge>
                        ) : null}
                      </div>

                      <div className="inline-flex max-w-full items-center gap-1.5 rounded border border-border bg-muted px-2 py-0.5 font-mono text-[10px] text-muted-foreground">
                        <FileCode2
                          className="h-3 w-3 shrink-0 text-status-running"
                          aria-hidden="true"
                        />
                        <span className="truncate">{configBadge}</span>
                      </div>

                      <MiniFlowGraphPreview
                        flowId={item.id}
                        graph={item.graph}
                        fallbackNodeCount={item.nodeCount}
                      />

                      <p className="font-mono text-[11px] tabular-nums text-muted-foreground">
                        {`${String(item.turnCount)} ${item.turnCount === 1 ? 'turn' : 'turns'} · ${String(item.roundCount)} ${item.roundCount === 1 ? 'round' : 'rounds'} · ${String(item.nodeCount)} ${item.nodeCount === 1 ? 'node' : 'nodes'} · ${String(item.edgeCount)} ${item.edgeCount === 1 ? 'edge' : 'edges'}`}
                      </p>
                    </div>

                    <div className="flex flex-wrap items-center gap-1.5 border-t border-border pt-3">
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
                        <FolderOpen className="h-3 w-3" aria-hidden="true" />
                        <span>Open Graph</span>
                      </Button>

                      <Button
                        variant="ghost"
                        size="sm"
                        onClick={(): void => {
                          setConfirmState({
                            open: true,
                            action: 'duplicate',
                            targetKind: 'flow',
                            item,
                          });
                        }}
                        testId={`duplicate-created-flow-${item.id}`}
                      >
                        <Copy className="h-3 w-3" aria-hidden="true" />
                        <span>Duplicate</span>
                      </Button>

                      {item.graph !== null ? (
                        <Button
                          variant="ghost"
                          size="sm"
                          onClick={(): void => {
                            if (item.graph !== null) {
                              setExportModalGraph(item.graph);
                            }
                          }}
                          testId={`export-created-flow-${item.id}`}
                        >
                          <FileCode2 className="h-3 w-3" aria-hidden="true" />
                          <span>Export JSON</span>
                        </Button>
                      ) : null}

                      <Button
                        variant="ghost"
                        size="sm"
                        onClick={(): void => {
                          setConfirmState({
                            open: true,
                            action: 'delete',
                            targetKind: 'flow',
                            item,
                          });
                        }}
                        testId={`delete-created-flow-${item.id}`}
                        className="ml-auto text-destructive hover:bg-destructive/12 hover:text-destructive"
                      >
                        <Trash2 className="h-3 w-3" aria-hidden="true" />
                        <span>Delete</span>
                      </Button>
                    </div>
                  </article>
                );
              })}
            </div>
          )}
        </section>

        {/* Section 2 (End): Templates */}
        <section
          data-testid="flows-templates-section"
          aria-label="Flow templates"
          className="space-y-3 border-t border-border pt-6"
        >
          <div className="flex flex-wrap items-center gap-2">
            <Sparkles
              className="h-3.5 w-3.5 text-muted-foreground"
              aria-hidden="true"
            />
            <h2 className="text-xs font-semibold uppercase tracking-wider text-foreground">
              Templates
            </h2>
            <Badge tone="neutral" testId="flows-templates-count">
              {String(templates.length)}
            </Badge>
            <span className="text-xs text-muted-foreground">
              Pre-configured turn-based multi-agent flows (Software Factory,
              Nano Banana, Code & QA verification loops)
            </span>
          </div>

          {templates.length === 0 ? (
            <div className="rounded-xl border border-dashed border-border bg-card/70 px-4 py-6 text-center text-xs text-muted-foreground">
              No templates available.
            </div>
          ) : (
            <div className="grid grid-cols-1 gap-3 md:grid-cols-2">
              {templates.map((tpl) => {
                const orderedTurns = getOrderedTurns(tpl);
                const orderedRounds = getOrderedRounds(tpl);
                const outputKinds = extractTemplateOutputKinds(tpl);
                const templateBadge = tpl.ui_meta?.template_badge ?? null;
                const configBadge = `flow-templates/${tpl.id}.json -> ${tpl.ui_meta?.engine_class ?? turnRoundFlowEngine.className}`;

                return (
                  <article
                    key={tpl.id}
                    data-testid={`flow-template-card-${tpl.id}`}
                    className="flex flex-col justify-between gap-3 rounded-xl border border-border bg-card p-4 text-card-foreground shadow-2xs transition-colors hover:border-border-strong"
                  >
                    <div className="space-y-2.5">
                      <div className="flex items-start justify-between gap-2">
                        <h3 className="text-sm font-semibold text-card-foreground">
                          {tpl.name}
                        </h3>
                        {templateBadge !== null ? (
                          <Badge tone="neutral">{templateBadge}</Badge>
                        ) : null}
                      </div>

                      <p className="line-clamp-2 text-xs leading-relaxed text-muted-foreground">
                        {tpl.description}
                      </p>

                      <div className="inline-flex max-w-full items-center gap-1.5 rounded border border-border bg-muted px-2 py-0.5 font-mono text-[10px] text-muted-foreground">
                        <FileCode2
                          className="h-3 w-3 shrink-0 text-status-warning"
                          aria-hidden="true"
                        />
                        <span className="truncate">{configBadge}</span>
                      </div>

                      <MiniFlowGraphPreview
                        flowId={tpl.id}
                        graph={tpl}
                        fallbackNodeCount={tpl.nodes.length}
                      />

                      {orderedTurns.length > 0 || orderedRounds.length > 0 ? (
                        <div className="flex flex-wrap items-center gap-1">
                          {orderedTurns.map((turn) => (
                            <span
                              key={turn.id}
                              className="rounded border border-border bg-secondary px-1.5 py-0.5 text-[10px] font-medium text-secondary-foreground"
                            >
                              {turn.title}
                            </span>
                          ))}
                          {orderedRounds.map((round) => (
                            <span
                              key={round.id}
                              className="rounded border border-status-warning/35 bg-status-warning/10 px-1.5 py-0.5 font-mono text-[10px] font-semibold text-status-warning"
                            >
                              {round.short_label}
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
                                className={`inline-flex items-center rounded-full border px-1.5 py-0.5 text-[10px] font-medium leading-none ${style.className}`}
                              >
                                {style.label}
                              </span>
                            );
                          })}
                        </div>
                      ) : null}
                    </div>

                    <div className="flex flex-wrap items-center justify-between gap-2 border-t border-border pt-3">
                      <span className="font-mono text-[11px] tabular-nums text-muted-foreground">
                        {`${String(tpl.nodes.length)} nodes · ${String(tpl.edges.length)} edges`}
                      </span>

                      <div className="flex flex-wrap items-center gap-1.5">
                        <Button
                          variant="primary"
                          size="sm"
                          onClick={(): void => {
                            onUseTemplate(tpl);
                          }}
                          testId={`use-flow-template-${tpl.id}`}
                        >
                          <span>Use Template</span>
                        </Button>
                        <Button
                          variant="ghost"
                          size="sm"
                          onClick={(): void => {
                            setExportModalGraph(tpl);
                          }}
                          testId={`export-flow-template-${tpl.id}`}
                        >
                          <FileCode2 className="h-3 w-3" aria-hidden="true" />
                          <span>Export JSON</span>
                        </Button>
                        <Button
                          variant="ghost"
                          size="sm"
                          onClick={(): void => {
                            setConfirmState({
                              open: true,
                              action: 'duplicate',
                              targetKind: 'template',
                              template: tpl,
                            });
                          }}
                          testId={`duplicate-flow-template-${tpl.id}`}
                        >
                          <Copy className="h-3 w-3" aria-hidden="true" />
                          <span>Duplicate</span>
                        </Button>
                        <Button
                          variant="ghost"
                          size="sm"
                          onClick={(): void => {
                            setConfirmState({
                              open: true,
                              action: 'delete',
                              targetKind: 'template',
                              template: tpl,
                            });
                          }}
                          testId={`delete-flow-template-${tpl.id}`}
                          className="text-destructive hover:bg-destructive/12 hover:text-destructive"
                        >
                          <Trash2 className="h-3 w-3" aria-hidden="true" />
                          <span>Delete</span>
                        </Button>
                      </div>
                    </div>
                  </article>
                );
              })}
            </div>
          )}
        </section>
      </div>

      <FlowConfirmModal
        isOpen={confirmState.open}
        action={modalAction}
        targetKind={modalTargetKind}
        targetName={modalTargetName}
        targetId={modalTargetId}
        isPending={isConfirmPending}
        onCancel={(): void => {
          if (!isConfirmPending) {
            setConfirmState({ open: false });
          }
        }}
        onConfirm={(): void => {
          void handleConfirmAccept();
        }}
      />

      <FlowImportModal
        isOpen={isImportModalOpen}
        onClose={(): void => {
          setIsImportModalOpen(false);
        }}
        onImportValidatedFlow={onImportFlow}
      />

      <FlowConfigModal
        isOpen={exportModalGraph !== null}
        graph={exportModalGraph ?? activeFlowGraph}
        onClose={(): void => {
          setExportModalGraph(null);
        }}
      />
    </div>
  );
}
