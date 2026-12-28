import { useEffect, useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  AgentId,
  AgentProfile,
  BundledFlowImportResponse,
  FlowConfigFile,
  FlowConsumerRef,
  FlowGraph,
  FlowId,
  FlowSummary,
  FlowUseCountsEntry,
  RecentlyDeletedItem,
} from '@prometheon/contracts';
import {
  createBlankTurnAwareFlow,
  createFlowApiClient,
  createRetentionApiClient,
  deriveQuarantineReportFromFlowConfig,
  hasQuarantineItems,
  shouldConfirm,
  turnRoundFlowEngine,
  useAppSettingsStore,
  useFlowGraphStore,
  useNavigationStore,
} from '@prometheon/domain';
import type {
  HarnessConfigApiClient,
  ImportFlowResult,
  InstantiateTemplateResponse,
  RetentionApiClient,
  VersionsApiClient,
} from '@prometheon/domain';
import {
  ActionMenu,
  AlertDialog,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
  Badge,
  Button,
  DropdownMenuItem,
  DropdownMenuSeparator,
  ErrorBanner,
  Icon,
  PageContainer,
  PageHeader,
  RelativeTime,
  SectionHeading,
  cn,
  formatNumber,
  part,
  useI18n,
} from '@prometheon/ui';
import type { Locale, MessageKey, MessageParams } from '@prometheon/ui';
import { FlowConfigModal } from './FlowConfigModal';
import { FlowConfirmModal } from './FlowConfirmModal';
import type { FlowConfirmAction } from './FlowConfirmModal';
import { FlowImportModal } from './FlowImportModal';
import { FlowTemplateGallery } from './FlowTemplateGallery';
import { MiniFlowGraphPreview } from './MiniFlowGraphPreview';
import { NewFlowModal } from './NewFlowModal';
import { resolveApiBaseUrl } from '../origin';
import { AgentAvatarStack } from '../home/RunningNowSection';
import { RecentlyDeletedDrawer } from '../versions/RecentlyDeletedDrawer';
import { useDefinitionUpdates } from './useDefinitionUpdates';
import { DeleteImpactDialog } from '../settings/DeleteImpactDialog';
import { RenameField } from '../settings/RenameField';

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
  /** Lists a flow the daemon has taken (or one validated here without a daemon) and opens it unless `open` is false. */
  readonly onImportFlow?:
    | ((
        config: FlowConfigFile,
        graph: FlowGraph,
        asTemplate: boolean,
        open?: boolean,
      ) => void | Promise<void>)
    | undefined;
  readonly errorMessages?: readonly string[] | undefined;
  readonly onDismissErrors?: (() => void) | undefined;
  readonly apiBaseUrl?: string | undefined;
  readonly harnessClient?: HarnessConfigApiClient | undefined;
  readonly versionsClient?: VersionsApiClient | undefined;
  readonly onRefreshFlows?: (() => void | Promise<void>) | undefined;
  readonly onTemplateInstantiated?:
    | ((result: InstantiateTemplateResponse) => void | Promise<void>)
    | undefined;
  readonly onDeletedItemRestored?:
    | ((item: RecentlyDeletedItem, restored: AgentProfile | FlowGraph) => void | Promise<void>)
    | undefined;
  /** Reads the template list again after an install or a way back. */
  readonly onTemplatesChanged?: (() => void | Promise<void>) | undefined;
  /** Opens this dialog when the page mounts, as Home's New flow and Import JSON ask. */
  readonly startWith?: FlowsStartWith | undefined;
  /** Archived flows and the delete preview; by default the daemon's. */
  readonly retentionClient?: RetentionApiClient | undefined;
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
      readonly item: CreatedFlowCardItem;
    };

/** A flow that other flows run: its delete was refused, or it was archived all the same. */
interface FlowTreeNotice {
  readonly kind: 'in_use' | 'archived';
  readonly item: CreatedFlowCardItem;
  readonly flows: readonly FlowConsumerRef[];
}

type Translate = (key: MessageKey, params?: MessageParams) => string;

