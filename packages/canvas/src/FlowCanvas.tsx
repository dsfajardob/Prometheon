import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from 'react';
import type {
  DragEvent,
  MouseEvent as ReactMouseEvent,
  ReactElement,
  ReactNode,
} from 'react';
import { getFlowNodeAgentId } from '@prometheon/contracts';
import type {
  AgentId,
  AgentProfile,
  EdgeInteraction,
  EdgeKind,
  FlowEdge,
  FlowGraph,
  FlowNode,
  FlowRoundDef,
  FlowTurnDef,
  NodeId,
  NodePosition,
  PluginRegistry,
} from '@prometheon/contracts';
import {
  deriveEndTerminationTurnId,
  detectLoopExecutionGroups,
  getLoopParentMap,
  isLoopMemberEligible,
  shouldConfirm,
  singleKeyShortcutsEnabled,
  turnRoundFlowEngine,
  useAgentRosterStore,
  useAppSettingsStore,
  useFlowGraphStore,
  useRunTelemetryStore,
} from '@prometheon/domain';
import type {
  ExpandedPipeline,
  LoopExecutionGroup,
  NodePositionUpdate,
  TurnContainerLayout,
} from '@prometheon/domain';
import { FlowStepsProvider, resolveZoomDetailTier } from '@prometheon/nodes';
import {
  isDialogOpen,
  isEditableElementFocused,
  part,
  toast,
  useTheme,
} from '@prometheon/ui';
import {
  Background,
  Controls,
  MiniMap,
  ReactFlow,
  ReactFlowProvider,
} from '@xyflow/react';
import type {
  Connection,
  Edge,
  FitViewOptions,
  OnConnectEnd,
  OnConnectStart,
  OnEdgesChange,
  OnNodeDrag,
  OnNodesChange,
  ReactFlowInstance,
  Viewport,
} from '@xyflow/react';
import {
  BASE_GRAPH_SKIN,
  toolbarPanelPosition,
  useGraphSkin,
} from './flows/graphSkin';
import { ensureNodePluginRegistry } from './registry';
import { preloadInspectorsForNode } from './LazyInspectorHost';
import {
  FLOW_PALETTE_MIME_TYPE,
  allocateNextPalettePosition,
  createPaletteFlowNode,
  parseFlowPaletteDropPayload,
} from './flows/paletteHelpers';
import type {
  CardPopoverKind,
  FlowCanvasHeatMode,
  PrometheonFlowNode,
} from './flows/flowCanvasTypes';
import { useExpandedCanvasLayer } from './flows/useExpandedPipeline';
import type { OpenSubflow } from './flows/useExpandedPipeline';
import { motionDuration } from './settings/applySettings';
import {
  MULTI_DELETE_TOAST_MS,
  MULTI_SELECTION_KEYS,
  PRO_OPTIONS,
  SNAP_GRID,
  TURN_BG_PREFIX,
  VISUAL_END_EDGE_ID,
  VISUAL_PREFIX,
  say,
} from './flows/canvas/flowCanvasConstants';
import type {
  QuickAddItem,
  QuickAddState,
} from './flows/canvas/flowCanvasConstants';
import {
  allocateLoopStepNodeId,
  findContainingTurnId,
  getMiniMapNodeColor,
  handleCanvasConnection,
  isHandleCompatibleWithDragSource,
  isInternalVisualHandleId,
  resolveConnectionEdgeKind,
  toReactFlowEdge,
} from './flows/canvas/flowCanvasEdges';
import type {
  PortHandleCompatibilityCheck,
  ToReactFlowEdgeOptions,
} from './flows/canvas/flowCanvasEdges';
import {
  buildEffectiveTurnByNodeId,
  formatMacroSpinePayloadLabel,
} from './flows/canvas/flowCanvasConsultAndWireless';
import {
  applyFlowCanvasVisualState,
  buildFlowCanvasStructuralTopology,
  buildFlowCanvasTopology,
  findContainingLoopGroup,
  getActiveTurnIdsForNode,
  parseProjectedInstanceIdentity,
} from './flows/canvas/flowCanvasTopology';
import type {
  FlowCanvasStructuralTopology,
  FlowCanvasTopologyInput,
  FlowCanvasTopologyResult,
} from './flows/canvas/flowCanvasTopology';
import { EDGE_TYPES, NODE_TYPES } from './flows/canvas/FlowCanvasNodeTypes';
import {
  FlowCanvasDeleteConfirmDialog,
  FlowCanvasEdgeQuickBar,
  FlowCanvasEmptyOnboarding,
  FlowCanvasHud,
  FlowCanvasQuickAddPopover,
} from './flows/canvas/FlowCanvasOverlays';
import type { PendingLastInstanceDelete } from './flows/canvas/FlowCanvasOverlays';

export {
  buildFlowCanvasTopology,
  formatMacroSpinePayloadLabel,
  handleCanvasConnection,
  isHandleCompatibleWithDragSource,
  resolveConnectionEdgeKind,
  toReactFlowEdge,
};
export type {
  FlowCanvasTopologyInput,
  FlowCanvasTopologyResult,
  PortHandleCompatibilityCheck,
  ToReactFlowEdgeOptions,
};

export type {
  CardPopoverKind,
  FlowCanvasHeatMode,
  NodeConsultCandidateOption,
  NodeConsultPartnerEntry,
  NodeWirelessDataCandidate,
  NodeWirelessDataEntry,
  PrometheonFlowNode,
  PrometheonInputsGroupFlowNode,
  PrometheonInputsGroupNodeData,
  PrometheonLoopPackageFlowNode,
  PrometheonLoopPackageNodeData,
  PrometheonNodeData,
  PrometheonStandardFlowNode,
  PrometheonStandardNodeData,
  PrometheonTurnGroupFlowNode,
  PrometheonTurnGroupNodeData,
  PrometheonVisualLoopRouterFlowNode,
  PrometheonVisualLoopRouterNodeData,
} from './flows/flowCanvasTypes';

export interface FlowCanvasProps {
  readonly registry: PluginRegistry;
  readonly edgeMode: EdgeKind;
  readonly mode?: 'edit' | 'live' | undefined;
  readonly edgeInteraction?: EdgeInteraction | undefined;
  readonly activeTurnFilter?: string | null | undefined;
  readonly selectedStepId?: string | null | undefined;
  readonly activeRoundFilter?: string | null | undefined;
  readonly hideTalkLines?: boolean | undefined;
  readonly paletteAgents?: readonly AgentProfile[] | undefined;
  readonly onChangeTurnFilter?: ((turnId: string | null) => void) | undefined;
  readonly onSelectStep?: ((turnId: string | null) => void) | undefined;
  readonly viewMode?: 'graph' | 'list' | undefined;
  readonly onChangeViewMode?: ((mode: 'graph' | 'list') => void) | undefined;
  readonly onSave?: (() => void) | undefined;
  /** When provided, the HUD shows the "Connect with" (Output / Talk line / Loop back) control. */
  readonly onChangeEdgeMode?: ((mode: EdgeKind) => void) | undefined;
  readonly onChangeEdgeInteraction?:
    | ((interaction: EdgeInteraction) => void)
    | undefined;
  /** When provided, the HUD View menu offers a "Hide talk lines" toggle. */
  readonly onToggleHideTalkLines?: (() => void) | undefined;
  readonly fitViewSignal?: number | undefined;
  /** Optional ReactFlow fitView padding (e.g. to clear floating palette panels). */
  readonly fitViewPadding?: FitViewOptions['padding'] | undefined;
  readonly onSelectedNodeIdsChange?:
    | ((nodeIds: readonly NodeId[]) => void)
    | undefined;
  /** The flows its flow steps run, drawn open inside them (`useExpandedPipeline`). */
  readonly expandedPipeline?: ExpandedPipeline | null | undefined;
  readonly onOpenSubflow?: OpenSubflow | undefined;
}

const GRAPH_CONTROLS_PART_ATTRS = part('graph-controls');
const MINIMAP_PART_ATTRS = part('minimap');
const EMPTY_MEASURED_NODE_SIZES: ReadonlyMap<
  string,
  { readonly width: number; readonly height: number }
> = new Map();

