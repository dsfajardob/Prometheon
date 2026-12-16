import { useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  AgentProfile,
  FlowConfigFile,
  FlowGraph,
  FlowId,
  FlowRoundDef,
  FlowSummary,
  FlowTurnDef,
  RecentlyDeletedItem,
} from '@prometheon/contracts';
import { turnRoundFlowEngine } from '@prometheon/domain';
import type { VersionsApiClient } from '@prometheon/domain';
import {
  ActionMenu,
  Button,
  DropdownMenuItem,
  DropdownMenuSeparator,
  ErrorBanner,
  PageContainer,
  PageHeader,
  SectionHeading,
  cn,
} from '@prometheon/ui';
import {
  ArrowUpRight,
  Copy,
  FileCode2,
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
import { resolveApiBaseUrl } from '../origin';
import { RecentlyDeletedDrawer } from '../versions/RecentlyDeletedDrawer';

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
  readonly errorMessages?: readonly string[] | undefined;
  readonly onDismissErrors?: (() => void) | undefined;
  readonly apiBaseUrl?: string | undefined;
  readonly versionsClient?: VersionsApiClient | undefined;
  readonly onDeletedItemRestored?:
    | ((item: RecentlyDeletedItem, restored: AgentProfile | FlowGraph) => void | Promise<void>)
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

const CARD_CLASS =
  'flex flex-col gap-3 rounded-lg border border-border bg-card p-4 text-card-foreground shadow-card transition-[border-color,box-shadow] hover:border-border-strong hover:shadow-raised';

function pluralize(count: number, singular: string, plural: string): string {
  return `${String(count)} ${count === 1 ? singular : plural}`;
}

function formatFlowMeta(
  stepCount: number,
  roundCount: number,
  nodeCount: number,
): string {
  const parts: string[] = [];
  if (stepCount > 0) {
    parts.push(pluralize(stepCount, 'step', 'steps'));
  }
  if (roundCount > 0) {
    parts.push(pluralize(roundCount, 'round', 'rounds'));
  }
  parts.push(pluralize(nodeCount, 'node', 'nodes'));
  return parts.join(' · ');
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
    errorMessages,
    onDismissErrors,
    apiBaseUrl,
    versionsClient,
    onDeletedItemRestored,
  } = props;

  const [confirmState, setConfirmState] = useState<PendingConfirmState>({
    open: false,
  });
  const [isConfirmPending, setIsConfirmPending] = useState<boolean>(false);
  const [isImportModalOpen, setIsImportModalOpen] = useState<boolean>(false);
  const [isRecentlyDeletedOpen, setIsRecentlyDeletedOpen] = useState<boolean>(false);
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
      className="relative flex min-h-0 flex-1 overflow-hidden text-foreground"
    >
      <div className="prometheon-sidebar-scroll min-w-0 flex-1 overflow-y-auto">
      <PageContainer width="wide">
        <PageHeader
          title="Flows"
          description="Build a flow from scratch, or start from a template."
          actions={
            <div className="flex items-center gap-2">
              <Button variant="ghost" size="md" onClick={(): void => { setIsRecentlyDeletedOpen(true); }} testId="flows-recently-deleted-button">
                <Trash2 aria-hidden="true" /><span>Recently deleted</span>
              </Button>
              <Button variant="ghost" size="md" onClick={onOpenActiveGraph} title={`Open ${activeFlowGraph.name} in the editor`} testId="flows-open-active-graph">
                <ArrowUpRight aria-hidden="true" /><span>Open current flow</span>
              </Button>
            </div>
          }
        />

        {errorMessages !== undefined && errorMessages.length > 0 ? (
          <ErrorBanner
            title="API / Validation Error"
            messages={errorMessages}
            onDismiss={onDismissErrors}
            testId="flows-overview-error-banner"
          />
        ) : null}

        {/* Section 1 (Beginning): Created Flows */}
        <section
          data-testid="flows-created-section"
          aria-label="Created flows"
          className="space-y-3"
        >
          <SectionHeading
            title="Created flows"
            count={createdItems.length}
            countTestId="flows-created-count"
            actions={
              <>
                <Button
                  variant="ghost"
                  size="md"
                  onClick={(): void => {
                    setIsImportModalOpen(true);
                  }}
                  testId="flows-import-json-button"
                >
                  <Upload aria-hidden="true" />
                  <span>Import JSON</span>
                </Button>

                <Button
                  variant="primary"
                  size="md"
                  onClick={onCreateNewFlow}
                  testId="flows-create-new"
                >
                  <span>+ New flow</span>
                </Button>
              </>
            }
          />

          {createdItems.length === 0 ? (
            <p className="text-[13px] text-muted-foreground">
              No flows yet. Create one, or start from a template below.
            </p>
          ) : (
            <div className="grid grid-cols-1 gap-4 sm:grid-cols-2 xl:grid-cols-3">
              {createdItems.map((item) => {
                const isActive = item.id === activeFlowId;
                const configPath = `flows/${item.id}.json`;
                return (
                  <article
                    key={item.id}
                    data-testid={`created-flow-card-${item.id}`}
                    className={cn(
                      CARD_CLASS,
                      isActive ? 'ring-1 ring-primary/50' : null,
                    )}
                  >
                    <div className="flex items-start justify-between gap-2">
                      <div className="min-w-0 space-y-0.5">
                        <h3 className="truncate text-sm font-semibold tracking-tight text-card-foreground">
                          {item.name}
                        </h3>
                        <p className="line-clamp-2 min-h-8 text-xs leading-4 text-muted-foreground">
                          {item.description.trim().length > 0
                            ? item.description
                            : 'No description yet.'}
                        </p>
                      </div>
                      <ActionMenu
                        ariaLabel={`More actions for ${item.name}`}
                        testId={`created-flow-menu-${item.id}`}
                      >
                        <DropdownMenuItem
                          testId={`duplicate-created-flow-${item.id}`}
                          onSelect={(): void => {
                            setConfirmState({
                              open: true,
                              action: 'duplicate',
                              targetKind: 'flow',
                              item,
                            });
                          }}
                        >
                          <span className="inline-flex items-center gap-2">
                            <Copy aria-hidden="true" />
                            <span>Duplicate</span>
                          </span>
                        </DropdownMenuItem>
                        {item.graph !== null ? (
                          <DropdownMenuItem
                            testId={`export-created-flow-${item.id}`}
                            onSelect={(): void => {
                              if (item.graph !== null) {
                                setExportModalGraph(item.graph);
                              }
                            }}
                          >
                            <span className="inline-flex items-center gap-2">
                              <FileCode2 aria-hidden="true" />
                              <span>Export JSON</span>
                            </span>
                          </DropdownMenuItem>
                        ) : null}
                        <DropdownMenuSeparator />
                        <DropdownMenuItem
                          destructive
                          testId={`delete-created-flow-${item.id}`}
                          onSelect={(): void => {
                            setConfirmState({
                              open: true,
                              action: 'delete',
                              targetKind: 'flow',
                              item,
                            });
                          }}
                        >
                          <span className="inline-flex items-center gap-2">
                            <Trash2 aria-hidden="true" />
                            <span>Delete</span>
                          </span>
                        </DropdownMenuItem>
                      </ActionMenu>
                    </div>

                    <MiniFlowGraphPreview
                      flowId={item.id}
                      graph={item.graph}
                      fallbackNodeCount={item.nodeCount}
                    />

                    <div className="flex items-center justify-between gap-2">
                      <p
                        title={`${configPath} → ${turnRoundFlowEngine.className}`}
                        className="flex min-w-0 items-center gap-1.5 truncate text-[11px] tabular-nums text-muted-foreground"
                      >
                        {isActive ? (
                          <span
                            data-testid={`created-flow-active-${item.id}`}
                            className="inline-flex shrink-0 items-center gap-1 font-medium text-primary"
                          >
                            <span
                              aria-hidden="true"
                              className="size-1.5 rounded-full bg-primary"
                            />
                            Current
                          </span>
                        ) : null}
                        {isActive ? <span aria-hidden="true">·</span> : null}
                        <span className="truncate">
                          {formatFlowMeta(
                            item.turnCount,
                            item.roundCount,
                            item.nodeCount,
                          )}
                        </span>
                      </p>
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
                        <span>Open</span>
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
          className="space-y-3"
        >
          <SectionHeading
            title="Templates"
            count={templates.length}
            countTestId="flows-templates-count"
          />

          {templates.length === 0 ? (
            <p className="text-[13px] text-muted-foreground">
              No templates available.
            </p>
          ) : (
            <div className="grid grid-cols-1 gap-4 sm:grid-cols-2 xl:grid-cols-3">
              {templates.map((tpl) => {
                const configPath = `flow-templates/${tpl.id}.json → ${tpl.ui_meta?.engine_class ?? turnRoundFlowEngine.className}`;

                return (
                  <article
                    key={tpl.id}
                    data-testid={`flow-template-card-${tpl.id}`}
                    className={CARD_CLASS}
                  >
                    <div className="flex items-start justify-between gap-2">
                      <div className="min-w-0 space-y-0.5">
                        <h3 className="truncate text-sm font-semibold tracking-tight text-card-foreground">
                          {tpl.name}
                        </h3>
                        <p
                          title={tpl.description}
                          className="line-clamp-2 min-h-8 text-xs leading-4 text-muted-foreground"
                        >
                          {tpl.description}
                        </p>
                      </div>
                      <ActionMenu
                        ariaLabel={`More actions for ${tpl.name}`}
                        testId={`flow-template-menu-${tpl.id}`}
                      >
                        <DropdownMenuItem
                          testId={`duplicate-flow-template-${tpl.id}`}
                          onSelect={(): void => {
                            setConfirmState({
                              open: true,
                              action: 'duplicate',
                              targetKind: 'template',
                              template: tpl,
                            });
                          }}
                        >
                          <span className="inline-flex items-center gap-2">
                            <Copy aria-hidden="true" />
                            <span>Duplicate</span>
                          </span>
                        </DropdownMenuItem>
                        <DropdownMenuItem
                          testId={`export-flow-template-${tpl.id}`}
                          onSelect={(): void => {
                            setExportModalGraph(tpl);
                          }}
                        >
                          <span className="inline-flex items-center gap-2">
                            <FileCode2 aria-hidden="true" />
                            <span>Export JSON</span>
                          </span>
                        </DropdownMenuItem>
                        <DropdownMenuSeparator />
                        <DropdownMenuItem
                          destructive
                          testId={`delete-flow-template-${tpl.id}`}
                          onSelect={(): void => {
                            setConfirmState({
                              open: true,
                              action: 'delete',
                              targetKind: 'template',
                              template: tpl,
                            });
                          }}
                        >
                          <span className="inline-flex items-center gap-2">
                            <Trash2 aria-hidden="true" />
                            <span>Delete</span>
                          </span>
                        </DropdownMenuItem>
                      </ActionMenu>
                    </div>

                    <MiniFlowGraphPreview
                      flowId={tpl.id}
                      graph={tpl}
                      fallbackNodeCount={tpl.nodes.length}
                    />

                    <div className="flex items-center justify-between gap-2">
                      <p
                        title={configPath}
                        className="min-w-0 truncate text-[11px] tabular-nums text-muted-foreground"
                      >
                        {formatFlowMeta(
                          getOrderedTurns(tpl).length,
                          getOrderedRounds(tpl).length,
                          tpl.nodes.length,
                        )}
                      </p>
                      <Button
                        variant="secondary"
                        size="sm"
                        onClick={(): void => {
                          onUseTemplate(tpl);
                        }}
                        testId={`use-flow-template-${tpl.id}`}
                      >
                        <span>Use template</span>
                      </Button>
                    </div>
                  </article>
                );
              })}
            </div>
          )}
        </section>
      </PageContainer>
      </div>

      {isRecentlyDeletedOpen ? (
        <div className="h-full shrink-0 max-xl:absolute max-xl:inset-y-0 max-xl:right-0 max-xl:z-30">
          <RecentlyDeletedDrawer
            apiBaseUrl={apiBaseUrl ?? resolveApiBaseUrl()}
            versionsClient={versionsClient}
            onClose={(): void => { setIsRecentlyDeletedOpen(false); }}
            onRestored={onDeletedItemRestored}
          />
        </div>
      ) : null}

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