function joinNames(flows: readonly FlowConsumerRef[], locale: Locale): string {
  return new Intl.ListFormat(locale, { type: 'conjunction' }).format(flows.map((flow) => flow.name));
}

function noticeText(notice: FlowTreeNotice, t: Translate, locale: Locale): string {
  const one = notice.flows.length === 1;
  const names = joinNames(notice.flows, locale);
  return notice.kind === 'in_use'
    ? t(one ? 'flows.inUse.one' : 'flows.inUse.other', { names })
    : t(one ? 'flows.stillRuns.one' : 'flows.stillRuns.other', { names });
}

const CARD_CLASS =
  'flex flex-col gap-3 rounded-lg border border-border bg-card p-4 text-card-foreground shadow-card transition-[border-color,box-shadow] hover:border-border-strong hover:shadow-raised';

/** `count` with its noun in the app's language: the `.one` message for 1, `.other` otherwise. */
function pluralize(t: Translate, locale: Locale, count: number, one: MessageKey, other: MessageKey): string {
  return t(count === 1 ? one : other, { count: formatNumber(count, locale) });
}

/** The agents a flow's graph names, each once, in node order; none without a graph. */
export function flowAgentIds(graph: FlowGraph | null): readonly AgentId[] {
  const ids: AgentId[] = [];
  for (const node of graph?.nodes ?? []) {
    const id = node.kind.Agent?.agent_id;
    if (id !== null && id !== undefined && !ids.includes(id)) ids.push(id);
  }
  return ids;
}

/** Where Flows opens when another screen asks: the New flow or the Import JSON dialog. */
export type FlowsStartWith = 'new_flow' | 'import_json';

export interface FlowRunFactsProps {
  readonly flowId: FlowId;
  /** The daemon's listing of the flow: its run count and last run, when it reports them. */
  readonly summary: FlowSummary | undefined;
  readonly graph: FlowGraph | null;
}

/** A flow card's agents, run count and last run, each only when known: nothing is made up. */
export function FlowRunFacts(props: FlowRunFactsProps): ReactElement | null {
  const { flowId, summary, graph } = props;
  const { locale, t } = useI18n();
  const agentIds = flowAgentIds(graph);
  const runs = summary?.session_count ?? 0;
  const lastRun = summary?.last_run_at_utc_ms ?? null;
  if (agentIds.length === 0 && runs === 0 && lastRun === null) return null;
  return (
    <span data-testid={`flow-run-facts-${flowId}`} className="flex min-w-0 items-center gap-2 text-2xs tabular-nums text-muted-foreground">
      <AgentAvatarStack agentIds={agentIds} testId={`flow-agents-${flowId}`} />
      {runs > 0 ? <span data-testid={`flow-runs-${flowId}`}>{pluralize(t, locale, runs, 'flows.runs.one', 'flows.runs.other')}</span> : null}
      {lastRun !== null ? (
        <span className="inline-flex items-center gap-1">
          <span>{t('flows.lastRun')}</span>
          <RelativeTime utcMs={lastRun} testId={`flow-last-run-${flowId}`} />
        </span>
      ) : null}
    </span>
  );
}