function FlowCanvasInner(props: FlowCanvasProps): ReactElement {
  const {
    registry: rawRegistry,
    edgeMode,
    mode = 'edit',
    edgeInteraction,
    activeTurnFilter,
    selectedStepId,
    activeRoundFilter,
    hideTalkLines = false,
    paletteAgents,
    onChangeTurnFilter,
    onSelectStep,
    viewMode = 'graph',
    onChangeViewMode,
    onSave,
    onChangeEdgeMode,
    onChangeEdgeInteraction,
    onToggleHideTalkLines,
    fitViewSignal,
    fitViewPadding,
    onSelectedNodeIdsChange,
    expandedPipeline = null,
    onOpenSubflow,
  } = props;
  const registry = useMemo(
    () => ensureNodePluginRegistry(rawRegistry),
    [rawRegistry],
  );
  const isLiveMode = mode === 'live';

  const { resolvedTheme } = useTheme();
  const [isViewMenuOpen, setIsViewMenuOpen] = useState<boolean>(false);
  // The same problems the editor's header counts: the flow's diagnostics, step rules included.
  const graphValidationErrorCount = useFlowGraphStore(
    (state) => state.validationErrorCount,
  );

  const flowId = useFlowGraphStore((state) => state.flowId);
  const flowName = useFlowGraphStore((state) => state.name);
  const flowDescription = useFlowGraphStore((state) => state.description);
  const flowUiMeta = useFlowGraphStore((state) => state.flowUiMeta);
  const nodes = useFlowGraphStore((state) => state.nodes);
  const edges = useFlowGraphStore((state) => state.edges);
  const selectedNodeId = useFlowGraphStore((state) => state.selectedNodeId);
  const canUndo = useFlowGraphStore((state) => state.undoStack.length > 0);
  const canRedo = useFlowGraphStore((state) => state.redoStack.length > 0);
  const updateNodePosition = useFlowGraphStore(
    (state) => state.updateNodePosition,
  );
  const updateNodePositions = useFlowGraphStore(
    (state) => state.updateNodePositions,
  );
  const removeNode = useFlowGraphStore((state) => state.removeNode);
  const removeNodes = useFlowGraphStore((state) => state.removeNodes);
  const undoGraphMutation = useFlowGraphStore(
    (state) => state.undoGraphMutation,
  );
  const redoGraphMutation = useFlowGraphStore((state) => state.redoGraphMutation);
  const removeEdge = useFlowGraphStore((state) => state.removeEdge);
  const selectNode = useFlowGraphStore((state) => state.selectNode);
  const storeAgents = useAgentRosterStore((state) => state.agents);

  // Precomputed O(1) scalar prevents 30 Hz token/log updates from scanning nodesById or re-rendering FlowCanvas.
  const runningNodeIdsKey = useRunTelemetryStore(
    (state) => state.runningNodeIdsKey,
  );

  const runningNodeIds = useMemo<ReadonlySet<NodeId>>(
    () =>
      runningNodeIdsKey.length === 0
        ? new Set<NodeId>()
        : new Set<NodeId>(runningNodeIdsKey.split('\0')),
    [runningNodeIdsKey],
  );

  const [rfInstance, setRfInstance] =
    useState<ReactFlowInstance<PrometheonFlowNode> | null>(null);
  const [zoomPercent, setZoomPercent] = useState<number>(100);
  const [selectedEdgeSelection, setSelectedEdgeSelection] = useState<{
    readonly flowId: FlowNode['id'];
    readonly edgeId: string;
  } | null>(null);
  const [multiSelection, setMultiSelection] = useState<{
    readonly flowId: FlowNode['id'];
    readonly nodeIds: ReadonlySet<NodeId>;
  }>(() => ({ flowId: '', nodeIds: new Set() }));
  const [pendingMultiDeleteIds, setPendingMultiDeleteIds] = useState<
    readonly NodeId[]
  >([]);
  const [pendingLastInstanceDelete, setPendingLastInstanceDelete] = useState<{ readonly nodeId: NodeId; readonly label: string; readonly isMultiTurn: boolean } | null>(null);
  const [hoveredNodeTarget, setHoveredNodeTarget] = useState<{ readonly flowId: FlowNode['id']; readonly logicalNodeId: NodeId; readonly agentId: AgentId | null } | null>(null);
  const [dropTargetTurnState, setDropTargetTurnState] = useState<{ readonly flowId: FlowNode['id']; readonly turnId: string } | null>(null);
  const [liveInstanceDrag, setLiveInstanceDrag] = useState<{ readonly flowId: FlowNode['id']; readonly positions: ReadonlyMap<string, NodePosition> }>(() => ({ flowId: '', positions: new Map() }));
  const [selectedInstanceTarget, setSelectedInstanceTarget] = useState<{ readonly flowId: FlowNode['id']; readonly instanceId: string; readonly logicalNodeId: NodeId; readonly turnId: string | null } | null>(null);
  const [heatMode, setHeatMode] = useState<FlowCanvasHeatMode>('none');
  const [focusedConsultTarget, setFocusedConsultTarget] = useState<{
    readonly flowId: FlowNode['id'];
    readonly agentId: AgentId | null;
    readonly agentName: string;
  } | null>(null);
  const [openCardPopoverState, setOpenCardPopoverState] = useState<{
    readonly flowId: FlowNode['id'];
    readonly nodeId: NodeId;
    readonly kind: CardPopoverKind;
  } | null>(null);
  const [openStepOutputState, setOpenStepOutputState] = useState<{
    readonly flowId: FlowNode['id'];
    readonly turnId: string;
  } | null>(null);
  const [quickAddOverlay, setQuickAddOverlay] = useState<{
    readonly flowId: FlowNode['id'];
    readonly state: QuickAddState;
  } | null>(null);
  const quickAddNonceRef = useRef<number>(0);
  const [liveTurnDrag, setLiveTurnDrag] = useState<{
    readonly flowId: FlowNode['id'];
    readonly positions: ReadonlyMap<string, NodePosition>;
  }>(() => ({ flowId: '', positions: new Map() }));
  const [flowCheckNotice, setFlowCheckNotice] = useState<{
    readonly flowId: FlowNode['id'];
    readonly label: string;
  } | null>(null);

  const activeFlowCheckLabel =
    flowCheckNotice !== null && flowCheckNotice.flowId === flowId
      ? flowCheckNotice.label
      : null;

  const selectedEdgeId =
    selectedEdgeSelection !== null && selectedEdgeSelection.flowId === flowId
      ? selectedEdgeSelection.edgeId
      : null;

  const setSelectedEdgeId = useCallback(
    (edgeId: string | null): void => {
      setSelectedEdgeSelection(
        edgeId === null ? null : { flowId, edgeId },
      );
    },
    [flowId],
  );

  const multiSelectedNodeIds = useMemo<ReadonlySet<NodeId>>(
    () =>
      multiSelection.flowId === flowId ? multiSelection.nodeIds : new Set(),
    [multiSelection, flowId],
  );

  const clearMultiSelection = useCallback((): void => {
    setMultiSelection((prev) =>
      prev.nodeIds.size === 0 ? prev : { flowId, nodeIds: new Set() },
    );
  }, [flowId]);

  const quickAddState =
    quickAddOverlay !== null && quickAddOverlay.flowId === flowId
      ? quickAddOverlay.state
      : null;

  const setQuickAddState = useCallback(
    (nextState: QuickAddState | null): void => {
      setQuickAddOverlay(
        nextState === null ? null : { flowId, state: nextState },
      );
    },
    [flowId],
  );

  const liveTurnPositions = useMemo<ReadonlyMap<string, NodePosition>>(
    () =>
      liveTurnDrag.flowId === flowId ? liveTurnDrag.positions : new Map(),
    [liveTurnDrag, flowId],
  );
  const liveInstancePositions = useMemo<ReadonlyMap<string, NodePosition>>(
    () => (liveInstanceDrag.flowId === flowId ? liveInstanceDrag.positions : new Map()),
    [liveInstanceDrag, flowId],
  );
  const activeDropTargetTurnId = dropTargetTurnState?.flowId === flowId ? dropTargetTurnState.turnId : null;
  const activeHoveredLogicalNodeId = hoveredNodeTarget?.flowId === flowId ? hoveredNodeTarget.logicalNodeId : null;
  const activeHoveredAgentId = hoveredNodeTarget?.flowId === flowId ? hoveredNodeTarget.agentId : null;
  const activeSelectedInstanceTarget = selectedInstanceTarget?.flowId === flowId ? selectedInstanceTarget : null;
  const zoomTier = resolveZoomDetailTier(zoomPercent / 100);

  const [internalFocusedTurn, setInternalFocusedTurn] = useState<{
    readonly flowId: string;
    readonly turnId: string | null;
  }>({ flowId: '', turnId: null });
  const effectiveTurnFilter =
    activeTurnFilter !== undefined
      ? activeTurnFilter
      : internalFocusedTurn.flowId === flowId
        ? internalFocusedTurn.turnId
        : null;

  const canvasContainerRef = useRef<HTMLDivElement | null>(null);
  const prevTurnFilterRef = useRef<string | null | undefined>(effectiveTurnFilter);
  const prevRoundFilterRef = useRef<string | null | undefined>(
    activeRoundFilter,
  );

  const clearConnectCompatibilityDom = useCallback((): void => {
    const container = canvasContainerRef.current;
    if (container === null) {
      return;
    }
    container.removeAttribute('data-connecting');
    container.querySelector('.react-flow')?.removeAttribute('data-connecting');
    const marked = container.querySelectorAll<HTMLElement>(
      '[data-port-compatible]',
    );
    for (const el of marked) {
      el.removeAttribute('data-port-compatible');
    }
  }, []);

  useEffect(() => {
    return (): void => {
      clearConnectCompatibilityDom();
    };
  }, [clearConnectCompatibilityDom]);

  // Attach theme contract `data-part` attributes onto ReactFlow's Controls and MiniMap panels
  // because `@xyflow/react` does not forward arbitrary `data-*` props to its inner `<Panel>` DOM.
  useLayoutEffect(() => {
    const container = canvasContainerRef.current;
    if (container === null) {
      return;
    }
    const applyPart = (
      selector: string,
      attrs: { readonly 'data-part': string },
    ): void => {
      const element = container.querySelector(selector);
      if (element !== null) {
        element.setAttribute('data-part', attrs['data-part']);
      }
    };
    applyPart('.react-flow__controls', GRAPH_CONTROLS_PART_ATTRS);
    applyPart('.react-flow__minimap', MINIMAP_PART_ATTRS);
  }, []);

  const deleteSingleWorkingNode = useCallback(
    (nodeId: NodeId, instanceTurnId?: string | null): void => {
      const store = useFlowGraphStore.getState();
      const target = store.nodes.find((e) => e.id === nodeId);
      if (target === undefined || 'Start' in target.kind || 'End' in target.kind) return;
      const validTurnIds = new Set<string>((store.flowUiMeta?.turns ?? []).map((turn) => turn.id));
      const activeTurnIds = getActiveTurnIdsForNode(target, validTurnIds);
      if (activeTurnIds.length >= 2 && instanceTurnId != null && activeTurnIds.includes(instanceTurnId)) {
        store.moveNodeInstanceToTurn(target.id, null, instanceTurnId);
        setSelectedInstanceTarget(null); clearMultiSelection();
        toast.info(say('flowCanvas.removedInstance'), { action: { label: say('flowGraph.toolbar.undo'), onClick: (): void => { useFlowGraphStore.getState().undoGraphMutation(); } } });
        return;
      }
      if (('Agent' in target.kind || 'Harness' in target.kind) && (activeTurnIds.length >= 1 || (target.ui_meta?.turn_id?.trim() ?? '').length > 0)) {
        setPendingLastInstanceDelete({ nodeId: target.id, label: target.label, isMultiTurn: (target.ui_meta?.turn_tasks?.length ?? 0) >= 1 });
        return;
      }
      removeNode(nodeId); setSelectedInstanceTarget(null); clearMultiSelection();
      toast.info(say('flowCanvas.nodeDeleted'), { action: { label: say('flowGraph.toolbar.undo'), onClick: (): void => { useFlowGraphStore.getState().undoGraphMutation(); } } });
    },
    [removeNode, clearMultiSelection],
  );

  /** Several nodes at once: canvas undo brings them back, so the dialog asks only while that confirmation is on (D-069). */
  const deleteWorkingNodes = useCallback(
    (ids: readonly NodeId[], askFirst: boolean): void => {
      if (askFirst && shouldConfirm('delete_nodes', useAppSettingsStore.getState().settings)) { setPendingMultiDeleteIds(ids); return; }
      setPendingMultiDeleteIds([]); clearMultiSelection();
      const count = removeNodes(ids);
      if (count === 0) return;
      // The toast's Undo reverts this delete only: once the flow changes, or another edit or an
      // undo moves the history, the toast closes and its Undo does nothing.
      const atDelete = useFlowGraphStore.getState();
      const flowAtDelete = atDelete.flowId;
      const depthAtDelete = atDelete.undoStack.length;
      const snapshotAtDelete = atDelete.undoStack[depthAtDelete - 1];
      const stillThisDelete = (state: typeof atDelete): boolean =>
        state.flowId === flowAtDelete && state.undoStack.length === depthAtDelete && state.undoStack[depthAtDelete - 1] === snapshotAtDelete;
      let stopWatching = (): void => undefined;
      const toastId = toast.info(say(count === 1 ? 'flowCanvas.nodesDeleted.one' : 'flowCanvas.nodesDeleted.other', { n: String(count) }), {
        durationMs: MULTI_DELETE_TOAST_MS,
        action: {
          label: say('flowGraph.toolbar.undo'),
          onClick: (): void => {
            stopWatching();
            if (stillThisDelete(useFlowGraphStore.getState())) useFlowGraphStore.getState().undoGraphMutation();
          },
        },
      });
      const unsubscribe = useFlowGraphStore.subscribe((state) => {
        if (!stillThisDelete(state)) { stopWatching(); toast.dismiss(toastId); }
      });
      const expiry = setTimeout(() => { stopWatching(); }, MULTI_DELETE_TOAST_MS);
      stopWatching = (): void => { unsubscribe(); clearTimeout(expiry); };
    },
    [removeNodes, clearMultiSelection],
  );

  const currentGraph = useMemo<FlowGraph>(
    () => ({
      id: flowId,
      name: flowName,
      description: flowDescription,
      nodes: [...nodes],
      edges: [...edges],
      ...(flowUiMeta !== null ? { ui_meta: flowUiMeta } : {}),
    }),
    [flowId, flowName, flowDescription, nodes, edges, flowUiMeta],
  );

  const hasWorkingNodes = useMemo<boolean>(
    () =>
      nodes.some(
        (node) => !('Start' in node.kind) && !('End' in node.kind),
      ),
    [nodes],
  );

  // Defer O(N log N) overlap detection off 60 Hz drag frames: freeze during active drag
  // and recompute immediately on drag-end or any non-drag structural/programmatic edit.
  const [dragOverlayState, setDragOverlayState] = useState<{
    readonly flowId: FlowNode['id'];
    readonly active: boolean;
    readonly frozenOverlap: boolean;
  }>({ flowId: '', active: false, frozenOverlap: false });

  const isActivelyDragging =
    dragOverlayState.active && dragOverlayState.flowId === flowId;

  const hasOverlap = useMemo<boolean>(
    () =>
      isActivelyDragging
        ? dragOverlayState.frozenOverlap
        : turnRoundFlowEngine.hasNodeCardOverlap(currentGraph),
    [isActivelyDragging, dragOverlayState.frozenOverlap, currentGraph],
  );

  const hasOverlapRef = useRef<boolean>(hasOverlap);
  useLayoutEffect(() => {
    hasOverlapRef.current = hasOverlap;
  }, [hasOverlap]);

  const turnContainers = useMemo<readonly TurnContainerLayout[]>(
    () => turnRoundFlowEngine.computeTurnGroupContainers(currentGraph),
    [currentGraph],
  );

  const endTerminationTurnId = useMemo<string | null>(
    () => deriveEndTerminationTurnId(currentGraph),
    [currentGraph],
  );

  const activeRound = useMemo<FlowRoundDef | null>(() => {
    if (activeRoundFilter === undefined || activeRoundFilter === null) {
      return null;
    }
    return (
      flowUiMeta?.rounds?.find((round) => round.id === activeRoundFilter) ??
      null
    );
  }, [activeRoundFilter, flowUiMeta]);

  const roundTurnSet = useMemo<ReadonlySet<string>>(
    () => new Set(activeRound?.turn_ids ?? []),
    [activeRound],
  );

  const availableAgents = useMemo<readonly AgentProfile[]>(
    () => paletteAgents ?? storeAgents,
    [paletteAgents, storeAgents],
  );

  // Auto-frame viewport on flow load or instance initialization
  const fitPaddingRef = useRef<NonNullable<FitViewOptions['padding']>>(fitViewPadding ?? 0.16);
  useEffect(() => {
    fitPaddingRef.current = fitViewPadding ?? 0.16;
  }, [fitViewPadding]);

  useEffect(() => {
    if (
      flowId.length === 0 ||
      rfInstance === null ||
      typeof rfInstance.fitView !== 'function'
    ) {
      return;
    }
    void rfInstance.fitView({ padding: fitPaddingRef.current, duration: motionDuration(220) });
  }, [rfInstance, flowId]);

  // Auto-frame viewport when effectiveTurnFilter changes
  useEffect(() => {
    const previous = prevTurnFilterRef.current;
    prevTurnFilterRef.current = effectiveTurnFilter;

    if (rfInstance === null || typeof rfInstance.fitView !== 'function') {
      return;
    }

    if (effectiveTurnFilter !== undefined && effectiveTurnFilter !== null) {
      void rfInstance.fitView({
        nodes: [{ id: `${TURN_BG_PREFIX}${effectiveTurnFilter}` }],
        padding: 0.25,
        duration: motionDuration(240),
      });
    } else if (
      previous !== undefined &&
      previous !== null &&
      activeRound === null
    ) {
      void rfInstance.fitView({ padding: fitPaddingRef.current, duration: motionDuration(220) });
    }
  }, [rfInstance, effectiveTurnFilter, activeRound]);

  // Auto-frame viewport when activeRoundFilter changes
  useEffect(() => {
    const previous = prevRoundFilterRef.current;
    prevRoundFilterRef.current = activeRoundFilter;

    if (rfInstance === null || typeof rfInstance.fitView !== 'function') {
      return;
    }

    if (
      activeRoundFilter !== undefined &&
      activeRoundFilter !== null &&
      activeRound !== null
    ) {
      const targetNodes = activeRound.turn_ids.map((turnId) => ({
        id: `${TURN_BG_PREFIX}${turnId}`,
      }));
      if (targetNodes.length > 0) {
        void rfInstance.fitView({
          nodes: targetNodes,
          padding: 0.24,
          duration: motionDuration(240),
        });
      }
    } else if (
      previous !== undefined &&
      previous !== null &&
      (effectiveTurnFilter === undefined || effectiveTurnFilter === null)
    ) {
      void rfInstance.fitView({ padding: fitPaddingRef.current, duration: motionDuration(220) });
    }
  }, [rfInstance, activeRoundFilter, activeRound, effectiveTurnFilter]);

  const loopGroups = useMemo<readonly LoopExecutionGroup[]>(
    () => detectLoopExecutionGroups(nodes, edges),
    [nodes, edges],
  );

  const loopGroupByControllerId = useMemo<
    ReadonlyMap<NodeId, LoopExecutionGroup>
  >(() => {
    const map = new Map<NodeId, LoopExecutionGroup>();
    for (const group of loopGroups) {
      map.set(group.loopNodeId, group);
    }
    return map;
  }, [loopGroups]);

  const loopParentMap = useMemo<ReadonlyMap<NodeId, LoopExecutionGroup>>(
    () => getLoopParentMap(loopGroups),
    [loopGroups],
  );

  const internalLoopEdgeIds = useMemo<ReadonlySet<string>>(() => {
    const set = new Set<string>();
    for (const group of loopGroups) {
      for (const edgeId of group.internalEdgeIds) {
        set.add(edgeId);
      }
    }
    return set;
  }, [loopGroups]);

  const handleAddStepInsideLoop = useCallback(
    (loopNodeId: NodeId): void => {
      const state = useFlowGraphStore.getState();
      const nextId = allocateLoopStepNodeId(state.nodes);
      const groups = detectLoopExecutionGroups(state.nodes, state.edges);
      const targetGroup = groups.find(
        (group) => group.loopNodeId === loopNodeId,
      );
      const nextStepNumber = (targetGroup?.memberNodeIds.length ?? 0) + 1;
      const created = registry.nodes.Agent.createDefaultNode(nextId, {
        x: 0,
        y: 0,
      });
      const stepNode: FlowNode = {
        ...created,
        label: `Loop Step ${String(nextStepNumber)}`,
      };
      state.addStepInsideLoop(loopNodeId, stepNode);
    },
    [registry],
  );

  const handleSelectTurn = useCallback(
    (turnId: string): void => {
      selectNode(null);
      clearMultiSelection();
      setSelectedEdgeId(null);
      setQuickAddState(null);
      if (onSelectStep !== undefined) {
        onSelectStep(selectedStepId === turnId ? null : turnId);
      }
      if (onChangeTurnFilter !== undefined) {
        onChangeTurnFilter(effectiveTurnFilter === turnId ? null : turnId);
        return;
      }
      setInternalFocusedTurn((prev) => ({
        flowId,
        turnId:
          prev.flowId === flowId && prev.turnId === turnId ? null : turnId,
      }));
      if (
        onSelectStep === undefined &&
        rfInstance !== null &&
        typeof rfInstance.fitView === 'function'
      ) {
        void rfInstance.fitView({
          nodes: [{ id: `${TURN_BG_PREFIX}${turnId}` }],
          padding: 0.25,
          duration: motionDuration(240),
        });
      }
    },
    [
      selectNode,
      clearMultiSelection,
      setSelectedEdgeId,
      setQuickAddState,
      onSelectStep,
      selectedStepId,
      onChangeTurnFilter,
      effectiveTurnFilter,
      flowId,
      rfInstance,
    ],
  );

  const handleRenameTurn = useCallback(
    (turnId: string, nextTitle: string): string | null =>
      // The store decides; its refusal goes back to the frame's name field.
      isLiveMode ? null : useFlowGraphStore.getState().renameFlowTurn(turnId, nextTitle),
    [isLiveMode],
  );

  const handleAddAgentToTurn = useCallback(
    (turnId: string): void => {
      if (isLiveMode) {
        return;
      }
      const storeState = useFlowGraphStore.getState();
      const agent = availableAgents[0];
      if (agent === undefined) {
        return;
      }
      const turnMembers = storeState.nodes.filter(
        (node) => node.ui_meta?.turn_id === turnId,
      );
      const layout = turnContainers.find((entry) => entry.turn.id === turnId);
      let candidateX = layout !== undefined ? layout.x + 36 : 160;
      let candidateY = layout !== undefined ? layout.y + 64 : 160;
      if (turnMembers.length > 0) {
        const rightmost = turnMembers.reduce((best, node) =>
          node.position.x > best.position.x ? node : best,
        );
        candidateX = rightmost.position.x + 252;
        candidateY = rightmost.position.y;
      }
      let guard = 0;
      while (
        guard < 24 &&
        storeState.nodes.some(
          (node) =>
            Math.abs(node.position.x - candidateX) < 232 &&
            Math.abs(node.position.y - candidateY) < 120,
        )
      ) {
        candidateY += 136;
        guard += 1;
      }

      const created = storeState.addAgentProfileNode(
        agent,
        { x: candidateX, y: candidateY },
        turnId,
      );
      storeState.selectNode(created.id);
      clearMultiSelection();
      setSelectedEdgeId(null);
    },
    [
      isLiveMode,
      availableAgents,
      turnContainers,
      clearMultiSelection,
      setSelectedEdgeId,
    ],
  );

  const selectedFlowNode = useMemo<FlowNode | null>(
    () =>
      selectedNodeId !== null
        ? (nodes.find((node) => node.id === selectedNodeId) ?? null)
        : null,
    [nodes, selectedNodeId],
  );

  const activeConsultTarget =
    focusedConsultTarget !== null && focusedConsultTarget.flowId === flowId
      ? focusedConsultTarget
      : null;

  const openCardPopover = useMemo<
    { readonly nodeId: NodeId; readonly kind: CardPopoverKind } | null
  >(
    () =>
      openCardPopoverState !== null && openCardPopoverState.flowId === flowId
        ? {
            nodeId: openCardPopoverState.nodeId,
            kind: openCardPopoverState.kind,
          }
        : null,
    [openCardPopoverState, flowId],
  );

  const openStepOutputTurnId =
    openStepOutputState !== null && openStepOutputState.flowId === flowId
      ? openStepOutputState.turnId
      : null;

  const handleStepOutputPopoverOpenChange = useCallback(
    (turnId: string, open: boolean): void => {
      setOpenStepOutputState((prev) => {
        if (open) {
          setOpenCardPopoverState(null);
          return { flowId, turnId };
        }
        if (
          prev !== null &&
          prev.flowId === flowId &&
          prev.turnId === turnId
        ) {
          return null;
        }
        return prev;
      });
    },
    [flowId],
  );

  const handleCardPopoverOpenChange = useCallback(
    (nodeId: NodeId, kind: CardPopoverKind, open: boolean): void => {
      setOpenCardPopoverState((prev) => {
        if (open) {
          setOpenStepOutputState(null);
          return { flowId, nodeId, kind };
        }
        if (
          prev !== null &&
          prev.flowId === flowId &&
          prev.nodeId === nodeId &&
          prev.kind === kind
        ) {
          return null;
        }
        return prev;
      });
    },
    [flowId],
  );

  const handleFocusDataNode = useCallback(
    (targetNodeId: NodeId, summaryLabel: string): void => {
      setSelectedEdgeId(null);
      setQuickAddState(null);
      setOpenCardPopoverState(null);
      setFocusedConsultTarget(null);
      clearMultiSelection();
      selectNode(targetNodeId);
      setFlowCheckNotice({
        flowId,
        label: summaryLabel,
      });
    },
    [
      setSelectedEdgeId,
      setQuickAddState,
      clearMultiSelection,
      selectNode,
      flowId,
    ],
  );

  const handleFocusConsultPartner = useCallback(
    (
      sourceNodeId: NodeId,
      agentId: AgentId | null,
      agentName: string,
      targetNodeIds: readonly NodeId[],
      turnAppearanceCount: number,
    ): void => {
      const turnCount = agentId !== null ? Math.max(1, turnAppearanceCount) : 1;
      const noticeLabel =
        agentId !== null
          ? turnCount === 1
            ? say('flowCanvas.sameAgent.one', { agent: agentName })
            : say('flowCanvas.sameAgent.other', { agent: agentName, n: String(turnCount) })
          : say('flowCanvas.consultPartner', { agent: agentName });

      setSelectedEdgeId(null);
      setQuickAddState(null);
      setOpenCardPopoverState(null);
      clearMultiSelection();
      selectNode(null);
      setFocusedConsultTarget({
        flowId,
        agentId,
        agentName,
      });
      setFlowCheckNotice({
        flowId,
        label: noticeLabel,
      });

      if (rfInstance !== null && typeof rfInstance.fitView === 'function') {
        const focusIds = new Set<NodeId>([sourceNodeId, ...targetNodeIds]);
        if (agentId !== null) {
          for (const entry of useFlowGraphStore.getState().nodes) {
            if (getFlowNodeAgentId(entry) === agentId) {
              focusIds.add(entry.id);
            }
          }
        }
        if (focusIds.size > 1) {
          void rfInstance.fitView({
            nodes: [...focusIds].map((id) => ({ id })),
            padding: 0.25,
            duration: motionDuration(240),
          });
        }
      }
    },
    [
      setSelectedEdgeId,
      setQuickAddState,
      clearMultiSelection,
      selectNode,
      flowId,
      rfInstance,
    ],
  );

  const highlightedAgentId = useMemo<AgentId | null>(() => {
    const selectedAgentId =
      selectedFlowNode !== null ? (getFlowNodeAgentId(selectedFlowNode) ?? '') : '';
    if (selectedAgentId.length > 0) {
      return selectedAgentId;
    }
    return activeConsultTarget?.agentId ?? null;
  }, [selectedFlowNode, activeConsultTarget]);

  const highlightedConsultNameLower = useMemo<string | null>(() => {
    if (
      selectedFlowNode !== null &&
      getFlowNodeAgentId(selectedFlowNode) !== null
    ) {
      return null;
    }
    if (
      activeConsultTarget !== null &&
      activeConsultTarget.agentId === null &&
      activeConsultTarget.agentName.trim().length > 0
    ) {
      return activeConsultTarget.agentName.trim().toLowerCase();
    }
    return null;
  }, [selectedFlowNode, activeConsultTarget]);

  const graphSkin = useGraphSkin();

  // Stage 1 (PERF-003): structural projection memoized ONLY on structural graph/agent/skin state.
  // Hover, selection, popovers, zoom, and live drag do NOT re-run consult/wireless/pipeline/spine builds.
  const structuralTopology = useMemo<FlowCanvasStructuralTopology>(
    () =>
      buildFlowCanvasStructuralTopology({
        graph: currentGraph,
        turnContainers,
        endTerminationTurnId,
        loopGroups,
        loopGroupByControllerId,
        loopParentMap,
        internalLoopEdgeIds,
        availableAgents,
        registry,
        skin: graphSkin,
      }),
    [
      currentGraph,
      turnContainers,
      endTerminationTurnId,
      loopGroups,
      loopGroupByControllerId,
      loopParentMap,
      internalLoopEdgeIds,
      availableAgents,
      registry,
      graphSkin,
    ],
  );

  // Stage 2 (PERF-003): lightweight transient visual overlay + lazy O(N) open-popover candidates.
  const topology = useMemo<FlowCanvasTopologyResult>(
    () =>
      applyFlowCanvasVisualState(structuralTopology, {
        liveTurnPositions,
        selectedNodeId,
        selectedNodeIds: multiSelectedNodeIds,
        runningNodeIds,
        selectedEdgeId,
        highlightedAgentId,
        highlightedConsultNameLower,
        openCardPopover: isLiveMode ? null : openCardPopover,
        openStepOutputTurnId: isLiveMode ? null : openStepOutputTurnId,
        activeEdgeInteraction: edgeInteraction,
        activeTurnFilter: effectiveTurnFilter,
        selectedStepId,
        activeRound,
        roundTurnSet,
        hideTalkLines,
        heatMode,
        isReadOnly: isLiveMode,
        zoomTier,
        dropTargetTurnId: activeDropTargetTurnId,
        hoveredLogicalNodeId: activeHoveredLogicalNodeId,
        hoveredAgentId: activeHoveredAgentId,
        liveInstancePositions,
        onAddStepInsideLoop: isLiveMode ? undefined : handleAddStepInsideLoop,
        onSelectTurn: handleSelectTurn,
        onAddAgentToTurn: isLiveMode ? undefined : handleAddAgentToTurn,
        onRenameTurn: isLiveMode ? undefined : handleRenameTurn,
        onStepOutputPopoverOpenChange: isLiveMode
          ? undefined
          : handleStepOutputPopoverOpenChange,
        onCardPopoverOpenChange: isLiveMode
          ? undefined
          : handleCardPopoverOpenChange,
        onFocusDataNode: handleFocusDataNode,
        onFocusConsultPartner: handleFocusConsultPartner,
      }),
    [
      structuralTopology,
      liveTurnPositions,
      selectedNodeId,
      multiSelectedNodeIds,
      runningNodeIds,
      selectedEdgeId,
      highlightedAgentId,
      highlightedConsultNameLower,
      openCardPopover,
      openStepOutputTurnId,
      edgeInteraction,
      effectiveTurnFilter,
      selectedStepId,
      activeRound,
      roundTurnSet,
      hideTalkLines,
      heatMode,
      isLiveMode,
      zoomTier,
      activeDropTargetTurnId,
      activeHoveredLogicalNodeId,
      activeHoveredAgentId,
      liveInstancePositions,
      handleAddStepInsideLoop,
      handleSelectTurn,
      handleAddAgentToTurn,
      handleRenameTurn,
      handleStepOutputPopoverOpenChange,
      handleCardPopoverOpenChange,
      handleFocusDataNode,
      handleFocusConsultPartner,
    ],
  );

  useEffect(() => {
    if (onSelectedNodeIdsChange === undefined) return;
    const combined = new Set<NodeId>(multiSelectedNodeIds);
    if (selectedNodeId !== null) combined.add(selectedNodeId);
    onSelectedNodeIdsChange([...combined]);
  }, [multiSelectedNodeIds, onSelectedNodeIdsChange, selectedNodeId]);

  // The canvas is fully controlled from the flow store, so React Flow's measured node
  // sizes are fed back here. Scoped by flowId so switching flows drops stale entries.
  const [measuredNodeSizesState, setMeasuredNodeSizesState] = useState<{
    readonly flowId: FlowNode['id'];
    readonly sizes: ReadonlyMap<string, { readonly width: number; readonly height: number }>;
  }>(() => ({ flowId: '', sizes: EMPTY_MEASURED_NODE_SIZES }));
  const measuredNodeSizes =
    measuredNodeSizesState.flowId === flowId
      ? measuredNodeSizesState.sizes
      : EMPTY_MEASURED_NODE_SIZES;

  const expandedLayer = useExpandedCanvasLayer(expandedPipeline, registry, zoomTier, onOpenSubflow);
  const rfNodes = useMemo<PrometheonFlowNode[]>(
    () =>
      expandedLayer.nodes(topology.rfNodes).map((node) => {
        const size = measuredNodeSizes.get(node.id);
        return size === undefined
          ? node
          : { ...node, measured: { width: size.width, height: size.height } };
      }),
    [expandedLayer, topology, measuredNodeSizes],
  );

  const rfEdges = useMemo<Edge[]>(
    () => expandedLayer.edges(topology.rfEdges),
    [expandedLayer, topology],
  );

  const onNodesChange = useCallback<OnNodesChange<PrometheonFlowNode>>(
    (changes) => {
      const movedLoopIds = new Set<NodeId>();
      const batchUpdates = new Map<
        NodeId,
        { readonly x: number; readonly y: number }
      >();
      const removedWorkingIds: NodeId[] = [];
      let selectMutations: Array<{
        readonly id: NodeId;
        readonly selected: boolean;
      }> | null = null;

      const hasSizeOrRemoveChange = changes.some(
        (change) =>
          (change.type === 'dimensions' && change.dimensions !== undefined) ||
          change.type === 'remove',
      );
      if (hasSizeOrRemoveChange) {
        setMeasuredNodeSizesState((prevState) => {
          const base =
            prevState.flowId === flowId
              ? prevState.sizes
              : EMPTY_MEASURED_NODE_SIZES;
          let next: Map<
            string,
            { readonly width: number; readonly height: number }
          > | null = null;
          for (const change of changes) {
            if (change.type === 'remove') {
              if ((next ?? base).has(change.id)) {
                next ??= new Map(base);
                next.delete(change.id);
              }
              continue;
            }
            if (change.type !== 'dimensions' || change.dimensions === undefined) {
              continue;
            }
            const { width, height } = change.dimensions;
            const known = (next ?? base).get(change.id);
            if (
              known !== undefined &&
              known.width === width &&
              known.height === height
            ) {
              continue;
            }
            next ??= new Map(base);
            next.set(change.id, { width, height });
          }
          if (next === null) {
            return prevState.flowId === flowId
              ? prevState
              : { flowId, sizes: EMPTY_MEASURED_NODE_SIZES };
          }
          return { flowId, sizes: next };
        });
      }

      const hasDraggingPosition =
        !isLiveMode &&
        changes.some(
          (change) => change.type === 'position' && change.dragging === true,
        );
      const hasDragEndPosition =
        !isLiveMode &&
        !hasDraggingPosition &&
        changes.some(
          (change) => change.type === 'position' && change.dragging === false,
        );
      if (hasDraggingPosition) {
        setDragOverlayState((prev) =>
          prev.active && prev.flowId === flowId
            ? prev
            : { flowId, active: true, frozenOverlap: hasOverlapRef.current },
        );
      } else if (hasDragEndPosition) {
        setDragOverlayState((prev) =>
          prev.active
            ? { flowId: '', active: false, frozenOverlap: false }
            : prev,
        );
      }

      // Pass 0: handle draggable TurnGroupContainer drags & selection changes
      for (const change of changes) {
        if (change.type === 'select') {
          if (
            change.id.startsWith(TURN_BG_PREFIX) ||
            change.id.startsWith(VISUAL_PREFIX)
          ) {
            continue;
          }
          const parsedIdentity = parseProjectedInstanceIdentity(change.id);
          const targetNode = useFlowGraphStore
            .getState()
            .nodes.find((entry) => entry.id === parsedIdentity.logicalNodeId);
          if (
            targetNode === undefined ||
            'Start' in targetNode.kind ||
            'End' in targetNode.kind
          ) {
            continue;
          }
          if (selectMutations === null) {
            selectMutations = [];
          }
          selectMutations.push({
            id: parsedIdentity.logicalNodeId,
            selected: change.selected,
          });
          continue;
        }

        if (
          isLiveMode ||
          change.type !== 'position' ||
          change.position === undefined ||
          !change.id.startsWith(TURN_BG_PREFIX)
        ) {
          continue;
        }
        const turnId = change.id.slice(TURN_BG_PREFIX.length);
        const layout = turnContainers.find((item) => item.turn.id === turnId);
        if (layout === undefined) {
          continue;
        }
        const nextPos = change.position;
        const dx = nextPos.x - layout.x;
        const dy = nextPos.y - layout.y;
        if (Math.abs(dx) >= 20 || Math.abs(dy) >= 20) {
          useFlowGraphStore.getState().moveTurnNodes(turnId, dx, dy);
          setLiveTurnDrag((prev) => {
            if (prev.flowId !== flowId || !prev.positions.has(turnId)) {
              return prev;
            }
            const next = new Map(prev.positions);
            next.delete(turnId);
            return { flowId, positions: next };
          });
        } else if (change.dragging === true) {
          setLiveTurnDrag((prev) => {
            const base =
              prev.flowId === flowId
                ? prev.positions
                : new Map<string, NodePosition>();
            const next = new Map(base);
            next.set(turnId, { x: nextPos.x, y: nextPos.y });
            return { flowId, positions: next };
          });
        } else {
          if (dx !== 0 || dy !== 0) {
            useFlowGraphStore.getState().moveTurnNodes(turnId, dx, dy);
          }
          setLiveTurnDrag((prev) => {
            if (prev.flowId !== flowId || !prev.positions.has(turnId)) {
              return prev;
            }
            const next = new Map(prev.positions);
            next.delete(turnId);
            return { flowId, positions: next };
          });
        }
      }

      if (selectMutations !== null) {
        const applied = selectMutations;
        setMultiSelection((prev) => {
          const base = prev.flowId === flowId ? prev.nodeIds : new Set<NodeId>();
          const next = new Set(base);
          for (const item of applied) {
            if (item.selected) {
              next.add(item.id);
            } else {
              next.delete(item.id);
            }
          }
          return { flowId, nodeIds: next };
        });
      }

      // Pass 1: move LoopController packages and all packaged members atomically
      if (isLiveMode) {
        return;
      }
      for (const change of changes) {
        if (
          change.type !== 'position' ||
          change.position === undefined ||
          change.id.startsWith(TURN_BG_PREFIX) ||
          change.id.startsWith(VISUAL_PREFIX)
        ) {
          continue;
        }
        const loopGroup = loopGroupByControllerId.get(change.id);
        if (loopGroup === undefined) {
          continue;
        }
        const dx = change.position.x - loopGroup.bounds.x;
        const dy = change.position.y - loopGroup.bounds.y;
        if (dx !== 0 || dy !== 0) {
          movedLoopIds.add(loopGroup.loopNodeId);
          const currentNodes = useFlowGraphStore.getState().nodes;
          const affectedIds = new Set<NodeId>([
            loopGroup.loopNodeId,
            ...loopGroup.memberNodeIds,
          ]);
          for (const node of currentNodes) {
            if (affectedIds.has(node.id)) {
              batchUpdates.set(node.id, {
                x: node.position.x + dx,
                y: node.position.y + dy,
              });
            }
          }
        }
      }

      const removedTargets: Array<{ readonly nodeId: NodeId; readonly turnId: string | null }> = [];
      for (const change of changes) {
        if (change.type === 'position' && change.position !== undefined) {
          if (change.id.startsWith(TURN_BG_PREFIX) || change.id.startsWith(VISUAL_PREFIX) || loopGroupByControllerId.has(change.id)) continue;
          const parsed = parseProjectedInstanceIdentity(change.id);
          if (parsed.turnId !== null) {
            const instPos = change.position;
            setLiveInstanceDrag((prev) => {
              const next = new Map(prev.flowId === flowId ? prev.positions : undefined);
              if (change.dragging === false) next.delete(change.id);
              else next.set(change.id, { x: instPos.x, y: instPos.y });
              return { flowId, positions: next };
            });
            continue;
          }
          const parentGroup = loopParentMap.get(change.id);
          if (parentGroup !== undefined) {
            if (!movedLoopIds.has(parentGroup.loopNodeId)) {
              batchUpdates.set(change.id, { x: parentGroup.bounds.x + change.position.x, y: parentGroup.bounds.y + change.position.y });
            }
            continue;
          }
          batchUpdates.set(change.id, { x: change.position.x, y: change.position.y });
        } else if (change.type === 'remove' && !change.id.startsWith(TURN_BG_PREFIX) && !change.id.startsWith(VISUAL_PREFIX)) {
          const parsed = parseProjectedInstanceIdentity(change.id);
          const target = useFlowGraphStore.getState().nodes.find((e) => e.id === parsed.logicalNodeId);
          if (target !== undefined && !('Start' in target.kind) && !('End' in target.kind)) {
            removedWorkingIds.push(parsed.logicalNodeId);
            removedTargets.push({ nodeId: parsed.logicalNodeId, turnId: parsed.turnId ?? (target.ui_meta?.turn_id ?? null) });
          }
        }
      }
      if (removedWorkingIds.length >= 2) deleteWorkingNodes([...new Set(removedWorkingIds)], true);
      else if (removedTargets.length === 1 && removedTargets[0] !== undefined) {
        deleteSingleWorkingNode(removedTargets[0].nodeId, removedTargets[0].turnId);
      }

      if (batchUpdates.size === 1) {
        const first = batchUpdates.entries().next();
        if (!first.done) {
          updateNodePosition(first.value[0], first.value[1]);
        }
      } else if (batchUpdates.size > 1) {
        const updates: NodePositionUpdate[] = [];
        for (const [nodeId, position] of batchUpdates) {
          updates.push({ nodeId, position });
        }
        updateNodePositions(updates);
      }
    },
    [
      flowId,
      isLiveMode,
      turnContainers,
      loopGroupByControllerId,
      loopParentMap,
      updateNodePosition,
      updateNodePositions,
      deleteSingleWorkingNode,
      deleteWorkingNodes,
    ],
  );

  const onEdgesChange = useCallback<OnEdgesChange>(
    (changes) => {
      if (isLiveMode) {
        return;
      }
      for (const change of changes) {
        if (change.type === 'remove') {
          removeEdge(change.id);
          if (selectedEdgeId === change.id) {
            setSelectedEdgeId(null);
          }
        }
      }
    },
    [isLiveMode, removeEdge, selectedEdgeId, setSelectedEdgeId],
  );

  const handleConnectStart = useCallback<OnConnectStart>(
    (_event, params) => {
      if (isLiveMode) {
        return;
      }
      const originNodeId = params.nodeId;
      const originHandleType = params.handleType;
      const container = canvasContainerRef.current;
      if (
        originNodeId === null ||
        originHandleType === null ||
        container === null
      ) {
        return;
      }

      const stateNodes = useFlowGraphStore.getState().nodes;
      const originNode = stateNodes.find((entry) => entry.id === originNodeId);
      if (originNode === undefined || 'End' in originNode.kind) {
        return;
      }

      container.setAttribute('data-connecting', 'true');
      container
        .querySelector('.react-flow')
        ?.setAttribute('data-connecting', 'true');

      const handles = container.querySelectorAll<HTMLElement>(
        '.prometheon-port-handle, .react-flow__handle',
      );
      for (const handleEl of handles) {
        const candPortId =
          handleEl.getAttribute('data-handleid') ??
          handleEl.getAttribute('data-port-id');
        if (candPortId === null || isInternalVisualHandleId(candPortId)) {
          continue;
        }
        const candNodeId =
          handleEl.getAttribute('data-nodeid') ??
          handleEl
            .closest<HTMLElement>('[data-node-id]')
            ?.getAttribute('data-node-id') ??
          handleEl
            .closest<HTMLElement>('.react-flow__node')
            ?.getAttribute('data-id') ??
          null;
        if (candNodeId === null) {
          continue;
        }
        const candHandleType: 'source' | 'target' | null =
          handleEl.classList.contains('target')
            ? 'target'
            : handleEl.classList.contains('source')
              ? 'source'
              : null;
        if (candHandleType === null) {
          continue;
        }
        if (
          candNodeId === originNodeId &&
          candPortId === (params.handleId ?? originNode.outputs[0]?.id) &&
          candHandleType === originHandleType
        ) {
          handleEl.removeAttribute('data-port-compatible');
          continue;
        }

        const compatible = isHandleCompatibleWithDragSource({
          nodes: stateNodes,
          originNodeId,
          originPortId: params.handleId,
          originHandleType,
          candidateNodeId: candNodeId,
          candidatePortId: candPortId,
          candidateHandleType: candHandleType,
          edgeMode,
        });
        handleEl.setAttribute(
          'data-port-compatible',
          compatible ? 'valid' : 'invalid',
        );
      }
    },
    [edgeMode, isLiveMode],
  );

  const handleConnectEnd = useCallback<OnConnectEnd>(() => {
    clearConnectCompatibilityDom();
  }, [clearConnectCompatibilityDom]);

  const onConnect = useCallback(
    (connection: Connection): void => {
      clearConnectCompatibilityDom();
      if (isLiveMode) {
        return;
      }
      const result = handleCanvasConnection(
        connection,
        edgeMode,
        edgeInteraction,
      );
      if (result !== null && result.ok) {
        const latestState = useFlowGraphStore.getState();
        const latestGroups = detectLoopExecutionGroups(
          latestState.nodes,
          latestState.edges,
        );
        const latestParentMap = getLoopParentMap(latestGroups);
        const effectiveTurns = buildEffectiveTurnByNodeId(
          latestState.nodes,
          latestParentMap,
        );
        const srcTurn = effectiveTurns.get(connection.source) ?? null;
        const tgtTurn = effectiveTurns.get(connection.target) ?? null;
        if (srcTurn !== null && tgtTurn !== null && srcTurn !== tgtTurn) {
          toast.info(say('flowCanvas.crossStep'), {
            description: say('flowCanvas.crossStepHint'),
          });
        }
      }
    },
    [clearConnectCompatibilityDom, edgeMode, edgeInteraction, isLiveMode],
  );

  const onNodeClick = useCallback(
    (event: ReactMouseEvent, node: PrometheonFlowNode): void => {
      if (
        node.type === 'prometheon-turn-group' ||
        node.type === 'prometheon-inputs-group'
      ) {
        return;
      }
      if (node.type === 'prometheon-visual-loop-router') {
        const loopNode = useFlowGraphStore
          .getState()
          .nodes.find((entry) => entry.id === node.data.loopNodeId);
        if (loopNode !== undefined) {
          preloadInspectorsForNode(registry, loopNode);
        }
        onSelectStep?.(null);
        setFlowCheckNotice(null);
        setFocusedConsultTarget(null);
        setOpenCardPopoverState(null);
        setSelectedEdgeId(null);
        setQuickAddState(null);
        clearMultiSelection();
        selectNode(node.data.loopNodeId);
        return;
      }
      if (
        node.type === 'prometheon-node' &&
        ('Start' in node.data.flowNode.kind ||
          'End' in node.data.flowNode.kind)
      ) {
        onSelectStep?.(null);
        selectNode(null);
        clearMultiSelection();
        setFocusedConsultTarget(null);
        setOpenCardPopoverState(null);
        setSelectedEdgeId(null);
        setQuickAddState(null);
        const initialTurnContainer = turnContainers[0];
        if (initialTurnContainer !== undefined) {
          if (onChangeTurnFilter !== undefined) {
            onChangeTurnFilter(initialTurnContainer.turn.id);
          } else {
            setInternalFocusedTurn({
              flowId,
              turnId: initialTurnContainer.turn.id,
            });
          }
          if (rfInstance !== null && typeof rfInstance.fitView === 'function') {
            void rfInstance.fitView({
              nodes: [
                { id: node.id },
                { id: `${TURN_BG_PREFIX}${initialTurnContainer.turn.id}` },
              ],
              padding: 0.24,
              duration: motionDuration(260),
            });
          }
          setFlowCheckNotice({
            flowId,
            label: say('flowCanvas.checkingFrom', { step: initialTurnContainer.turn.title }),
          });
        }
        return;
      }

      const logicalNodeId = node.type === 'prometheon-node' ? (node.data.logicalNodeId ?? node.data.flowNode.id) : node.id;
      const instanceTurnId = node.type === 'prometheon-node' ? (node.data.instanceTurnId ?? null) : null;
      if (node.type === 'prometheon-node') {
        preloadInspectorsForNode(registry, node.data.flowNode);
      } else {
        const targetFlowNode = useFlowGraphStore
          .getState()
          .nodes.find((entry) => entry.id === logicalNodeId);
        if (targetFlowNode !== undefined) {
          preloadInspectorsForNode(registry, targetFlowNode);
        }
      }
      onSelectStep?.(null); setFlowCheckNotice(null); setFocusedConsultTarget(null);
      setSelectedEdgeId(null); setQuickAddState(null);
      setOpenCardPopoverState((prev) => (prev !== null && prev.nodeId !== logicalNodeId ? null : prev));
      setSelectedInstanceTarget({ flowId, instanceId: node.id, logicalNodeId, turnId: instanceTurnId });
      if (event.shiftKey || event.metaKey || event.ctrlKey) {
        const previousPrimary = useFlowGraphStore.getState().selectedNodeId;
        const wasAlreadySelected = multiSelectedNodeIds.has(logicalNodeId) || previousPrimary === logicalNodeId;
        const nextSet = new Set<NodeId>(multiSelectedNodeIds);
        if (previousPrimary !== null) nextSet.add(previousPrimary);
        if (wasAlreadySelected) nextSet.delete(logicalNodeId);
        else nextSet.add(logicalNodeId);
        setMultiSelection({ flowId, nodeIds: nextSet });
        const remaining = [...nextSet];
        selectNode(wasAlreadySelected ? (previousPrimary === logicalNodeId ? (remaining[remaining.length - 1] ?? null) : previousPrimary) : logicalNodeId);
        return;
      }
      clearMultiSelection();
      selectNode(logicalNodeId);
    },
    [
      selectNode,
      clearMultiSelection,
      multiSelectedNodeIds,
      setSelectedEdgeId,
      setQuickAddState,
      turnContainers,
      onChangeTurnFilter,
      onSelectStep,
      rfInstance,
      flowId,
      registry,
    ],
  );

  const onEdgeClick = useCallback(
    (_event: unknown, edge: Edge): void => {
      if (edge.id.startsWith(VISUAL_PREFIX)) {
        return;
      }
      onSelectStep?.(null);
      setFocusedConsultTarget(null);
      setOpenCardPopoverState(null);
      setSelectedEdgeId(edge.id);
      setQuickAddState(null);
      clearMultiSelection();
      selectNode(null);
    },
    [
      onSelectStep,
      selectNode,
      clearMultiSelection,
      setSelectedEdgeId,
      setQuickAddState,
    ],
  );

  const onPaneClick = useCallback((): void => {
    onSelectStep?.(null);
    selectNode(null);
    setSelectedInstanceTarget(null);
    clearMultiSelection();
    setSelectedEdgeId(null);
    setQuickAddState(null);
    setFlowCheckNotice(null);
    setFocusedConsultTarget(null);
    setOpenCardPopoverState(null);
  }, [
    onSelectStep,
    selectNode,
    clearMultiSelection,
    setSelectedEdgeId,
    setQuickAddState,
  ]);

  const handleNodeMouseEnter = useCallback((_event: ReactMouseEvent, node: PrometheonFlowNode): void => {
    if (node.type === 'prometheon-node') {
      preloadInspectorsForNode(registry, node.data.flowNode);
      setHoveredNodeTarget({ flowId, logicalNodeId: node.data.logicalNodeId ?? node.data.flowNode.id, agentId: getFlowNodeAgentId(node.data.flowNode) });
      return;
    }
    if (node.type === 'prometheon-visual-loop-router' || node.type === 'prometheon-loop-package') {
      const loopNodeId = node.type === 'prometheon-visual-loop-router' ? node.data.loopNodeId : node.id;
      const loopNode = useFlowGraphStore.getState().nodes.find((entry) => entry.id === loopNodeId);
      if (loopNode !== undefined) {
        preloadInspectorsForNode(registry, loopNode);
      }
    }
  }, [flowId, registry]);

  const handleNodeMouseLeave = useCallback((): void => {
    setHoveredNodeTarget((prev) => (prev !== null ? null : prev));
  }, []);

  const resolveRfNodeAbsPosition = useCallback((rfNode: PrometheonFlowNode): NodePosition => {
    const parentGroup = rfNode.parentId !== undefined ? loopGroupByControllerId.get(rfNode.parentId) : undefined;
    return parentGroup !== undefined ? { x: parentGroup.bounds.x + rfNode.position.x, y: parentGroup.bounds.y + rfNode.position.y } : rfNode.position;
  }, [loopGroupByControllerId]);

  const updateDropTargetForPoint = useCallback((point: NodePosition): void => {
    const hitTurnId = findContainingTurnId(turnContainers, point);
    setDropTargetTurnState((prev) => (hitTurnId === null ? (prev !== null ? null : prev) : prev?.flowId === flowId && prev.turnId === hitTurnId ? prev : { flowId, turnId: hitTurnId }));
  }, [flowId, turnContainers]);

  const handleNodeDragStart = useCallback<OnNodeDrag<PrometheonFlowNode>>(
    (): void => {
      if (isLiveMode) return;
      setDragOverlayState((prev) =>
        prev.active && prev.flowId === flowId
          ? prev
          : { flowId, active: true, frozenOverlap: hasOverlapRef.current },
      );
    },
    [flowId, isLiveMode],
  );

  const handleNodeDrag = useCallback<OnNodeDrag<PrometheonFlowNode>>((_event, draggedNode): void => {
    if (isLiveMode) return;
    if (draggedNode.type !== 'prometheon-node') return;
    const absPos = resolveRfNodeAbsPosition(draggedNode);
    updateDropTargetForPoint({ x: absPos.x + 106, y: absPos.y + 42 });
  }, [isLiveMode, resolveRfNodeAbsPosition, updateDropTargetForPoint]);

  const handleNodeDragStop = useCallback<OnNodeDrag<PrometheonFlowNode>>((_event, draggedNode): void => {
    setDropTargetTurnState(null);
    setDragOverlayState((prev) =>
      prev.active
        ? { flowId: '', active: false, frozenOverlap: false }
        : prev,
    );
    if (isLiveMode) return;
    if (draggedNode.type !== 'prometheon-node') return;
    const parsed = parseProjectedInstanceIdentity(draggedNode.id);
    const logicalNodeId = draggedNode.data.logicalNodeId ?? parsed.logicalNodeId;
    const sourceTurnId = draggedNode.data.instanceTurnId ?? parsed.turnId ?? (draggedNode.data.flowNode.ui_meta?.turn_id ?? null);
    setLiveInstanceDrag((prev) => {
      if (prev.flowId !== flowId || !prev.positions.has(draggedNode.id)) return prev;
      const next = new Map(prev.positions);
      next.delete(draggedNode.id);
      return { flowId, positions: next };
    });
    const storeState = useFlowGraphStore.getState();
    const flowNode = storeState.nodes.find((n) => n.id === logicalNodeId);
    if (flowNode === undefined || 'Start' in flowNode.kind || 'End' in flowNode.kind) return;
    const absPos = resolveRfNodeAbsPosition(draggedNode);
    const center: NodePosition = { x: absPos.x + 106, y: absPos.y + 42 };
    const oldLoopId = flowNode.ui_meta?.parent_loop_id ?? null;
    const targetLoop = isLoopMemberEligible(flowNode) ? findContainingLoopGroup(loopGroups, center, logicalNodeId) : null;
    if (targetLoop !== null) {
      if (oldLoopId !== targetLoop.loopNodeId) storeState.setNodeLoopMembership(logicalNodeId, targetLoop.loopNodeId);
      return;
    }
    if (oldLoopId !== null) storeState.setNodeLoopMembership(logicalNodeId, null);
    const targetTurnId = findContainingTurnId(turnContainers, center);
    const targetBox = targetTurnId !== null ? turnContainers.find((c) => c.turn.id === targetTurnId) : undefined;
    if (targetTurnId !== sourceTurnId) {
      const nextPos = parsed.turnId !== null && targetBox !== undefined ? { x: Math.max(28, absPos.x - targetBox.x), y: Math.max(54, absPos.y - targetBox.y) } : absPos;
      storeState.moveNodeInstanceToTurn(logicalNodeId, targetTurnId, sourceTurnId, nextPos);
    } else if (parsed.turnId !== null && targetTurnId !== null && targetBox !== undefined) {
      storeState.moveNodeInstanceToTurn(logicalNodeId, targetTurnId, sourceTurnId, { x: Math.max(28, absPos.x - targetBox.x), y: Math.max(54, absPos.y - targetBox.y) });
    }
  }, [flowId, isLiveMode, loopGroups, resolveRfNodeAbsPosition, turnContainers]);

  const handleDragOver = useCallback((event: DragEvent<HTMLDivElement>): void => {
    if (isLiveMode) return;
    event.preventDefault();
    if (event.dataTransfer !== null) event.dataTransfer.dropEffect = 'copy';
    if (rfInstance !== null && typeof rfInstance.screenToFlowPosition === 'function') {
      const converted = rfInstance.screenToFlowPosition({ x: event.clientX, y: event.clientY });
      if (Number.isFinite(converted.x) && Number.isFinite(converted.y)) updateDropTargetForPoint(converted);
    }
  }, [isLiveMode, rfInstance, updateDropTargetForPoint]);

  const handleDragLeave = useCallback((): void => { setDropTargetTurnState(null); }, []);

  const handleDrop = useCallback((event: DragEvent<HTMLDivElement>): void => {
    event.preventDefault();
    setDropTargetTurnState(null);
    if (isLiveMode) return;
    const payload = parseFlowPaletteDropPayload(event.dataTransfer?.getData(FLOW_PALETTE_MIME_TYPE) ?? '');
    if (payload === null) return;
    let dropPosition: NodePosition = { x: event.clientX > 0 ? event.clientX : 260, y: event.clientY > 0 ? event.clientY : 220 };
    if (rfInstance !== null && typeof rfInstance.screenToFlowPosition === 'function') {
      const converted = rfInstance.screenToFlowPosition({ x: event.clientX, y: event.clientY });
      if (Number.isFinite(converted.x) && Number.isFinite(converted.y)) dropPosition = converted;
    }
    const storeState = useFlowGraphStore.getState();
    const containingTurnId = findContainingTurnId(turnContainers, dropPosition);
    const resolvedTurnId = containingTurnId ?? effectiveTurnFilter ?? storeState.flowUiMeta?.turns[0]?.id ?? null;

    if (payload.type === 'agent') {
      const agent = availableAgents.find((item) => item.id === payload.agentId);
      if (agent === undefined) return;
      const existingNode = storeState.nodes.find((n) => getFlowNodeAgentId(n) === agent.id);
      if (existingNode !== undefined && containingTurnId !== null) {
        const validTurnSet = new Set<string>((storeState.flowUiMeta?.turns ?? []).map((turn) => turn.id));
        const activeTurns = getActiveTurnIdsForNode(existingNode, validTurnSet);
        if (activeTurns.length === 0) {
          storeState.moveNodeInstanceToTurn(existingNode.id, containingTurnId, null, dropPosition);
          storeState.selectNode(existingNode.id);
          return;
        }
        if (!activeTurns.includes(containingTurnId)) {
          const targetBox = turnContainers.find((c) => c.turn.id === containingTurnId);
          const existingTasks = existingNode.ui_meta?.turn_tasks ?? [];
          const seededTasks = existingTasks.length > 0 ? existingTasks.map((task) => ({ ...task })) : activeTurns.map((tId) => ({ turn_id: tId, task_prompt: 'Agent' in existingNode.kind ? (existingNode.kind.Agent.overrides?.main_prompt ?? null) : null, output_kind: null }));
          const localPos = targetBox !== undefined ? { x: Math.max(28, dropPosition.x - targetBox.x), y: Math.max(54, dropPosition.y - targetBox.y) } : null;
          storeState.updateNode({ ...existingNode, ui_meta: { ...(existingNode.ui_meta ?? {}), turn_tasks: [...seededTasks, { turn_id: containingTurnId, task_prompt: null, output_kind: null, position: localPos }] } });
          storeState.selectNode(existingNode.id);
          return;
        }
      }
      storeState.addAgentProfileNode(agent, dropPosition, resolvedTurnId);
      return;
    }
    const createdNode = createPaletteFlowNode({ registry, existingNodes: storeState.nodes, kind: payload.kind, position: dropPosition, turnId: resolvedTurnId, roundId: storeState.flowUiMeta?.active_round_id ?? null });
    storeState.addNode(createdNode);
    storeState.selectNode(createdNode.id);
  }, [rfInstance, turnContainers, effectiveTurnFilter, availableAgents, isLiveMode, registry]);

  const handleTidyLayout = useCallback((): void => {
    useFlowGraphStore.getState().autoLayoutGraph();
    if (rfInstance !== null && typeof rfInstance.fitView === 'function') {
      void rfInstance.fitView({ padding: fitPaddingRef.current, duration: motionDuration(240) });
    }
  }, [rfInstance]);

  const handleFitView = useCallback((): void => {
    if (rfInstance !== null && typeof rfInstance.fitView === 'function') {
      void rfInstance.fitView({ padding: fitPaddingRef.current, duration: motionDuration(240) });
    }
  }, [rfInstance]);

  const prevFitViewSignalRef = useRef<number>(fitViewSignal ?? 0);
  useEffect(() => {
    const nextSignal = fitViewSignal ?? 0;
    if (nextSignal !== prevFitViewSignalRef.current) {
      prevFitViewSignalRef.current = nextSignal;
      if (nextSignal > 0) handleFitView();
    }
  }, [fitViewSignal, handleFitView]);

  const handleZoomReset = useCallback((): void => {
    if (rfInstance !== null && typeof rfInstance.zoomTo === 'function') {
      void rfInstance.zoomTo(1, { duration: motionDuration(180) });
    }
    setZoomPercent(100);
  }, [rfInstance]);

  const handleViewportMove = useCallback(
    (_event: MouseEvent | TouchEvent | null, viewport: Viewport): void => {
      if (Number.isFinite(viewport.zoom) && viewport.zoom > 0) {
        const nextPct = Math.round(viewport.zoom * 100);
        setZoomPercent((prev) => (prev === nextPct ? prev : nextPct));
      }
    },
    [],
  );

  const handleInitInstance = useCallback(
    (instance: ReactFlowInstance<PrometheonFlowNode>): void => {
      setRfInstance(instance);
      if (typeof instance.getZoom === 'function') {
        const zoom = instance.getZoom();
        if (Number.isFinite(zoom) && zoom > 0) {
          setZoomPercent(Math.round(zoom * 100));
        }
      }
    },
    [],
  );

  const openQuickAddAt = useCallback(
    (clientX: number, clientY: number, useAllocatedFallback: boolean): void => {
      if (isLiveMode) {
        return;
      }
      const rect = canvasContainerRef.current?.getBoundingClientRect();
      const rawLeft = rect !== undefined ? clientX - rect.left : 16;
      const rawTop = rect !== undefined ? clientY - rect.top : 52;
      const maxLeft =
        rect !== undefined && rect.width > 300 ? rect.width - 280 : 320;
      const maxTop =
        rect !== undefined && rect.height > 320 ? rect.height - 280 : 280;
      const left = Math.max(12, Math.min(rawLeft, maxLeft));
      const top = Math.max(12, Math.min(rawTop, maxTop));
      // Opening Quick add dismisses the HUD View menu so only one floating
      // panel is open at a time (and Escape closes the visible one).
      setIsViewMenuOpen(false);

      let flowPosition: NodePosition = useAllocatedFallback
        ? allocateNextPalettePosition(useFlowGraphStore.getState().nodes.length)
        : {
            x: clientX > 0 ? clientX : 260,
            y: clientY > 0 ? clientY : 220,
          };

      if (
        !useAllocatedFallback &&
        rfInstance !== null &&
        typeof rfInstance.screenToFlowPosition === 'function'
      ) {
        const converted = rfInstance.screenToFlowPosition({
          x: clientX,
          y: clientY,
        });
        if (Number.isFinite(converted.x) && Number.isFinite(converted.y)) {
          flowPosition = converted;
        }
      }

      quickAddNonceRef.current += 1;
      setQuickAddState({ left, top, flowPosition, openNonce: quickAddNonceRef.current });
    },
    [isLiveMode, rfInstance, setQuickAddState],
  );

  // Focus-guarded power-user keyboard shortcuts (listener attaches once per mount via ref).
  const handleWindowKeyDown = useCallback(
    (event: globalThis.KeyboardEvent): void => {
      if (isEditableElementFocused(event.target)) {
        return;
      }
      if (isDialogOpen()) {
        return;
      }

      const keyLower = event.key.toLowerCase();
      const hasPrimaryMod = (event.metaKey || event.ctrlKey) && !event.altKey;
      const hasNoMod = !event.metaKey && !event.ctrlKey && !event.altKey;
      if (hasNoMod && (keyLower === 'f' || event.key === '/') && !singleKeyShortcutsEnabled()) return;

      if (event.key === 'Escape') {
        if (quickAddState !== null) {
          event.preventDefault();
          setQuickAddState(null);
          return;
        }
        if (
          selectedNodeId !== null ||
          selectedEdgeId !== null ||
          multiSelectedNodeIds.size > 0 ||
          activeConsultTarget !== null ||
          activeFlowCheckLabel !== null ||
          effectiveTurnFilter !== null
        ) {
          event.preventDefault();
          selectNode(null);
          clearMultiSelection();
          setSelectedEdgeId(null);
          setFocusedConsultTarget(null);
          setFlowCheckNotice(null);
          onChangeTurnFilter?.(null);
          setInternalFocusedTurn({ flowId, turnId: null });
        }
        return;
      }

      if (hasNoMod && keyLower === 'f') {
        event.preventDefault();
        handleFitView();
        return;
      }

      if (isLiveMode) {
        return;
      }

      // Cmd/Ctrl-K is the app's search (SEARCH-04); `/` adds a node here.
      if (hasNoMod && event.key === '/') {
        event.preventDefault();
        openQuickAddAt(16, 52, true);
        return;
      }

      if (hasPrimaryMod && keyLower === 'd') {
        const activeId = useFlowGraphStore.getState().selectedNodeId;
        if (activeId !== null) {
          event.preventDefault();
          useFlowGraphStore.getState().duplicateNode(activeId);
        }
        return;
      }

      if (hasPrimaryMod && !event.shiftKey && keyLower === 'z') {
        event.preventDefault();
        useFlowGraphStore.getState().undoGraphMutation();
        return;
      }

      if (!event.defaultPrevented && ((hasPrimaryMod && event.shiftKey && keyLower === 'z') || (hasPrimaryMod && !event.shiftKey && keyLower === 'y'))) {
        event.preventDefault();
        useFlowGraphStore.getState().redoGraphMutation();
        return;
      }

      if (hasPrimaryMod && keyLower === 's') {
        if (onSave !== undefined) {
          event.preventDefault();
          onSave();
        }
        return;
      }

      if (
        hasNoMod &&
        (event.key === 'Backspace' || event.key === 'Delete')
      ) {
        if (selectedEdgeId !== null) {
          event.preventDefault();
          removeEdge(selectedEdgeId);
          setSelectedEdgeId(null);
          return;
        }

        const stateNodes = useFlowGraphStore.getState().nodes;
        const candidateSet = new Set<NodeId>(multiSelectedNodeIds);
        if (selectedNodeId !== null) {
          candidateSet.add(selectedNodeId);
        }
        const workingTargets = stateNodes
          .filter(
            (entry) =>
              candidateSet.has(entry.id) &&
              !('Start' in entry.kind) &&
              !('End' in entry.kind),
          )
          .map((entry) => entry.id);

        if (workingTargets.length >= 2) {
          event.preventDefault();
          deleteWorkingNodes(workingTargets, true);
        } else if (workingTargets.length === 1 && workingTargets[0] !== undefined) {
          event.preventDefault();
          const onlyId = workingTargets[0];
          deleteSingleWorkingNode(onlyId, activeSelectedInstanceTarget?.logicalNodeId === onlyId ? activeSelectedInstanceTarget.turnId : null);
        }
      }
    },
    [
      quickAddState,
      setQuickAddState,
      selectedNodeId,
      selectedEdgeId,
      multiSelectedNodeIds,
      activeConsultTarget,
      activeFlowCheckLabel,
      effectiveTurnFilter,
      onChangeTurnFilter,
      flowId,
      isLiveMode,
      selectNode,
      clearMultiSelection,
      setSelectedEdgeId,
      openQuickAddAt,
      handleFitView,
      onSave,
      removeEdge,
      deleteSingleWorkingNode,
      deleteWorkingNodes,
      activeSelectedInstanceTarget,
    ],
  );

  const keyDownHandlerRef = useRef<(event: globalThis.KeyboardEvent) => void>(
    handleWindowKeyDown,
  );

  useLayoutEffect(() => {
    keyDownHandlerRef.current = handleWindowKeyDown;
  }, [handleWindowKeyDown]);

  useEffect(() => {
    function onWindowKeyDown(event: globalThis.KeyboardEvent): void {
      keyDownHandlerRef.current(event);
    }
    window.addEventListener('keydown', onWindowKeyDown);
    return (): void => {
      window.removeEventListener('keydown', onWindowKeyDown);
    };
  }, []);

  const handleCanvasDoubleClick = useCallback(
    (event: ReactMouseEvent<HTMLDivElement>): void => {
      if (isLiveMode) {
        return;
      }
      const target = event.target;
      if (!(target instanceof Element)) {
        return;
      }
      if (
        target.closest('.react-flow__pane') === null ||
        target.closest('.react-flow__node') !== null ||
        target.closest('.react-flow__edge') !== null
      ) {
        return;
      }
      openQuickAddAt(event.clientX, event.clientY, false);
    },
    [isLiveMode, openQuickAddAt],
  );

  const insertQuickAddItem = useCallback(
    (item: QuickAddItem): void => {
      if (isLiveMode || quickAddState === null) {
        return;
      }
      const storeState = useFlowGraphStore.getState();
      const containingTurnId = findContainingTurnId(
        turnContainers,
        quickAddState.flowPosition,
      );
      const resolvedTurnId =
        containingTurnId ??
        effectiveTurnFilter ??
        storeState.flowUiMeta?.turns[0]?.id ??
        null;

      if (item.kind === 'agent') {
        const created = storeState.addAgentProfileNode(
          item.agent,
          quickAddState.flowPosition,
          resolvedTurnId,
        );
        storeState.selectNode(created.id);
      } else {
        const createdNode = createPaletteFlowNode({
          registry,
          existingNodes: storeState.nodes,
          kind: item.nodeKind,
          position: quickAddState.flowPosition,
          turnId: resolvedTurnId,
          roundId: storeState.flowUiMeta?.active_round_id ?? null,
        });
        storeState.addNode(createdNode);
        storeState.selectNode(createdNode.id);
      }

      clearMultiSelection();
      setSelectedEdgeId(null);
      setQuickAddState(null);
    },
    [
      isLiveMode,
      quickAddState,
      turnContainers,
      effectiveTurnFilter,
      registry,
      clearMultiSelection,
      setSelectedEdgeId,
      setQuickAddState,
    ],
  );

  const handleEmptyOnboardingAdd = useCallback(
    (kind: 'agent' | 'input'): void => {
      if (isLiveMode) {
        return;
      }
      const storeState = useFlowGraphStore.getState();
      const resolvedTurnId =
        effectiveTurnFilter ?? storeState.flowUiMeta?.turns[0]?.id ?? null;
      const position = allocateNextPalettePosition(storeState.nodes.length);

      if (kind === 'agent' && availableAgents[0] !== undefined) {
        const created = storeState.addAgentProfileNode(
          availableAgents[0],
          position,
          resolvedTurnId,
        );
        storeState.selectNode(created.id);
      } else {
        const createdNode = createPaletteFlowNode({
          registry,
          existingNodes: storeState.nodes,
          kind: kind === 'input' ? 'Input' : 'Agent',
          position,
          turnId: resolvedTurnId,
          roundId: storeState.flowUiMeta?.active_round_id ?? null,
        });
        storeState.addNode(createdNode);
        storeState.selectNode(createdNode.id);
      }
      clearMultiSelection();
      setSelectedEdgeId(null);
    },
    [
      isLiveMode,
      effectiveTurnFilter,
      availableAgents,
      registry,
      clearMultiSelection,
      setSelectedEdgeId,
    ],
  );

  const selectedEdge = useMemo<FlowEdge | null>(
    () =>
      selectedEdgeId !== null
        ? (edges.find((edge) => edge.id === selectedEdgeId) ?? null)
        : null,
    [edges, selectedEdgeId],
  );

  const nodeLabelById = useMemo<ReadonlyMap<string, string>>(() => {
    const map = new Map<string, string>();
    for (const node of nodes) {
      map.set(node.id, node.label);
    }
    return map;
  }, [nodes]);

  const hasVisualEndEdge = useMemo<boolean>(
    () => rfEdges.some((edge) => edge.id === VISUAL_END_EDGE_ID),
    [rfEdges],
  );

  const handleToggleQuickAdd = useCallback((): void => {
    if (quickAddState !== null) {
      setQuickAddState(null);
      return;
    }
    openQuickAddAt(16, 52, true);
  }, [openQuickAddAt, quickAddState, setQuickAddState]);

  const handleClearFlowCheck = useCallback((): void => {
    setFlowCheckNotice(null);
    setFocusedConsultTarget(null);
    onChangeTurnFilter?.(null);
    setInternalFocusedTurn({ flowId, turnId: null });
  }, [flowId, onChangeTurnFilter]);

  const handleDeleteSelectedEdge = useCallback(
    (edgeId: string): void => {
      removeEdge(edgeId);
      setSelectedEdgeId(null);
    },
    [removeEdge, setSelectedEdgeId],
  );

  const handleDismissDeleteDialog = useCallback((): void => {
    setPendingMultiDeleteIds([]);
    setPendingLastInstanceDelete(null);
  }, []);

  const handleConfirmMultiDelete = useCallback(
    (ids: readonly NodeId[]): void => {
      deleteWorkingNodes(ids, false);
    },
    [deleteWorkingNodes],
  );

  const handleConfirmLastInstanceDelete = useCallback(
    (target: PendingLastInstanceDelete): void => {
      setPendingLastInstanceDelete(null);
      removeNode(target.nodeId);
      setSelectedInstanceTarget(null);
      clearMultiSelection();
      toast.info(say('flowCanvas.nodeDeleted'), {
        action: {
          label: say('flowGraph.toolbar.undo'),
          onClick: (): void => {
            useFlowGraphStore.getState().undoGraphMutation();
          },
        },
      });
    },
    [clearMultiSelection, removeNode],
  );

  return (
    <div
      ref={canvasContainerRef}
      {...part('graph-canvas')}
      data-testid="flow-canvas"
      data-canvas-mode={isLiveMode ? 'live' : 'edit'}
      data-focused-turn-id={effectiveTurnFilter ?? ''}
      data-edge-mode={edgeMode}
      data-edge-interaction={edgeInteraction ?? 'OutputHandoff'}
      data-hide-talk-lines={hideTalkLines ? 'true' : 'false'}
      data-heat-mode={heatMode}
      data-visual-end-edge-id={hasVisualEndEdge ? VISUAL_END_EDGE_ID : ''}
      onDragOver={handleDragOver}
      onDragLeave={handleDragLeave}
      onDrop={handleDrop}
      onDoubleClick={handleCanvasDoubleClick}
      className="@container/canvas relative h-full w-full bg-canvas text-canvas-foreground"
    >
      <FlowCanvasHud
        isLiveMode={isLiveMode}
        graphSkin={graphSkin}
        isQuickAddOpen={quickAddState !== null}
        onToggleQuickAdd={handleToggleQuickAdd}
        activeFlowCheckLabel={activeFlowCheckLabel}
        onClearFlowCheck={handleClearFlowCheck}
        graphValidationErrorCount={graphValidationErrorCount}
        nodeCount={nodes.length}
        edgeCount={edges.length}
        hasOverlap={hasOverlap}
        canUndo={canUndo}
        onUndo={undoGraphMutation}
        canRedo={canRedo}
        onRedo={redoGraphMutation}
        onTidyLayout={handleTidyLayout}
        onFitView={handleFitView}
        zoomPercent={zoomPercent}
        onZoomReset={handleZoomReset}
        edgeMode={edgeMode}
        edgeInteraction={edgeInteraction}
        onChangeEdgeMode={onChangeEdgeMode}
        onChangeEdgeInteraction={onChangeEdgeInteraction}
        isViewMenuOpen={isViewMenuOpen}
        onViewMenuOpenChange={setIsViewMenuOpen}
        heatMode={heatMode}
        onChangeHeatMode={setHeatMode}
        hideTalkLines={hideTalkLines}
        onToggleHideTalkLines={onToggleHideTalkLines}
        viewMode={viewMode}
        onChangeViewMode={onChangeViewMode}
      />

      {!isLiveMode && !hasWorkingNodes ? (
        <FlowCanvasEmptyOnboarding
          onAddAgent={(): void => {
            handleEmptyOnboardingAdd('agent');
          }}
          onAddInput={(): void => {
            handleEmptyOnboardingAdd('input');
          }}
        />
      ) : null}

      {quickAddState !== null ? (
        <FlowCanvasQuickAddPopover
          key={quickAddState.openNonce}
          quickAddState={quickAddState}
          availableAgents={availableAgents}
          onSelectItem={insertQuickAddItem}
          onClose={(): void => {
            setQuickAddState(null);
          }}
        />
      ) : null}

      {!isLiveMode && selectedEdge !== null ? (
        <FlowCanvasEdgeQuickBar
          selectedEdge={selectedEdge}
          nodeLabelById={nodeLabelById}
          onDeleteEdge={handleDeleteSelectedEdge}
        />
      ) : null}

      <FlowCanvasDeleteConfirmDialog
        pendingMultiDeleteIds={pendingMultiDeleteIds}
        pendingLastInstanceDelete={pendingLastInstanceDelete}
        onDismiss={handleDismissDeleteDialog}
        onConfirmMultiDelete={handleConfirmMultiDelete}
        onConfirmLastInstanceDelete={handleConfirmLastInstanceDelete}
      />

      <ReactFlow<PrometheonFlowNode>
        nodes={rfNodes}
        edges={rfEdges}
        nodeTypes={NODE_TYPES}
        edgeTypes={EDGE_TYPES}
        nodesDraggable={!isLiveMode}
        nodesConnectable={!isLiveMode}
        elementsSelectable={true}
        onInit={handleInitInstance}
        onMove={handleViewportMove}
        onNodesChange={onNodesChange}
        onEdgesChange={onEdgesChange}
        onConnectStart={handleConnectStart}
        onConnectEnd={handleConnectEnd}
        onConnect={onConnect}
        onNodeClick={onNodeClick}
        onNodeMouseEnter={handleNodeMouseEnter}
        onNodeMouseLeave={handleNodeMouseLeave}
        onNodeDragStart={handleNodeDragStart}
        onNodeDrag={handleNodeDrag}
        onNodeDragStop={handleNodeDragStop}
        onEdgeClick={onEdgeClick}
        onPaneClick={onPaneClick}
        zoomOnDoubleClick={false}
        snapToGrid
        snapGrid={SNAP_GRID}
        colorMode={resolvedTheme}
        fitView
        {...(fitViewPadding !== undefined ? { fitViewOptions: { padding: fitViewPadding } } : {})}
        multiSelectionKeyCode={MULTI_SELECTION_KEYS}
        deleteKeyCode={null}
        proOptions={PRO_OPTIONS}
      >
        <Background {...graphSkin.background} />
        <Controls
          position={toolbarPanelPosition(BASE_GRAPH_SKIN.toolbar)}
          orientation="vertical"
          showInteractive={false}
          showFitView={false}
        />
        <MiniMap
          pannable
          zoomable
          className="@max-3xl/canvas:hidden"
          nodeStrokeWidth={graphSkin.minimap.nodeStrokeWidth}
          nodeColor={getMiniMapNodeColor}
          maskColor={graphSkin.minimap.maskColor}
        />
      </ReactFlow>
    </div>
  );
}

