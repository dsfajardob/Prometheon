import { useCallback, useEffect, useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  AgentProfile,
  EdgeInteraction,
  EdgeKind,
  FlowGraph,
  FlowId,
  FlowNode,
  FlowSummary,
  FlowTurnDef,
  NodeId,
  PluginRegistry,
} from '@prometheon/contracts';
import { createStarterAgents, useFlowGraphStore } from '@prometheon/domain';
import { ErrorBanner, isEditableElementFocused } from '@prometheon/ui';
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
import { StepInspectorDrawer } from './StepInspectorDrawer';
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
  const [selectedStepSelection, setSelectedStepSelection] = useState<{
    readonly flowId: FlowId;
    readonly stepId: string;
  } | null>(null);

  const flowId = useFlowGraphStore((state) => state.flowId);
  const flowName = useFlowGraphStore((state) => state.name);
  const flowDescription = useFlowGraphStore((state) => state.description);
  const flowUiMeta = useFlowGraphStore((state) => state.flowUiMeta);
  const nodes = useFlowGraphStore((state) => state.nodes);
  const edges = useFlowGraphStore((state) => state.edges);

  const orderedSteps = useMemo<readonly FlowTurnDef[]>(
    () =>
      [...(flowUiMeta?.turns ?? [])].sort(
        (left, right) => left.order_index - right.order_index,
      ),
    [flowUiMeta],
  );

  const effectiveRoundFilter =
    activeRoundFilter !== null &&
    (flowUiMeta?.rounds ?? []).some((round) => round.id === activeRoundFilter)
      ? activeRoundFilter
      : null;

  const inspectableNode =
    selectedNode !== null &&
    !('Start' in selectedNode.kind) &&
    !('End' in selectedNode.kind)
      ? selectedNode
      : null;

  const selectedStepId =
    inspectableNode === null &&
    selectedStepSelection !== null &&
    selectedStepSelection.flowId === flowId
      ? selectedStepSelection.stepId
      : null;

  const selectedStep = useMemo<FlowTurnDef | null>(
    () =>
      selectedStepId !== null
        ? (orderedSteps.find((step) => step.id === selectedStepId) ?? null)
        : null,
    [orderedSteps, selectedStepId],
  );

  useEffect(() => {
    if (viewMode !== 'list') {
      return undefined;
    }
    function handleListKeyDown(event: globalThis.KeyboardEvent): void {
      if (isEditableElementFocused(event.target)) {
        return;
      }
      if (
        typeof document !== 'undefined' &&
        document.querySelector('[role="dialog"], [role="alertdialog"]') !== null
      ) {
        return;
      }
      const keyLower = event.key.toLowerCase();
      const hasPrimaryMod = (event.metaKey || event.ctrlKey) && !event.altKey;

      if (event.key === 'Escape' && inspectableNode !== null) {
        event.preventDefault();
        onCloseInspector();
        return;
      }
      if (hasPrimaryMod && keyLower === 's') {
        event.preventDefault();
        onSave();
        return;
      }
      if (hasPrimaryMod && !event.shiftKey && keyLower === 'z') {
        event.preventDefault();
        useFlowGraphStore.getState().undoGraphMutation();
        return;
      }
      if (hasPrimaryMod && keyLower === 'd' && inspectableNode !== null) {
        event.preventDefault();
        useFlowGraphStore.getState().duplicateNode(inspectableNode.id);
      }
    }

    window.addEventListener('keydown', handleListKeyDown);
    return (): void => {
      window.removeEventListener('keydown', handleListKeyDown);
    };
  }, [viewMode, inspectableNode, onCloseInspector, onSave]);

  const handleSelectStep = useCallback(
    (stepId: string | null): void => {
      if (stepId !== null) {
        useFlowGraphStore.getState().selectNode(null);
        setSelectedStepSelection({ flowId, stepId });
      } else {
        setSelectedStepSelection(null);
      }
    },
    [flowId],
  );

  const handleSelectTurnFilter = useCallback(
    (turnId: string | null): void => {
      if (turnId !== null) {
        setActiveRoundFilter(null);
      }
      onChangeTurnFilter(turnId);
    },
    [onChangeTurnFilter],
  );

  const handleTimelineSelectStep = useCallback(
    (turnId: string | null): void => {
      if (turnId !== null) {
        setActiveRoundFilter(null);
        useFlowGraphStore.getState().selectNode(null);
        setSelectedStepSelection({ flowId, stepId: turnId });
      } else {
        setSelectedStepSelection(null);
      }
      onChangeTurnFilter(turnId);
    },
    [flowId, onChangeTurnFilter],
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
        selectedStepId ??
        activeTurnFilter ??
        storeState.flowUiMeta?.turns[0]?.id ??
        null;
      setSelectedStepSelection(null);
      storeState.addAgentProfileNode(agent, position, resolvedTurnId);
    },
    [activeTurnFilter, selectedStepId],
  );

  const handleAddAgentToStep = useCallback(
    (stepId: string, preferredAgent?: AgentProfile): void => {
      const storeState = useFlowGraphStore.getState();
      const fallbackAgents =
        rosterAgents.length > 0 ? rosterAgents : createStarterAgents();
      const agent = preferredAgent ?? fallbackAgents[0];
      if (agent === undefined) {
        return;
      }
      const stepMembers = storeState.nodes.filter(
        (node) => node.ui_meta?.turn_id === stepId,
      );
      let candidateX = 480;
      let candidateY = 140;
      if (stepMembers.length > 0) {
        const bottomMost = stepMembers.reduce((best, node) =>
          node.position.y > best.position.y ? node : best,
        );
        candidateX = bottomMost.position.x;
        candidateY = bottomMost.position.y + 140;
      } else {
        const position = allocateNextPalettePosition(storeState.nodes.length);
        candidateX = position.x;
        candidateY = position.y;
      }
      setSelectedStepSelection(null);
      const created = storeState.addAgentProfileNode(
        agent,
        { x: candidateX, y: candidateY },
        stepId,
      );
      storeState.selectNode(created.id);
    },
    [rosterAgents],
  );

  const handleDeleteStep = useCallback(
    (stepId: string): void => {
      useFlowGraphStore.getState().removeFlowTurn(stepId);
      setSelectedStepSelection(null);
      if (activeTurnFilter === stepId) {
        onChangeTurnFilter(null);
      }
    },
    [activeTurnFilter, onChangeTurnFilter],
  );

  const handleSelectNodeFromStepDrawer = useCallback(
    (nodeId: NodeId): void => {
      setSelectedStepSelection(null);
      useFlowGraphStore.getState().selectNode(nodeId);
    },
    [],
  );

  return (
    <div
      data-testid="dedicated-flow-graph-view"
      className="flex min-h-0 flex-1 flex-col overflow-hidden bg-background text-foreground"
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
        selectedStepId={selectedStepId}
        onSelectTurn={handleTimelineSelectStep}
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

      <main className="relative flex min-h-0 flex-1 overflow-hidden">
        {bannerMessages.length > 0 ? (
          <div className="pointer-events-none absolute inset-x-0 top-3 z-40 flex justify-center px-4">
            <div className="pointer-events-auto w-full max-w-xl shadow-lg">
              <ErrorBanner
                title={bannerTitle}
                messages={bannerMessages}
                testId="workbench-error-banner"
                {...(canDismissBanner ? { onDismiss: onDismissBanner } : {})}
              />
            </div>
          </div>
        ) : null}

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
            className="flex h-full w-5 shrink-0 cursor-pointer items-center justify-center border-r border-border bg-sidebar text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground"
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
                selectedStepId={selectedStepId}
                activeRoundFilter={effectiveRoundFilter}
                hideTalkLines={hideTalkLines}
                paletteAgents={rosterAgents}
                onChangeTurnFilter={handleSelectTurnFilter}
                onSelectStep={handleSelectStep}
                viewMode={viewMode}
                onChangeViewMode={setViewMode}
                onSave={onSave}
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

        {inspectableNode !== null ? (
          <div className="max-xl:absolute max-xl:inset-y-0 max-xl:right-0 max-xl:z-30 max-xl:flex max-xl:shadow-2xl xl:contents">
            <LazyInspectorHost
              node={inspectableNode}
              registry={registry}
              apiBaseUrl={apiBaseUrl}
              onClose={onCloseInspector}
              onUpdateNode={onUpdateNode}
              onDeleteNode={onDeleteNode}
            />
          </div>
        ) : selectedStep !== null ? (
          <div className="max-xl:absolute max-xl:inset-y-0 max-xl:right-0 max-xl:z-30 max-xl:flex max-xl:shadow-2xl xl:contents">
            <StepInspectorDrawer
              step={selectedStep}
              orderedSteps={orderedSteps}
              nodes={nodes}
              edges={edges}
              rosterAgents={
                rosterAgents.length > 0 ? rosterAgents : createStarterAgents()
              }
              onClose={(): void => {
                setSelectedStepSelection(null);
              }}
              onSelectStep={(nextStepId): void => {
                handleSelectStep(nextStepId);
              }}
              onSelectNode={handleSelectNodeFromStepDrawer}
              onAddAgentToStep={handleAddAgentToStep}
              onDeleteStep={handleDeleteStep}
            />
          </div>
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
