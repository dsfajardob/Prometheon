import { Fragment, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import { checkInterfaceBreakage } from '@prometheon/contracts';
import type {
  AgentProfile,
  BrowseDirectoryResponse,
  BuilderDraftFlow,
  BuilderDraftId,
  BuilderDraftSnapshot,
  CheckDirectoryResponse,
  ContextNodeValue,
  EdgeInteraction,
  EdgeKind,
  EntityVersionDetail,
  FlowContextSnapshot,
  FlowGraph,
  FlowId,
  FlowInterfaceBreakage,
  FlowNode,
  FlowSummary,
  FlowUsageRef,
  FlowTurnDef,
  NodeId,
  NodeRuntimeState,
  OutputKind,
  PluginRegistry,
  ProjectId,
  SubflowRulesFlow,
  ValidationDiagnostic,
  ValidationSeverity,
} from '@prometheon/contracts';
import {
  EXPANDED_PIPELINE_AUTO_FOLD_NODES,
  FlowApiError,
  createBuilderApiClient,
  createFlowApiClient,
  createHandoversApiClient,
  createVersionsApiClient,
  flowHasExplicitWorkspaceInput,
  forgetFlowWorkspace,
  getRememberedFlowWorkspace,
  isLoopMemberEligible,
  rememberFlowWorkspace,
  turnRoundFlowEngine,
  useAgentRosterStore,
  useBuilderStore,
  useCatalogStore,
  useFlowGraphStore,
  useRunTelemetryStore,
} from '@prometheon/domain';
import type {
  BuilderApiClient,
  FlowApiClient,
  HandoversApiClient,
  HarnessConfigApiClient,
  InvocationsApiClient,
  VersionsApiClient,
} from '@prometheon/domain';
import {
  Badge,
  Button,
  ErrorBanner,
  FolderPickerModal,
  Icon,
  formatNumber,
  isDialogOpen,
  isEditableElementFocused,
  part,
  toast,
  translate,
  useI18n,
  useThemeSlot,
} from '@prometheon/ui';
import { SubflowCardContext } from '@prometheon/nodes';
import type { SubflowCardInfo } from '@prometheon/nodes';
import { BuilderModalSheet } from '../builder/BuilderModalSheet';
import type { BuilderDraftEditorContext } from '../builder/BuilderWorkspace';
import { FlowCanvas } from '../FlowCanvas';
import {
  LazyInspectorHost,
  preloadInspectorsForNode,
  preloadInspectorsForNodes,
} from '../LazyInspectorHost';
import { ensureNodePluginRegistry } from '../registry';
import { WorkbenchToolbar } from '../WorkbenchToolbar';
import { FlowConfigModal } from './FlowConfigModal';
import { FlowDefaultPinsDialog } from './FlowDefaultPinsDialog';
import { FlowGraphListView } from './FlowGraphListView';
import { FlowPaletteHost, computeFloatingPaletteFitPadding } from './FlowPaletteHost';
import { FlowInterfaceEditorDrawer, InterfaceBreakageDialog } from './FlowInterfaceEditorDrawer';
import type { FlowPaletteNodeKind } from './FlowGraphPaletteSidebar';
import { FlowUpperTimelineHeader } from './FlowUpperTimelineHeader';
import { FlowValidationPanel } from './FlowValidationPanel';
import { useGraphSkin } from './graphSkin';
import { InPlaceSubFlowEditDrawer } from './InPlaceSubFlowEditDrawer';
import { StepInspectorDrawer } from './StepInspectorDrawer';
import { VersionHistoryDrawer } from '../versions/VersionHistoryDrawer';
import {
  allocateNextPalettePosition,
  createPaletteFlowNode,
} from './paletteHelpers';
import { frameTrail, useExpandedPipeline } from './useExpandedPipeline';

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
  readonly selectedNode: FlowNode | null;
  readonly bannerTitle: string;
  readonly bannerMessages: readonly string[];
  readonly canDismissBanner: boolean;
  readonly onBackToFlows: () => void;
  readonly onChangeEdgeMode: (mode: EdgeKind) => void;
  readonly onChangeEdgeInteraction: (interaction: EdgeInteraction) => void;
  readonly onChangeTurnFilter: (turnId: string | null) => void;
  readonly onToggleHideTalkLines: () => void;
  readonly onRefreshSavedFlows: () => void;
  readonly onSave: () => void;
  readonly onRun: (workspaceRoot?: string) => Promise<void>;
  readonly onCancel: () => void;
  readonly onBrowseDirectory: (
    path?: string,
    includeHidden?: boolean,
  ) => Promise<BrowseDirectoryResponse>;
  readonly onCheckDirectory?:
    | ((path: string) => Promise<CheckDirectoryResponse>)
    | undefined;
  readonly onCreateDirectory?:
    | ((parentPath: string, name: string) => Promise<BrowseDirectoryResponse>)
    | undefined;
  readonly onCloseInspector: () => void;
  readonly onUpdateNode: (updated: FlowNode) => void;
  readonly onDeleteNode: (nodeId: string) => void;
  readonly onDismissBanner: () => void;
  readonly versionsClient?: VersionsApiClient | undefined;
  readonly flowClient?: FlowApiClient | undefined;
  readonly onFlowRestored?:
    | ((flowId: FlowId, detail: EntityVersionDetail) => void | Promise<void>)
    | undefined;
  readonly builderDraftId?: BuilderDraftId | undefined;
  readonly isBuilderDraft?: boolean | undefined;
  readonly builderClient?: BuilderApiClient | undefined;
  readonly builderProjectId?: ProjectId | undefined;
  readonly onBackToBuilder?: (() => void) | undefined;
  /** Reads an invocation's logged tool calls for the inspector; null fetches nothing. */
  readonly invocationsClient?: InvocationsApiClient | null | undefined;
  /** The folder the latest run started here works in; null when not known. */
  readonly runWorkspace?: string | null | undefined;
  /** Reads the flows that run this one ("Used by"); a client of `apiBaseUrl` when left out. */
  readonly handoversClient?: Pick<HandoversApiClient, 'listFlowUsages'> | undefined;
  /** Lets "Export" take along the flows this one runs, as one bundle. */
  readonly harnessClient?: HarnessConfigApiClient | undefined;
}

/** What the flows that run `flowId` were read as, when it was opened. */
interface UsedBy {
  readonly flowId: FlowId;
  readonly usages: readonly FlowUsageRef[];
  readonly parents: readonly SubflowRulesFlow[];
}

const NO_RUN_NODES: Readonly<Record<string, NodeRuntimeState>> = {};

/** The flows opened before this one from their flow steps, oldest first. */
type BackTrail = readonly { readonly id: FlowId; readonly name: string }[];
const NO_TRAIL: BackTrail = [];

/** What the nodes returned in the last run, as the flow context names them; null while nothing ran. */
function lastRunSnapshot(runNodes: Readonly<Record<string, NodeRuntimeState>>): FlowContextSnapshot | null {
  const nodes: Record<NodeId, ContextNodeValue> = {};
  for (const [id, state] of Object.entries(runNodes)) {
    for (const value of Object.values(state.outputs)) {
      if (value === 'Skip') continue;
      const json = value.Json;
      if (value.Text !== undefined) nodes[id] = { kind: 'text', text: value.Text };
      else if (typeof json === 'object' && json !== null && !Array.isArray(json)) nodes[id] = { kind: 'data', fields: json };
    }
  }
  return Object.keys(nodes).length > 0 ? { input: '', round: 1, nodes, previous: {} } : null;
}

