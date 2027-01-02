import {
  Suspense,
  createElement,
  lazy,
  startTransition,
  useCallback,
  useDeferredValue,
  useEffect,
  useMemo,
  useRef,
  useState,
} from 'react';
import type { ComponentType, KeyboardEvent, LazyExoticComponent, ReactElement } from 'react';
import { describeNodeAgent } from '@prometheon/contracts';
import type {
  AgentProfile,
  EntityVersionSummary,
  FlowEdge,
  FlowGraph,
  FlowId,
  FlowNode,
  FlowSummary,
  FlowTurnDef,
  InspectorPanelProps,
  InspectorPlugin,
  NodeId,
  PluginRegistry,
  PluginSurfaceScope,
  PluginTraceList,
} from '@prometheon/contracts';
import {
  codeLoopFacts,
  createCodeNodesApiClient,
  createFlowApiClient,
  createPromptPartsClient,
  createVersionsApiClient,
  evaluateNodeReplacements,
  mayCarryStopsYolo,
  selectNodeLogs,
  selectNodeRuntime,
  useAgentRosterStore,
  useFlowGraphStore,
  usePluginsStore,
  useProjectStore,
  useRunTelemetryStore,
  useNavigationStore,
  useSessionStore,
} from '@prometheon/domain';
import type { FlowApiClient, InvocationsApiClient, PluginsApiClient, PromptPartsClient, VersionsApiClient } from '@prometheon/domain';
import { validationErrorText } from './flows/validationWords';
import { useOfflineBundledAgents } from './offlineDefinitions';
import { findProjectById } from './projectLookup';
import {
  NodeReplacementPanel,
  countAgentTurnsInGraph,
  loadPluginTracePanel,
} from '@prometheon/inspectors';
import { activePluginSwitches } from '@prometheon/contracts';
import { ScopedPluginSlot, defaultPluginsClient, pluginRows, usePluginScopes } from './plugins/AgentPluginsSection';
import { FlowStepsProvider, NodeFallbackBadge } from '@prometheon/nodes';
import { Button, DrawerShell, ErrorBoundary, Icon, cn, getLocale, part, toast, translate, trapTab, useFocusReturn, useI18n, useThemeSlot } from '@prometheon/ui';

export interface LazyInspectorHostProps {
  readonly node: FlowNode;
  readonly registry: PluginRegistry;
  readonly apiBaseUrl: string;
  readonly onClose: () => void;
  readonly onUpdateNode: (updated: FlowNode) => void;
  readonly onDeleteNode?: ((nodeId: NodeId) => void) | undefined;
  readonly onDuplicateNode?: ((nodeId: NodeId) => void) | undefined;
  readonly graph?: FlowGraph | undefined;
  readonly rosterAgents?: readonly AgentProfile[] | undefined;
  readonly onReplaceNode?:
    | ((replacementNode: FlowNode, remappedEdges: readonly FlowEdge[]) => void)
    | undefined;
  /** Reads an invocation's logged tool calls; null in tests, which then fetch nothing. */
  readonly invocationsClient?: InvocationsApiClient | null | undefined;
  /** The folder the shown run works in; plugin traces and panels follow its project. */
  readonly runWorkspace?: string | null | undefined;
  /** Lists the flows a flow step may run; defaults to the daemon at `apiBaseUrl`. */
  readonly flowsClient?: Pick<FlowApiClient, 'listFlows'> | undefined;
  /** Reads a flow's saved versions; defaults to the daemon at `apiBaseUrl`. */
  readonly versionsClient?: Pick<VersionsApiClient, 'listVersions'> | undefined;
  /** Reads an invocation's prompt parts by source; defaults to the daemon at `apiBaseUrl`. */
  readonly promptPartsClient?: Pick<PromptPartsClient, 'invocationParts'> | undefined;
}

type InspectorHostMode = 'inspect' | 'config' | 'replace';

type InspectorComponent = ComponentType<InspectorPanelProps>;

// Module-level WeakMaps keyed by InspectorPlugin instance so preloaded promises,
// synchronously resolved components, and React.lazy wrappers are shared once per
// plugin without cross-test collisions.
/** One remembered width for the node drawers of the flow editor (configure, replace, loading). */
const NODE_DRAWER_WIDTH_KEY = 'prometheon.node-inspector.drawer-width.v1';

const inspectorLoadPromises = new WeakMap<
  InspectorPlugin,
  ReturnType<InspectorPlugin['loadComponent']>
>();
const resolvedInspectorComponents = new WeakMap<
  InspectorPlugin,
  InspectorComponent
