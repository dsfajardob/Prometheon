import { useCallback, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  AgentProfile,
  EdgeInteraction,
  EdgeKind,
  FlowGraph,
  FlowId,
  FlowNode,
  FlowSummary,
  PluginRegistry,
} from '@prometheon/contracts';
import { useFlowGraphStore } from '@prometheon/domain';
import { ErrorBanner } from '@prometheon/ui';
import { PanelLeftClose, PanelLeftOpen } from 'lucide-react';
import { FlowCanvas } from '../FlowCanvas';
import { LazyInspectorHost } from '../LazyInspectorHost';
import { WorkbenchToolbar } from '../WorkbenchToolbar';
import { FlowConfigModal } from './FlowConfigModal';
import { FlowGraphListView } from './FlowGraphListView';
import { FlowGraphPaletteSidebar } from './FlowGraphPaletteSidebar';
import type { FlowPaletteNodeKind } from './FlowGraphPaletteSidebar';
import { FlowTurnsStrip } from './FlowTurnsStrip';
import { FlowUpperTimelineHeader } from './FlowUpperTimelineHeader';
import {
  allocateNextPalettePosition,
  createPaletteFlowNode,
} from './paletteHelpers';

export interface DedicatedFlowGraphViewProps {
  readonly registry: PluginRegistry;
  readonly apiBaseUrl: string;
  readonly rosterAgents: readonly AgentProfile[];
  readonly savedFlows: readonly FlowSummary[];
  readonly edgeMode: EdgeKind;
  readonly edgeInteraction: EdgeInteraction;
  readonly activeTurnFilter: string | null;
  readonly hideTalkLines: boolean;
  readonly isSaving: boolean;
  readonly isStartingRun: boolean;
  readonly isCancellingRun: boolean;
  readonly isLoadingFlow: boolean;
  readonly selectedNode: FlowNode | null;
  readonly bannerTitle: string;
  readonly bannerMessages: readonly string[];
  readonly canDismissBanner: boolean;
  readonly onBackToFlows: () => void;
  readonly onChangeEdgeMode: (mode: EdgeKind) => void;
  readonly onChangeEdgeInteraction: (interaction: EdgeInteraction) => void;
  readonly onChangeTurnFilter: (turnId: string | null) => void;
  readonly onToggleHideTalkLines: () => void;
  readonly onSelectSavedFlow: (flowId: FlowId) => void;
  readonly onRefreshSavedFlows: () => void;
  readonly onSave: () => void;
  readonly onRun: () => void;
  readonly onCancel: () => void;
  readonly onCloseInspector: () => void;
  readonly onUpdateNode: (updated: FlowNode) => void;
  readonly onDeleteNode: (nodeId: string) => void;
  readonly onDismissBanner: () => void;
}