function folderDisplayName(folderPath: string): string {
  const trimmed = folderPath.trim().replace(/[\\/]+$/, '');
  const parts = trimmed.split(/[\\/]/).filter((piece) => piece.length > 0);
  return parts[parts.length - 1] ?? (folderPath.trim() || '/');
}

const BASE_VALIDATION_DECORATION_CSS = [
  '[data-testid="flow-canvas-validation-scope"] [data-node-id][data-validation-severity="error"] { outline: 2px solid var(--status-error); outline-offset: 2px; }',
  '[data-testid="flow-canvas-validation-scope"] [data-node-id][data-validation-severity="warning"] { outline: 2px solid var(--status-warning); outline-offset: 2px; }',
  '[data-testid="flow-canvas-validation-scope"] .react-flow__edge[data-validation-severity="error"] .react-flow__edge-path { stroke: var(--status-error); stroke-width: 2.5px; }',
  '[data-testid="flow-canvas-validation-scope"] .react-flow__edge[data-validation-severity="warning"] .react-flow__edge-path { stroke: var(--status-warning); stroke-width: 2.25px; }',
].join('\n');

function escapeCssAttrValue(value: string): string {
  return value
    .replaceAll('\\', '\\\\')
    .replaceAll('"', '\\"')
    .replaceAll('\n', '\\a ')
    .replaceAll('\r', '\\d ')
    .replaceAll('\f', '\\c ');
}

function buildValidationDecorationCss(
  nodeSeverities: ReadonlyMap<string, ValidationSeverity>,
  edgeSeverities: ReadonlyMap<string, ValidationSeverity>,
): string {
  if (nodeSeverities.size === 0 && edgeSeverities.size === 0) {
    return BASE_VALIDATION_DECORATION_CSS;
  }
  const rules: string[] = [BASE_VALIDATION_DECORATION_CSS];
  for (const [nodeId, severity] of nodeSeverities) {
    const escaped = escapeCssAttrValue(nodeId);
    const token =
      severity === 'error' ? 'var(--status-error)' : 'var(--status-warning)';
    rules.push(
      `[data-testid="flow-canvas-validation-scope"] [data-node-id="${escaped}"] { outline: 2px solid ${token}; outline-offset: 2px; }`,
    );
  }
  for (const [edgeId, severity] of edgeSeverities) {
    const escaped = escapeCssAttrValue(edgeId);
    const token =
      severity === 'error' ? 'var(--status-error)' : 'var(--status-warning)';
    const width = severity === 'error' ? '2.5px' : '2.25px';
    rules.push(
      `[data-testid="flow-canvas-validation-scope"] .react-flow__edge[data-id="${escaped}"] .react-flow__edge-path { stroke: ${token}; stroke-width: ${width}; }`,
    );
  }
  return rules.join('\n');
}