>();
const inspectorComponentCache = new WeakMap<
  InspectorPlugin,
  InspectorComponent
>();

function loadInspectorModule(
  plugin: InspectorPlugin,
): ReturnType<InspectorPlugin['loadComponent']> {
  const existing = inspectorLoadPromises.get(plugin);
  if (existing !== undefined) {
    return existing;
  }
  const pending = plugin
    .loadComponent()
    .then((mod) => {
      resolvedInspectorComponents.set(plugin, mod.default);
      return mod;
    })
    .catch((err: unknown) => {
      inspectorLoadPromises.delete(plugin);
      throw err;
    });
  inspectorLoadPromises.set(plugin, pending);
  return pending;
}

/** Preloads an inspector plugin's lazy chunk once, sharing the promise with React.lazy. */
export function preloadInspectorPlugin(plugin: InspectorPlugin): void {
  void loadInspectorModule(plugin).catch(() => undefined);
}

/** Preloads all matching inspector plugin chunks for a node on hover/focus. */
export function preloadInspectorsForNode(
  registry: PluginRegistry,
  node: FlowNode,
): void {
  if ('Start' in node.kind || 'End' in node.kind) {
    return;
  }
  for (const plugin of registry.getInspectorsForNode(node)) {
    preloadInspectorPlugin(plugin);
  }
}

/** Preloads matching inspector plugin chunks for all inspectable nodes in a graph (deduplicated). */
export function preloadInspectorsForNodes(
  registry: PluginRegistry,
  nodes: readonly FlowNode[],
): void {
  const seen = new Set<InspectorPlugin>();
  for (const node of nodes) {
    if ('Start' in node.kind || 'End' in node.kind) {
      continue;
    }
    for (const plugin of registry.getInspectorsForNode(node)) {
      if (seen.has(plugin)) {
        continue;
      }
      seen.add(plugin);
      preloadInspectorPlugin(plugin);
    }
  }
}

function hasResolvedInspector(plugin: InspectorPlugin): boolean {
  return resolvedInspectorComponents.has(plugin);
}

function getInspectorComponent(plugin: InspectorPlugin): InspectorComponent {
  const cached = inspectorComponentCache.get(plugin);
  if (cached !== undefined) {
    return cached;
  }
  const resolved = resolvedInspectorComponents.get(plugin);
  if (resolved !== undefined) {
    inspectorComponentCache.set(plugin, resolved);
    return resolved;
  }
  const next: LazyExoticComponent<InspectorComponent> = lazy(() =>
    loadInspectorModule(plugin),
  );
  inspectorComponentCache.set(plugin, next);
  return next;
}

/** Below 1280px the inspector covers the canvas (DESIGN §5): the host then holds the focus. */
function useOverlaysCanvas(): boolean {
  const [narrow, setNarrow] = useState(() => window.innerWidth < 1280);
  useEffect(() => {
    const fit = (): void => { setNarrow(window.innerWidth < 1280); };
    window.addEventListener('resize', fit);
    return (): void => { window.removeEventListener('resize', fit); };
  }, []);
  return narrow;
}

function InspectorSuspenseFallback(props: {
  readonly label: string;
  readonly headerActions?: ReactElement | undefined;
  readonly onClose: () => void;
}): ReactElement {
  return (
    <DrawerShell
      title={props.label}
      subtitle={translate(getLocale(), 'lazyInspector.loading')}
      headerActions={props.headerActions}
      onClose={props.onClose}
      testId="inspector-loading-fallback"
      storageKey={NODE_DRAWER_WIDTH_KEY}
    >
      <div className="flex h-40 items-center justify-center">
        <p className="text-xs text-muted-foreground">
          {translate(getLocale(), 'lazyInspector.loading')}
        </p>
      </div>
    </DrawerShell>
  );
}

const LazyPluginTracePanel = lazy(loadPluginTracePanel);

const trimSlash = (path: string): string => path.replace(/[\\/]+$/, '');
type LoadedTrace = { readonly pluginId: string; readonly label: string; readonly list: PluginTraceList };

/**
 * What plugins that are on in the run's project add under the inspector: the run's trace of
 * each one that declares a trace (the panel's code loads only once a trace is there), then their
 * panels. The project is the one whose folder the run worked in; with none, nothing is shown.
 */