const NO_STEPS: readonly FlowTurnDef[] = [];

/** The open flow's steps, so an agent node can name its step and its output (AGENTS.md §6.3). */
function FlowCanvasSteps(props: { readonly children: ReactNode }): ReactElement {
  const steps = useFlowGraphStore((state) => state.flowUiMeta?.turns ?? NO_STEPS);
  return <FlowStepsProvider steps={steps}>{props.children}</FlowStepsProvider>;
}

export function FlowCanvas(props: FlowCanvasProps): ReactElement {
  return (
    <ReactFlowProvider>
      <FlowCanvasSteps>
      <FlowCanvasInner
        registry={props.registry}
        edgeMode={props.edgeMode}
        mode={props.mode}
        edgeInteraction={props.edgeInteraction}
        activeTurnFilter={props.activeTurnFilter}
        selectedStepId={props.selectedStepId}
        activeRoundFilter={props.activeRoundFilter}
        hideTalkLines={props.hideTalkLines}
        paletteAgents={props.paletteAgents}
        onChangeTurnFilter={props.onChangeTurnFilter}
        onSelectStep={props.onSelectStep}
        viewMode={props.viewMode}
        onChangeViewMode={props.onChangeViewMode}
        onSave={props.onSave}
        onChangeEdgeMode={props.onChangeEdgeMode}
        onChangeEdgeInteraction={props.onChangeEdgeInteraction}
        onToggleHideTalkLines={props.onToggleHideTalkLines}
        fitViewSignal={props.fitViewSignal}
        fitViewPadding={props.fitViewPadding}
        onSelectedNodeIdsChange={props.onSelectedNodeIdsChange}
        expandedPipeline={props.expandedPipeline}
        onOpenSubflow={props.onOpenSubflow}
      />
      </FlowCanvasSteps>
    </ReactFlowProvider>
  );
}