export function DedicatedFlowGraphView(
  props: DedicatedFlowGraphViewProps,
): ReactElement {
  const {
    registry: rawRegistry,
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
    selectedNode,
    bannerTitle,
    bannerMessages,
    canDismissBanner,
    onBackToFlows,
    onChangeEdgeMode,
    onChangeEdgeInteraction,
    onChangeTurnFilter,
    onToggleHideTalkLines,
    onRefreshSavedFlows,
    onSave,
    onRun,
    onCancel,
    onBrowseDirectory,
    onCheckDirectory,
    onCreateDirectory,
    onCloseInspector,
    onUpdateNode,
    onDeleteNode,
    onDismissBanner,
    versionsClient,
    flowClient,
    onFlowRestored,
    builderDraftId,
    isBuilderDraft,
    builderClient,
    builderProjectId,
    onBackToBuilder,
    invocationsClient,
    runWorkspace,
    handoversClient,
    harnessClient,
  } = props;
  const registry = useMemo(
    () => ensureNodePluginRegistry(rawRegistry),
    [rawRegistry],
  );
  const { locale, t } = useI18n();
  const paletteModel = useThemeSlot('palette.model');
  const paletteSide = useThemeSlot('palette.side');
  const inspectorSide = useThemeSlot('inspector.side');
  const graphSkin = useGraphSkin();
  const rightCornerTopClass =
    !graphSkin.isBuiltin &&
    graphSkin.toolbar.position === 'top' &&
    graphSkin.toolbar.align === 'end'
      ? 'top-14'
      : 'top-3';
  const inspectorOverlayClass =
    inspectorSide === 'left'
      ? 'max-xl:absolute max-xl:inset-y-0 max-xl:left-0 max-xl:z-30 max-xl:flex max-xl:shadow-pop xl:order-2 xl:flex xl:h-full xl:shrink-0'
      : 'max-xl:absolute max-xl:inset-y-0 max-xl:right-0 max-xl:z-30 max-xl:flex max-xl:shadow-pop xl:order-4 xl:flex xl:h-full xl:shrink-0';

  const activeBuilderDraft = useBuilderStore((state) => state.activeDraft);
  const isDraftMode = isBuilderDraft === true || builderDraftId !== undefined;
  const resolvedDraftId =
    builderDraftId ?? (isDraftMode ? activeBuilderDraft?.id : undefined);

  const [isConfigModalOpen, setIsConfigModalOpen] = useState<boolean>(false);
  const [isDefaultPinsOpen, setIsDefaultPinsOpen] = useState<boolean>(false);
  const [isBuilderSheetOpen, setIsBuilderSheetOpen] = useState<boolean>(false);
  const [isVersionHistoryOpen, setIsVersionHistoryOpen] =
    useState<boolean>(false);
  const [isInterfaceOpen, setIsInterfaceOpen] = useState<boolean>(false);
  const [usedBy, setUsedBy] = useState<UsedBy | null>(null);
  const [breakages, setBreakages] = useState<readonly FlowInterfaceBreakage[]>([]);
  /** Counts the saves made inside frames, so the flows they run are read again. */
  const [childSaves, setChildSaves] = useState<number>(0);
  const [trail, setTrail] = useState<{ readonly at: FlowId; readonly flows: BackTrail }>({ at: '', flows: NO_TRAIL });
  const [workspacePickerMode, setWorkspacePickerMode] = useState<
    'run' | 'change' | null
  >(null);
  const [viewMode, setViewMode] = useState<'graph' | 'list'>('graph');
  const [isPaletteCollapsed, setIsPaletteCollapsed] = useState<boolean>(false);
  const [isFloatingPaletteCollapsed, setIsFloatingPaletteCollapsed] = useState<boolean>(false);
  const rightCornerRightClass =
    rightCornerTopClass === 'top-14' &&
    paletteModel === 'floating' &&
    !isFloatingPaletteCollapsed
      ? paletteSide === 'left'
        ? 'right-64'
        : 'right-56'
      : 'right-3';
  const [activeRoundFilter, setActiveRoundFilter] = useState<string | null>(
    null,
  );
  const [selectedStepSelection, setSelectedStepSelection] = useState<{
    readonly flowId: FlowId;
    readonly stepId: string;
  } | null>(null);
  const [fitViewSignal, setFitViewSignal] = useState<number>(0);
  const [isValidationPanelOpen, setIsValidationPanelOpen] = useState<boolean>(false);
  const canvasScopeRef = useRef<HTMLDivElement>(null);
  const [canvasSelection, setCanvasSelection] = useState<{ readonly flowId: FlowId; readonly nodeIds: readonly NodeId[] }>(() => ({ flowId: '', nodeIds: [] }));
  const flowId = useFlowGraphStore((state) => state.flowId);
  const flowName = useFlowGraphStore((state) => state.name);
  const flowDescription = useFlowGraphStore((state) => state.description);
  const flowUiMeta = useFlowGraphStore((state) => state.flowUiMeta);
  const nodes = useFlowGraphStore((state) => state.nodes);
  const edges = useFlowGraphStore((state) => state.edges);
  const isFlowDirty = useFlowGraphStore((state) => state.isDirty);
  const validationDiagnostics = useFlowGraphStore((state) => state.validationDiagnostics);
  const validationFindings = useFlowGraphStore((state) => state.validationFindings);
  const isValidatingDraft = useFlowGraphStore((state) => state.isValidatingDraft);
  const harnesses = useAgentRosterStore((state) => state.harnesses);
  const catalogSaved = useCatalogStore((state) => state.saved);
  const canUndo = useFlowGraphStore((state) => state.undoStack.length > 0);
  const canRedo = useFlowGraphStore((state) => state.redoStack.length > 0);
  const undoGraphMutation = useFlowGraphStore((state) => state.undoGraphMutation);
  const redoGraphMutation = useFlowGraphStore((state) => state.redoGraphMutation);
  const targetsKey = useMemo(
    () => [...new Set(nodes.flatMap((node) => ('SubFlow' in node.kind && node.kind.SubFlow.flow_id !== '' ? [node.kind.SubFlow.flow_id] : [])))].sort().join('\n'),
    [nodes],
  );
  // Only a flow with flow steps follows the run, so a live run never re-renders the others.
  const runNodes = useRunTelemetryStore((state) => (targetsKey === '' ? NO_RUN_NODES : state.nodesById));
  const flowApi = useMemo(() => flowClient ?? createFlowApiClient(apiBaseUrl), [apiBaseUrl, flowClient]);
  const usagesApi = useMemo(() => handoversClient ?? createHandoversApiClient(apiBaseUrl), [apiBaseUrl, handoversClient]);
  const versionsApi = useMemo(() => versionsClient ?? createVersionsApiClient(apiBaseUrl), [apiBaseUrl, versionsClient]);
  const focusedFrameId = useFlowGraphStore((state) => state.focusedFrameId);
  const backTrail = trail.at === flowId ? trail.flows : NO_TRAIL;

  const [rememberedPref, setRememberedPref] = useState<{
    readonly flowId: FlowId;
    readonly path: string | null;
  }>(() => ({
    flowId,
    path: getRememberedFlowWorkspace(flowId),
  }));
  if (rememberedPref.flowId !== flowId) {
    setRememberedPref({
      flowId,
      path: getRememberedFlowWorkspace(flowId),
    });
  }
  const rememberedWorkspace =
    rememberedPref.flowId === flowId ? rememberedPref.path : null;
  const rememberedFolderName =
    rememberedWorkspace !== null
      ? folderDisplayName(rememberedWorkspace)
      : null;

  const hasExplicitWorkspace = useMemo<boolean>(
    () => flowHasExplicitWorkspaceInput(nodes),
    [nodes],
  );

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
      if (isDialogOpen()) {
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
      if (
        !event.defaultPrevented &&
        ((hasPrimaryMod && event.shiftKey && keyLower === 'z') ||
          (hasPrimaryMod && !event.shiftKey && keyLower === 'y'))
      ) {
        event.preventDefault();
        useFlowGraphStore.getState().redoGraphMutation();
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

  const handleShowAllSteps = useCallback((): void => {
    setActiveRoundFilter(null);
    onChangeTurnFilter(null);
  }, [onChangeTurnFilter]);

  const handleSelectRoundFilter = useCallback(
    (roundId: string | null): void => {
      setActiveRoundFilter(roundId);
      if (roundId !== null) {
        onChangeTurnFilter(null);
      }
    },
    [onChangeTurnFilter],
  );

  const currentGraph: FlowGraph = useMemo(() => ({
    id: flowId,
    name: flowName,
    description: flowDescription,
    nodes: [...nodes],
    edges: [...edges],
    ...(flowUiMeta !== null ? { ui_meta: flowUiMeta } : {}),
  }), [flowId, flowName, flowDescription, nodes, edges, flowUiMeta]);

  // Reads once per flow which flows run it, and those flows, so a save can say what it breaks there.
  useEffect(() => {
    if (isDraftMode || flowId === '') return undefined;
    let live = true;
    const load = async (): Promise<void> => {
      const usages = await usagesApi.listFlowUsages(flowId);
      const ids = [...new Set(usages.filter((usage) => usage.pinned_version == null).map((usage) => usage.flow_id))];
      const read = await Promise.all(ids.map(async (id) => {
        try { return turnRoundFlowEngine.extractConfigFile(await flowApi.getFlow(id)); } catch { return null; }
      }));
      if (live) setUsedBy({ flowId, usages, parents: read.filter((flow): flow is NonNullable<typeof flow> => flow !== null) });
    };
    load().catch(() => undefined);
    return (): void => { live = false; };
  }, [flowApi, flowId, isDraftMode, usagesApi]);

  // The flows the steps run, drawn inside them; what each takes, for the steps' cards.
  const expanded = useExpandedPipeline(currentGraph, flowApi, versionsApi, childSaves);
  const frameIds = expanded.pipeline?.frameIds ?? [];
  const foldedCount = expanded.pipeline?.autoFoldedFrameIds.length ?? 0;
  const hasOpenFrames = expanded.pipeline?.nodes.some((node) => node.kind === 'frame') === true;
  const focusTrail = useMemo(() => frameTrail(expanded.pipeline, focusedFrameId), [expanded.pipeline, focusedFrameId]);
  // The focused frame's flow, for its simple changes in place.
  const focusedFlow = useMemo(() => {
    const frame = expanded.pipeline?.nodes.find((node) => node.id === focusedFrameId);
    if (frame?.childFlow == null || !('SubFlow' in frame.instance.node.kind)) return null;
    return { frameId: frame.id, flow: frame.childFlow, pinned: frame.instance.node.kind.SubFlow.pinned_version ?? null, parentFlowId: frame.flowId };
  }, [expanded.pipeline, focusedFrameId]);

  const subflowCard = useMemo<SubflowCardInfo>(
    () => ({ graph: { nodes: [...nodes], ui_meta: flowUiMeta }, snapshot: lastRunSnapshot(runNodes), takes: expanded.takes }),
    [expanded.takes, flowUiMeta, nodes, runNodes],
  );

  const loadIntoEditor = useCallback(async (id: FlowId): Promise<void> => {
    const loaded = await flowApi.getFlow(id);
    const normalized = (loaded.ui_meta?.turns.length ?? 0) > 0 ? turnRoundFlowEngine.ensureStartAndEndNodes(loaded) : loaded;
    useFlowGraphStore.getState().loadFlow(normalized, flowApi.getFlowRevision?.(loaded.id) ?? null);
  }, [flowApi]);

  // Opens another flow in this editor, keeping the path back; unsaved changes stay until saved.
  const goToFlow = useCallback((target: FlowId, flows: BackTrail, nodeId: NodeId | null): void => {
    if (useFlowGraphStore.getState().isDirty) { toast.info(translate(locale, 'flowGraph.saveFirst')); return; }
    void loadIntoEditor(target).then(() => {
      setTrail({ at: target, flows });
      onChangeTurnFilter(null);
      if (nodeId !== null) useFlowGraphStore.getState().selectNode(nodeId);
    }).catch(() => { toast.error(translate(locale, 'flowGraph.openFailed')); });
  }, [loadIntoEditor, locale, onChangeTurnFilter]);

  const handleOpenSubflow = useCallback((target: FlowId, nodeId: NodeId | null): void => {
    goToFlow(target, [...backTrail, { id: flowId, name: flowName }], nodeId);
  }, [backTrail, flowId, flowName, goToFlow]);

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

  // A flow chosen in the palette goes into the selected or shown step, returning what that step needs.
  const paletteStep = orderedSteps.find((step) => step.id === (selectedStepId ?? activeTurnFilter)) ?? orderedSteps[0] ?? null;
  const handleAddPaletteSubFlow = useCallback(
    (flow: { readonly id: FlowId; readonly name: string }, outputKind: OutputKind): void => {
      const storeState = useFlowGraphStore.getState();
      const created = createPaletteFlowNode({
        registry, existingNodes: storeState.nodes, kind: 'SubFlow', position: allocateNextPalettePosition(storeState.nodes.length),
        turnId: paletteStep?.id ?? null, roundId: storeState.flowUiMeta?.active_round_id ?? null,
      });
      if (!('SubFlow' in created.kind)) return;
      storeState.addNode({ ...created, label: flow.name, kind: { SubFlow: { ...created.kind.SubFlow, flow_id: flow.id, output_kind: outputKind } } });
      storeState.selectNode(created.id);
    },
    [paletteStep, registry],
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
      const agent = preferredAgent ?? rosterAgents[0];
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

  const preloadInspectorForNodeId = useCallback(
    (nodeId: NodeId): void => {
      const target = useFlowGraphStore
        .getState()
        .nodes.find((entry) => entry.id === nodeId);
      if (target !== undefined) {
        preloadInspectorsForNode(registry, target);
      }
    },
    [registry],
  );

  // Warm inspector chunks for visible node types during browser idle time after the graph mounts.
  // Keyed on distinct node kind tags so 60 Hz drag position updates never re-schedule idle work.
  const inspectableKindKey = useMemo<string>(() => {
    const tags = new Set<string>();
    for (const node of nodes) {
      if ('Start' in node.kind || 'End' in node.kind) continue;
      const tag = Object.keys(node.kind)[0];
      if (tag !== undefined) tags.add(tag);
    }
    return [...tags].sort().join(',');
  }, [nodes]);

  const latestNodesRef = useRef<readonly FlowNode[]>(nodes);
  useEffect(() => {
    latestNodesRef.current = nodes;
  }, [nodes]);

  useEffect(() => {
    if (inspectableKindKey.length === 0) return undefined;
    const warmUp = (): void => {
      preloadInspectorsForNodes(registry, latestNodesRef.current);
    };
    if (
      typeof window.requestIdleCallback === 'function' &&
      typeof window.cancelIdleCallback === 'function'
    ) {
      const idleId = window.requestIdleCallback(warmUp, { timeout: 1000 });
      return (): void => {
        window.cancelIdleCallback(idleId);
      };
    }
    const timerId = window.setTimeout(warmUp, 150);
    return (): void => {
      window.clearTimeout(timerId);
    };
  }, [inspectableKindKey, registry]);

  const handleSelectNodeFromStepDrawer = useCallback(
    (nodeId: NodeId): void => {
      preloadInspectorForNodeId(nodeId);
      setSelectedStepSelection(null);
      useFlowGraphStore.getState().selectNode(nodeId);
    },
    [preloadInspectorForNodeId],
  );

  const handleFlowRestored = useCallback(
    async (detail: EntityVersionDetail): Promise<void> => {
      const targetFlowId = flowId;
      try {
        await loadIntoEditor(targetFlowId);
      } catch {
        // Best-effort reload when running offline/mocked without a flowClient.
      }
      onRefreshSavedFlows();
      await onFlowRestored?.(targetFlowId, detail);
    },
    [flowId, loadIntoEditor, onFlowRestored, onRefreshSavedFlows],
  );

  const runFlow = useCallback(
    (workspaceRoot?: string): void => {
      const targetFlowId = flowId;
      void onRun(workspaceRoot).catch((err: unknown) => {
        if (
          workspaceRoot !== undefined &&
          err instanceof FlowApiError &&
          err.status === 422
        ) {
          forgetFlowWorkspace(targetFlowId);
          setRememberedPref((prev) =>
            prev.flowId === targetFlowId
              ? { flowId: targetFlowId, path: null }
              : prev,
          );
        }
      });
    },
    [flowId, onRun],
  );

  const handleSelectedNodeIdsChange = useCallback((nodeIds: readonly NodeId[]): void => {
    setCanvasSelection({ flowId, nodeIds });
  }, [flowId]);

  const effectiveSelectedNodeIds = useMemo<readonly NodeId[]>(
    () => (canvasSelection.flowId === flowId && canvasSelection.nodeIds.length > 0 ? canvasSelection.nodeIds : selectedNode !== null ? [selectedNode.id] : []),
    [canvasSelection, flowId, selectedNode],
  );

  const canGroupAsLoop = useMemo<boolean>(() => {
    if (effectiveSelectedNodeIds.length === 0) return false;
    const nodeById = new Map<NodeId, FlowNode>(nodes.map((n) => [n.id, n]));
    const eligible = effectiveSelectedNodeIds.map((id) => nodeById.get(id)).filter((n): n is FlowNode => n !== undefined && isLoopMemberEligible(n));
    const first = eligible[0];
    if (first === undefined) return false;
    const commonTurnId = first.ui_meta?.turn_id ?? null;
    return eligible.every((n) => (n.ui_meta?.turn_id ?? null) === commonTurnId);
  }, [effectiveSelectedNodeIds, nodes]);

  const handleGroupSelectionAsLoop = useCallback((): void => {
    if (effectiveSelectedNodeIds.length > 0) useFlowGraphStore.getState().groupSelectionAsLoop(effectiveSelectedNodeIds);
  }, [effectiveSelectedNodeIds]);

  const fitViewPadding = useMemo(
    () =>
      paletteModel === 'floating'
        ? computeFloatingPaletteFitPadding(paletteSide, isFloatingPaletteCollapsed)
        : undefined,
    [paletteModel, paletteSide, isFloatingPaletteCollapsed],
  );

  const handleToolbarFitView = useCallback((): void => { setFitViewSignal((prev) => prev + 1); }, []);

  useEffect(() => {
    const harnessDescriptors = harnesses.length > 0 ? harnesses.map((h) => h.descriptor) : undefined;
    const installedHarnesses = harnesses.length > 0 ? new Set(harnesses.filter((h) => h.detection.installed).map((h) => h.descriptor.harness_id)) : undefined;
    const merged = catalogSaved?.merged;
    const catalogEntries = merged != null
      ? Object.fromEntries(
          Object.entries(merged)
            .filter((pair): pair is [string, NonNullable<(typeof pair)[1]>] => pair[1] != null)
            .map(([id, entry]) => [id, entry.entries]),
        )
      : undefined;
    useFlowGraphStore.getState().setValidationContext({
      agents: rosterAgents,
      ...(harnessDescriptors !== undefined ? { harnesses: harnessDescriptors } : {}),
      ...(catalogEntries !== undefined ? { catalogEntries } : {}),
      ...(installedHarnesses !== undefined ? { installedHarnesses } : {}),
    });
  }, [harnesses, rosterAgents, catalogSaved]);

  useEffect(() => {
    if (flowClient?.validateFlowDraft === undefined) return undefined;
    const timer = setTimeout(() => { void useFlowGraphStore.getState().syncDraftValidation(flowClient, flowId, currentGraph); }, 250);
    return (): void => { clearTimeout(timer); };
  }, [flowClient, flowId, currentGraph]);

  const markedValidationElementsRef = useRef<Set<Element>>(new Set());

  const validationSeverities = useMemo(() => {
    const nodeSeverities = new Map<string, ValidationSeverity>();
    const edgeSeverities = new Map<string, ValidationSeverity>();
    const mark = (
      map: Map<string, ValidationSeverity>,
      key: string | null | undefined,
      severity: ValidationSeverity,
    ): void => {
      if (key != null && map.get(key) !== 'error') {
        map.set(key, severity);
      }
    };
    for (const diagnostic of validationDiagnostics) {
      mark(nodeSeverities, diagnostic.node_id, diagnostic.severity);
      mark(nodeSeverities, diagnostic.loop_id, diagnostic.severity);
      mark(edgeSeverities, diagnostic.edge_id, diagnostic.severity);
    }
    return {
      nodeSeverities,
      edgeSeverities,
      css: buildValidationDecorationCss(nodeSeverities, edgeSeverities),
    };
  }, [validationDiagnostics]);

  useEffect(() => {
    const prevMarked = markedValidationElementsRef.current;
    const root = viewMode === 'graph' ? canvasScopeRef.current : null;
    if (root === null) {
      for (const el of prevMarked) {
        el.removeAttribute('data-validation-severity');
      }
      prevMarked.clear();
      return;
    }

    const { nodeSeverities, edgeSeverities } = validationSeverities;
    if (nodeSeverities.size === 0 && edgeSeverities.size === 0) {
      if (prevMarked.size > 0) {
        for (const el of prevMarked) {
          el.removeAttribute('data-validation-severity');
        }
        prevMarked.clear();
      }
      return;
    }

    const nextMarked = new Set<Element>();
    for (const [nodeId, severity] of nodeSeverities) {
      const escaped = escapeCssAttrValue(nodeId);
      root.querySelectorAll(`[data-node-id="${escaped}"]`).forEach((el) => {
        el.setAttribute('data-validation-severity', severity);
        nextMarked.add(el);
      });
    }
    for (const [edgeId, severity] of edgeSeverities) {
      const escaped = escapeCssAttrValue(edgeId);
      root
        .querySelectorAll(`.react-flow__edge[data-id="${escaped}"]`)
        .forEach((el) => {
          el.setAttribute('data-validation-severity', severity);
          nextMarked.add(el);
        });
    }
    for (const el of prevMarked) {
      if (!nextMarked.has(el)) {
        el.removeAttribute('data-validation-severity');
      }
    }
    markedValidationElementsRef.current = nextMarked;
  }, [validationSeverities, viewMode]);

  useEffect(() => (): void => {
    markedValidationElementsRef.current.clear();
  }, []);

  const handleSelectDiagnostic = useCallback((diag: ValidationDiagnostic): void => {
    const targetNodeId = diag.node_id ?? diag.loop_id ?? null;
    if (targetNodeId !== null) {
      preloadInspectorForNodeId(targetNodeId);
      setSelectedStepSelection(null);
      if (diag.turn_id != null && activeTurnFilter !== null && activeTurnFilter !== diag.turn_id) onChangeTurnFilter(null);
      useFlowGraphStore.getState().selectNode(targetNodeId);
    } else if (diag.turn_id != null) { handleTimelineSelectStep(diag.turn_id); }
    else if (diag.edge_id != null) {
      const edge = edges.find((e) => e.id === diag.edge_id);
      if (edge !== undefined) {
        preloadInspectorForNodeId(edge.source_node);
        setSelectedStepSelection(null);
        useFlowGraphStore.getState().selectNode(edge.source_node);
      }
    }
  }, [activeTurnFilter, edges, handleTimelineSelectStep, onChangeTurnFilter, preloadInspectorForNodeId]);

  const handleToolbarRun = useCallback((): void => {
    const graphState = useFlowGraphStore.getState();
    if (
      graphState.validationErrors.length > 0 ||
      flowHasExplicitWorkspaceInput(graphState.nodes)
    ) {
      runFlow();
      return;
    }
    if (rememberedWorkspace !== null) {
      runFlow(rememberedWorkspace);
      return;
    }
    setWorkspacePickerMode('run');
  }, [rememberedWorkspace, runFlow]);

  const syncDraftNow = useCallback(async (): Promise<void> => {
    if (!isDraftMode || resolvedDraftId === undefined || activeBuilderDraft === null) return;
    const graph: FlowGraph = {
      id: flowId,
      name: flowName,
      description: flowDescription,
      nodes: [...nodes],
      edges: [...edges],
      ...(flowUiMeta !== null ? { ui_meta: flowUiMeta } : {}),
    };
    let config: ReturnType<typeof turnRoundFlowEngine.extractConfigFile>;
    try { config = turnRoundFlowEngine.extractConfigFile(graph); } catch { return; }
    const existing = activeBuilderDraft.current.flows ?? [];
    const idx = existing.findIndex((f) => f.flow_id === config.flow_id);
    const updated: BuilderDraftFlow = idx >= 0 && existing[idx] !== undefined ? { ...existing[idx], config } : { flow_id: config.flow_id, config, base_revision: null, is_new: true };
    const snapshot: BuilderDraftSnapshot = {
      ...(activeBuilderDraft.current.agents !== undefined ? { agents: activeBuilderDraft.current.agents } : {}),
      flows: idx >= 0 ? existing.map((f, i) => (i === idx ? updated : f)) : [updated, ...existing],
      ...(activeBuilderDraft.current.rationales !== undefined ? { rationales: activeBuilderDraft.current.rationales } : {}),
    };
    await useBuilderStore.getState().syncHandEditedDraft(builderClient ?? createBuilderApiClient(apiBaseUrl), resolvedDraftId, snapshot, builderProjectId);
  }, [activeBuilderDraft, apiBaseUrl, builderClient, builderProjectId, edges, flowDescription, flowId, flowName, flowUiMeta, isDraftMode, nodes, resolvedDraftId]);

  useEffect(() => {
    if (!isDraftMode || !isFlowDirty) return undefined;
    const timer = window.setTimeout((): void => { void syncDraftNow(); }, 200);
    return (): void => { window.clearTimeout(timer); };
  }, [isDraftMode, isFlowDirty, syncDraftNow]);

  const handleEffectiveSave = useCallback((): void => {
    if (isDraftMode) { void syncDraftNow(); return; }
    const parents = usedBy?.flowId === flowId ? usedBy.parents : [];
    let found: FlowInterfaceBreakage[] = [];
    try { found = parents.length > 0 ? checkInterfaceBreakage(turnRoundFlowEngine.extractConfigFile(currentGraph), parents) : []; } catch { found = []; }
    if (found.length > 0) { setBreakages(found); return; }
    onSave();
  }, [currentGraph, flowId, isDraftMode, onSave, syncDraftNow, usedBy]);

  const handleBackToBuilder = useCallback((): void => {
    if (useFlowGraphStore.getState().isDirty) void syncDraftNow();
    if (onBackToBuilder !== undefined) onBackToBuilder();
    else onBackToFlows();
  }, [onBackToBuilder, onBackToFlows, syncDraftNow]);

  return (
    <div data-testid="dedicated-flow-graph-view" className="flex min-h-0 flex-1 flex-col overflow-hidden bg-background text-foreground">
      {/* The flow's name is an editable field in the toolbar; screen readers get it as the page title. */}
      <h1 className="sr-only">{flowName.trim().length > 0 ? flowName : t('flowGraph.editor')}</h1>
      {isDraftMode ? (
        <div {...part('alert', { tone: 'warning' })} data-testid="builder-draft-editor-banner" className="flex shrink-0 items-center justify-between gap-3 border-b border-border bg-card px-3 py-2 text-card-foreground">
          <div className="flex items-center gap-2">
            <Badge tone="warning" testId="builder-draft-editor-pill">{t('flowGraph.draftPill')}</Badge>
            <span className="text-xs text-muted-foreground">{t('flowGraph.draftSync')}</span>
          </div>
          <Button variant="secondary" size="sm" testId="builder-back-to-builder-btn" onClick={handleBackToBuilder}>
            <Icon name="arrow-left" aria-hidden="true" />
            <span>{t('flowGraph.backToBuilder')}</span>
          </Button>
        </div>
      ) : null}

      <WorkbenchToolbar
        edgeMode={edgeMode}
        edgeInteraction={edgeInteraction}
        showBottomRow={false}
        savedFlows={savedFlows}
        isSaving={isSaving}
        isStartingRun={isStartingRun}
        isCancellingRun={isCancellingRun}
        onBackToFlows={isDraftMode ? undefined : onBackToFlows}
        onOpenConfigModal={isDraftMode ? undefined : (): void => { setIsConfigModalOpen(true); }}
        onOpenDefaultPins={(): void => { setIsDefaultPinsOpen(true); }}
        onOpenInterface={(): void => { setSelectedStepSelection(null); onCloseInspector(); setIsVersionHistoryOpen(false); setIsInterfaceOpen(true); }}
        onOpenVersionHistory={isDraftMode ? undefined : (): void => { setSelectedStepSelection(null); onCloseInspector(); setIsInterfaceOpen(false); setIsVersionHistoryOpen(true); }}
        onChangeEdgeMode={onChangeEdgeMode}
        onChangeEdgeInteraction={onChangeEdgeInteraction}
        onRefreshSavedFlows={onRefreshSavedFlows}
        onAddNodeKind={(kind): void => { handleAddPaletteNodeKind(kind); }}
        onSave={handleEffectiveSave}
        onRun={handleToolbarRun}
        onCancel={onCancel}
        canUndo={canUndo}
        canRedo={canRedo}
        onUndo={(): void => { undoGraphMutation(); }}
        onRedo={(): void => { redoGraphMutation(); }}
        canGroupAsLoop={canGroupAsLoop}
        onGroupAsLoop={handleGroupSelectionAsLoop}
        onFitView={handleToolbarFitView}
        onOpenAllFrames={frameIds.length > 0 ? (): void => { useFlowGraphStore.getState().setFramesOpen(frameIds, true); } : undefined}
        onFoldAllFrames={frameIds.length > 0 ? (): void => { useFlowGraphStore.getState().setFramesOpen(frameIds, false); } : undefined}
        hideTalkLines={hideTalkLines}
        onToggleHideTalkLines={onToggleHideTalkLines}
        runFolderAction={
          !hasExplicitWorkspace &&
          rememberedWorkspace !== null &&
          rememberedFolderName !== null ? (
            <Button
              variant="ghost"
              size="md"
              ariaLabel={t('flowGraph.changeRunFolder', { name: rememberedFolderName })}
              title={rememberedWorkspace}
              testId="toolbar-change-run-folder"
              onClick={(): void => {
                setWorkspacePickerMode('change');
              }}
              className="max-w-[160px] px-2 font-normal"
            >
              <span className="min-w-0 truncate">{rememberedFolderName}</span>
            </Button>
          ) : undefined
        }
      />

      <FlowUpperTimelineHeader
        activeTurnFilter={activeTurnFilter}
        selectedStepId={selectedStepId}
        onSelectTurn={handleTimelineSelectStep}
        activeRoundFilter={effectiveRoundFilter}
        onSelectRound={handleSelectRoundFilter}
        rosterAgents={rosterAgents}
        onShowAllSteps={handleShowAllSteps}
        onStepAdded={handleSelectStep}
        isValidationPanelOpen={isValidationPanelOpen}
        onToggleValidationPanel={(): void => { setIsValidationPanelOpen((prev) => !prev); }}
      />

      <div
        data-palette-model={paletteModel}
        data-palette-side={paletteSide}
        data-inspector-side={inspectorSide}
        className="relative flex min-h-0 flex-1 overflow-hidden"
      >
        {bannerMessages.length > 0 ? (
          <div className="pointer-events-none absolute inset-x-0 top-14 z-40 flex justify-center px-4">
            <div className="pointer-events-auto w-full max-w-xl rounded-lg shadow-pop">
              <ErrorBanner
                title={bannerTitle}
                messages={bannerMessages}
                testId="workbench-error-banner"
                {...(canDismissBanner ? { onDismiss: onDismissBanner } : {})}
              />
            </div>
          </div>
        ) : null}

        {viewMode === 'graph' && paletteModel === 'column' ? (
          <FlowPaletteHost
            rosterAgents={rosterAgents}
            onAddNodeKind={handleAddPaletteNodeKind}
            onAddAgent={handleAddPaletteAgent}
            flowClient={flowApi}
            subflowStep={paletteStep}
            onAddSubFlow={handleAddPaletteSubFlow}
            collapsed={isPaletteCollapsed}
            onToggleCollapse={(): void => {
              setIsPaletteCollapsed((prev) => !prev);
            }}
          />
        ) : null}

        <div
          className={
            paletteModel === 'drawer'
              ? 'relative order-3 flex min-h-0 min-w-0 flex-1 flex-col'
              : 'relative order-3 min-h-0 min-w-0 flex-1'
          }
        >
          <div
            className={
              paletteModel === 'drawer' ? 'relative min-h-0 flex-1' : 'contents'
            }
          >
            {viewMode === 'graph' && paletteModel === 'column' ? (
              <button
                {...part('button', { variant: 'ghost', size: 'icon-sm' })}
                type="button"
                data-testid="flow-toggle-palette-sidebar"
                aria-label={
                  isPaletteCollapsed
                    ? t('flowGraph.paletteExpand')
                    : t('flowGraph.paletteCollapse')
                }
                aria-expanded={!isPaletteCollapsed}
                title={
                  isPaletteCollapsed
                    ? t('flowGraph.paletteShow')
                    : t('flowGraph.paletteHide')
                }
                onClick={(): void => {
                  setIsPaletteCollapsed((prev) => !prev);
                }}
                className={
                  paletteSide === 'right'
                    ? 'absolute top-1/2 right-0 z-30 flex h-10 w-4 -translate-y-1/2 cursor-pointer items-center justify-center rounded-l-md bg-sidebar text-muted-foreground/70 transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50'
                    : 'absolute top-1/2 left-0 z-30 flex h-10 w-4 -translate-y-1/2 cursor-pointer items-center justify-center rounded-r-md bg-sidebar text-muted-foreground/70 transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50'
                }
              >
                {(paletteSide === 'right' ? !isPaletteCollapsed : isPaletteCollapsed) ? (
                  <Icon name="chevron-right" className="h-3 w-3" aria-hidden="true" />
                ) : (
                  <Icon name="chevron-left" className="h-3 w-3" aria-hidden="true" />
                )}
              </button>
            ) : null}
            {viewMode === 'graph' ? (
              <div ref={canvasScopeRef} data-testid="flow-canvas-validation-scope" className="absolute inset-0">
                <style>{validationSeverities.css}</style>
                <SubflowCardContext.Provider value={subflowCard}>
                <FlowCanvas
                  registry={registry}
                  edgeMode={edgeMode}
                  edgeInteraction={edgeInteraction}
                  activeTurnFilter={activeTurnFilter}
                  selectedStepId={selectedStepId}
                  activeRoundFilter={effectiveRoundFilter}
                  hideTalkLines={hideTalkLines}
                  onChangeEdgeMode={onChangeEdgeMode}
                  onChangeEdgeInteraction={onChangeEdgeInteraction}
                  onToggleHideTalkLines={onToggleHideTalkLines}
                  paletteAgents={rosterAgents}
                  onChangeTurnFilter={handleSelectTurnFilter}
                  onSelectStep={handleSelectStep}
                  viewMode={viewMode}
                  onChangeViewMode={setViewMode}
                  onSave={handleEffectiveSave}
                  // Open frames move the flow's nodes, so the canvas fits again when the first opens or all fold.
                  fitViewSignal={fitViewSignal * 2 + (hasOpenFrames ? 1 : 0)}
                  fitViewPadding={fitViewPadding}
                  onSelectedNodeIdsChange={handleSelectedNodeIdsChange}
                  expandedPipeline={expanded.pipeline}
                  onOpenSubflow={handleOpenSubflow}
                />
                </SubflowCardContext.Provider>
                {backTrail.length > 0 || focusTrail.length > 0 || foldedCount > 0 ? (
                  <div className="pointer-events-none absolute inset-x-0 top-14 z-20 flex flex-col items-center gap-1 px-4">
                    {backTrail.length > 0 || focusTrail.length > 0 ? (
                      <nav {...part('hud')} aria-label={t('flowGraph.path')} data-testid="flow-tree-breadcrumb" className="pointer-events-auto flex items-center gap-0.5 rounded-xl border border-border bg-popover/90 p-1 text-xs text-popover-foreground shadow-pop backdrop-blur-md">
                        {[
                          ...backTrail.map((flow, i) => ({ key: `flow-${String(i)}`, label: flow.name, go: (): void => { goToFlow(flow.id, backTrail.slice(0, i), null); } })),
                          { key: 'here', label: flowName, go: focusTrail.length > 0 ? (): void => { useFlowGraphStore.getState().focusFrame(null); } : undefined },
                          ...focusTrail.map((frame, i) => ({ key: frame.id, label: frame.label, go: i < focusTrail.length - 1 ? (): void => { useFlowGraphStore.getState().focusFrame(frame.id); } : undefined })),
                        ].map((crumb, i) => (
                          <Fragment key={crumb.key}>
                            {i > 0 ? <span aria-hidden="true" className="px-0.5 text-muted-foreground">▸</span> : null}
                            {crumb.go === undefined ? <span className="px-2 font-medium">{crumb.label}</span> : (
                              <Button variant="ghost" size="sm" testId={`flow-tree-crumb-${String(i)}`} onClick={crumb.go} className="font-normal text-muted-foreground">{crumb.label}</Button>
                            )}
                          </Fragment>
                        ))}
                      </nav>
                    ) : null}
                    {foldedCount > 0 ? (
                      <p {...part('hud')} data-testid="expanded-pipeline-notice" className="pointer-events-auto rounded-lg bg-popover/90 px-2 py-1 text-2xs text-muted-foreground shadow-pop backdrop-blur-md">
                        {t(foldedCount === 1 ? 'flowGraph.folded.one' : 'flowGraph.folded.other', { limit: formatNumber(EXPANDED_PIPELINE_AUTO_FOLD_NODES, locale), count: formatNumber(foldedCount, locale) })}
                      </p>
                    ) : null}
                  </div>
                ) : null}
              </div>
            ) : (
              <div className="absolute inset-0 overflow-auto">
                <FlowGraphListView
                  rosterAgents={rosterAgents}
                  activeTurnFilter={activeTurnFilter}
                  onChangeViewMode={setViewMode}
                  onAddAgent={handleAddPaletteAgent}
                  onPreloadNode={preloadInspectorForNodeId}
                />
              </div>
            )}

            {viewMode === 'graph' && paletteModel === 'floating' ? (
              <FlowPaletteHost
                rosterAgents={rosterAgents}
                onAddNodeKind={handleAddPaletteNodeKind}
                onAddAgent={handleAddPaletteAgent}
                flowClient={flowApi}
                subflowStep={paletteStep}
                onAddSubFlow={handleAddPaletteSubFlow}
                collapsed={isPaletteCollapsed}
                onToggleCollapse={(): void => {
                  setIsPaletteCollapsed((prev) => !prev);
                }}
                onEffectiveCollapsedChange={setIsFloatingPaletteCollapsed}
              />
            ) : null}

            {isValidationPanelOpen ? (
              <div className={`absolute ${rightCornerTopClass} ${rightCornerRightClass} z-30`}>
                <FlowValidationPanel
                  diagnostics={validationDiagnostics} findings={validationFindings} nodes={nodes} turns={orderedSteps} isValidating={isValidatingDraft}
                  onSelectDiagnostic={handleSelectDiagnostic} onClose={(): void => { setIsValidationPanelOpen(false); }}
                />
              </div>
            ) : !isDraftMode ? (
              <div className={`absolute ${rightCornerTopClass} ${rightCornerRightClass} z-20`}>
                <Button
                  variant="secondary"
                  size="sm"
                  testId="flow-ask-builder-btn"
                  onClick={(): void => { setIsBuilderSheetOpen(true); }}
                  className="bg-popover/90 shadow-pop backdrop-blur-md"
                >
                  <Icon name="sparkles" className="size-3.5" aria-hidden="true" />
                  <span>{t('flowGraph.askBuilder')}</span>
                </Button>
              </div>
            ) : null}
          </div>

          {viewMode === 'graph' && paletteModel === 'drawer' ? (
            <FlowPaletteHost
              rosterAgents={rosterAgents}
              onAddNodeKind={handleAddPaletteNodeKind}
              onAddAgent={handleAddPaletteAgent}
              flowClient={flowApi}
              subflowStep={paletteStep}
              onAddSubFlow={handleAddPaletteSubFlow}
              collapsed={isPaletteCollapsed}
              onToggleCollapse={(): void => {
                setIsPaletteCollapsed((prev) => !prev);
              }}
            />
          ) : null}
        </div>

        {isInterfaceOpen ? (
          <div data-inspector-side={inspectorSide} className={inspectorOverlayClass}>
            <FlowInterfaceEditorDrawer
              key={flowId}
              agents={rosterAgents}
              usages={isDraftMode ? [] : usedBy?.flowId === flowId ? usedBy.usages : null}
              onClose={(): void => { setIsInterfaceOpen(false); }}
            />
          </div>
        ) : !isDraftMode && isVersionHistoryOpen ? (
          <div data-inspector-side={inspectorSide} className={inspectorOverlayClass}>
            <VersionHistoryDrawer
              kind="flow"
              entityId={flowId}
              entityName={flowName}
              apiBaseUrl={apiBaseUrl}
              versionsClient={versionsClient}
              onClose={(): void => {
                setIsVersionHistoryOpen(false);
              }}
              onRestored={handleFlowRestored}
            />
          </div>
        ) : focusedFlow !== null ? (
          <div data-inspector-side={inspectorSide} className={inspectorOverlayClass}>
            <InPlaceSubFlowEditDrawer
              key={focusedFlow.frameId}
              flow={focusedFlow.flow}
              pinnedVersion={focusedFlow.pinned}
              parentFlowId={focusedFlow.parentFlowId}
              agents={rosterAgents}
              harnesses={harnesses}
              flowClient={flowApi}
              usagesClient={usagesApi}
              onOpenFlow={(id): void => { handleOpenSubflow(id, null); }}
              onSaved={(): void => { setChildSaves((count) => count + 1); }}
              onClose={(): void => { useFlowGraphStore.getState().focusFrame(null); }}
            />
          </div>
        ) : inspectableNode !== null ? (
          <div data-inspector-side={inspectorSide} className={inspectorOverlayClass}>
            <LazyInspectorHost
              node={inspectableNode}
              registry={registry}
              apiBaseUrl={apiBaseUrl}
              rosterAgents={rosterAgents}
              onClose={onCloseInspector}
              onUpdateNode={onUpdateNode}
              onDeleteNode={onDeleteNode}
              invocationsClient={invocationsClient}
              runWorkspace={runWorkspace}
            />
          </div>
        ) : selectedStep !== null ? (
          <div data-inspector-side={inspectorSide} className={inspectorOverlayClass}>
            <StepInspectorDrawer
              step={selectedStep}
              orderedSteps={orderedSteps}
              nodes={nodes}
              edges={edges}
              rosterAgents={rosterAgents}
              onClose={(): void => {
                setSelectedStepSelection(null);
              }}
              onSelectStep={(nextStepId): void => {
                handleSelectStep(nextStepId);
              }}
              onSelectNode={handleSelectNodeFromStepDrawer}
              onPreloadNode={preloadInspectorForNodeId}
              onAddAgentToStep={handleAddAgentToStep}
              onDeleteStep={handleDeleteStep}
            />
          </div>
        ) : null}
      </div>

      {!isDraftMode ? (
        <FlowConfigModal
          isOpen={isConfigModalOpen}
          graph={currentGraph}
          harnessClient={harnessClient}
          onClose={(): void => {
            setIsConfigModalOpen(false);
          }}
        />
      ) : null}

      <InterfaceBreakageDialog
        breakages={breakages}
        onCancel={(): void => { setBreakages([]); }}
        onConfirm={(): void => { setBreakages([]); onSave(); }}
      />

      <FlowDefaultPinsDialog
        isOpen={isDefaultPinsOpen}
        defaultPins={flowUiMeta?.default_pins ?? []}
        defaultResponderAgentId={flowUiMeta?.default_responder_agent_id}
        questionPolicy={flowUiMeta?.question_policy}
        maxQuestionsPerAsking={flowUiMeta?.max_questions_per_asking}
        steps={orderedSteps}
        nodes={nodes}
        onSave={(patch): void => {
          useFlowGraphStore.getState().setSessionDefaults(patch);
        }}
        onClose={(): void => {
          setIsDefaultPinsOpen(false);
        }}
      />

      {!isDraftMode ? (
        <BuilderModalSheet
          open={isBuilderSheetOpen}
          onClose={(): void => { setIsBuilderSheetOpen(false); }}
          registry={registry}
          apiBaseUrl={apiBaseUrl}
          builderClient={builderClient}
          versionsClient={versionsClient}
          projectId={builderProjectId}
          targetFlowId={flowId}
          entityTitle={flowName}
          savedFlows={savedFlows}
          renderDraftEditor={(ctx): ReactElement => <BuilderDraftGraphEditor {...ctx} />}
          onSaved={onRefreshSavedFlows}
        />
      ) : null}

      <FolderPickerModal
        isOpen={workspacePickerMode !== null}
        title={t('flowGraph.pickFolder')}
        initialPath={rememberedWorkspace ?? undefined}
        requireWritable={true}
        onBrowse={onBrowseDirectory}
        onCheckFolder={onCheckDirectory}
        onCreateFolder={onCreateDirectory}
        onSelect={(selectedPath): void => {
          rememberFlowWorkspace(flowId, selectedPath);
          setRememberedPref({ flowId, path: selectedPath });
          const mode = workspacePickerMode;
          setWorkspacePickerMode(null);
          if (mode === 'run') {
            runFlow(selectedPath);
          }
        }}
        onClose={(): void => {
          setWorkspacePickerMode(null);
        }}
      />
    </div>
  );
}

const defaultBuilderBrowseDirectory = (): Promise<BrowseDirectoryResponse> =>
  Promise.resolve({ current_path: '/', parent_path: null, is_writable_on_disk: false, shortcuts: [], entries: [] });

export function BuilderDraftGraphEditor(props: BuilderDraftEditorContext): ReactElement {
  const {
    draft, registry, apiBaseUrl, builderClient, projectId, savedFlows,
    onExit, onBrowseDirectory, onCheckDirectory, onCreateDirectory,
  } = props;
  const { t } = useI18n();
  const rosterAgents = useAgentRosterStore((s) => s.agents);
  const loading = useBuilderStore((s) => s.loading);
  const error = useBuilderStore((s) => s.error);
  const selectedNodeId = useFlowGraphStore((s) => s.selectedNodeId);
  const flowNodes = useFlowGraphStore((s) => s.nodes);
  const [editorEdgeMode, setEditorEdgeMode] = useState<EdgeKind>('Forward');
  const [editorEdgeInteraction, setEditorEdgeInteraction] = useState<EdgeInteraction>('OutputHandoff');
  const [editorTurnFilter, setEditorTurnFilter] = useState<string | null>(null);
  const [editorHideTalkLines, setEditorHideTalkLines] = useState<boolean>(false);

  const selectedNode = selectedNodeId !== null ? (flowNodes.find((n) => n.id === selectedNodeId) ?? null) : null;
  const noop = (): void => undefined;

  return (
    <DedicatedFlowGraphView
      registry={registry} apiBaseUrl={apiBaseUrl} rosterAgents={rosterAgents} savedFlows={savedFlows}
      edgeMode={editorEdgeMode} edgeInteraction={editorEdgeInteraction} activeTurnFilter={editorTurnFilter}
      hideTalkLines={editorHideTalkLines} isSaving={loading} isStartingRun={false} isCancellingRun={false}
      selectedNode={selectedNode} bannerTitle={t('builder.draft')} bannerMessages={error !== null ? [error] : []}
      canDismissBanner={true} onBackToFlows={onExit} onBackToBuilder={onExit}
      onChangeEdgeMode={setEditorEdgeMode} onChangeEdgeInteraction={setEditorEdgeInteraction}
      onChangeTurnFilter={setEditorTurnFilter} onToggleHideTalkLines={(): void => { setEditorHideTalkLines((prev) => !prev); }}
      onRefreshSavedFlows={noop} onSave={noop} onRun={async (): Promise<void> => undefined} onCancel={noop}
      onBrowseDirectory={onBrowseDirectory ?? defaultBuilderBrowseDirectory} onCheckDirectory={onCheckDirectory}
      onCreateDirectory={onCreateDirectory} onCloseInspector={(): void => { useFlowGraphStore.getState().selectNode(null); }}
      onUpdateNode={(updated): void => { useFlowGraphStore.getState().updateNode(updated); }}
      onDeleteNode={(nodeId): void => { useFlowGraphStore.getState().removeNode(nodeId); }}
      onDismissBanner={(): void => { useBuilderStore.setState({ error: null }); }}
      builderDraftId={draft.id} isBuilderDraft={true} builderClient={builderClient} builderProjectId={projectId}
    />
  );
}