export function PluginInspectorExtras(props: {
  readonly nodeId: NodeId;
  readonly runWorkspace: string | null;
  readonly client?: PluginsApiClient | undefined;
}): ReactElement | null {
  const { nodeId, runWorkspace } = props;
  const project = useProjectStore((s) => (runWorkspace === null ? undefined
    : s.projects.find((p) => trimSlash(p.root_path) === trimSlash(runWorkspace))));
  const projectId = project?.id ?? null;
  const runId = useRunTelemetryStore((s) => s.activeRunId);
  // The node's status is part of what the traces are read for: a node opened while it runs
  // writes its trace later, so the traces are read again when its status changes.
  const nodeStatus = useRunTelemetryStore((s) => selectNodeRuntime(nodeId)(s)?.status ?? '');
  const installed = usePluginsStore((s) => s.installed);
  const client = useMemo(() => props.client ?? defaultPluginsClient(), [props.client]);
  const { entries } = usePluginScopes(client, projectId);
  const sources = useMemo(() => pluginRows(installed, entries).flatMap(({ entry, scope }) => {
    const trace = entry.manifest.inspector_trace;
    return trace != null && scope.effective.enabled ? [{ pluginId: entry.manifest.plugin_id, label: trace.label }] : [];
  }), [installed, entries]);
  // Kept with the run, node and plugins it was read for, so another run's trace never shows.
  const traceKey = `${projectId ?? ''}:${runId ?? ''}:${nodeId}:${nodeStatus}:${sources.map((s) => s.pluginId).join(',')}`;
  const [loaded, setLoaded] = useState<{ readonly key: string; readonly traces: readonly LoadedTrace[] } | null>(null);
  useEffect(() => {
    if (projectId === null || runId === null || sources.length === 0) return undefined;
    let live = true;
    // A plugin that refuses (off in this project, no trace) simply shows nothing.
    void Promise.all(sources.map(async (s): Promise<LoadedTrace | null> => {
      try {
        return { ...s, list: await client.traces(s.pluginId, { project_id: projectId, run_id: runId, node_id: nodeId }) };
      } catch {
        return null;
      }
    })).then((all) => {
      if (live) setLoaded({ key: traceKey, traces: all.flatMap((t) => (t !== null && t.list.traces.length > 0 ? [t] : [])) });
    });
    return (): void => { live = false; };
  }, [client, projectId, runId, nodeId, sources, traceKey]);
  const traces = loaded !== null && loaded.key === traceKey ? loaded.traces : [];
  const scope = useMemo<PluginSurfaceScope | null>(
    () => (project === undefined ? null : { kind: 'inspector', workspace: project.root_path, nodeId, ...(runId !== null ? { runId } : {}) }), [project, nodeId, runId],
  );
  if (scope === null) return null;
  return (
    <>
      {traces.length > 0 ? (
        <Suspense fallback={null}><LazyPluginTracePanel key={`${runId ?? ''}:${nodeId}`} traces={traces} /></Suspense>
      ) : null}
      <ScopedPluginSlot slot="inspector_panel" scope={scope} projectId={projectId} entries={entries} className="max-h-72 overflow-y-auto border-t border-border bg-background px-3 py-3" />
    </>
  );
}