function formatFlowMeta(
  t: Translate,
  locale: Locale,
  stepCount: number,
  roundCount: number,
  nodeCount: number,
): string {
  const parts: string[] = [];
  if (stepCount > 0) {
    parts.push(pluralize(t, locale, stepCount, 'flows.steps.one', 'flows.steps.other'));
  }
  if (roundCount > 0) {
    parts.push(pluralize(t, locale, roundCount, 'flows.rounds.one', 'flows.rounds.other'));
  }
  parts.push(pluralize(t, locale, nodeCount, 'flows.nodes.one', 'flows.nodes.other'));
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
    harnessClient,
    versionsClient,
    onRefreshFlows,
    onTemplateInstantiated,
    onDeletedItemRestored,
    onTemplatesChanged,
    startWith,
    retentionClient,
  } = props;
  const { locale, t } = useI18n();
  // The offers of newer shipped templates are read through the same client that imports a flow.
  const definitionUpdates = useDefinitionUpdates(harnessClient, { onChanged: onTemplatesChanged });

  const [confirmState, setConfirmState] = useState<PendingConfirmState>({
    open: false,
  });
  const [isConfirmPending, setIsConfirmPending] = useState<boolean>(false);
  const [isImportModalOpen, setIsImportModalOpen] = useState<boolean>(startWith === 'import_json');
  const [isNewFlowModalOpen, setIsNewFlowModalOpen] = useState<boolean>(startWith === 'new_flow');
  const [isRecentlyDeletedOpen, setIsRecentlyDeletedOpen] = useState<boolean>(false);
  const [exportModalGraph, setExportModalGraph] = useState<FlowGraph | null>(
    null,
  );

  const [useCounts, setUseCounts] = useState<ReadonlyMap<FlowId, FlowUseCountsEntry>>(() => new Map());
  const [archivedById, setArchivedById] = useState<ReadonlyMap<FlowId, boolean>>(() => new Map());
  const [notice, setNotice] = useState<FlowTreeNotice | null>(null);
  const [archiveError, setArchiveError] = useState<string | null>(null);
  const getFlowUseCounts = harnessClient?.getFlowUseCounts;
  const archiveFlow = harnessClient?.archiveFlow;
  const importFlowTreeBundle = harnessClient?.importFlowTreeBundle;

  const showArchived = useNavigationStore((s) => s.archivedShownIn.includes('flows'));
  const [renamingId, setRenamingId] = useState<FlowId | null>(null);
  const [deleteItem, setDeleteItem] = useState<CreatedFlowCardItem | null>(null);
  const baseUrl = apiBaseUrl ?? resolveApiBaseUrl();
  const retention = useMemo<RetentionApiClient>(() => retentionClient ?? createRetentionApiClient(baseUrl), [retentionClient, baseUrl]);
  // The saved flows, archived ones included; the cards hide those unless Show archived is on.
  const listedFlows = savedFlows;
  const inDaemon = (id: FlowId): boolean => listedFlows.some((summary) => summary.id === id);

  const renameFlow = async (id: FlowId, name: string): Promise<string | null> => {
    try {
      const client = createFlowApiClient(baseUrl);
      await client.saveFlow({ ...(await client.getFlow(id)), name });
      await onRefreshFlows?.();
      return null;
    } catch (err: unknown) {
      return err instanceof Error ? err.message : String(err);
    }
  };

  const settings = useAppSettingsStore((s) => s.settings);
  const activeFlowIsDirty = useFlowGraphStore((s) => s.isDirty);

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

    for (const summary of listedFlows) {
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
    listedFlows,
    deletedFlowIds,
    activeFlowId,
    activeFlowGraph,
    activeFlowIsTemplate,
  ]);

  // Read again whenever the listed flows change (an import, a delete); no flow listed, no badge.
  const listedFlowIds = createdItems.map((item) => item.id).join(' ');
  useEffect(() => {
    if (getFlowUseCounts === undefined || listedFlowIds.length === 0) {
      return undefined;
    }
    let cancelled = false;
    void getFlowUseCounts()
      .then((rows) => {
        if (!cancelled) setUseCounts(new Map(rows.map((row) => [row.flow_id, row])));
      })
      .catch(() => undefined);
    return (): void => {
      cancelled = true;
    };
  }, [getFlowUseCounts, listedFlowIds]);

  const isArchived = (item: CreatedFlowCardItem): boolean =>
    archivedById.get(item.id) ??
    (item.graph?.ui_meta?.archived_at_utc_ms ?? listedFlows.find((summary) => summary.id === item.id)?.archived_at_utc_ms ?? null) !== null;
  const visibleItems = createdItems.filter((item) => showArchived || !isArchived(item));

  /** Archives a flow or brings it back; one that others still run says so. */
  const setFlowArchived = async (item: CreatedFlowCardItem, archived: boolean): Promise<void> => {
    if (archiveFlow === undefined) {
      return;
    }
    setNotice(null);
    try {
      const result = await archiveFlow(item.id, archived);
      setArchivedById((prev) => new Map(prev).set(item.id, result.archived_at_utc_ms != null));
      if (archived && result.used_by.length > 0) setNotice({ kind: 'archived', item, flows: result.used_by });
    } catch (err: unknown) {
      setArchiveError(err instanceof Error ? err.message : String(err));
    }
  };

  /**
   * Asks first unless the user turned this confirmation off (D-069); then runs it at once. A
   * duplicate's undo is deleting the copy. A delete's undo is the workbench banner, which restores
   * the daemon's copy: so it skips the question only for a flow the daemon has (in `savedFlows`)
   * and, for the open flow, only without unsaved edits; otherwise it asks as if the switch were on.
   */
  const requestFlowAction = (action: FlowConfirmAction, item: CreatedFlowCardItem): void => {
    // The daemon refuses to delete a flow that others run (409): say which, before asking.
    const usedBy = useCounts.get(item.id)?.used_by ?? [];
    if (action === 'delete' && usedBy.length > 0) {
      setNotice({ kind: 'in_use', item, flows: usedBy });
      return;
    }
    const undoRestoresIt = action === 'duplicate' || (
      savedFlows.some((summary) => summary.id === item.id) &&
      !(item.id === activeFlowId && activeFlowIsDirty)
    );
    if (!undoRestoresIt || shouldConfirm(action === 'duplicate' ? 'duplicate_flow' : 'delete_flow', settings)) {
      if (action === 'delete') setDeleteItem(item);
      else setConfirmState({ open: true, action, item });
      return;
    }
    void (action === 'duplicate' ? onDuplicateFlow(item.graph, item.id) : onDeleteFlow(item.id));
  };

  const handleConfirmAccept = async (): Promise<void> => {
    if (!confirmState.open) {
      return;
    }
    setIsConfirmPending(true);
    try {
      if (confirmState.action === 'duplicate') {
        await onDuplicateFlow(confirmState.item.graph, confirmState.item.id);
      } else {
        await onDeleteFlow(confirmState.item.id);
      }
      setConfirmState({ open: false });
    } finally {
      setIsConfirmPending(false);
    }
  };

  const modalAction: FlowConfirmAction = confirmState.open
    ? confirmState.action
    : 'duplicate';
  const modalTargetName = confirmState.open ? confirmState.item.name : '';
  const modalTargetId = confirmState.open ? confirmState.item.id : '';

  return (
    <div
      data-testid="flows-overview-page"
      className="relative flex min-h-0 flex-1 overflow-hidden text-foreground"
    >
      <div className="prometheon-sidebar-scroll min-w-0 flex-1 overflow-y-auto">
      <PageContainer width="wide">
        <PageHeader
          title={t('flows.title')}
          description={t('flows.description')}
          actions={
            <div className="flex items-center gap-2">
              <Button variant="ghost" size="md" onClick={(): void => { setIsRecentlyDeletedOpen(true); }} testId="flows-recently-deleted-button">
                <Icon name="trash-2" aria-hidden="true" /><span>{t('flows.recentlyDeleted')}</span>
              </Button>
              <Button variant="ghost" size="md" onClick={onOpenActiveGraph} title={t('flows.openCurrentTitle', { name: activeFlowGraph.name })} testId="flows-open-active-graph">
                <Icon name="arrow-up-right" aria-hidden="true" /><span>{t('flows.openCurrent')}</span>
              </Button>
            </div>
          }
        />

        {(errorMessages?.length ?? 0) > 0 || archiveError !== null ? (
          <ErrorBanner
            title={t('flows.errorTitle')}
            messages={[...(errorMessages ?? []), ...(archiveError !== null ? [archiveError] : [])]}
            onDismiss={archiveError !== null ? (): void => { setArchiveError(null); onDismissErrors?.(); } : onDismissErrors}
            testId="flows-overview-error-banner"
          />
        ) : null}

        {/* Section 1 (Beginning): Created Flows */}
        <section
          data-testid="flows-created-section"
          aria-label={t('flows.created')}
          className="space-y-3"
        >
          <SectionHeading
            title={t('flows.created')}
            count={visibleItems.length}
            countTestId="flows-created-count"
            actions={
              <>
                <label className="inline-flex cursor-pointer items-center gap-1.5 text-xs text-muted-foreground">
                  <input {...part('checkbox', { state: { checked: showArchived } })} type="checkbox" className="size-3.5 accent-primary" data-testid="flows-show-archived" checked={showArchived} onChange={(): void => { useNavigationStore.getState().toggleArchivedShown('flows'); }} />
                  {t('shell.sidebar.showArchived')}
                </label>
                <Button
                  variant="ghost"
                  size="md"
                  onClick={(): void => {
                    setIsImportModalOpen(true);
                  }}
                  testId="flows-import-json-button"
                >
                  <Icon name="upload" aria-hidden="true" />
                  <span>{t('flows.importJson')}</span>
                </Button>

                <Button
                  variant="ghost"
                  size="md"
                  onClick={onCreateNewFlow}
                  testId="flows-create-new"
                >
                  <span>{t('flows.blank')}</span>
                </Button>

                <Button
                  variant="primary"
                  size="md"
                  onClick={(): void => {
                    setIsNewFlowModalOpen(true);
                  }}
                  testId="flows-open-new-flow-modal"
                >
                  <span>{t('flows.new')}</span>
                </Button>
              </>
            }
          />

          {visibleItems.length === 0 ? (
            <p className="text-mid text-muted-foreground">
              {t('flows.empty')}
            </p>
          ) : (
            <div className="grid grid-cols-1 gap-4 sm:grid-cols-2 xl:grid-cols-3">
              {visibleItems.map((item) => {
                const isActive = item.id === activeFlowId;
                const configPath = `flows/${item.id}.json`;
                const counts = useCounts.get(item.id);
                const archived = isArchived(item);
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
                        {renamingId === item.id ? (
                          <RenameField value={item.name} label={t('flows.nameLabel')} testId={`rename-created-flow-input-${item.id}`} onSave={(name) => renameFlow(item.id, name)} onDone={(): void => { setRenamingId(null); }} />
                        ) : (
                          <h3 className="truncate text-sm font-semibold tracking-tight text-card-foreground">
                            {item.name}
                          </h3>
                        )}
                        <p className="line-clamp-2 min-h-8 text-xs leading-4 text-muted-foreground">
                          {item.description.trim().length > 0
                            ? item.description
                            : t('flows.noDescription')}
                        </p>
                      </div>
                      <ActionMenu
                        ariaLabel={t('flows.moreActions', { name: item.name })}
                        testId={`created-flow-menu-${item.id}`}
                      >
                        {inDaemon(item.id) ? (
                          <DropdownMenuItem testId={`rename-created-flow-${item.id}`} onSelect={(): void => { setRenamingId(item.id); }}>
                            <span>{t('retention.rename')}</span>
                          </DropdownMenuItem>
                        ) : null}
                        <DropdownMenuItem
                          testId={`duplicate-created-flow-${item.id}`}
                          onSelect={(): void => {
                            requestFlowAction('duplicate', item);
                          }}
                        >
                          <span className="inline-flex items-center gap-2">
                            <Icon name="copy" aria-hidden="true" />
                            <span>{t('flows.duplicate')}</span>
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
                              <Icon name="file-code-2" aria-hidden="true" />
                              <span>{t('flows.exportJson')}</span>
                            </span>
                          </DropdownMenuItem>
                        ) : null}
                        {archiveFlow !== undefined && inDaemon(item.id) ? (
                          <DropdownMenuItem
                            testId={`archive-created-flow-${item.id}`}
                            onSelect={(): void => {
                              void setFlowArchived(item, !archived);
                            }}
                          >
                            <span className="inline-flex items-center gap-2">
                              {archived ? <Icon name="archive-restore" aria-hidden="true" /> : <Icon name="archive" aria-hidden="true" />}
                              <span>{archived ? t('retention.unarchive') : t('flows.archive')}</span>
                            </span>
                          </DropdownMenuItem>
                        ) : null}
                        <DropdownMenuSeparator />
                        <DropdownMenuItem
                          destructive
                          testId={`delete-created-flow-${item.id}`}
                          onSelect={(): void => {
                            requestFlowAction('delete', item);
                          }}
                        >
                          <span className="inline-flex items-center gap-2">
                            <Icon name="trash-2" aria-hidden="true" />
                            <span>{t('flows.delete')}</span>
                          </span>
                        </DropdownMenuItem>
                      </ActionMenu>
                    </div>

                    <MiniFlowGraphPreview
                      flowId={item.id}
                      graph={item.graph}
                      fallbackNodeCount={item.nodeCount}
                    />
                    <FlowRunFacts flowId={item.id} summary={listedFlows.find((summary) => summary.id === item.id)} graph={item.graph} />

                    <div className="flex items-center justify-between gap-2">
                      <p
                        title={`${configPath} → ${turnRoundFlowEngine.className}`}
                        className="flex min-w-0 items-center gap-1.5 truncate text-2xs tabular-nums text-muted-foreground"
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
                            {t('flows.current')}
                          </span>
                        ) : null}
                        {isActive ? <span aria-hidden="true">·</span> : null}
                        <span className="truncate">
                          {formatFlowMeta(
                            t,
                            locale,
                            item.turnCount,
                            item.roundCount,
                            item.nodeCount,
                          )}
                        </span>
                        {counts !== undefined && counts.uses.length > 0 ? (
                          <Badge testId={`created-flow-uses-${item.id}`} title={joinNames(counts.uses, locale)} className="shrink-0 tabular-nums">
                            {pluralize(t, locale, counts.uses.length, 'flows.uses.one', 'flows.uses.other')}
                          </Badge>
                        ) : null}
                        {counts !== undefined && counts.used_by.length > 0 ? (
                          <Badge testId={`created-flow-used-by-${item.id}`} title={joinNames(counts.used_by, locale)} className="shrink-0 tabular-nums">
                            {t('flows.usedBy', { count: formatNumber(counts.used_by.length, locale) })}
                          </Badge>
                        ) : null}
                        {archived ? <Badge tone="warning" testId={`created-flow-archived-${item.id}`} className="shrink-0">{t('flows.archived')}</Badge> : null}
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
                        <span>{t('flows.open')}</span>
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
          aria-label={t('flows.templatesLabel')}
          className="space-y-3"
        >
          <SectionHeading
            title={t('flows.templates')}
            count={templates.length}
            countTestId="flows-templates-count"
          />

          <FlowTemplateGallery
            templates={templates}
            onUseTemplate={onUseTemplate}
            onDuplicateTemplate={onDuplicateTemplate}
            onExportTemplate={(tpl): void => {
              setExportModalGraph(tpl);
            }}
            onDeleteTemplate={onDeleteTemplate}
            updates={definitionUpdates.updates?.flow_templates}
            onInstallUpdate={(tpl, offer): Promise<void> => definitionUpdates.install('flow_template', offer, tpl.name)}
          />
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

      <DeleteImpactDialog
        target={deleteItem === null ? null : {
          kind: 'flow', id: deleteItem.id, name: deleteItem.name,
          // Never saved: the daemon has no copy, so nothing waits in Recently Deleted.
          permanent: !inDaemon(deleteItem.id),
          unsavedEdits: deleteItem.id === activeFlowId && activeFlowIsDirty,
        }}
        client={deleteItem !== null && inDaemon(deleteItem.id) ? retention : null}
        onCancel={(): void => { setDeleteItem(null); }}
        onConfirm={async (): Promise<void> => { if (deleteItem !== null) await onDeleteFlow(deleteItem.id); setDeleteItem(null); }}
      />

      <FlowConfirmModal
        isOpen={confirmState.open}
        action={modalAction}
        targetKind="flow"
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

      <AlertDialog open={notice !== null} onOpenChange={(open): void => { if (!open) setNotice(null); }}>
        {notice !== null ? (
          <AlertDialogContent testId="flow-tree-notice">
            <AlertDialogHeader>
              <AlertDialogTitle>{t(notice.kind === 'in_use' ? 'flows.cantDelete' : 'flows.isArchived', { name: notice.item.name })}</AlertDialogTitle>
              <AlertDialogDescription>{noticeText(notice, t, locale)}</AlertDialogDescription>
            </AlertDialogHeader>
            <AlertDialogFooter>
              {archiveFlow !== undefined ? (
                <Button variant="secondary" size="sm" testId="flow-tree-notice-archive" onClick={(): void => { void setFlowArchived(notice.item, notice.kind === 'in_use'); }}>
                  {notice.kind === 'in_use' ? t('flows.archiveInstead') : t('flows.bringBack')}
                </Button>
              ) : null}
              <Button variant="primary" size="sm" autoFocus testId="flow-tree-notice-ok" onClick={(): void => { setNotice(null); }}>{t('flows.ok')}</Button>
            </AlertDialogFooter>
          </AlertDialogContent>
        ) : null}
      </AlertDialog>

      <NewFlowModal
        isOpen={isNewFlowModalOpen}
        templates={templates}
        harnessClient={harnessClient}
        flows={savedFlows}
        onCreateFromFlows={onOpenCreatedFlow}
        onClose={(): void => {
          setIsNewFlowModalOpen(false);
        }}
        onCreateBlankFlow={(customName): void => {
          if (customName !== undefined && customName.trim().length > 0) {
            onOpenCreatedFlow(createBlankTurnAwareFlow(customName));
          } else {
            onCreateNewFlow();
          }
        }}
        onTemplateInstantiated={async (result): Promise<void> => {
          if (onTemplateInstantiated !== undefined) {
            await onTemplateInstantiated(result);
          }
          if (onRefreshFlows !== undefined) {
            await onRefreshFlows();
          }
          onOpenCreatedFlow(result.flow);
        }}
      />

      <FlowImportModal
        isOpen={isImportModalOpen}
        harnessClient={harnessClient}
        onClose={(): void => {
          setIsImportModalOpen(false);
        }}
        onImportValidatedFlow={async (
          config,
          graph,
          asTemplate,
        ): Promise<ImportFlowResult> => {
          // The daemon has taken the file: it is listed at once; a flow held for review is
          // opened by "Review in Flow" only.
          if (harnessClient?.importFlowConfigWithReport !== undefined) {
            const result = await harnessClient.importFlowConfigWithReport(
              config,
              asTemplate,
            );
            await onImportFlow?.(config, result.flow, asTemplate, !hasQuarantineItems(result.quarantine));
            return result;
          }
          if (harnessClient?.importFlowConfig !== undefined) {
            const importedGraph = await harnessClient.importFlowConfig(
              config,
              asTemplate,
            );
            const fallback = deriveQuarantineReportFromFlowConfig(
              config,
              importedGraph,
            );
            await onImportFlow?.(config, importedGraph, asTemplate, !hasQuarantineItems(fallback));
            return { flow: importedGraph, quarantine: fallback };
          }
          const fallback = deriveQuarantineReportFromFlowConfig(config, graph);
          if (!hasQuarantineItems(fallback)) {
            await onImportFlow?.(config, graph, asTemplate);
          }
          return { flow: graph, quarantine: fallback };
        }}
        onImportFlowBundle={importFlowTreeBundle === undefined ? undefined : async (bundle): Promise<BundledFlowImportResponse> => {
          // Every flow of the bundle is written; the root is listed now, the rest by the next read.
          const result = await importFlowTreeBundle(bundle);
          const root = bundle.flows.at(-1);
          if (root !== undefined) await onImportFlow?.(root, result.flow, false, false);
          await onRefreshFlows?.();
          return result;
        }}
        onOpenFlowInEditor={(flow, config, asTemplate): void => {
          setIsImportModalOpen(false);
          if (onImportFlow !== undefined && config !== undefined) {
            void onImportFlow(config, flow, asTemplate ?? false);
            return;
          }
          onOpenCreatedFlow(flow);
        }}
      />

      <FlowConfigModal
        isOpen={exportModalGraph !== null}
        graph={exportModalGraph ?? activeFlowGraph}
        harnessClient={harnessClient}
        onClose={(): void => {
          setExportModalGraph(null);
        }}
      />
    </div>
  );
}