export function DedicatedFlowGraphView(
  props: DedicatedFlowGraphViewProps,
): ReactElement {
  const {
    registry,
    apiBaseUrl,
    rosterAgents,
    savedFlows,
    edgeMode,
    edgeInteraction,
    activeTurnFilter,
    hideTalkLines,
    isSaving,
    isStartingRun,
    isCancellingRun,
    isLoadingFlow,
    selectedNode,
    bannerTitle,
    bannerMessages,
    canDismissBanner,
    onBackToFlows,
    onChangeEdgeMode,
    onChangeEdgeInteraction,
    onChangeTurnFilter,
    onToggleHideTalkLines,
    onSelectSavedFlow,
    onRefreshSavedFlows,
    onSave,
    onRun,
    onCancel,
    onCloseInspector,
    onUpdateNode,
    onDeleteNode,
    onDismissBanner,
  } = props;

  const [isConfigModalOpen, setIsConfigModalOpen] = useState<boolean>(false);
  const [viewMode, setViewMode] = useState<'graph' | 'list'>('graph');
  const [isPaletteCollapsed, setIsPaletteCollapsed] = useState<boolean>(false);
  const [activeRoundFilter, setActiveRoundFilter] = useState<string | null>(
    null,
  );

  const flowId = useFlowGraphStore((state) => state.flowId);
  const flowName = useFlowGraphStore((state) => state.name);
  const flowDescription = useFlowGraphStore((state) => state.description);
  const flowUiMeta = useFlowGraphStore((state) => state.flowUiMeta);
  const nodes = useFlowGraphStore((state) => state.nodes);
  const edges = useFlowGraphStore((state) => state.edges);

  const effectiveRoundFilter =
    activeRoundFilter !== null &&
    (flowUiMeta?.rounds ?? []).some((round) => round.id === activeRoundFilter)
      ? activeRoundFilter
      : null;

  const handleSelectTurnFilter = useCallback(
    (turnId: string | null): void => {
      if (turnId !== null) {
        setActiveRoundFilter(null);
      }
      onChangeTurnFilter(turnId);
    },
    [onChangeTurnFilter],
  );

  const handleSelectRoundFilter = useCallback(
    (roundId: string | null): void => {
      setActiveRoundFilter(roundId);
      if (roundId !== null) {
        onChangeTurnFilter(null);
      }
    },
    [onChangeTurnFilter],
  );

  const currentGraph: FlowGraph = {
    id: flowId,
    name: flowName,
    description: flowDescription,
    nodes: [...nodes],
    edges: [...edges],
    ...(flowUiMeta !== null ? { ui_meta: flowUiMeta } : {}),
  };

  const handleAddPaletteNodeKind = useCallback(
    (kind: FlowPaletteNodeKind): void => {
      const storeState = useFlowGraphStore.getState();
      const position = allocateNextPalettePosition(storeState.nodes.length);
      const resolvedTurnId =
        activeTurnFilter ?? storeState.flowUiMeta?.turns[0]?.id ?? null;
      const createdNode = createPaletteFlowNode({
        registry,
        existingNodes: storeState.nodes,
        kind,
        position,
        turnId: resolvedTurnId,
        roundId: storeState.flowUiMeta?.active_round_id ?? null,
      });
      storeState.addNode(createdNode);
      storeState.selectNode(createdNode.id);
    },
    [activeTurnFilter, registry],
  );

  const handleAddPaletteAgent = useCallback(
    (agent: AgentProfile): void => {
      const storeState = useFlowGraphStore.getState();
      const position = allocateNextPalettePosition(storeState.nodes.length);
      const resolvedTurnId =
        activeTurnFilter ?? storeState.flowUiMeta?.turns[0]?.id ?? null;
      storeState.addAgentProfileNode(agent, position, resolvedTurnId);
    },
    [activeTurnFilter],
  );

  return (
    <div
      data-testid="dedicated-flow-graph-view"
      className="flex min-h-0 flex-1 flex-col overflow-hidden bg-[#0b0b0d]"
    >
      <WorkbenchToolbar
        edgeMode={edgeMode}
        edgeInteraction={edgeInteraction}
        showBottomRow={false}
        savedFlows={savedFlows}
        isSaving={isSaving}
        isStartingRun={isStartingRun}
        isCancellingRun={isCancellingRun}
        isLoadingFlow={isLoadingFlow}
        onBackToFlows={onBackToFlows}
        onOpenConfigModal={(): void => {
          setIsConfigModalOpen(true);
        }}
        onChangeEdgeMode={onChangeEdgeMode}
        onChangeEdgeInteraction={onChangeEdgeInteraction}
        onSelectSavedFlow={onSelectSavedFlow}
        onRefreshSavedFlows={onRefreshSavedFlows}
        onAddNodeKind={(kind): void => {
          handleAddPaletteNodeKind(kind);
        }}
        onSave={onSave}
        onRun={onRun}
        onCancel={onCancel}
      />

      <FlowUpperTimelineHeader
        activeTurnFilter={activeTurnFilter}
        onSelectTurn={handleSelectTurnFilter}
        activeRoundFilter={effectiveRoundFilter}
        onSelectRound={handleSelectRoundFilter}
      />

      <FlowTurnsStrip
        activeTurnFilter={activeTurnFilter}
        onChangeTurnFilter={handleSelectTurnFilter}
        activeRoundFilter={effectiveRoundFilter}
        onChangeRoundFilter={handleSelectRoundFilter}
        edgeMode={edgeMode}
        edgeInteraction={edgeInteraction}
        onChangeEdgeMode={onChangeEdgeMode}
        onChangeEdgeInteraction={onChangeEdgeInteraction}
        hideTalkLines={hideTalkLines}
        onToggleHideTalkLines={onToggleHideTalkLines}
        showRightViewControls
      />

      {bannerMessages.length > 0 ? (
        <div className="shrink-0 border-b border-zinc-800 bg-[#0b0b0d] px-3 py-2">
          <ErrorBanner
            title={bannerTitle}
            messages={bannerMessages}
            testId="workbench-error-banner"
            {...(canDismissBanner ? { onDismiss: onDismissBanner } : {})}
          />
        </div>
      ) : null}

      <main className="relative flex min-h-0 flex-1 overflow-hidden">
        {viewMode === 'graph' && !isPaletteCollapsed ? (
          <FlowGraphPaletteSidebar
            rosterAgents={rosterAgents}
            onAddNodeKind={handleAddPaletteNodeKind}
            onAddAgent={handleAddPaletteAgent}
          />
        ) : null}

        {viewMode === 'graph' ? (
          <button
            type="button"
            data-testid="flow-toggle-palette-sidebar"
            aria-label={
              isPaletteCollapsed
                ? 'Expand palette sidebar'
                : 'Collapse palette sidebar'
            }
            aria-expanded={!isPaletteCollapsed}
            title={
              isPaletteCollapsed
                ? 'Expand palette sidebar'
                : 'Collapse palette sidebar'
            }
            onClick={(): void => {
              setIsPaletteCollapsed((prev) => !prev);
            }}
            className="flex h-full w-5 shrink-0 cursor-pointer items-center justify-center border-r border-zinc-800/90 bg-[#101013] text-zinc-400 transition-colors hover:bg-zinc-900 hover:text-zinc-100"
          >
            {isPaletteCollapsed ? (
              <PanelLeftOpen className="h-3.5 w-3.5" aria-hidden="true" />
            ) : (
              <PanelLeftClose className="h-3.5 w-3.5" aria-hidden="true" />
            )}
          </button>
        ) : null}

        <div className="relative min-h-0 min-w-0 flex-1">
          {viewMode === 'graph' ? (
            <div className="absolute inset-0">
              <FlowCanvas
                registry={registry}
                edgeMode={edgeMode}
                edgeInteraction={edgeInteraction}
                activeTurnFilter={activeTurnFilter}
                activeRoundFilter={effectiveRoundFilter}
                hideTalkLines={hideTalkLines}
                paletteAgents={rosterAgents}
                onChangeTurnFilter={handleSelectTurnFilter}
                viewMode={viewMode}
                onChangeViewMode={setViewMode}
              />
            </div>
          ) : (
            <div className="absolute inset-0 overflow-auto">
              <FlowGraphListView
                rosterAgents={rosterAgents}
                activeTurnFilter={activeTurnFilter}
                onChangeViewMode={setViewMode}
                onAddAgent={handleAddPaletteAgent}
              />
            </div>
          )}
        </div>

        {selectedNode !== null ? (
          <LazyInspectorHost
            node={selectedNode}
            registry={registry}
            apiBaseUrl={apiBaseUrl}
            onClose={onCloseInspector}
            onUpdateNode={onUpdateNode}
            onDeleteNode={onDeleteNode}
          />
        ) : null}
      </main>

      <FlowConfigModal
        isOpen={isConfigModalOpen}
        graph={currentGraph}
        onClose={(): void => {
          setIsConfigModalOpen(false);
        }}
      />
    </div>
  );
}