export function LazyInspectorHost(
  props: LazyInspectorHostProps,
): ReactElement | null {
  const {
    node,
    registry,
    apiBaseUrl,
    onClose,
    onUpdateNode,
    onDeleteNode,
    onDuplicateNode,
    graph,
    rosterAgents,
    onReplaceNode,
    invocationsClient,
    runWorkspace,
  } = props;
  const { t } = useI18n();

  const overlay = useOverlaysCanvas();
  const inspectorSide = useThemeSlot('inspector.side');
  // Overlaying, the whole host is the trapped surface: its mode tabs and actions sit inside it,
  // so the drawers within stay docked (a trap of their own would leave the tabs out).
  const hostRef = useRef<HTMLDivElement>(null);
  useFocusReturn(hostRef, overlay ? (panel): HTMLElement => panel : null);

  const flowId = useFlowGraphStore((state) => state.flowId);
  const flowName = useFlowGraphStore((state) => state.name);
  const flowDescription = useFlowGraphStore((state) => state.description);
  const flowUiMeta = useFlowGraphStore((state) => state.flowUiMeta);
  const storeNodes = useFlowGraphStore((state) => state.nodes);
  const storeEdges = useFlowGraphStore((state) => state.edges);
  const storeAgents = useAgentRosterStore((state) => state.agents);
  const installedPlugins = usePluginsStore((state) => state.installed);
  const activeSwitches = useMemo(() => activePluginSwitches(installedPlugins), [installedPlugins]);

  const [mode, setMode] = useState<InspectorHostMode>('inspect');
  const [selectedInspectorId, setSelectedInspectorId] = useState<string | null>(
    null,
  );
  const modeTabRefs = useRef<Partial<Record<InspectorHostMode, HTMLButtonElement | null>>>({});

  const isBoundaryAnchor = 'Start' in node.kind || 'End' in node.kind;
  const matchingInspectors = useMemo<readonly InspectorPlugin[]>(
    () => (isBoundaryAnchor ? [] : registry.getInspectorsForNode(node)),
    [isBoundaryAnchor, registry, node],
  );
  const activeInspector: InspectorPlugin | undefined =
    (selectedInspectorId !== null
      ? matchingInspectors.find((plugin) => plugin.id === selectedInspectorId)
      : undefined) ?? matchingInspectors[0];

  // Keep controlled edits on the same inspector plugin synchronous; defer initial uncached
  // mount (initialValue = null) and cross-plugin switches via React 19's transition deferred
  // lane so the outer Suspense boundary commits revealed first and never triggers React 19's
  // 300 ms FALLBACK_THROTTLE_MS while a lazy inspector chunk loads.
  const currentInspectorPair = useMemo(
    () => (activeInspector === undefined ? null : { plugin: activeInspector, node }),
    [activeInspector, node],
  );
  const isActiveInspectorResolved =
    activeInspector !== undefined && hasResolvedInspector(activeInspector);
  const deferredInspectorPair = useDeferredValue(
    currentInspectorPair,
    isActiveInspectorResolved ? currentInspectorPair : null,
  );
  const renderedInspector =
    activeInspector !== undefined &&
    (isActiveInspectorResolved ||
      (deferredInspectorPair !== null &&
        deferredInspectorPair.plugin === activeInspector))
      ? { plugin: activeInspector, node }
      : deferredInspectorPair;
  const renderedNodeId = renderedInspector?.node.id ?? node.id;

  // Subscribes exclusively to the rendered node's runtime snapshot and logs.
  const runtime = useRunTelemetryStore(selectNodeRuntime(renderedNodeId));
  const logs = useRunTelemetryStore(selectNodeLogs(renderedNodeId));

  const currentStoreGraph = useMemo<FlowGraph>(
    () => ({
      id: flowId,
      name: flowName,
      description: flowDescription,
      nodes: [...storeNodes],
      edges: [...storeEdges],
      ...(flowUiMeta !== null ? { ui_meta: flowUiMeta } : {}),
    }),
    [flowId, flowName, flowDescription, storeNodes, storeEdges, flowUiMeta],
  );

  const sessionClient = useSessionStore((state) => state.client);
  const fallbackRosterAgents = useOfflineBundledAgents(
    sessionClient,
    rosterAgents === undefined && storeAgents.length === 0,
  );

  const resolvedGraph = graph ?? currentStoreGraph;
  const resolvedRosterAgents =
    rosterAgents ??
    (storeAgents.length > 0 ? storeAgents : fallbackRosterAgents);

  const resolvedOnReplaceNode = useCallback(
    (replacementNode: FlowNode, remappedEdges: readonly FlowEdge[]): void => {
      if (onReplaceNode !== undefined) {
        onReplaceNode(replacementNode, remappedEdges);
        return;
      }
      useFlowGraphStore
        .getState()
        .applyNodeReplacement(replacementNode, remappedEdges);
    },
    [onReplaceNode],
  );

  // A flow step's inspector picks among the saved flows, their versions and the project's folders;
  // they are read only while a flow step is open.
  const isFlowStep = 'SubFlow' in node.kind;
  const flowsClient = useMemo(() => props.flowsClient ?? createFlowApiClient(apiBaseUrl), [props.flowsClient, apiBaseUrl]);
  const versionsClient = useMemo(() => props.versionsClient ?? createVersionsApiClient(apiBaseUrl), [props.versionsClient, apiBaseUrl]);
  const promptPartsClient = useMemo(() => props.promptPartsClient ?? createPromptPartsClient(apiBaseUrl), [props.promptPartsClient, apiBaseUrl]);
  const [availableFlows, setAvailableFlows] = useState<readonly FlowSummary[]>([]);
  useEffect(() => {
    if (!isFlowStep) return undefined;
    let live = true;
    flowsClient.listFlows().then((flows) => { if (live) setAvailableFlows(flows); }, () => undefined);
    return (): void => { live = false; };
  }, [isFlowStep, flowsClient]);
  const loadFlowVersions = useCallback(
    (id: FlowId): Promise<readonly EntityVersionSummary[]> => versionsClient.listVersions('flow', id),
    [versionsClient],
  );
  const projectFolders = useProjectStore(
    (s) => findProjectById(s.projects, s.activeProjectId)?.linked_folders,
  );
  // A Code node picks its program among the open project's files, and its time line and a loop's
  // stop condition read the loop around it.
  const projectRoot = useProjectStore((s) => findProjectById(s.projects, s.activeProjectId)?.root_path);
  const isCodeOrLoop = 'Code' in node.kind || 'LoopController' in node.kind;
  const browseFiles = useMemo(() => ('Code' in node.kind ? createCodeNodesApiClient(apiBaseUrl).browseFiles : null), [node.kind, apiBaseUrl]);
  const loopFacts = useMemo(
    () => (isCodeOrLoop ? codeLoopFacts(resolvedGraph.nodes, resolvedGraph.edges, node.id) : null),
    [isCodeOrLoop, resolvedGraph.nodes, resolvedGraph.edges, node.id],
  );
  // In the editor's own store a flow step changes through its store action (one undo step; another flow drops the pin).
  const handleUpdateNode = useCallback((updated: FlowNode): void => {
    if (graph === undefined && 'SubFlow' in updated.kind) {
      useFlowGraphStore.getState().updateSubFlowNode(updated.id, { ...updated.kind.SubFlow, label: updated.label });
      return;
    }
    onUpdateNode(updated);
  }, [graph, onUpdateNode]);

  const isReplaceableNode = !isBoundaryAnchor;

  const evaluation = useMemo(
    () =>
      evaluateNodeReplacements({
        graph: resolvedGraph,
        targetNodeId: node.id,
        rosterAgents: resolvedRosterAgents,
        registry,
      }),
    [resolvedGraph, node.id, resolvedRosterAgents, registry],
  );

  const nodeTurnId = node.ui_meta?.turn_id ?? null;
  const graphTurns = resolvedGraph.ui_meta?.turns;
  const orderedSteps = useMemo<readonly FlowTurnDef[]>(
    () =>
      [...(graphTurns ?? [])].sort(
        (left, right) => left.order_index - right.order_index,
      ),
    [graphTurns],
  );
  const currentTurnTitle = useMemo<string | null>(() => {
    if (nodeTurnId === null) {
      return null;
    }
    const matchedTurn = graphTurns?.find((turn) => turn.id === nodeTurnId);
    return matchedTurn?.title ?? nodeTurnId;
  }, [nodeTurnId, graphTurns]);

  const incidentCounts = useMemo<{
    readonly upstream: number;
    readonly downstream: number;
  }>(() => {
    let upstream = 0;
    let downstream = 0;
    for (const edge of resolvedGraph.edges) {
      if (edge.target_node === node.id) {
        upstream += 1;
      }
      if (edge.source_node === node.id) {
        downstream += 1;
      }
    }
    return { upstream, downstream };
  }, [resolvedGraph.edges, node.id]);

  // Boundary Start/End anchors are strictly non-inspectable.
  if (isBoundaryAnchor) {
    return null;
  }

  const nodePlugin = registry.getNodePlugin(node.kind);
  const ConfigEditor = nodePlugin.ConfigEditorComponent;

  const effectiveMode: InspectorHostMode =
    mode === 'config' && ConfigEditor !== undefined
      ? 'config'
      : mode === 'replace' && isReplaceableNode
        ? 'replace'
        : 'inspect';

  const availableModes: readonly InspectorHostMode[] = [
    'inspect',
    ...(ConfigEditor !== undefined ? (['config'] as const) : []),
    ...(isReplaceableNode ? (['replace'] as const) : []),
  ];

  const activateMode = (nextMode: InspectorHostMode): void => {
    if (nextMode === 'inspect') {
      if (activeInspector !== undefined) {
        preloadInspectorPlugin(activeInspector);
      }
      startTransition(() => {
        setMode('inspect');
      });
      return;
    }
    setMode(nextMode);
  };

  const handleModeTabKeyDown = (event: KeyboardEvent<HTMLDivElement>): void => {
    if (availableModes.length <= 1) {
      return;
    }
    const currentIndex = availableModes.indexOf(effectiveMode);
    if (currentIndex < 0) {
      return;
    }
    let nextIndex: number | null = null;
    if (event.key === 'ArrowRight') {
      nextIndex = (currentIndex + 1) % availableModes.length;
    } else if (event.key === 'ArrowLeft') {
      nextIndex = (currentIndex - 1 + availableModes.length) % availableModes.length;
    } else if (event.key === 'Home') {
      nextIndex = 0;
    } else if (event.key === 'End') {
      nextIndex = availableModes.length - 1;
    }
    if (nextIndex === null) {
      return;
    }
    const nextMode = availableModes[nextIndex];
    if (nextMode === undefined) {
      return;
    }
    event.preventDefault();
    activateMode(nextMode);
    modeTabRefs.current[nextMode]?.focus();
  };

  const resolvedNodeTitle =
    'Agent' in node.kind || 'Harness' in node.kind
      ? describeNodeAgent(node, resolvedRosterAgents).title
      : node.label;

  const sameAgentTurnCount = countAgentTurnsInGraph(
    node,
    resolvedGraph,
    resolvedRosterAgents,
  );
  const sameAgentTurnLabel = t('inspector.sameAgent', { n: sameAgentTurnCount });
  const sameAgentTurnBadge =
    sameAgentTurnCount >= 2 ? (
      <span
        data-testid="same-agent-multi-turn-badge"
        title={sameAgentTurnLabel}
        className="inline-block h-5 max-w-36 truncate rounded-sm bg-status-warning/14 px-1.5 text-2xs leading-5 font-medium tabular-nums text-status-warning"
      >
        {sameAgentTurnLabel}
      </span>
    ) : undefined;

  return (
    <div
      ref={hostRef}
      {...(overlay
        ? { tabIndex: -1, onKeyDown: (event: KeyboardEvent<HTMLDivElement>): void => { trapTab(event, hostRef.current); } }
        : {})}
      data-testid="lazy-inspector-host"
      data-node-id={node.id}
      data-side={inspectorSide}
      className="flex h-full max-w-[min(calc(100vw-2rem),max(46vw,22rem))] shrink-0 flex-col bg-background text-foreground"
    >
      <div
        {...part('toolbar')}
        data-testid="inspector-host-mode-bar"
        className={cn(
          'flex flex-wrap items-center justify-between gap-1.5 border-border bg-background px-3 pt-2.5 pb-1',
          inspectorSide === 'left' ? 'border-r' : 'border-l',
        )}
      >
        <NodeFallbackBadge
          agent={resolvedRosterAgents.find((a) => a.id === describeNodeAgent(node, resolvedRosterAgents).agentId)}
          testId="inspector-fallback-badge"
          invocationId={runtime?.invocationId ?? null}
          status={runtime?.status}
        />
        <div
          role="tablist"
          {...part('tabs')}
          aria-label={t('lazyInspector.mode')}
          onKeyDown={handleModeTabKeyDown}
          className="inline-flex items-center gap-0.5 rounded-md bg-muted p-0.5"
        >
          <button
            ref={(el): void => {
              modeTabRefs.current.inspect = el;
            }}
            type="button"
            role="tab"
            {...part('tab', { state: { selected: effectiveMode === 'inspect' } })}
            aria-selected={effectiveMode === 'inspect'}
            tabIndex={effectiveMode === 'inspect' ? 0 : -1}
            data-testid="inspector-host-tab-inspect"
            onPointerEnter={(): void => {
              if (activeInspector !== undefined) {
                preloadInspectorPlugin(activeInspector);
              }
            }}
            onFocus={(): void => {
              if (activeInspector !== undefined) {
                preloadInspectorPlugin(activeInspector);
              }
            }}
            onClick={(): void => {
              activateMode('inspect');
            }}
            className={
              effectiveMode === 'inspect'
                ? 'inline-flex items-center gap-1 rounded-sm bg-card px-2 py-1 text-2xs font-medium text-foreground shadow-card transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50'
                : 'inline-flex items-center gap-1 rounded-sm px-2 py-1 text-2xs font-medium text-muted-foreground transition-colors hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50'
            }
          >
            <Icon name="terminal" className="h-3 w-3" aria-hidden="true" />
            <span>{t('lazyInspector.inspect')}</span>
          </button>

          {ConfigEditor !== undefined ? (
            <button
              ref={(el): void => {
                modeTabRefs.current.config = el;
              }}
              type="button"
              role="tab"
              {...part('tab', { state: { selected: effectiveMode === 'config' } })}
              aria-selected={effectiveMode === 'config'}
              tabIndex={effectiveMode === 'config' ? 0 : -1}
              data-testid="inspector-host-tab-config"
              onClick={(): void => {
                activateMode('config');
              }}
              className={
                effectiveMode === 'config'
                  ? 'inline-flex items-center gap-1 rounded-sm bg-card px-2 py-1 text-2xs font-medium text-foreground shadow-card transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50'
                  : 'inline-flex items-center gap-1 rounded-sm px-2 py-1 text-2xs font-medium text-muted-foreground transition-colors hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50'
              }
            >
              <Icon name="sliders-horizontal" className="h-3 w-3" aria-hidden="true" />
              <span>{t('lazyInspector.configure')}</span>
            </button>
          ) : null}

          {isReplaceableNode ? (
            <button
              ref={(el): void => {
                modeTabRefs.current.replace = el;
              }}
              type="button"
              role="tab"
              {...part('tab', { state: { selected: effectiveMode === 'replace' } })}
              aria-selected={effectiveMode === 'replace'}
              tabIndex={effectiveMode === 'replace' ? 0 : -1}
              data-testid="inspector-host-tab-replace"
              onClick={(): void => {
                activateMode('replace');
              }}
              className={
                effectiveMode === 'replace'
                  ? 'inline-flex items-center gap-1 rounded-sm bg-card px-2 py-1 text-2xs font-medium text-foreground shadow-card transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50'
                  : 'inline-flex items-center gap-1 rounded-sm px-2 py-1 text-2xs font-medium text-muted-foreground transition-colors hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50'
              }
            >
              <Icon name="arrow-left-right" className="h-3 w-3" aria-hidden="true" />
              <span>{t('nodeReplace.replace')}</span>
            </button>
          ) : null}
        </div>

        <div className="flex shrink-0 items-center gap-0.5">
          {effectiveMode === 'inspect' && matchingInspectors.length > 1 ? (
            <select
              {...part('field', { size: 'sm' })}
              aria-label={t('lazyInspector.plugin')}
              data-testid="inspector-plugin-select"
              value={activeInspector?.id ?? ''}
              onPointerEnter={(): void => {
                for (const plugin of matchingInspectors) {
                  preloadInspectorPlugin(plugin);
                }
              }}
              onFocus={(): void => {
                for (const plugin of matchingInspectors) {
                  preloadInspectorPlugin(plugin);
                }
              }}
              onChange={(event): void => {
                const nextId = event.target.value;
                const target = matchingInspectors.find((plugin) => plugin.id === nextId);
                if (target !== undefined) {
                  preloadInspectorPlugin(target);
                }
                startTransition(() => {
                  setSelectedInspectorId(nextId);
                });
              }}
              className="h-7 rounded-md border border-input bg-field px-1.5 text-2xs text-foreground transition-colors hover:border-border-strong focus:border-ring focus:ring-2 focus:ring-ring/25 focus:outline-none"
            >
              {matchingInspectors.map((plugin) => (
                <option key={plugin.id} value={plugin.id}>
                  {plugin.label}
                </option>
              ))}
            </select>
          ) : null}

          <Button
            variant="ghost"
            size="icon-sm"
            onClick={(): void => {
              useFlowGraphStore
                .getState()
                .quickConnectNewAgent(node.id, resolvedRosterAgents[0]);
            }}
            ariaLabel={t('lazyInspector.addAgent')}
            title={t('lazyInspector.addAgent')}
            testId="inspector-connect-agent"
          >
            <Icon name="plus" aria-hidden="true" />
          </Button>

          <Button
            variant="ghost"
            size="icon-sm"
            onClick={(): void => {
              if (onDuplicateNode !== undefined) {
                onDuplicateNode(node.id);
              } else {
                useFlowGraphStore.getState().duplicateNode(node.id);
              }
            }}
            ariaLabel={t('lazyInspector.duplicate')}
            title={t('lazyInspector.duplicateTitle')}
            testId="inspector-duplicate-node"
          >
            <Icon name="copy" aria-hidden="true" />
          </Button>

          {onDeleteNode !== undefined ? (
            <Button
              variant="ghost"
              size="icon-sm"
              onClick={(): void => {
                onDeleteNode(node.id);
                toast.info(t('lazyInspector.deleted'), {
                  action: {
                    label: t('builder.undo'),
                    onClick: (): void => {
                      useFlowGraphStore.getState().undoGraphMutation();
                    },
                  },
                });
              }}
              ariaLabel={t('lazyInspector.delete')}
              title={t('lazyInspector.deleteTitle')}
              testId="inspector-delete-node"
              className="hover:bg-destructive/12 hover:text-destructive"
            >
              <Icon name="trash-2" aria-hidden="true" />
            </Button>
          ) : null}
        </div>
      </div>

      <div className="min-h-0 flex-1 overflow-hidden">
        {effectiveMode === 'replace' && isReplaceableNode ? (
          <DrawerShell
            title={`${t('nodeReplace.replace')} · ${resolvedNodeTitle}`}
            headerActions={sameAgentTurnBadge}
            onClose={onClose}
            testId="node-replace-drawer"
            storageKey={NODE_DRAWER_WIDTH_KEY}
          >
            <NodeReplacementPanel
              node={node}
              evaluation={evaluation}
              rosterAgents={resolvedRosterAgents}
              currentTurnTitle={currentTurnTitle}
              incidentUpstreamCount={incidentCounts.upstream}
              incidentDownstreamCount={incidentCounts.downstream}
              onReplaceNode={resolvedOnReplaceNode}
              validationText={validationErrorText}
            />
          </DrawerShell>
        ) : effectiveMode === 'config' && ConfigEditor !== undefined ? (
          <DrawerShell
            title={`${t('lazyInspector.configure')} · ${resolvedNodeTitle}`}
            headerActions={sameAgentTurnBadge}
            onClose={onClose}
            testId="node-config-drawer"
            storageKey={NODE_DRAWER_WIDTH_KEY}
          >
            <FlowStepsProvider steps={orderedSteps}>
              <ConfigEditor
                node={node}
                onChange={onUpdateNode}
                rosterAgents={resolvedRosterAgents}
                isReviewAdviser={mayCarryStopsYolo(resolvedGraph, node)}
                loopFields={loopFacts?.fields}
                loopCheckedFields={loopFacts?.checkedFields}
                onStopsYoloChange={(stops): void => {
                  if (graph === undefined) {
                    useFlowGraphStore.getState().setNodeStopsYolo(node.id, stops);
                  } else {
                    onUpdateNode({
                      ...node,
                      ui_meta: { ...(node.ui_meta ?? {}), stops_yolo: stops },
                    });
                  }
                }}
              />
            </FlowStepsProvider>
          </DrawerShell>
        ) : activeInspector !== undefined ? (
          // Keep Suspense mounted and revealed on initial mount (rendering the lightweight
          // placeholder as revealed content while the DeferredLane loads an uncached chunk)
          // and outside the keyed ErrorBoundary so switching inspector plugins/nodes reuses
          // the existing Suspense boundary without triggering React 19's 300 ms throttle.
          <Suspense
            fallback={
              <InspectorSuspenseFallback
                label={resolvedNodeTitle}
                headerActions={sameAgentTurnBadge}
                onClose={onClose}
              />
            }
          >
            {renderedInspector !== null ? (
              <ErrorBoundary
                key={`${renderedInspector.plugin.id}:${renderedInspector.node.id}`} title={t('lazyInspector.crashed')} secondary={{ label: t('lazyInspector.closePanel'), onClick: onClose }}
                onHome={(): void => { useNavigationStore.getState().setActivePage('home'); }} testId="inspector-error-boundary"
              >
                {createElement(getInspectorComponent(renderedInspector.plugin), {
                  node: renderedInspector.node,
                  runtime,
                  logs,
                  apiBaseUrl,
                  onClose,
                  onUpdateNode: handleUpdateNode,
                  graph: resolvedGraph,
                  rosterAgents: resolvedRosterAgents,
                  registry,
                  onReplaceNode: resolvedOnReplaceNode,
                  loadToolCalls: invocationsClient?.listToolCalls ?? null,
                  invocationId: runtime?.invocationId ?? null,
                  loadInvocation: invocationsClient?.getInvocation ?? null,
                  loadPromptParts: promptPartsClient.invocationParts,
                  pluginSwitches: activeSwitches,
                  availableFlows,
                  loadFlowVersions,
                  projectFolders,
                  overlay,
                  projectRoot,
                  browseFiles,
                  loopMaxRounds: loopFacts?.maxRounds ?? null,
                })}
              </ErrorBoundary>
            ) : (
              <InspectorSuspenseFallback
                label={resolvedNodeTitle}
                headerActions={sameAgentTurnBadge}
                onClose={onClose}
              />
            )}
          </Suspense>
        ) : (
          <DrawerShell
            title={resolvedNodeTitle}
            headerActions={sameAgentTurnBadge}
            onClose={onClose}
            testId="node-inspector-empty"
            storageKey={NODE_DRAWER_WIDTH_KEY}
          >
            <p className="text-xs text-muted-foreground">
              {t('lazyInspector.noPlugin')}
            </p>
          </DrawerShell>
        )}
      </div>
      <PluginInspectorExtras nodeId={node.id} runWorkspace={runWorkspace ?? null} />
    </div>
  );
}
