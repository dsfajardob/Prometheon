import { memo, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type {
  ComponentType,
  DragEvent,
  MouseEvent as ReactMouseEvent,
  ReactElement,
} from 'react';
import {
  describeNodeAgent,
  getFlowNodeAgentId,
  getNodeKindTag,
  isPortCompatible,
} from '@prometheon/contracts';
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
  NodeRuntimeState,
  OutputKind,
  PluginRegistry,
} from '@prometheon/contracts';
import { LOOP_PACKAGE_MIN_HEIGHT, LOOP_PACKAGE_MIN_WIDTH, deriveEndTerminationTurnId, detectLoopExecutionGroups, formatFlowStepOutputBadge, getLoopParentMap, getNodeCardDimensions, isAutoGate, isFlowNodeDisabled, isLoopMemberEligible, projectPipelineLayout, resolveFlowStepOutputSpec, selectNodeRuntime, turnRoundFlowEngine, useAgentRosterStore, useFlowGraphStore, useRunTelemetryStore, shouldConfirm, singleKeyShortcutsEnabled, useAppSettingsStore } from '@prometheon/domain';
import type {
  ConnectEdgeResult,
  ExpandedPipeline,
  FlowStepOutputSpec,
  LoopExecutionGroup,
  NodePositionUpdate,
  TurnContainerLayout,
} from '@prometheon/domain';
import { LoopPackageContainer, SubFlowFrameFlowNodeView, SubFlowInnerFlowNodeView, TurnGroupContainer, resolveZoomDetailTier } from '@prometheon/nodes';
import type { SubFlowFrameFlowNode, SubFlowInnerFlowNode, ZoomDetailTier } from '@prometheon/nodes';
import {
  AlertDialog,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
  Badge,
  Button,
  Icon,
  Kbd,
  Popover,
  PopoverContent,
  PopoverTrigger,
  TermHint,
  cn,
  formatNumber,
  getLocale,
  isDialogOpen,
  isEditableElementFocused,
  part,
  toast,
  translate,
  useI18n,
  useTheme,
} from '@prometheon/ui';
import type { MessageKey } from '@prometheon/ui';

const say = (key: MessageKey, params?: Record<string, string>): string => translate(getLocale(), key, params);
const num = (n: number): string => formatNumber(n, getLocale());
import {
  Background,
  BaseEdge,
  Controls,
  Handle,
  MiniMap,
  Position,
  ReactFlow,
  ReactFlowProvider,
} from '@xyflow/react';
import type {
  BuiltInEdge,
  Connection,
  Edge,
  EdgeProps,
  EdgeTypes,
  FitViewOptions,
  Node,
  NodeProps,
  NodeTypes,
  OnConnectEnd,
  OnConnectStart,
  OnEdgesChange,
  OnNodeDrag,
  OnNodesChange,
  ReactFlowInstance,
  Viewport,
} from '@xyflow/react';
import { TalkLineSettingsPopover } from './flows/TalkLineSettingsPopover';
import { FLOW_EDGE_RENDERERS, buildFlowEdgeRenderData } from './flows/FlowEdgeRenderers';
import { BASE_GRAPH_SKIN, edgeLabelProps, edgePaint, toolbarPanelPosition, useGraphSkin } from './flows/graphSkin';
import type { GraphSkin } from './flows/graphSkin';
import { FLOW_PALETTE_MIME_TYPE } from './flows/FlowGraphPaletteSidebar';
import type { FlowPaletteNodeKind } from './flows/FlowGraphPaletteSidebar';
import {
  allocateNextPalettePosition,
  createPaletteFlowNode,
  parseFlowPaletteDropPayload,
} from './flows/paletteHelpers';
import { useStepHoverStore } from './flows/stepHoverStore';
import { useExpandedCanvasLayer } from './flows/useExpandedPipeline';
import type { OpenSubflow } from './flows/useExpandedPipeline';
import { motionDuration } from './settings/applySettings';

export type FlowCanvasHeatMode = 'none' | 'tokens' | 'iterations';
export type CardPopoverKind = 'consult' | 'data-in' | 'data-feeds';

export interface NodeWirelessDataEntry {
  readonly nodeId: NodeId;
  readonly label: string;
  readonly dataKindLabel: string;
  readonly turnBadge: string | null;
  readonly dotColor: string;
  readonly isWorkspace: boolean;
  readonly wireless: boolean;
  readonly isStepOutput?: boolean | undefined;
}

export interface NodeWirelessDataCandidate {
  readonly nodeId: NodeId;
  readonly label: string;
  readonly dataKindLabel: string;
  readonly turnBadge: string | null;
  readonly dotColor: string;
  readonly group: 'inputs' | 'outputs' | 'consumers';
  readonly connected: boolean;
}

export interface NodeConsultPartnerEntry {
  readonly key: string;
  readonly slug: string;
  readonly agentId: AgentId | null;
  readonly agentName: string;
  readonly dotColor: string;
  readonly targetNodeIds: readonly NodeId[];
  readonly turnAppearanceCount: number;
  readonly highlighted: boolean;
}

export interface NodeConsultCandidateOption {
  readonly key: string;
  readonly slug: string;
  readonly agentId: AgentId | null;
  readonly agentName: string;
  readonly roleLabel: string;
  readonly turnBadge: string | null;
  readonly dotColor: string;
  readonly inFlow: boolean;
}

export type PrometheonStandardNodeData = {
  readonly flowNode: FlowNode;
  readonly instanceId?: string | undefined;
  readonly logicalNodeId?: NodeId | undefined;
  readonly instanceTurnId?: string | null | undefined;
  readonly alsoInStepTitles?: readonly string[] | undefined;
  readonly zoomTier?: ZoomDetailTier | undefined;
  readonly registry: PluginRegistry;
  readonly rosterAgents?: readonly AgentProfile[] | undefined;
  readonly heatMode?: FlowCanvasHeatMode | undefined;
  readonly isSameAgentHighlighted?: boolean | undefined;
  readonly consultPartners?: readonly NodeConsultPartnerEntry[] | undefined;
  readonly consultCandidates?: readonly NodeConsultCandidateOption[] | undefined;
  readonly wirelessDataInputs?: readonly NodeWirelessDataEntry[] | undefined;
  readonly dataInputCandidates?:
    | readonly NodeWirelessDataCandidate[]
    | undefined;
  readonly dataFeeds?: readonly NodeWirelessDataEntry[] | undefined;
  readonly dataFeedCandidates?:
    | readonly NodeWirelessDataCandidate[]
    | undefined;
  readonly showAllDataWires?: boolean | undefined;
  readonly hideTalkLines?: boolean | undefined;
  readonly isTurnFaded?: boolean | undefined;
  readonly openPopoverKind?: CardPopoverKind | null | undefined;
  readonly onCardPopoverOpenChange?:
    | ((nodeId: NodeId, kind: CardPopoverKind, open: boolean) => void)
    | undefined;
  readonly onFocusDataNode?:
    | ((targetNodeId: NodeId, summaryLabel: string) => void)
    | undefined;
  readonly onFocusConsultPartner?:
    | ((
        sourceNodeId: NodeId,
        agentId: AgentId | null,
        agentName: string,
        targetNodeIds: readonly NodeId[],
        turnAppearanceCount: number,
      ) => void)
    | undefined;
};

export type PrometheonLoopPackageNodeData = {
  readonly flowNode: FlowNode;
  readonly packagedStepCount: number;
  /** How many of the loop's members are flow steps (the box then counts passes). */
  readonly subflowMemberCount: number;
  readonly isTurnFaded?: boolean | undefined;
  readonly onAddStepInsideLoop: (loopNodeId: NodeId) => void;
};

export type PrometheonTurnGroupNodeData = {
  readonly layout: TurnContainerLayout;
  readonly active: boolean;
  readonly isTurnFaded?: boolean | undefined;
  readonly isDropTarget?: boolean | undefined;
  readonly stepOutputSpec?: FlowStepOutputSpec | undefined;
  readonly conversationBadgeLabel?: string | undefined;
  readonly isOutputPopoverOpen?: boolean | undefined;
  readonly onOutputPopoverOpenChange?:
    | ((turnId: string, open: boolean) => void)
    | undefined;
  readonly consultAgentNames?: readonly string[] | undefined;
  readonly onSelectTurn?: ((turnId: string) => void) | undefined;
  readonly onAddAgentToTurn?: ((turnId: string) => void) | undefined;
  readonly addAgentDisabled?: boolean | undefined;
  readonly onRenameTurn?:
    | ((turnId: string, nextTitle: string) => string | null)
    | undefined;
};

export type PrometheonInputsGroupNodeData = {
  readonly width: number;
  readonly height: number;
  readonly inputCount: number;
  readonly isTurnFaded?: boolean | undefined;
};

export type PrometheonVisualLoopRouterNodeData = {
  readonly loopNodeId: NodeId;
  readonly isTurnFaded?: boolean | undefined;
};

export type PrometheonNodeData =
  | PrometheonStandardNodeData
  | PrometheonLoopPackageNodeData
  | PrometheonTurnGroupNodeData
  | PrometheonInputsGroupNodeData
  | PrometheonVisualLoopRouterNodeData;

export type PrometheonStandardFlowNode = Node<
  PrometheonStandardNodeData,
  'prometheon-node'
>;

export type PrometheonLoopPackageFlowNode = Node<
  PrometheonLoopPackageNodeData,
  'prometheon-loop-package'
>;

export type PrometheonTurnGroupFlowNode = Node<
  PrometheonTurnGroupNodeData,
  'prometheon-turn-group'
>;

export type PrometheonInputsGroupFlowNode = Node<
  PrometheonInputsGroupNodeData,
  'prometheon-inputs-group'
>;

export type PrometheonVisualLoopRouterFlowNode = Node<
  PrometheonVisualLoopRouterNodeData,
  'prometheon-visual-loop-router'
>;

export type PrometheonFlowNode =
  | PrometheonStandardFlowNode
  | PrometheonLoopPackageFlowNode
  | PrometheonTurnGroupFlowNode
  | PrometheonInputsGroupFlowNode
  | PrometheonVisualLoopRouterFlowNode
  | SubFlowFrameFlowNode
  | SubFlowInnerFlowNode;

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

export interface ToReactFlowEdgeOptions {
  readonly isInternalLoopEdge?: boolean;
  readonly selected?: boolean;
  readonly executing?: boolean;
  /** The paint; `BASE_GRAPH_SKIN` when not given. */
  readonly skin?: GraphSkin;
}

interface QuickAddState {
  readonly left: number;
  readonly top: number;
  readonly flowPosition: NodePosition;
}

type QuickAddItem =
  | {
      readonly kind: 'node';
      readonly id: string;
      readonly nodeKind: FlowPaletteNodeKind;
      readonly label: string;
      readonly subtitle: string;
      readonly testId: string;
    }
  | {
      readonly kind: 'agent';
      readonly id: string;
      readonly agent: AgentProfile;
      readonly label: string;
      readonly subtitle: string;
      readonly testId: string;
    };

const PRO_OPTIONS = { hideAttribution: false } as const;
const SNAP_GRID: [number, number] = [20, 20];
const MULTI_SELECTION_KEYS: string[] = ['Shift', 'Meta', 'Control'];
const TURN_BG_PREFIX = 'turn-bg-';
const VISUAL_PREFIX = '__visual_';
/** How long the several-nodes delete toast and its Undo stay. */
const MULTI_DELETE_TOAST_MS = 4500;
const VISUAL_INPUTS_GROUP_ID = '__visual_inputs_group__';
const VISUAL_LOOP_ROUTER_PREFIX = '__visual_loop_router__';
const VISUAL_SPINE_PREFIX = '__visual_spine__';
const VISUAL_END_EDGE_ID = '__visual_turn_to_end__';
const VISUAL_ROUTER_WIDTH = 104;
const VISUAL_ROUTER_HEIGHT = 34;

const VISUAL_ROUTER_WRAPPER_STYLE = {
  background: 'transparent',
  border: 'none',
  padding: 0,
  boxShadow: 'none',
  width: VISUAL_ROUTER_WIDTH,
  height: VISUAL_ROUTER_HEIGHT,
} as const;

const FALLBACK_CONSULT_DOT_COLORS: readonly string[] = [
  'var(--status-accent)',
  'var(--status-running)',
  'var(--status-warning)',
  'var(--status-success)',
  'var(--primary)',
];

function resolveAgentDotColor(
  iconColor: string | null | undefined,
  fallbackIndex: number,
): string {
  if (
    iconColor !== undefined &&
    iconColor !== null &&
    iconColor.trim().length > 0
  ) {
    switch (iconColor.trim().toLowerCase()) {
      case 'rose':
      case 'pink':
        return 'var(--status-error)';
      case 'emerald':
      case 'green':
      case 'teal':
        return 'var(--status-success)';
      case 'sky':
      case 'cyan':
      case 'blue':
        return 'var(--status-running)';
      case 'indigo':
        return 'var(--primary)';
      case 'violet':
      case 'purple':
        return 'var(--status-accent)';
      case 'amber':
      case 'orange':
      case 'yellow':
        return 'var(--status-warning)';
      default:
        return 'var(--muted-foreground)';
    }
  }
  const len = FALLBACK_CONSULT_DOT_COLORS.length;
  const idx = ((fallbackIndex % len) + len) % len;
  return FALLBACK_CONSULT_DOT_COLORS[idx] ?? 'var(--muted-foreground)';
}

function slugifyConsultPartner(name: string): string {
  const slug = name
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^-+|-+$/g, '');
  return slug.length > 0 ? slug : 'partner';
}

/** Labels and subtitles are catalog keys, put into words when the quick add list is built. */
const QUICK_ADD_NODE_OPTIONS: readonly (QuickAddItem & { readonly label: MessageKey; readonly subtitle: MessageKey })[] = [
  {
    kind: 'node',
    id: 'quick-node-input',
    nodeKind: 'Input',
    label: 'flowGraph.toolbar.input',
    subtitle: 'flowCanvas.quick.inputHint',
    testId: 'quick-add-node-input',
  },
  {
    kind: 'node',
    id: 'quick-node-agent',
    nodeKind: 'Agent',
    label: 'flowGraph.toolbar.agent',
    subtitle: 'flowCanvas.quick.agentHint',
    testId: 'quick-add-node-agent',
  },
  {
    kind: 'node',
    id: 'quick-node-loop',
    nodeKind: 'LoopController',
    label: 'flowCanvas.quick.loop',
    subtitle: 'flowCanvas.quick.loopHint',
    testId: 'quick-add-node-loop',
  },
  {
    kind: 'node',
    id: 'quick-node-gate',
    nodeKind: 'AutoGate',
    label: 'flowCanvas.quick.gate',
    subtitle: 'flowCanvas.quick.gateHint',
    testId: 'quick-add-node-gate',
  },
];

const HUD_BUTTON_CLASS =
  'inline-flex h-6 cursor-pointer items-center gap-1 rounded-md px-2 text-2xs font-medium text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50 disabled:cursor-not-allowed disabled:opacity-40';

const HUD_ICON_BUTTON_CLASS =
  'inline-flex size-6 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50 disabled:cursor-not-allowed disabled:opacity-40 disabled:hover:bg-transparent';

const HUD_SEGMENT_CLASS =
  'inline-flex h-5 cursor-pointer items-center gap-1 rounded-sm px-1.5 text-2xs font-medium text-muted-foreground transition-colors hover:text-foreground';

const HUD_SEGMENT_ACTIVE_CLASS =
  'inline-flex h-5 cursor-pointer items-center gap-1 rounded-sm bg-card px-1.5 text-2xs font-medium text-foreground shadow-card';

function isFlowCanvasHeatMode(value: string): value is FlowCanvasHeatMode {
  return value === 'none' || value === 'tokens' || value === 'iterations';
}

function resolveHeatRingClass(
  heatMode: FlowCanvasHeatMode,
  runtime: NodeRuntimeState | undefined,
): string {
  switch (heatMode) {
    case 'none':
      return '';
    case 'tokens': {
      const totalTokens =
        runtime !== undefined
          ? runtime.tokenUsage.input_tokens + runtime.tokenUsage.output_tokens
          : 0;
      if (totalTokens >= 10_000) {
        return 'rounded-xl ring-2 ring-status-warning/75';
      }
      if (totalTokens > 0) {
        return 'rounded-xl ring-1 ring-status-running/60';
      }
      return '';
    }
    case 'iterations': {
      const iteration = runtime?.iteration ?? 0;
      if (iteration >= 3) {
        return 'rounded-xl ring-2 ring-status-warning/75';
      }
      if (iteration >= 1) {
        return 'rounded-xl ring-1 ring-status-running/60';
      }
      return '';
    }
    default:
      return heatMode satisfies never;
  }
}

interface AgentDataInputsFooterProps {
  readonly nodeId: NodeId;
  readonly nodeLabel: string;
  readonly inputs: readonly NodeWirelessDataEntry[];
  readonly candidates: readonly NodeWirelessDataCandidate[];
  readonly isOpen: boolean;
  readonly compact?: boolean | undefined;
  readonly onOpenChange?:
    | ((nodeId: NodeId, kind: CardPopoverKind, open: boolean) => void)
    | undefined;
  readonly onFocusDataNode?:
    | ((targetNodeId: NodeId, summaryLabel: string) => void)
    | undefined;
}

function AgentDataInputsFooter(
  props: AgentDataInputsFooterProps,
): ReactElement {
  const { t } = useI18n();
  const {
    nodeId,
    nodeLabel,
    inputs,
    candidates,
    isOpen,
    compact = false,
    onOpenChange,
    onFocusDataNode,
  } = props;

  const flowInputCandidates = candidates.filter((c) => c.group === 'inputs');
  const upstreamOutputCandidates = candidates.filter(
    (c) => c.group === 'outputs',
  );
  const showCountOnly = compact || inputs.length > 1;
  const singleInput = !showCountOnly && inputs.length === 1 ? inputs[0] : undefined;

  const renderCandidateRow = (
    option: NodeWirelessDataCandidate,
  ): ReactElement => (
    <button
      key={option.nodeId}
      type="button"
      role="checkbox"
      {...part('menu-item', { tone: 'neutral', state: { checked: option.connected } })}
      aria-checked={option.connected}
      data-testid={`node-data-in-option-${nodeId}-${option.nodeId}`}
      onClick={(event): void => {
        event.stopPropagation();
        useFlowGraphStore
          .getState()
          .toggleWirelessDataLink(option.nodeId, nodeId);
      }}
      className={cn(
        'flex w-full cursor-pointer items-center justify-between gap-2 rounded-md px-2 py-1.5 text-left text-2xs transition-colors',
        option.connected
          ? 'bg-status-running/12 text-popover-foreground hover:bg-status-running/18'
          : 'text-popover-foreground hover:bg-accent hover:text-accent-foreground',
      )}
    >
      <span className="flex min-w-0 items-center gap-2">
        <span
          aria-hidden="true"
          {...part('checkbox', { state: { checked: option.connected } })}
          className={cn(
            'flex h-3.5 w-3.5 shrink-0 items-center justify-center rounded-sm border transition-colors',
            option.connected
              ? 'border-status-running bg-status-running text-primary-foreground'
              : 'border-border-strong bg-background',
          )}
        >
          {option.connected ? <Icon name="check" className="h-2.5 w-2.5" /> : null}
        </span>
        <span
          aria-hidden="true"
          style={{ backgroundColor: option.dotColor }}
          className="h-1.5 w-1.5 shrink-0 rounded-full"
        />
        <span className="min-w-0 truncate font-medium">{option.label}</span>
      </span>
      <span className="flex shrink-0 items-center gap-1">
        <span
          {...part('badge', { variant: 'secondary', tone: 'neutral' })}
          className="rounded-sm border border-border bg-secondary px-1 py-0 font-mono text-4xs text-secondary-foreground"
        >
          {option.dataKindLabel}
        </span>
        {option.turnBadge !== null ? (
          <span className="text-4xs text-muted-foreground">
            {option.turnBadge}
          </span>
        ) : null}
      </span>
    </button>
  );

  const inputNamesTooltip = inputs.map((entry) => entry.label).join(', ');

  return (
    <div
      data-testid={`node-data-in-bar-${nodeId}`}
      onClick={(event): void => {
        event.stopPropagation();
      }}
      onDoubleClick={(event): void => {
        event.stopPropagation();
      }}
      className="flex h-[16px] min-w-0 items-center gap-0.5"
    >
      {singleInput !== undefined ? (
        <div className="flex min-w-0 items-center gap-0.5 overflow-hidden">
          <Icon name="arrow-down-right"
            className="h-2.5 w-2.5 shrink-0 text-status-running/80"
            aria-hidden="true"
          />
          <button
            type="button"
            {...part('chip', { tone: 'neutral' })}
            data-testid={`node-data-in-source-${nodeId}-${singleInput.nodeId}`}
            title={
              singleInput.turnBadge !== null
                ? t('flowCanvas.dataInputTurn', { label: singleInput.label, kind: singleInput.dataKindLabel, turn: singleInput.turnBadge })
                : t('flowCanvas.dataInput', { label: singleInput.label, kind: singleInput.dataKindLabel })
            }
            onClick={(event): void => {
              event.stopPropagation();
              onFocusDataNode?.(
                singleInput.nodeId,
                `${t('flowCanvas.dataInput', { label: singleInput.label, kind: singleInput.dataKindLabel })} → ${nodeLabel}`,
              );
            }}
            className="inline-flex h-[15px] max-w-[144px] min-w-0 cursor-pointer items-center truncate rounded-sm px-0.5 font-mono text-3xs leading-none text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
          >
            <span className="min-w-0 truncate">
              {singleInput.isStepOutput === true
                ? `${singleInput.label} · ${singleInput.dataKindLabel}`
                : singleInput.isWorkspace
                  ? singleInput.label
                  : `${singleInput.label} · ${singleInput.dataKindLabel}`}
            </span>
          </button>
        </div>
      ) : null}

      <Popover
        open={isOpen}
        onOpenChange={(nextOpen): void => {
          onOpenChange?.(nodeId, 'data-in', nextOpen);
        }}
        className="shrink-0"
      >
        <PopoverTrigger
          testId={`node-data-in-trigger-${nodeId}`}
          ariaLabel={t('flowCanvas.configureInputs', { node: nodeLabel })}
          className={
            inputs.length === 0 || showCountOnly
              ? '!border-0 !bg-transparent !shadow-none h-[15px] gap-0.5 px-1 font-mono text-3xs font-normal leading-none tabular-nums text-muted-foreground hover:!bg-accent hover:text-foreground'
              : '!border-0 !bg-transparent !shadow-none h-[15px] px-0.5 font-mono text-3xs font-normal leading-none tabular-nums text-muted-foreground/80 hover:!bg-accent hover:text-foreground'
          }
        >
          {inputs.length === 0 ? (
            <>
              <Icon name="arrow-down-right"
                className="h-2.5 w-2.5 shrink-0 text-status-running/80"
                aria-hidden="true"
              />
              <span>{t('flowCanvas.inputsChip')}</span>
            </>
          ) : showCountOnly ? (
            <span title={t('flowCanvas.dataInputsList', { names: inputNamesTooltip })}>{`⇥ ${String(inputs.length)}`}</span>
          ) : (
            <Icon name="plus" className="h-2.5 w-2.5" aria-hidden="true" />
          )}
        </PopoverTrigger>
        <PopoverContent
          align={inputs.length === 0 ? 'start' : 'end'}
          testId={`node-data-in-popover-${nodeId}`}
          className="z-50 w-64 rounded-xl p-2"
        >
          <div className="border-b border-border px-1.5 pb-1.5">
            <div className="flex items-center gap-1 text-2xs font-semibold text-popover-foreground">
              <Icon name="arrow-down-right"
                className="h-3 w-3 shrink-0 text-status-running"
                aria-hidden="true"
              />
              <span className="truncate">{t('flowCanvas.dataInputs')}</span>
            </div>
            <div className="truncate text-3xs text-muted-foreground">
              {t('flowCanvas.inputsFeeding', { node: nodeLabel })}
            </div>
          </div>

          <div className="prometheon-sidebar-scroll mt-1.5 max-h-52 space-y-1.5 overflow-y-auto pr-0.5">
            {candidates.length === 0 ? (
              <div className="px-2 py-3 text-center text-2xs text-muted-foreground">
                {t('flowCanvas.noUpstream')}
              </div>
            ) : (
              <>
                {flowInputCandidates.length > 0 ? (
                  <div className="space-y-0.5">
                    <div className="px-1.5 py-0.5 text-3xs font-semibold uppercase tracking-wider text-muted-foreground">
                      {t('flowCanvas.flowInputs')}
                    </div>
                    {flowInputCandidates.map(renderCandidateRow)}
                  </div>
                ) : null}
                {upstreamOutputCandidates.length > 0 ? (
                  <div className="space-y-0.5">
                    <div className="px-1.5 py-0.5 text-3xs font-semibold uppercase tracking-wider text-muted-foreground">
                      {t('flowCanvas.upstreamOutputs')}
                    </div>
                    {upstreamOutputCandidates.map(renderCandidateRow)}
                  </div>
                ) : null}
              </>
            )}
          </div>
        </PopoverContent>
      </Popover>
    </div>
  );
}

interface InputDataFeedsFooterProps {
  readonly nodeId: NodeId;
  readonly nodeLabel: string;
  readonly isWorkspace: boolean;
  readonly feeds: readonly NodeWirelessDataEntry[];
  readonly candidates: readonly NodeWirelessDataCandidate[];
  readonly isOpen: boolean;
  readonly onOpenChange?:
    | ((nodeId: NodeId, kind: CardPopoverKind, open: boolean) => void)
    | undefined;
  readonly onFocusDataNode?:
    | ((targetNodeId: NodeId, summaryLabel: string) => void)
    | undefined;
}

function InputDataFeedsFooter(
  props: InputDataFeedsFooterProps,
): ReactElement {
  const { t } = useI18n();
  const {
    nodeId,
    nodeLabel,
    isWorkspace,
    feeds,
    candidates,
    isOpen,
    onOpenChange,
    onFocusDataNode,
  } = props;

  const firstConsumer = feeds[0];
  const extraCount = Math.max(0, feeds.length - 1);

  return (
    <div
      data-testid={`node-data-feeds-bar-${nodeId}`}
      onClick={(event): void => {
        event.stopPropagation();
      }}
      onDoubleClick={(event): void => {
        event.stopPropagation();
      }}
      className="flex h-[16px] items-center justify-between gap-1"
    >
      {feeds.length > 0 ? (
        <div className="flex min-w-0 flex-1 items-center gap-1 overflow-hidden">
          <span className="inline-flex shrink-0 items-center gap-0.5 font-mono text-3xs leading-none tabular-nums text-muted-foreground">
            <Icon name="arrow-up-right"
              className={cn(
                'h-2.5 w-2.5 shrink-0',
                isWorkspace
                  ? 'text-status-warning/80'
                  : 'text-status-running/80',
              )}
              aria-hidden="true"
            />
            <span>{t('flowCanvas.feedsCount', { n: num(feeds.length) })}</span>
          </span>
          {firstConsumer !== undefined ? (
            <button
              type="button"
              {...part('chip', { tone: 'neutral' })}
              data-testid={`node-data-feed-target-${nodeId}-${firstConsumer.nodeId}`}
              title={`${t('flowCanvas.feedsNode', { node: firstConsumer.label })}${firstConsumer.turnBadge !== null ? ` (${firstConsumer.turnBadge})` : ''}`}
              onClick={(event): void => {
                event.stopPropagation();
                onFocusDataNode?.(
                  firstConsumer.nodeId,
                  `${nodeLabel} → ${firstConsumer.label} (${t(feeds.length === 1 ? 'flowCanvas.feedsNodes.one' : 'flowCanvas.feedsNodes.other', { n: num(feeds.length) })})`,
                );
              }}
              className="inline-flex h-[15px] max-w-[92px] min-w-0 cursor-pointer items-center truncate rounded-sm px-0.5 text-3xs leading-none text-foreground/80 transition-colors hover:bg-accent hover:text-foreground"
            >
              <span className="min-w-0 truncate">{firstConsumer.label}</span>
            </button>
          ) : null}
        </div>
      ) : null}

      <Popover
        open={isOpen}
        onOpenChange={(nextOpen): void => {
          onOpenChange?.(nodeId, 'data-feeds', nextOpen);
        }}
        className="shrink-0"
      >
        <PopoverTrigger
          testId={`node-data-feeds-trigger-${nodeId}`}
          ariaLabel={t('flowCanvas.configureFeeds', { node: nodeLabel })}
          className={
            feeds.length === 0
              ? '!border-0 !bg-transparent !shadow-none h-[15px] gap-0.5 px-1 font-mono text-3xs font-normal leading-none text-muted-foreground hover:!bg-accent hover:text-foreground'
              : '!border-0 !bg-transparent !shadow-none h-[15px] px-0.5 font-mono text-3xs font-normal leading-none tabular-nums text-muted-foreground/80 hover:!bg-accent hover:text-foreground'
          }
        >
          {feeds.length === 0 ? (
            <>
              <Icon name="arrow-up-right"
                className="h-2.5 w-2.5 shrink-0"
                aria-hidden="true"
              />
              <span>{t('flowCanvas.feedsChip')}</span>
            </>
          ) : extraCount > 0 ? (
            <span>{`+${String(extraCount)}`}</span>
          ) : (
            <Icon name="plus" className="h-2.5 w-2.5" aria-hidden="true" />
          )}
        </PopoverTrigger>
        <PopoverContent
          align="start"
          testId={`node-data-feeds-popover-${nodeId}`}
          className="z-50 w-64 rounded-xl p-2"
        >
          <div className="border-b border-border px-1.5 pb-1.5">
            <div className="flex items-center gap-1 text-2xs font-semibold text-popover-foreground">
              <Icon name="arrow-up-right"
                className={cn(
                  'h-3 w-3 shrink-0',
                  isWorkspace ? 'text-status-warning' : 'text-status-running',
                )}
                aria-hidden="true"
              />
              <span className="truncate">{t('flowCanvas.nodeFeeds', { node: nodeLabel })}</span>
            </div>
            <div className="truncate text-3xs text-muted-foreground">
              {t('flowCanvas.toggleFeeds')}
            </div>
          </div>

          <div className="prometheon-sidebar-scroll mt-1.5 max-h-52 space-y-0.5 overflow-y-auto pr-0.5">
            {candidates.length === 0 ? (
              <div className="px-2 py-3 text-center text-2xs text-muted-foreground">
                {t('flowCanvas.noTargets')}
              </div>
            ) : (
              candidates.map((option) => (
                <button
                  key={option.nodeId}
                  type="button"
                  role="checkbox"
                  {...part('menu-item', { tone: 'neutral', state: { checked: option.connected } })}
                  aria-checked={option.connected}
                  data-testid={`node-data-feeds-option-${nodeId}-${option.nodeId}`}
                  onClick={(event): void => {
                    event.stopPropagation();
                    useFlowGraphStore
                      .getState()
                      .toggleWirelessDataLink(nodeId, option.nodeId);
                  }}
                  className={cn(
                    'flex w-full cursor-pointer items-center justify-between gap-2 rounded-md px-2 py-1.5 text-left text-2xs transition-colors',
                    option.connected
                      ? 'bg-status-running/12 text-popover-foreground hover:bg-status-running/18'
                      : 'text-popover-foreground hover:bg-accent hover:text-accent-foreground',
                  )}
                >
                  <span className="flex min-w-0 items-center gap-2">
                    <span
                      aria-hidden="true"
                      {...part('checkbox', { state: { checked: option.connected } })}
                      className={cn(
                        'flex h-3.5 w-3.5 shrink-0 items-center justify-center rounded-sm border transition-colors',
                        option.connected
                          ? 'border-status-running bg-status-running text-primary-foreground'
                          : 'border-border-strong bg-background',
                      )}
                    >
                      {option.connected ? (
                        <Icon name="check" className="h-2.5 w-2.5" />
                      ) : null}
                    </span>
                    <span
                      aria-hidden="true"
                      style={{ backgroundColor: option.dotColor }}
                      className="h-1.5 w-1.5 shrink-0 rounded-full"
                    />
                    <span className="min-w-0 truncate font-medium">
                      {option.label}
                    </span>
                  </span>
                  {option.turnBadge !== null ? (
                    <span
                      {...part('badge', { variant: 'secondary', tone: 'neutral' })}
                      className="shrink-0 rounded-sm border border-border bg-secondary px-1.5 py-0 text-4xs text-muted-foreground"
                    >
                      {option.turnBadge}
                    </span>
                  ) : null}
                </button>
              ))
            )}
          </div>
        </PopoverContent>
      </Popover>
    </div>
  );
}

interface AgentCanTalkFooterProps {
  readonly nodeId: NodeId;
  readonly nodeLabel: string;
  readonly partners: readonly NodeConsultPartnerEntry[];
  readonly candidates: readonly NodeConsultCandidateOption[];
  readonly isOpen: boolean;
  readonly compact?: boolean | undefined;
  readonly onOpenChange?:
    | ((nodeId: NodeId, kind: CardPopoverKind, open: boolean) => void)
    | undefined;
  readonly onFocusPartner?:
    | ((
        sourceNodeId: NodeId,
        agentId: AgentId | null,
        agentName: string,
        targetNodeIds: readonly NodeId[],
        turnAppearanceCount: number,
      ) => void)
    | undefined;
}

function AgentCanTalkFooter(props: AgentCanTalkFooterProps): ReactElement {
  const { t } = useI18n();
  const {
    nodeId,
    nodeLabel,
    partners,
    candidates,
    isOpen,
    compact = false,
    onOpenChange,
    onFocusPartner,
  } = props;

  const inFlowCandidates = candidates.filter((item) => item.inFlow);
  const rosterCandidates = candidates.filter((item) => !item.inFlow);
  const [settingsPeerId, setSettingsPeerId] = useState<NodeId | null>(null);

  const findPartner = (option: NodeConsultCandidateOption): NodeConsultPartnerEntry | undefined => {
    const lower = option.agentName.trim().toLowerCase();
    return partners.find(
      (partner) =>
        partner.key === option.key ||
        partner.agentName.trim().toLowerCase() === lower,
    );
  };
  const isOptionSelected = (option: NodeConsultCandidateOption): boolean => findPartner(option) !== undefined;

  const renderCandidateRow = (
    option: NodeConsultCandidateOption,
  ): ReactElement => {
    const checked = isOptionSelected(option);
    const peerNodeId = option.inFlow ? (findPartner(option)?.targetNodeIds.find((id) => id !== nodeId) ?? null) : null;
    return (
      <div key={option.key} className="flex items-center gap-0.5">
      <button
        type="button"
        role="checkbox"
        {...part('menu-item', { tone: 'neutral', state: { checked } })}
        aria-checked={checked}
        data-testid={`node-can-talk-option-${nodeId}-${option.slug}`}
        onClick={(event): void => {
          event.stopPropagation();
          useFlowGraphStore
            .getState()
            .toggleNodeConsultPartner(nodeId, option.agentName, option.agentId);
        }}
        className={cn(
          'flex w-full cursor-pointer items-center justify-between gap-2 rounded-md px-2 py-1.5 text-left text-2xs transition-colors',
          checked
            ? 'bg-status-accent/12 text-popover-foreground hover:bg-status-accent/18'
            : 'text-popover-foreground hover:bg-accent hover:text-accent-foreground',
        )}
      >
        <span className="flex min-w-0 items-center gap-2">
          <span
            aria-hidden="true"
            {...part('checkbox', { state: { checked } })}
            className={cn(
              'flex h-3.5 w-3.5 shrink-0 items-center justify-center rounded-sm border transition-colors',
              checked
                ? 'border-status-accent bg-status-accent text-primary-foreground'
                : 'border-border-strong bg-background',
            )}
          >
            {checked ? <Icon name="check" className="h-2.5 w-2.5" /> : null}
          </span>
          <span
            aria-hidden="true"
            style={{ backgroundColor: option.dotColor }}
            className="h-1.5 w-1.5 shrink-0 rounded-full"
          />
          <span className="min-w-0 truncate font-medium">
            {option.agentName}
          </span>
        </span>
        {option.turnBadge !== null ? (
          <span
            {...part('badge', { variant: 'secondary', tone: 'neutral' })}
            className="shrink-0 rounded-sm border border-border bg-secondary px-1.5 py-0.2 text-4xs font-medium text-muted-foreground"
          >
            {option.turnBadge}
          </span>
        ) : (
          <span className="shrink-0 text-4xs text-muted-foreground">
            {option.roleLabel}
          </span>
        )}
      </button>
      {peerNodeId !== null ? (
        <button
          type="button"
          {...part('button', { variant: 'ghost', size: 'icon-sm' })}
          aria-label={t('flowCanvas.talkSettings', { agent: option.agentName })}
          data-testid={`node-can-talk-settings-${nodeId}-${option.slug}`}
          onClick={(event): void => {
            event.stopPropagation();
            setSettingsPeerId(peerNodeId);
          }}
          className="shrink-0 cursor-pointer rounded-sm p-1 text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
        >
          <Icon name="sliders-horizontal" className="h-3 w-3" aria-hidden="true" />
        </button>
      ) : null}
      </div>
    );
  };

  const visiblePartners = partners.slice(0, 2);
  const overflowCount = Math.max(0, partners.length - visiblePartners.length);
  const hasHighlightedPartner = partners.some((partner) => partner.highlighted);
  const partnerNamesTooltip = partners
    .map((partner) => partner.agentName)
    .join(', ');

  return (
    <div
      data-testid={`node-can-talk-bar-${nodeId}`}
      onClick={(event): void => {
        event.stopPropagation();
      }}
      onDoubleClick={(event): void => {
        event.stopPropagation();
      }}
      className="flex h-[16px] min-w-0 items-center gap-0.5"
    >
      {partners.length > 0 && !compact ? (
        <div className="flex min-w-0 items-center gap-0.5 overflow-hidden">
          <Icon name="message-circle"
            className="h-2.5 w-2.5 shrink-0 text-status-accent/80"
            aria-hidden="true"
          />
          {visiblePartners.map((partner, idx) => (
            <span
              key={partner.key}
              className="inline-flex min-w-0 items-center"
            >
              {idx > 0 ? (
                <span
                  aria-hidden="true"
                  className="pr-0.5 text-4xs text-muted-foreground/60"
                >
                  ,
                </span>
              ) : null}
              <button
                type="button"
                {...part('chip', { tone: 'accent', state: { selected: partner.highlighted } })}
                data-testid={`node-can-talk-partner-${nodeId}-${partner.slug}`}
                data-agent-id={partner.agentId ?? ''}
                data-same-agent-highlight={
                  partner.highlighted ? 'true' : 'false'
                }
                title={t('flowCanvas.canTalkTo', { agent: partner.agentName })}
                onClick={(event): void => {
                  event.stopPropagation();
                  onFocusPartner?.(
                    nodeId,
                    partner.agentId,
                    partner.agentName,
                    partner.targetNodeIds,
                    partner.turnAppearanceCount,
                  );
                }}
                className={cn(
                  'inline-flex h-[15px] min-w-0 cursor-pointer items-center truncate rounded-sm px-0.5 text-3xs leading-none transition-colors',
                  visiblePartners.length === 1 ? 'max-w-[116px]' : 'max-w-[58px]',
                  partner.highlighted
                    ? 'bg-status-accent/15 font-medium text-status-accent ring-1 ring-status-accent/55'
                    : 'text-status-accent/90 hover:bg-status-accent/12 hover:text-status-accent',
                )}
              >
                <span className="min-w-0 truncate">{partner.agentName}</span>
              </button>
            </span>
          ))}
        </div>
      ) : null}

      <Popover
        open={isOpen}
        onOpenChange={(nextOpen): void => {
          if (!nextOpen) setSettingsPeerId(null);
          onOpenChange?.(nodeId, 'consult', nextOpen);
        }}
        className="shrink-0"
      >
        <PopoverTrigger
          testId={`node-can-talk-trigger-${nodeId}`}
          ariaLabel={t('flowCanvas.configureTalk', { node: nodeLabel })}
          className={
            partners.length === 0
              ? '!border-0 !bg-transparent !shadow-none h-[15px] gap-0.5 px-1 font-mono text-3xs font-normal leading-none text-muted-foreground hover:!bg-accent hover:text-status-accent'
              : compact
                ? cn(
                    '!border-0 !shadow-none h-[15px] gap-0.5 px-1 text-3xs font-normal leading-none tabular-nums',
                    hasHighlightedPartner
                      ? '!bg-status-accent/15 font-medium text-status-accent ring-1 ring-status-accent/55'
                      : '!bg-transparent text-status-accent/90 hover:!bg-status-accent/12 hover:text-status-accent',
                  )
                : '!border-0 !bg-transparent !shadow-none h-[15px] px-0.5 font-mono text-3xs font-normal leading-none tabular-nums text-muted-foreground/80 hover:!bg-accent hover:text-status-accent'
          }
        >
          {partners.length === 0 ? (
            <>
              <Icon name="message-circle"
                className="h-2.5 w-2.5 shrink-0 text-status-accent/80"
                aria-hidden="true"
              />
              <span>{t('flowCanvas.talkChip')}</span>
            </>
          ) : compact ? (
            <span title={t('flowCanvas.canTalkList', { names: partnerNamesTooltip })}>{t('flowCanvas.talksTo', { n: num(partners.length) })}</span>
          ) : overflowCount > 0 ? (
            <span>{`+${String(overflowCount)}`}</span>
          ) : (
            <Icon name="plus" className="h-2.5 w-2.5" aria-hidden="true" />
          )}
        </PopoverTrigger>
        <PopoverContent
          align={partners.length === 0 ? 'start' : 'end'}
          testId={`node-can-talk-popover-${nodeId}`}
          className={cn('z-50 rounded-xl p-2', settingsPeerId !== null ? 'w-72' : 'w-60')}
        >
          {settingsPeerId !== null ? (
            <TalkLineSettingsPopover fromNodeId={nodeId} toNodeId={settingsPeerId} onBack={(): void => { setSettingsPeerId(null); }} />
          ) : (<>
          <div className="flex items-center justify-between gap-2 border-b border-border px-1.5 pb-1.5">
            <div className="min-w-0">
              <div className="flex items-center gap-1 text-2xs font-semibold text-popover-foreground">
                <Icon name="message-circle"
                  className="h-3 w-3 shrink-0 text-status-accent"
                  aria-hidden="true"
                />
                {/* Not truncated: the hint opens below the word and would be clipped. */}
                <span>{t('flowCanvas.canTalk.before')} <TermHint term="talk-line">{t('flowCanvas.canTalk.word')}</TermHint> {t('flowCanvas.canTalk.after')}</span>
              </div>
              <div className="truncate text-3xs text-muted-foreground">
                {t('flowCanvas.peers', { node: nodeLabel })}
              </div>
            </div>
            {partners.length > 0 ? (
              <button
                type="button"
                {...part('button', { variant: 'ghost', size: 'xs' })}
                data-testid={`node-can-talk-clear-${nodeId}`}
                onClick={(event): void => {
                  event.stopPropagation();
                  useFlowGraphStore
                    .getState()
                    .clearNodeConsultPartners(nodeId);
                }}
                className="shrink-0 cursor-pointer rounded-sm px-1.5 py-0.5 text-3xs font-medium text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
              >
                {t('flowCanvas.clear')}
              </button>
            ) : null}
          </div>

          <div className="prometheon-sidebar-scroll mt-1.5 max-h-52 space-y-1.5 overflow-y-auto pr-0.5">
            {candidates.length === 0 ? (
              <div className="px-2 py-3 text-center text-2xs text-muted-foreground">
                {t('flowCanvas.noPeers')}
              </div>
            ) : (
              <>
                {inFlowCandidates.length > 0 ? (
                  <div className="space-y-0.5">
                    <div className="px-1.5 py-0.5 text-3xs font-semibold uppercase tracking-wider text-muted-foreground">
                      {t('flowCanvas.inThisFlow')}
                    </div>
                    {inFlowCandidates.map(renderCandidateRow)}
                  </div>
                ) : null}
                {rosterCandidates.length > 0 ? (
                  <div className="space-y-0.5">
                    <div className="px-1.5 py-0.5 text-3xs font-semibold uppercase tracking-wider text-muted-foreground">
                      {t('flowCanvas.roster')}
                    </div>
                    {rosterCandidates.map(renderCandidateRow)}
                  </div>
                ) : null}
              </>
            )}
          </div>
          </>)}
        </PopoverContent>
      </Popover>
    </div>
  );
}

const PrometheonCanvasNode: ComponentType<
  NodeProps<PrometheonStandardFlowNode>
> = memo(function PrometheonCanvasNodeInner(
  props: NodeProps<PrometheonStandardFlowNode>,
): ReactElement {
  const { t } = useI18n();
  const { data, selected } = props;
  const resolvedInstanceId = data.instanceId ?? data.flowNode.id;
  const alsoInTitles = data.alsoInStepTitles ?? [];
  const runtime = useRunTelemetryStore(
    selectNodeRuntime(data.logicalNodeId ?? data.flowNode.id),
  );
  const plugin = data.registry.getNodePlugin(data.flowNode.kind);
  const CardComponent = plugin.CardComponent;
  const heatMode = data.heatMode ?? 'none';
  const heatRingClass = resolveHeatRingClass(heatMode, runtime);
  const isSameAgentHighlighted = data.isSameAgentHighlighted === true;
  const sameAgentClass = isSameAgentHighlighted
    ? 'rounded-xl ring-1 ring-status-warning/60'
    : '';
  const isDisabled = isFlowNodeDisabled(data.flowNode);
  const disabledClass = isDisabled ? 'opacity-55 saturate-50' : '';
  const wrapperClass = cn(
    'relative',
    heatRingClass,
    sameAgentClass,
    disabledClass,
  );

  const isInputNode = 'Input' in data.flowNode.kind;
  const isWorkingAgentNode =
    ('Agent' in data.flowNode.kind || 'Harness' in data.flowNode.kind) &&
    (data.flowNode.ui_meta?.gate_role ?? null) === null;
  const showAllDataWires = data.showAllDataWires === true;
  const openPopoverKind = data.openPopoverKind ?? null;
  const isConsultPopoverOpen = openPopoverKind === 'consult';
  const isDataInPopoverOpen = openPopoverKind === 'data-in';
  const isDataFeedsPopoverOpen = openPopoverKind === 'data-feeds';

  const consultPartners = data.consultPartners ?? [];
  const consultCandidates = data.consultCandidates ?? [];
  const wirelessDataInputs = data.wirelessDataInputs ?? [];
  const dataInputCandidates = data.dataInputCandidates ?? [];
  const dataFeeds = data.dataFeeds ?? [];
  const dataFeedCandidates = data.dataFeedCandidates ?? [];

  const showDataFeedsFooter =
    isInputNode &&
    !showAllDataWires &&
    (dataFeeds.length > 0 || selected || isDataFeedsPopoverOpen);
  const showDataInputsFooter =
    isWorkingAgentNode &&
    !showAllDataWires &&
    (wirelessDataInputs.length > 0 || selected || isDataInPopoverOpen);
  const showCanTalkFooter =
    isWorkingAgentNode &&
    data.hideTalkLines !== true &&
    (consultPartners.length > 0 || selected || isConsultPopoverOpen);

  const nodeDisplayLabel = isWorkingAgentNode
    ? describeNodeAgent(data.flowNode, data.rosterAgents).title
    : data.flowNode.label;

  const footerSlot = showDataFeedsFooter ? (
    <InputDataFeedsFooter
      nodeId={data.flowNode.id}
      nodeLabel={data.flowNode.label}
      isWorkspace={isWorkspaceInputNode(data.flowNode)}
      feeds={dataFeeds}
      candidates={dataFeedCandidates}
      isOpen={isDataFeedsPopoverOpen}
      onOpenChange={data.onCardPopoverOpenChange}
      onFocusDataNode={data.onFocusDataNode}
    />
  ) : showDataInputsFooter || showCanTalkFooter ? (
    <div className="flex h-[16px] items-center justify-between gap-1.5">
      <div className="min-w-0 flex-1">
        {showDataInputsFooter ? (
          <AgentDataInputsFooter
            nodeId={data.flowNode.id}
            nodeLabel={nodeDisplayLabel}
            inputs={wirelessDataInputs}
            candidates={dataInputCandidates}
            isOpen={isDataInPopoverOpen}
            compact={showCanTalkFooter}
            onOpenChange={data.onCardPopoverOpenChange}
            onFocusDataNode={data.onFocusDataNode}
          />
        ) : null}
      </div>
      {showCanTalkFooter ? (
        <div className="shrink-0">
          <AgentCanTalkFooter
            nodeId={data.flowNode.id}
            nodeLabel={nodeDisplayLabel}
            partners={consultPartners}
            candidates={consultCandidates}
            isOpen={isConsultPopoverOpen}
            compact={showDataInputsFooter}
            onOpenChange={data.onCardPopoverOpenChange}
            onFocusPartner={data.onFocusConsultPartner}
          />
        </div>
      ) : null}
    </div>
  ) : undefined;

  return (
    <div
      data-heat-active={
        heatMode !== 'none'
          ? heatRingClass.length > 0
            ? 'true'
            : 'false'
          : undefined
      }
      data-same-agent-highlight={isSameAgentHighlighted ? 'true' : 'false'}
      data-disabled={isDisabled ? 'true' : undefined}
      data-turn-faded={data.isTurnFaded === true ? 'true' : undefined}
      data-instance-id={resolvedInstanceId}
      data-zoom-tier={data.zoomTier ?? 'near'}
      className={wrapperClass}
    >
      {alsoInTitles.length > 0 ? (
        <div className="pointer-events-none absolute -top-2.5 left-2 z-20 max-w-[172px]">
          <Badge tone="warning" testId={`node-also-in-badge-${resolvedInstanceId}`} title={t('flowCanvas.alsoActive', { titles: alsoInTitles.join(', ') })} className="max-w-full truncate px-1.5 py-0">
            {t('flowCanvas.alsoIn', { titles: alsoInTitles.join(', ') })}
          </Badge>
        </div>
      ) : null}
      {isDisabled ? (
        <div className="pointer-events-none absolute -top-2 right-2 z-20">
          <Badge
            tone="neutral"
            testId={`canvas-node-disabled-badge-${data.flowNode.id}`}
            className="border-border bg-muted text-muted-foreground"
          >
            {t('flowCanvas.disabled')}
          </Badge>
        </div>
      ) : null}
      <Handle
        type="target"
        position={Position.Left}
        id="__visual_macro_in__"
        isConnectable={false}
        className="!pointer-events-none !h-1 !w-1 !border-0 !bg-transparent !opacity-0"
      />
      <CardComponent
        node={data.flowNode}
        selected={selected}
        runtime={runtime}
        footerSlot={footerSlot}
        rosterAgents={data.rosterAgents}
      />
      <Handle
        type="source"
        position={Position.Right}
        id="__visual_macro_out__"
        isConnectable={false}
        className="!pointer-events-none !h-1 !w-1 !border-0 !bg-transparent !opacity-0"
      />
    </div>
  );
});

const PrometheonLoopPackageNode: ComponentType<
  NodeProps<PrometheonLoopPackageFlowNode>
> = memo(function PrometheonLoopPackageNodeInner(
  props: NodeProps<PrometheonLoopPackageFlowNode>,
): ReactElement {
  const { data, selected } = props;
  const runtime = useRunTelemetryStore(selectNodeRuntime(data.flowNode.id));

  return (
    <div
      data-turn-faded={data.isTurnFaded === true ? 'true' : undefined}
      className="h-full w-full"
    >
      <LoopPackageContainer
        node={data.flowNode}
        selected={selected}
        runtime={runtime}
        packagedStepCount={data.packagedStepCount}
        subflowMemberCount={data.subflowMemberCount}
        minWidth={LOOP_PACKAGE_MIN_WIDTH}
        minHeight={LOOP_PACKAGE_MIN_HEIGHT}
        onAddStepInsideLoop={data.onAddStepInsideLoop}
      />
    </div>
  );
});

const STEP_OUTPUT_KINDS: readonly OutputKind[] = [
  'Text',
  'Cards',
  'Code',
  'Verdict',
  'Asset',
  'Data',
  'Any',
];

interface StepOutputEditorPopoverProps {
  readonly turn: FlowTurnDef;
  readonly resolvedOutput: FlowStepOutputSpec;
  readonly isOpen: boolean;
  readonly onOpenChange?:
    | ((turnId: string, open: boolean) => void)
    | undefined;
  readonly onOpenStepPanel?: ((turnId: string) => void) | undefined;
}

function StepOutputEditorPopover(
  props: StepOutputEditorPopoverProps,
): ReactElement {
  const { t } = useI18n();
  const { turn, resolvedOutput, isOpen, onOpenChange, onOpenStepPanel } = props;
  const [nameDraft, setNameDraft] = useState<string>(resolvedOutput.name);
  const badgeText = formatFlowStepOutputBadge(resolvedOutput);
  const conversationTurns = turn.conversation_turns ?? null;

  const commitOutputName = (raw: string): void => {
    const trimmed = raw.trim();
    useFlowGraphStore.getState().updateFlowStep(turn.id, {
      output_name: trimmed.length > 0 ? trimmed : resolvedOutput.name,
      output_kind: resolvedOutput.kind,
    });
  };

  return (
    <div
      className="nodrag nopan pointer-events-auto"
      onMouseDown={(event): void => {
        event.stopPropagation();
      }}
      onClick={(event): void => {
        event.stopPropagation();
      }}
    >
      <Popover
        open={isOpen}
        onOpenChange={(nextOpen): void => {
          if (nextOpen) {
            setNameDraft(resolvedOutput.name);
          }
          onOpenChange?.(turn.id, nextOpen);
        }}
      >
        <PopoverTrigger
          testId={`step-output-trigger-${turn.id}`}
          ariaLabel={t('flowCanvas.configureOutput', { step: turn.title })}
          className="!border-0 !bg-transparent !shadow-none h-[18px] gap-1.5 px-1.5 font-mono text-3xs font-medium leading-none text-foreground/80 transition-colors hover:!bg-card/80 hover:text-primary"
        >
          <span className="font-sans text-3xs font-normal text-muted-foreground">
            {t('flowCanvas.out')}
          </span>
          <span
            title={badgeText}
            className="inline-flex max-w-[164px] min-w-0 items-center"
          >
            <span className="min-w-0 truncate">{resolvedOutput.name}</span>
            <span aria-hidden="true" className="shrink-0 px-1">
              {' · '}
            </span>
            <span className="shrink-0 whitespace-nowrap">
              {resolvedOutput.kind}
            </span>
          </span>
          <span aria-hidden="true" className="text-muted-foreground">
            →
          </span>
        </PopoverTrigger>
        <PopoverContent
          align="end"
          testId={`step-output-popover-${turn.id}`}
          className="z-50 w-64 space-y-2.5 rounded-xl p-2.5"
        >
          <div className="flex items-start justify-between gap-2 border-b border-border pb-1.5">
            <div className="min-w-0">
              <div className="truncate text-2xs font-semibold text-popover-foreground">
                {t('flowCanvas.stepOutput', { step: turn.title })}
              </div>
              <div className="text-3xs text-muted-foreground">
                {t('flowCanvas.outputHint')}
              </div>
            </div>
            {onOpenStepPanel !== undefined ? (
              <button
                type="button"
                {...part('button', { variant: 'link', size: 'xs' })}
                data-testid={`step-output-open-panel-${turn.id}`}
                onClick={(): void => {
                  onOpenChange?.(turn.id, false);
                  onOpenStepPanel(turn.id);
                }}
                className="shrink-0 cursor-pointer rounded-sm px-1.5 py-0.5 text-3xs font-medium text-primary transition-colors hover:bg-primary/12"
              >
                Panel →
              </button>
            ) : null}
          </div>

          <div className="space-y-1">
            <label
              htmlFor={`step-output-name-${turn.id}`}
              className="block text-3xs font-semibold uppercase tracking-wider text-muted-foreground"
            >
              {t('flowCanvas.outputName')}
            </label>
            <input
              id={`step-output-name-${turn.id}`}
              type="text"
              {...part('field', { size: 'sm' })}
              data-testid={`step-output-name-input-${turn.id}`}
              value={nameDraft}
              onChange={(event): void => {
                setNameDraft(event.currentTarget.value);
              }}
              onBlur={(): void => {
                commitOutputName(nameDraft);
              }}
              onKeyDown={(event): void => {
                event.stopPropagation();
                if (event.key === 'Enter') {
                  event.preventDefault();
                  commitOutputName(nameDraft);
                  onOpenChange?.(turn.id, false);
                }
              }}
              placeholder="e.g. spec, cards, implementation"
              className="h-7 w-full rounded-md border border-input bg-background px-2 font-mono text-2xs text-foreground focus:border-ring focus:outline-none"
            />
          </div>

          <div className="space-y-1">
            <div className="text-3xs font-semibold uppercase tracking-wider text-muted-foreground">
              {t('flowCanvas.outputType')}
            </div>
            <div className="flex flex-wrap gap-1">
              {STEP_OUTPUT_KINDS.map((kind) => {
                const selected = resolvedOutput.kind === kind;
                return (
                  <button
                    key={kind}
                    type="button"
                    {...part('chip', { tone: 'neutral', state: { pressed: selected } })}
                    data-testid={`step-output-kind-${turn.id}-${kind}`}
                    aria-pressed={selected}
                    onClick={(): void => {
                      useFlowGraphStore.getState().updateFlowStep(turn.id, {
                        output_name:
                          nameDraft.trim().length > 0
                            ? nameDraft.trim()
                            : resolvedOutput.name,
                        output_kind: kind,
                      });
                    }}
                    className={cn(
                      'cursor-pointer rounded-md border px-2 py-0.5 font-mono text-3xs font-medium transition-colors',
                      selected
                        ? 'border-primary bg-primary/15 text-primary'
                        : 'border-border bg-secondary text-secondary-foreground hover:border-border-strong hover:bg-accent',
                    )}
                  >
                    {kind}
                  </button>
                );
              })}
            </div>
          </div>

          <div className="space-y-1 border-t border-border pt-2">
            <div className="flex items-center justify-between gap-2">
              <label
                htmlFor={`step-conv-turns-${turn.id}`}
                className="text-3xs font-semibold uppercase tracking-wider text-muted-foreground"
              >
                {t('flowCanvas.conversationTurns')}
              </label>
              <span className="text-3xs text-muted-foreground">
                Multi-agent talk
              </span>
            </div>
            <input
              id={`step-conv-turns-${turn.id}`}
              type="number"
              {...part('field', { size: 'sm' })}
              min={0}
              max={20}
              data-testid={`step-conversation-turns-input-${turn.id}`}
              value={conversationTurns !== null ? String(conversationTurns) : ''}
              placeholder={t('flowCanvas.singlePass')}
              onChange={(event): void => {
                const raw = event.currentTarget.value.trim();
                const parsed = raw.length > 0 ? Number(raw) : 0;
                useFlowGraphStore.getState().updateFlowStep(turn.id, {
                  conversation_turns:
                    Number.isFinite(parsed) && parsed >= 1
                      ? Math.floor(parsed)
                      : null,
                });
              }}
              onKeyDown={(event): void => {
                event.stopPropagation();
              }}
              className="h-7 w-full rounded-md border border-input bg-background px-2 font-mono text-2xs tabular-nums text-foreground focus:border-ring focus:outline-none"
            />
          </div>
        </PopoverContent>
      </Popover>
    </div>
  );
}

const PrometheonTurnGroupNode: ComponentType<
  NodeProps<PrometheonTurnGroupFlowNode>
> = memo(function PrometheonTurnGroupNodeInner(
  props: NodeProps<PrometheonTurnGroupFlowNode>,
): ReactElement {
  const { t } = useI18n();
  const { data } = props;
  const {
    layout,
    active,
    isDropTarget = false,
    stepOutputSpec,
    conversationBadgeLabel,
    isOutputPopoverOpen = false,
    onOutputPopoverOpenChange,
    consultAgentNames,
    onSelectTurn,
    onAddAgentToTurn,
    addAgentDisabled,
    onRenameTurn,
  } = data;
  const resolvedConsultNames = consultAgentNames ?? layout.consultAgentNames;
  // Only this frame re-renders when its step is pointed at in the Step DAG timeline.
  const isPointedAtInTimeline = useStepHoverStore(
    (state) => state.hoveredStepId === layout.turn.id,
  );
  // The flow's default YOLO switches decide this step's gate without the user.
  const gateKind = layout.turn.gate?.kind ?? null;
  const autoGate = useFlowGraphStore(
    (state) => isAutoGate(gateKind, state.flowUiMeta?.default_yolo),
  );

  const outputSlot =
    stepOutputSpec !== undefined ? (
      <StepOutputEditorPopover
        turn={layout.turn}
        resolvedOutput={stepOutputSpec}
        isOpen={isOutputPopoverOpen}
        onOpenChange={onOutputPopoverOpenChange}
        onOpenStepPanel={onSelectTurn}
      />
    ) : undefined;

  return (
    <div
      data-turn-faded={data.isTurnFaded === true ? 'true' : undefined}
      className="relative"
      style={{
        width: `${String(layout.width)}px`,
        height: `${String(layout.height)}px`,
      }}
    >
      <Handle
        type="target"
        position={Position.Left}
        id="turn-entry"
        className="!pointer-events-none !h-2 !w-2 !border-0 !bg-transparent !opacity-0"
      />
      <TurnGroupContainer
        turn={layout.turn}
        tone={layout.tone}
        width={layout.width}
        height={layout.height}
        memberCount={layout.memberNodeIds.length}
        conversationBadgeLabel={conversationBadgeLabel}
        outputSlot={outputSlot}
        consultAgentNames={[]}
        active={active}
        highlighted={isPointedAtInTimeline}
        isDropTarget={isDropTarget}
        onSelectTurn={onSelectTurn}
        onAddAgentToTurn={onAddAgentToTurn}
        addAgentDisabled={addAgentDisabled}
        onRenameTurn={onRenameTurn}
      />
      {autoGate && gateKind !== null ? (
        <span
          data-testid={`flow-step-auto-gate-${layout.turn.id}`}
          data-gate-kind={gateKind}
          title={t('flowCanvas.yoloGate')}
          className="pointer-events-none absolute top-1/2 -right-3 flex -translate-y-1/2 flex-col items-center gap-0.5"
        >
          <span aria-hidden="true" className="size-3 rotate-45 rounded-xs border border-status-warning bg-status-warning/25" />
          <span
            {...part('badge', { variant: 'secondary', tone: 'warning' })}
            className="rounded-sm bg-popover/90 px-1 text-4xs font-medium text-status-warning"
          >
            {t('flowCanvas.auto')}
          </span>
        </span>
      ) : null}
      {resolvedConsultNames.length > 0 ? (
        <div
          data-testid={`turn-group-consults-${layout.turn.id}`}
          className="sr-only"
        >
          {resolvedConsultNames.join(', ')}
        </div>
      ) : null}
      <Handle
        type="source"
        position={Position.Right}
        id="turn-exit"
        className="!pointer-events-none !h-2 !w-2 !border-0 !bg-transparent !opacity-0"
      />
    </div>
  );
});

const PrometheonInputsGroupNode: ComponentType<
  NodeProps<PrometheonInputsGroupFlowNode>
> = memo(function PrometheonInputsGroupNodeInner(
  props: NodeProps<PrometheonInputsGroupFlowNode>,
): ReactElement {
  const { t } = useI18n();
  const { data } = props;
  const { width, height, inputCount } = data;

  return (
    <div
      {...part('step-frame', { variant: 'plain' })}
      data-testid="flow-entry-inputs-container"
      data-turn-faded={data.isTurnFaded === true ? 'true' : undefined}
      style={{
        width: `${String(width)}px`,
        height: `${String(height)}px`,
      }}
      className="pointer-events-none relative flex select-none flex-col justify-between rounded-2xl border border-dashed border-border-strong bg-muted/45 px-3 py-2 backdrop-blur-xs"
    >
      <Handle
        type="target"
        position={Position.Left}
        id="inputs-entry"
        isConnectable={false}
        className="!pointer-events-none !h-2 !w-2 !border-0 !bg-transparent !opacity-0"
      />
      <div className="flex items-center justify-between gap-2">
        <span className="inline-flex items-center gap-1.5 text-xs font-semibold leading-4 text-foreground">
          <Icon name="file-input"
            className="h-3.5 w-3.5 shrink-0 text-status-running"
            aria-hidden="true"
          />
          <span>{t('flowCanvas.inputs')}</span>
        </span>
        <span className="font-mono text-3xs leading-4 tabular-nums text-muted-foreground">
          {t(inputCount === 1 ? 'flowCanvas.sources.one' : 'flowCanvas.sources.other', { n: num(inputCount) })}
        </span>
      </div>
      <Handle
        type="source"
        position={Position.Right}
        id="inputs-exit"
        isConnectable={false}
        className="!pointer-events-none !h-2 !w-2 !border-0 !bg-transparent !opacity-0"
      />
    </div>
  );
});

const PrometheonVisualLoopRouterNode: ComponentType<
  NodeProps<PrometheonVisualLoopRouterFlowNode>
> = memo(function PrometheonVisualLoopRouterNodeInner(
  props: NodeProps<PrometheonVisualLoopRouterFlowNode>,
): ReactElement {
  const { data } = props;

  return (
    <div
      {...part('node-card', { variant: 'standard', kind: 'gate' })}
      data-testid={`visual-loop-router-${data.loopNodeId}`}
      data-turn-faded={data.isTurnFaded === true ? 'true' : undefined}
      className="relative flex h-[34px] w-[104px] cursor-pointer items-center justify-center rounded-lg border border-border-strong bg-card px-2.5 py-1 text-2xs font-medium whitespace-nowrap text-card-foreground shadow-xs transition-colors hover:border-primary/60 hover:bg-accent"
    >
      <Handle
        type="target"
        position={Position.Left}
        id="router-in"
        isConnectable={false}
        className="!pointer-events-none !h-1 !w-1 !border-0 !bg-transparent !opacity-0"
      />
      <span>{say('flowCanvas.router')}</span>
      <Handle
        type="target"
        position={Position.Bottom}
        id="router-feedback"
        isConnectable={false}
        className="!pointer-events-none !h-1 !w-1 !border-0 !bg-transparent !opacity-0"
      />
      <Handle
        type="source"
        position={Position.Right}
        id="router-out"
        isConnectable={false}
        className="!pointer-events-none !h-1 !w-1 !border-0 !bg-transparent !opacity-0"
      />
    </div>
  );
});

const PrometheonLoopBackEdge: ComponentType<EdgeProps> = memo(
  function PrometheonLoopBackEdgeInner(props: EdgeProps): ReactElement {
    const { sourceX, sourceY, targetX, targetY, style, markerEnd, data } = props;
    const rawRailY =
      typeof data === 'object' &&
      data !== null &&
      'returnRailY' in data &&
      typeof data['returnRailY'] === 'number'
        ? data['returnRailY']
        : undefined;
    const railY = Math.max(
      sourceY + 18,
      targetY + 18,
      rawRailY ?? Math.max(sourceY, targetY) + 72,
    );
    const rightX = sourceX + 14;
    const radius = useGraphSkin().corners.loopRail;
    const path = [
      `M ${String(sourceX)} ${String(sourceY)}`,
      `L ${String(rightX - radius)} ${String(sourceY)}`,
      `Q ${String(rightX)} ${String(sourceY)} ${String(rightX)} ${String(sourceY + radius)}`,
      `L ${String(rightX)} ${String(railY - radius)}`,
      `Q ${String(rightX)} ${String(railY)} ${String(rightX - radius)} ${String(railY)}`,
      `L ${String(targetX + radius)} ${String(railY)}`,
      `Q ${String(targetX)} ${String(railY)} ${String(targetX)} ${String(railY - radius)}`,
      `L ${String(targetX)} ${String(targetY)}`,
    ].join(' ');
    return (
      <BaseEdge
        path={path}
        {...(style !== undefined ? { style } : {})}
        {...(markerEnd !== undefined ? { markerEnd } : {})}
      />
    );
  },
);

const EDGE_TYPES: EdgeTypes = {
  'prometheon-loop-back': PrometheonLoopBackEdge,
  ...FLOW_EDGE_RENDERERS,
};

const NODE_TYPES: NodeTypes = {
  'prometheon-node': PrometheonCanvasNode,
  'prometheon-loop-package': PrometheonLoopPackageNode,
  'prometheon-turn-group': PrometheonTurnGroupNode,
  'prometheon-inputs-group': PrometheonInputsGroupNode,
  'prometheon-visual-loop-router': PrometheonVisualLoopRouterNode,
  'prometheon-subflow-frame': SubFlowFrameFlowNodeView,
  'prometheon-subflow-inner': SubFlowInnerFlowNodeView,
};

function allocateLoopStepNodeId(existingNodes: readonly FlowNode[]): NodeId {
  const existingIds = new Set<string>(existingNodes.map((node) => node.id));
  let index = existingNodes.length + 1;
  while (existingIds.has(`harness-step-${String(index)}`)) {
    index += 1;
  }
  return `harness-step-${String(index)}`;
}

export function toReactFlowEdge(
  edge: FlowEdge,
  options?: ToReactFlowEdgeOptions,
): Edge {
  const isInternalLoopEdge = options?.isInternalLoopEdge === true;
  const isSelected = options?.selected === true;
  const isExecuting = options?.executing === true;
  const { edges: paint, labels } = options?.skin ?? BASE_GRAPH_SKIN;

  switch (edge.kind) {
    case 'Forward':
      if (edge.interaction === 'Conversation') {
        return {
          id: edge.id,
          type: 'default',
          source: edge.source_node,
          sourceHandle: edge.source_port,
          target: edge.target_node,
          targetHandle: edge.target_port,
          animated: false,
          selected: isSelected,
          interactionWidth: 24,
          zIndex: isInternalLoopEdge ? 20 : 15,
          className: cn(
            'prometheon-edge-conversation',
            isExecuting && 'prometheon-edge-executing',
          ),
          ...(isSelected
            ? { label: say('flowCanvas.talkEdge'), ...edgeLabelProps(labels.talk) }
            : {}),
          ...edgePaint(isSelected ? paint.talk.selected : paint.talk.idle),
          data: { edgeKind: 'Forward', interaction: 'Conversation' },
        };
      }
      if (edge.interaction === 'NextRound') {
        return {
          id: edge.id,
          type: 'smoothstep',
          source: edge.source_node,
          sourceHandle: edge.source_port,
          target: edge.target_node,
          targetHandle: edge.target_port,
          animated: false,
          selected: isSelected,
          interactionWidth: 24,
          zIndex: isInternalLoopEdge ? 20 : 15,
          className: cn(
            'prometheon-edge-next-round',
            isExecuting && 'prometheon-edge-executing',
          ),
          label: 'next round',
          ...edgeLabelProps(isSelected ? labels.nextRound.selected : labels.nextRound.idle),
          ...edgePaint(isSelected ? paint.nextRound.selected : paint.nextRound.idle),
          data: { edgeKind: 'Forward', interaction: 'NextRound' },
        };
      }
      {
        const hasCondition =
          (edge.when !== undefined &&
            edge.when !== null &&
            edge.when.trim().length > 0) ||
          edge.is_default === true ||
          edge.fan_out === true;
        return {
          id: edge.id,
          type: hasCondition ? 'prometheon-conditional' : 'smoothstep',
          source: edge.source_node,
          sourceHandle: edge.source_port,
          target: edge.target_node,
          targetHandle: edge.target_port,
          animated: false,
          selected: isSelected,
          interactionWidth: 24,
          zIndex: isInternalLoopEdge ? 20 : 15,
          className: cn(
            'prometheon-edge-forward',
            isExecuting && 'prometheon-edge-executing',
          ),
          ...edgePaint(
            isSelected
              ? paint.handoff.selected
              : isInternalLoopEdge
                ? paint.handoff.inLoop
                : paint.handoff.idle,
          ),
          data: hasCondition
            ? buildFlowEdgeRenderData(edge)
            : { edgeKind: 'Forward' },
        };
      }
    case 'LoopBack': {
      return {
        id: edge.id,
        type: 'smoothstep',
        source: edge.source_node,
        sourceHandle: edge.source_port,
        target: edge.target_node,
        targetHandle: edge.target_port,
        animated: false,
        selected: isSelected,
        interactionWidth: 24,
        zIndex: 20,
        className: cn(
          'prometheon-edge-loopback',
          isExecuting && 'prometheon-edge-executing',
        ),
        ...edgePaint(isSelected ? paint.loop.selected : paint.loop.idle),
        ...(isSelected ? { label: 'LoopBack', ...edgeLabelProps(labels.loop) } : {}),
        data: { edgeKind: 'LoopBack' },
      };
    }
    default:
      return edge.kind satisfies never;
  }
}

export function resolveConnectionEdgeKind(
  nodes: readonly FlowNode[],
  connection: Connection,
  edgeMode: EdgeKind,
): EdgeKind {
  if (edgeMode === 'LoopBack') {
    return 'LoopBack';
  }
  const targetNode = nodes.find((node) => node.id === connection.target);
  if (targetNode === undefined) {
    return 'Forward';
  }
  const targetPortId = connection.targetHandle ?? targetNode.inputs[0]?.id;
  if (targetPortId === undefined) {
    return 'Forward';
  }
  const targetPort = targetNode.inputs.find((port) => port.id === targetPortId);
  if (targetPort !== undefined && targetPort.is_loop_feedback) {
    return 'LoopBack';
  }
  return 'Forward';
}

export interface PortHandleCompatibilityCheck {
  readonly nodes: readonly FlowNode[];
  readonly originNodeId: string;
  readonly originPortId: string | null;
  readonly originHandleType: 'source' | 'target';
  readonly candidateNodeId: string;
  readonly candidatePortId: string;
  readonly candidateHandleType: 'source' | 'target';
  readonly edgeMode: EdgeKind;
}

export function isHandleCompatibleWithDragSource(
  check: PortHandleCompatibilityCheck,
): boolean {
  const {
    nodes,
    originNodeId,
    originPortId,
    originHandleType,
    candidateNodeId,
    candidatePortId,
    candidateHandleType,
    edgeMode,
  } = check;

  if (
    originNodeId === candidateNodeId ||
    originHandleType === candidateHandleType
  ) {
    return false;
  }

  const originNode = nodes.find((node) => node.id === originNodeId);
  const candidateNode = nodes.find((node) => node.id === candidateNodeId);
  if (
    originNode === undefined ||
    candidateNode === undefined ||
    'End' in originNode.kind ||
    'End' in candidateNode.kind
  ) {
    return false;
  }

  const sourceNode = originHandleType === 'source' ? originNode : candidateNode;
  const targetNode = originHandleType === 'source' ? candidateNode : originNode;
  const sourcePortId =
    originHandleType === 'source' ? originPortId : candidatePortId;
  const targetPortId =
    originHandleType === 'source' ? candidatePortId : originPortId;

  const sourcePort =
    sourcePortId !== null
      ? sourceNode.outputs.find((port) => port.id === sourcePortId)
      : sourceNode.outputs[0];
  const targetPort =
    targetPortId !== null
      ? targetNode.inputs.find((port) => port.id === targetPortId)
      : targetNode.inputs[0];

  if (sourcePort === undefined || targetPort === undefined) {
    return false;
  }

  const effectiveKind: EdgeKind =
    edgeMode === 'LoopBack' || targetPort.is_loop_feedback
      ? 'LoopBack'
      : 'Forward';

  if (effectiveKind === 'LoopBack') {
    return (
      'LoopController' in targetNode.kind &&
      targetPort.is_loop_feedback &&
      isPortCompatible(sourcePort.data_type, targetPort.data_type)
    );
  }

  return isPortCompatible(sourcePort.data_type, targetPort.data_type);
}

export function handleCanvasConnection(
  connection: Connection,
  edgeMode: EdgeKind,
  interaction?: EdgeInteraction,
): ConnectEdgeResult | null {
  const state = useFlowGraphStore.getState();
  const sourceNode = state.nodes.find((node) => node.id === connection.source);
  const targetNode = state.nodes.find((node) => node.id === connection.target);
  const sourcePort = connection.sourceHandle ?? sourceNode?.outputs[0]?.id;
  const targetPort = connection.targetHandle ?? targetNode?.inputs[0]?.id;

  if (
    connection.source.length === 0 ||
    connection.target.length === 0 ||
    sourcePort === undefined ||
    targetPort === undefined
  ) {
    return null;
  }

  const kind = resolveConnectionEdgeKind(state.nodes, connection, edgeMode);
  return state.connectEdge({
    sourceNode: connection.source,
    sourcePort,
    targetNode: connection.target,
    targetPort,
    kind,
    ...(kind === 'Forward' && interaction !== undefined ? { interaction } : {}),
  });
}

function getMiniMapNodeColor(node: Node): string {
  if (
    node.id.startsWith(TURN_BG_PREFIX) ||
    node.id === VISUAL_INPUTS_GROUP_ID
  ) {
    return 'var(--secondary)';
  }
  if (node.id.startsWith(VISUAL_LOOP_ROUTER_PREFIX)) {
    return 'var(--edge-default)';
  }
  if (node.selected === true) {
    return 'var(--primary)';
  }
  const flowNode = useFlowGraphStore
    .getState()
    .nodes.find((entry) => entry.id === node.id);
  if (flowNode === undefined) {
    return 'var(--muted-foreground)';
  }
  const kindTag = getNodeKindTag(flowNode.kind);
  switch (kindTag) {
    case 'Start':
    case 'End':
      return 'var(--muted-foreground)';
    case 'Input':
    case 'Agent':
    case 'Code':
    case 'SubFlow':
      return 'var(--edge-internal)';
    case 'LoopController':
      return 'color-mix(in oklab, var(--muted-foreground) 18%, transparent)';
    case 'Router':
      return 'var(--status-accent)';
    default:
      return kindTag satisfies never;
  }
}

function findContainingTurnId(
  containers: readonly TurnContainerLayout[],
  position: NodePosition,
): string | null {
  for (const container of containers) {
    if (
      position.x >= container.x &&
      position.x <= container.x + container.width &&
      position.y >= container.y &&
      position.y <= container.y + container.height
    ) {
      return container.turn.id;
    }
  }
  return null;
}

function isInternalVisualHandleId(portId: string): boolean {
  return (
    portId.startsWith('__visual_') ||
    portId === 'turn-entry' ||
    portId === 'turn-exit' ||
    portId === 'inputs-entry' ||
    portId === 'inputs-exit' ||
    portId === 'visual-end-in' ||
    portId.startsWith('router-') ||
    portId === 'consult-in'
  );
}

export interface FlowCanvasTopologyInput {
  readonly graph: FlowGraph;
  readonly turnContainers: readonly TurnContainerLayout[];
  readonly endTerminationTurnId: string | null;
  readonly loopGroups: readonly LoopExecutionGroup[];
  readonly loopGroupByControllerId: ReadonlyMap<NodeId, LoopExecutionGroup>;
  readonly loopParentMap: ReadonlyMap<NodeId, LoopExecutionGroup>;
  readonly internalLoopEdgeIds: ReadonlySet<string>;
  readonly availableAgents: readonly AgentProfile[];
  readonly liveTurnPositions: ReadonlyMap<string, NodePosition>;
  readonly selectedNodeId: NodeId | null;
  readonly selectedNodeIds?: ReadonlySet<NodeId> | undefined;
  readonly runningNodeIds?: ReadonlySet<NodeId> | undefined;
  readonly selectedEdgeId: string | null;
  readonly highlightedAgentId: AgentId | null;
  readonly highlightedConsultNameLower?: string | null | undefined;
  readonly openCardPopover?:
    | { readonly nodeId: NodeId; readonly kind: CardPopoverKind }
    | null
    | undefined;
  readonly openStepOutputTurnId?: string | null | undefined;
  readonly activeEdgeInteraction?: EdgeInteraction | undefined;
  readonly activeTurnFilter?: string | null | undefined;
  readonly selectedStepId?: string | null | undefined;
  readonly activeRound: FlowRoundDef | null;
  readonly roundTurnSet: ReadonlySet<string>;
  readonly hideTalkLines: boolean;
  readonly showAllDataWires?: boolean | undefined;
  readonly heatMode: FlowCanvasHeatMode;
  readonly isReadOnly?: boolean | undefined;
  readonly zoomTier?: ZoomDetailTier | undefined;
  readonly dropTargetTurnId?: string | null | undefined;
  readonly hoveredLogicalNodeId?: NodeId | null | undefined;
  readonly hoveredAgentId?: AgentId | null | undefined;
  readonly liveInstancePositions?:
    | ReadonlyMap<string, NodePosition>
    | undefined;
  readonly registry: PluginRegistry;
  /** The paint; `BASE_GRAPH_SKIN` when not given. */
  readonly skin?: GraphSkin | undefined;
  readonly onAddStepInsideLoop?: ((loopNodeId: NodeId) => void) | undefined;
  readonly onSelectTurn?: ((turnId: string) => void) | undefined;
  readonly onAddAgentToTurn?: ((turnId: string) => void) | undefined;
  readonly onRenameTurn?:
    | ((turnId: string, nextTitle: string) => string | null)
    | undefined;
  readonly onStepOutputPopoverOpenChange?:
    | ((turnId: string, open: boolean) => void)
    | undefined;
  readonly onCardPopoverOpenChange?:
    | ((nodeId: NodeId, kind: CardPopoverKind, open: boolean) => void)
    | undefined;
  readonly onFocusDataNode?:
    | ((targetNodeId: NodeId, summaryLabel: string) => void)
    | undefined;
  readonly onFocusConsultPartner?:
    | ((
        sourceNodeId: NodeId,
        agentId: AgentId | null,
        agentName: string,
        targetNodeIds: readonly NodeId[],
        turnAppearanceCount: number,
      ) => void)
    | undefined;
}

export interface FlowCanvasTopologyResult {
  readonly rfNodes: readonly PrometheonFlowNode[];
  readonly rfEdges: readonly Edge[];
  readonly appearancesByAgentId: ReadonlyMap<AgentId, ReadonlySet<string>>;
}

interface ResolvedConsultPartner {
  readonly key: string;
  readonly agentId: AgentId | null;
  readonly agentName: string;
  readonly dotColor: string;
}

interface MacroPipelineBlock {
  readonly rfId: string;
  readonly blockKind: 'turn' | 'gate' | 'inputs';
  readonly turnId: string | null;
  readonly gateNodeId: NodeId | null;
  readonly entryHandle: string;
  readonly exitHandle: string;
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
  readonly centerY: number;
}

function isWorkspaceInputNode(node: FlowNode): boolean {
  if (!('Input' in node.kind)) {
    return false;
  }
  const value = node.kind.Input.value;
  if (value !== 'Skip' && 'Workspace' in value) {
    return true;
  }
  return node.ui_meta?.input_media_kind === 'Workspace';
}

function isExternalAutoDecisionGate(
  node: FlowNode,
  effectiveTurnId: string | null,
  isInsideLoop: boolean,
): boolean {
  return (
    ('Agent' in node.kind || 'Harness' in node.kind) &&
    node.ui_meta?.gate_role === 'AutoDecision' &&
    effectiveTurnId === null &&
    !isInsideLoop
  );
}

function buildEffectiveTurnByNodeId(
  nodes: readonly FlowNode[],
  loopParentMap: ReadonlyMap<NodeId, LoopExecutionGroup>,
): ReadonlyMap<NodeId, string | null> {
  const nodeById = new Map<NodeId, FlowNode>();
  for (const node of nodes) {
    nodeById.set(node.id, node);
  }
  const result = new Map<NodeId, string | null>();
  for (const node of nodes) {
    if ('Start' in node.kind || 'End' in node.kind) {
      result.set(node.id, null);
      continue;
    }
    const directTurn = node.ui_meta?.turn_id?.trim() ?? '';
    if (directTurn.length > 0) {
      result.set(node.id, directTurn);
      continue;
    }
    const parentLoop = loopParentMap.get(node.id);
    if (parentLoop !== undefined) {
      const loopTurn =
        nodeById.get(parentLoop.loopNodeId)?.ui_meta?.turn_id?.trim() ?? '';
      result.set(node.id, loopTurn.length > 0 ? loopTurn : null);
      continue;
    }
    result.set(node.id, null);
  }
  return result;
}

function resolveConsultPartnerProfile(
  rawRef: string,
  agentById: ReadonlyMap<AgentId, AgentProfile>,
  agentByNameLower: ReadonlyMap<string, AgentProfile>,
  fallbackIndex: number,
  explicitAgentId?: AgentId | null,
): ResolvedConsultPartner | null {
  const trimmed = rawRef.trim();
  if (trimmed.length === 0) {
    return null;
  }
  const explicitTrimmed = explicitAgentId?.trim() ?? '';
  const matched =
    (explicitTrimmed.length > 0 ? agentById.get(explicitTrimmed) : undefined) ??
    agentById.get(trimmed) ??
    agentByNameLower.get(trimmed.toLowerCase());

  if (matched !== undefined) {
    return {
      key: `id:${matched.id}`,
      agentId: matched.id,
      agentName: matched.name,
      dotColor: resolveAgentDotColor(matched.ui_meta?.icon_color, fallbackIndex),
    };
  }

  const fallbackId = explicitTrimmed.length > 0 ? explicitTrimmed : null;
  return {
    key:
      fallbackId !== null ? `id:${fallbackId}` : `name:${trimmed.toLowerCase()}`,
    agentId: fallbackId,
    agentName: trimmed,
    dotColor: resolveAgentDotColor(null, fallbackIndex),
  };
}

function buildNodeConsultData(params: {
  readonly nodes: readonly FlowNode[];
  readonly edges: readonly FlowEdge[];
  readonly turnContainers: readonly TurnContainerLayout[];
  readonly effectiveTurnByNodeId: ReadonlyMap<NodeId, string | null>;
  readonly availableAgents: readonly AgentProfile[];
  readonly highlightedAgentId: AgentId | null;
  readonly highlightedConsultNameLower?: string | null | undefined;
}): {
  readonly partnersByNodeId: ReadonlyMap<
    NodeId,
    readonly NodeConsultPartnerEntry[]
  >;
  readonly candidatesByNodeId: ReadonlyMap<
    NodeId,
    readonly NodeConsultCandidateOption[]
  >;
  readonly consultNamesByTurnId: ReadonlyMap<string, readonly string[]>;
  readonly appearancesByAgentId: ReadonlyMap<AgentId, ReadonlySet<string>>;
} {
  const {
    nodes,
    edges,
    turnContainers,
    effectiveTurnByNodeId,
    availableAgents,
    highlightedAgentId,
    highlightedConsultNameLower,
  } = params;

  const nodeById = new Map<NodeId, FlowNode>();
  for (const node of nodes) {
    nodeById.set(node.id, node);
  }

  const turnTitleById = new Map<string, string>();
  for (const layout of turnContainers) {
    turnTitleById.set(layout.turn.id, layout.turn.title);
  }

  const agentById = new Map<AgentId, AgentProfile>();
  const agentByNameLower = new Map<string, AgentProfile>();
  for (const agent of availableAgents) {
    agentById.set(agent.id, agent);
    agentByNameLower.set(agent.name.trim().toLowerCase(), agent);
  }

  const appearancesByAgentId = new Map<AgentId, Set<string>>();
  const recordAppearance = (agentId: AgentId | null, turnKey: string): void => {
    if (agentId === null || agentId.trim().length === 0) {
      return;
    }
    let set = appearancesByAgentId.get(agentId);
    if (set === undefined) {
      set = new Set<string>();
      appearancesByAgentId.set(agentId, set);
    }
    set.add(turnKey);
  };

  const workingAgentNodes: FlowNode[] = [];
  for (const node of nodes) {
    if ('Start' in node.kind || 'End' in node.kind) {
      continue;
    }
    const agentId = getFlowNodeAgentId(node) ?? '';
    const turnId = effectiveTurnByNodeId.get(node.id) ?? null;
    if (agentId.length > 0) {
      recordAppearance(
        agentId,
        turnId !== null ? turnId : `__unassigned__:${node.id}`,
      );
    }
    if (
      ('Agent' in node.kind || 'Harness' in node.kind) &&
      (node.ui_meta?.gate_role ?? null) === null
    ) {
      workingAgentNodes.push(node);
    }
  }

  const findMatchingNodeIdsForPartner = (
    selfNodeId: NodeId,
    partner: ResolvedConsultPartner,
  ): readonly NodeId[] => {
    const partnerNameLower = partner.agentName.trim().toLowerCase();
    const matchedIds: NodeId[] = [];
    for (const candidate of workingAgentNodes) {
      if (candidate.id === selfNodeId) {
        continue;
      }
      const candAgentId = getFlowNodeAgentId(candidate) ?? '';
      if (
        partner.agentId !== null &&
        partner.agentId.length > 0 &&
        candAgentId === partner.agentId
      ) {
        matchedIds.push(candidate.id);
        continue;
      }
      const candInfo = describeNodeAgent(candidate, availableAgents);
      const candName = (
        candInfo.state === 'resolved' ? candInfo.agentName : candInfo.title
      ).toLowerCase();
      if (candName.length > 0 && candName === partnerNameLower) {
        matchedIds.push(candidate.id);
      }
    }
    return matchedIds;
  };

  const partnersByNodeId = new Map<
    NodeId,
    readonly NodeConsultPartnerEntry[]
  >();
  const turnNamesAccumulator = new Map<string, string[]>();
  const turnNamesSeen = new Map<string, Set<string>>();

  const recordTurnConsultName = (
    turnId: string | null,
    partner: ResolvedConsultPartner,
  ): void => {
    if (turnId === null) {
      return;
    }
    let seen = turnNamesSeen.get(turnId);
    let list = turnNamesAccumulator.get(turnId);
    if (seen === undefined || list === undefined) {
      seen = new Set<string>();
      list = [];
      turnNamesSeen.set(turnId, seen);
      turnNamesAccumulator.set(turnId, list);
    }
    if (!seen.has(partner.key)) {
      seen.add(partner.key);
      list.push(partner.agentName);
    }
    recordAppearance(partner.agentId, turnId);
  };

  for (const node of nodes) {
    if (
      'Start' in node.kind ||
      'End' in node.kind ||
      'LoopController' in node.kind
    ) {
      continue;
    }
    const turnId = effectiveTurnByNodeId.get(node.id) ?? null;
    const partnerOrder: ResolvedConsultPartner[] = [];
    const partnerByKey = new Map<string, ResolvedConsultPartner>();
    const targetNodeSetByKey = new Map<string, Set<NodeId>>();
    let fallbackIndex = 0;

    const registerNodePartner = (
      partner: ResolvedConsultPartner | null,
      explicitTargetId?: NodeId,
    ): void => {
      if (partner === null) {
        return;
      }
      if (!partnerByKey.has(partner.key)) {
        partnerByKey.set(partner.key, partner);
        partnerOrder.push(partner);
        fallbackIndex += 1;
      }
      let targets = targetNodeSetByKey.get(partner.key);
      if (targets === undefined) {
        targets = new Set<NodeId>(
          findMatchingNodeIdsForPartner(node.id, partner),
        );
        targetNodeSetByKey.set(partner.key, targets);
      }
      if (explicitTargetId !== undefined && explicitTargetId !== node.id) {
        targets.add(explicitTargetId);
      }
      recordTurnConsultName(turnId, partner);
    };

    const consultNames = node.ui_meta?.consult_agent_names ?? [];
    for (const rawName of consultNames) {
      const partner = resolveConsultPartnerProfile(
        rawName,
        agentById,
        agentByNameLower,
        fallbackIndex,
      );
      registerNodePartner(partner);
    }

    for (const edge of edges) {
      if (edge.kind !== 'Forward' || edge.interaction !== 'Conversation') {
        continue;
      }
      let peerNode: FlowNode | undefined;
      if (edge.source_node === node.id) {
        peerNode = nodeById.get(edge.target_node);
      } else if (edge.target_node === node.id) {
        peerNode = nodeById.get(edge.source_node);
      }
      if (
        peerNode === undefined ||
        'Start' in peerNode.kind ||
        'End' in peerNode.kind ||
        'LoopController' in peerNode.kind
      ) {
        continue;
      }
      const peerInfo = describeNodeAgent(peerNode, availableAgents);
      const partner = resolveConsultPartnerProfile(
        peerInfo.state === 'resolved' ? peerInfo.agentName : peerInfo.title,
        agentById,
        agentByNameLower,
        fallbackIndex,
        peerInfo.agentId,
      );
      registerNodePartner(partner, peerNode.id);
    }

    if (partnerOrder.length === 0) {
      continue;
    }

    const usedSlugs = new Set<string>();
    const entries: NodeConsultPartnerEntry[] = [];
    for (const partner of partnerOrder) {
      const baseSlug = slugifyConsultPartner(partner.agentName);
      let slug = baseSlug;
      let suffix = 2;
      while (usedSlugs.has(slug)) {
        slug = `${baseSlug}-${String(suffix)}`;
        suffix += 1;
      }
      usedSlugs.add(slug);

      const targetNodeIds = [...(targetNodeSetByKey.get(partner.key) ?? [])];
      const highlightedByAgentId =
        highlightedAgentId !== null &&
        highlightedAgentId.length > 0 &&
        partner.agentId === highlightedAgentId;
      const highlightedByName =
        highlightedConsultNameLower !== undefined &&
        highlightedConsultNameLower !== null &&
        highlightedConsultNameLower.length > 0 &&
        partner.agentName.trim().toLowerCase() === highlightedConsultNameLower;

      entries.push({
        key: partner.key,
        slug,
        agentId: partner.agentId,
        agentName: partner.agentName,
        dotColor: partner.dotColor,
        targetNodeIds,
        turnAppearanceCount: 1,
        highlighted: highlightedByAgentId || highlightedByName,
      });
    }

    partnersByNodeId.set(node.id, entries);
  }

  // Build candidate checklist options for each working Agent node
  interface BaseCandidate {
    readonly key: string;
    readonly agentId: AgentId | null;
    readonly agentName: string;
    readonly roleLabel: string;
    readonly turnIds: ReadonlySet<string>;
    readonly dotColor: string;
    readonly inFlow: boolean;
  }

  const baseCandidatesByKey = new Map<string, BaseCandidate>();
  let candidateColorIdx = 0;

  for (const flowAgentNode of workingAgentNodes) {
    const flowAgentInfo = describeNodeAgent(flowAgentNode, availableAgents);
    const resolved = resolveConsultPartnerProfile(
      flowAgentInfo.state === 'resolved'
        ? flowAgentInfo.agentName
        : flowAgentInfo.title,
      agentById,
      agentByNameLower,
      candidateColorIdx,
      flowAgentInfo.agentId,
    );
    if (resolved === null) {
      continue;
    }
    const turnId = effectiveTurnByNodeId.get(flowAgentNode.id) ?? null;
    const roleLabel =
      flowAgentInfo.role ??
      (resolved.agentId !== null
        ? agentById.get(resolved.agentId)?.role
        : undefined) ??
      'Agent';

    const existing = baseCandidatesByKey.get(resolved.key);
    if (existing !== undefined) {
      const nextTurns = new Set<string>(existing.turnIds);
      if (turnId !== null) {
        nextTurns.add(turnId);
      }
      baseCandidatesByKey.set(resolved.key, {
        ...existing,
        turnIds: nextTurns,
      });
    } else {
      const turnSet = new Set<string>();
      if (turnId !== null) {
        turnSet.add(turnId);
      }
      baseCandidatesByKey.set(resolved.key, {
        key: resolved.key,
        agentId: resolved.agentId,
        agentName: resolved.agentName,
        roleLabel,
        turnIds: turnSet,
        dotColor: resolved.dotColor,
        inFlow: true,
      });
      candidateColorIdx += 1;
    }
  }

  for (const rosterAgent of availableAgents) {
    const key = `id:${rosterAgent.id}`;
    if (baseCandidatesByKey.has(key)) {
      continue;
    }
    baseCandidatesByKey.set(key, {
      key,
      agentId: rosterAgent.id,
      agentName: rosterAgent.name,
      roleLabel: rosterAgent.role,
      turnIds: new Set<string>(),
      dotColor: resolveAgentDotColor(
        rosterAgent.ui_meta?.icon_color,
        candidateColorIdx,
      ),
      inFlow: false,
    });
    candidateColorIdx += 1;
  }

  const allBaseCandidates = [...baseCandidatesByKey.values()];
  const candidatesByNodeId = new Map<
    NodeId,
    readonly NodeConsultCandidateOption[]
  >();

  for (const selfNode of workingAgentNodes) {
    const selfInfo = describeNodeAgent(selfNode, availableAgents);
    const selfAgentId = selfInfo.agentId ?? '';
    const selfNameLower = (
      selfInfo.state === 'resolved' ? selfInfo.agentName : selfInfo.title
    ).toLowerCase();
    const currentPartners = partnersByNodeId.get(selfNode.id) ?? [];

    const options: NodeConsultCandidateOption[] = [];
    const usedOptionKeys = new Set<string>();
    const usedSlugs = new Set<string>();

    const pushOption = (entry: {
      readonly key: string;
      readonly agentId: AgentId | null;
      readonly agentName: string;
      readonly roleLabel: string;
      readonly turnBadge: string | null;
      readonly dotColor: string;
      readonly inFlow: boolean;
    }): void => {
      if (usedOptionKeys.has(entry.key)) {
        return;
      }
      usedOptionKeys.add(entry.key);
      const baseSlug = slugifyConsultPartner(entry.agentName);
      let slug = baseSlug;
      let suffix = 2;
      while (usedSlugs.has(slug)) {
        slug = `${baseSlug}-${String(suffix)}`;
        suffix += 1;
      }
      usedSlugs.add(slug);
      options.push({
        ...entry,
        slug,
      });
    };

    for (const candidate of allBaseCandidates) {
      const isSelfById =
        selfAgentId.length > 0 && candidate.agentId === selfAgentId;
      const isSelfByName =
        selfAgentId.length === 0 &&
        candidate.agentName.trim().toLowerCase() === selfNameLower;
      if (isSelfById || isSelfByName) {
        continue;
      }
      let turnBadge: string | null = null;
      if (candidate.turnIds.size === 1) {
        const onlyTurnId = [...candidate.turnIds][0];
        turnBadge =
          onlyTurnId !== undefined
            ? (turnTitleById.get(onlyTurnId) ?? onlyTurnId)
            : null;
      } else if (candidate.turnIds.size > 1) {
        turnBadge = say('flowCanvas.turns', { n: num(candidate.turnIds.size) });
      }
      pushOption({
        key: candidate.key,
        agentId: candidate.agentId,
        agentName: candidate.agentName,
        roleLabel: candidate.roleLabel,
        turnBadge,
        dotColor: candidate.dotColor,
        inFlow: candidate.inFlow,
      });
    }

    for (const partner of currentPartners) {
      pushOption({
        key: partner.key,
        agentId: partner.agentId,
        agentName: partner.agentName,
        roleLabel: say('flowCanvas.custom'),
        turnBadge: null,
        dotColor: partner.dotColor,
        inFlow: false,
      });
    }

    candidatesByNodeId.set(selfNode.id, options);
  }

  const finalizedPartnersByNodeId = new Map<
    NodeId,
    readonly NodeConsultPartnerEntry[]
  >();
  for (const [nodeId, entries] of partnersByNodeId) {
    finalizedPartnersByNodeId.set(
      nodeId,
      entries.map((entry) => ({
        ...entry,
        turnAppearanceCount:
          entry.agentId !== null
            ? (appearancesByAgentId.get(entry.agentId)?.size ?? 1)
            : 1,
      })),
    );
  }

  const consultNamesByTurnId = new Map<string, readonly string[]>();
  for (const [turnId, names] of turnNamesAccumulator) {
    consultNamesByTurnId.set(turnId, names);
  }

  return {
    partnersByNodeId: finalizedPartnersByNodeId,
    candidatesByNodeId,
    consultNamesByTurnId,
    appearancesByAgentId,
  };
}

function resolveNodeDataPayloadKind(
  node: FlowNode,
  nodeById: ReadonlyMap<NodeId, FlowNode>,
  loopGroupByControllerId: ReadonlyMap<NodeId, LoopExecutionGroup>,
  availableAgents: readonly AgentProfile[],
): string {
  if ('Input' in node.kind) {
    if (isWorkspaceInputNode(node)) {
      return 'Workspace';
    }
    return node.ui_meta?.input_media_kind ?? 'Data';
  }
  if ('Agent' in node.kind || 'Harness' in node.kind) {
    const outKind = describeNodeAgent(node, availableAgents).outputKind;
    return outKind === 'Any' ? 'Output' : outKind;
  }
  if ('LoopController' in node.kind) {
    const group = loopGroupByControllerId.get(node.id);
    if (group !== undefined) {
      for (const memberId of group.memberNodeIds) {
        const member = nodeById.get(memberId);
        if (
          member !== undefined &&
          ('Agent' in member.kind || 'Harness' in member.kind) &&
          (member.ui_meta?.gate_role ?? null) === null
        ) {
          const memberOut = describeNodeAgent(
            member,
            availableAgents,
          ).outputKind;
          if (memberOut !== 'Any' && memberOut !== 'Verdict') {
            return memberOut;
          }
        }
      }
    }
    return 'Output';
  }
  return 'Data';
}

export function formatMacroSpinePayloadLabel(
  payloadKinds: readonly string[],
): string | undefined {
  if (payloadKinds.length === 0) {
    return undefined;
  }
  const counts = new Map<string, number>();
  const order: string[] = [];
  for (const raw of payloadKinds) {
    const trimmed = raw.trim();
    if (trimmed.length === 0) {
      continue;
    }
    const existing = counts.get(trimmed);
    if (existing === undefined) {
      counts.set(trimmed, 1);
      order.push(trimmed);
    } else {
      counts.set(trimmed, existing + 1);
    }
  }
  const primary = order[0];
  if (primary === undefined) {
    return undefined;
  }
  if (order.length === 1) {
    const count = counts.get(primary) ?? 1;
    return count > 1 ? `${primary} ×${String(count)}` : primary;
  }
  return `${primary} +${String(order.length - 1)}`;
}

function isDataEdgeWirelessInReadableMode(params: {
  readonly edge: FlowEdge;
  readonly hasTurns: boolean;
  readonly nodeById: ReadonlyMap<NodeId, FlowNode>;
  readonly effectiveTurnByNodeId: ReadonlyMap<NodeId, string | null>;
  readonly internalLoopEdgeIds: ReadonlySet<string>;
  readonly workspaceFanOutTargets: ReadonlyMap<NodeId, ReadonlySet<NodeId>>;
  readonly externalAutoGateIds: ReadonlySet<NodeId>;
}): boolean {
  const {
    edge,
    hasTurns,
    nodeById,
    effectiveTurnByNodeId,
    internalLoopEdgeIds,
    workspaceFanOutTargets,
    externalAutoGateIds,
  } = params;

  if (
    edge.kind !== 'Forward' ||
    edge.interaction === 'Conversation' ||
    edge.interaction === 'NextRound'
  ) {
    return false;
  }
  if (internalLoopEdgeIds.has(edge.id)) {
    return false;
  }

  const sourceNode = nodeById.get(edge.source_node);
  if (sourceNode === undefined || 'Start' in sourceNode.kind) {
    return false;
  }

  const srcTurn = effectiveTurnByNodeId.get(edge.source_node) ?? null;
  const tgtTurn = effectiveTurnByNodeId.get(edge.target_node) ?? null;

  if ('Input' in sourceNode.kind) {
    if (
      hasTurns &&
      (srcTurn !== null || tgtTurn !== null) &&
      srcTurn !== tgtTurn
    ) {
      return true;
    }
    if (
      isWorkspaceInputNode(sourceNode) &&
      (workspaceFanOutTargets.get(sourceNode.id)?.size ?? 0) >= 2
    ) {
      return true;
    }
    return false;
  }

  if (srcTurn !== null && tgtTurn !== null && srcTurn !== tgtTurn) {
    return true;
  }
  if (
    (srcTurn !== null && externalAutoGateIds.has(edge.target_node)) ||
    (tgtTurn !== null && externalAutoGateIds.has(edge.source_node))
  ) {
    return true;
  }
  return false;
}

function canNodesConnectWithDataPort(
  sourceNode: FlowNode,
  targetNode: FlowNode,
): boolean {
  if (
    sourceNode.id === targetNode.id ||
    'End' in sourceNode.kind ||
    'End' in targetNode.kind ||
    'Start' in sourceNode.kind ||
    'Start' in targetNode.kind
  ) {
    return false;
  }
  for (const outPort of sourceNode.outputs) {
    for (const inPort of targetNode.inputs) {
      if (
        !inPort.is_loop_feedback &&
        isPortCompatible(outPort.data_type, inPort.data_type)
      ) {
        return true;
      }
    }
  }
  return false;
}

function buildNodeWirelessData(params: {
  readonly nodes: readonly FlowNode[];
  readonly edges: readonly FlowEdge[];
  readonly turnContainers: readonly TurnContainerLayout[];
  readonly stepOutputByTurnId: ReadonlyMap<string, FlowStepOutputSpec>;
  readonly effectiveTurnByNodeId: ReadonlyMap<NodeId, string | null>;
  readonly loopGroupByControllerId: ReadonlyMap<NodeId, LoopExecutionGroup>;
  readonly internalLoopEdgeIds: ReadonlySet<string>;
  readonly workspaceFanOutTargets: ReadonlyMap<NodeId, ReadonlySet<NodeId>>;
  readonly externalAutoGateIds: ReadonlySet<NodeId>;
  readonly availableAgents: readonly AgentProfile[];
}): {
  readonly wirelessInputsByNodeId: ReadonlyMap<
    NodeId,
    readonly NodeWirelessDataEntry[]
  >;
  readonly dataInputCandidatesByNodeId: ReadonlyMap<
    NodeId,
    readonly NodeWirelessDataCandidate[]
  >;
  readonly dataFeedsByInputId: ReadonlyMap<
    NodeId,
    readonly NodeWirelessDataEntry[]
  >;
  readonly dataFeedCandidatesByInputId: ReadonlyMap<
    NodeId,
    readonly NodeWirelessDataCandidate[]
  >;
} {
  const {
    nodes,
    edges,
    turnContainers,
    stepOutputByTurnId,
    effectiveTurnByNodeId,
    loopGroupByControllerId,
    internalLoopEdgeIds,
    workspaceFanOutTargets,
    externalAutoGateIds,
    availableAgents,
  } = params;

  const hasTurns = turnContainers.length > 0;
  const nodeById = new Map<NodeId, FlowNode>();
  for (const node of nodes) {
    nodeById.set(node.id, node);
  }

  const turnTitleById = new Map<string, string>();
  const turnOrderById = new Map<string, number>();
  turnContainers.forEach((layout, idx) => {
    turnTitleById.set(layout.turn.id, layout.turn.title);
    turnOrderById.set(layout.turn.id, idx);
  });

  const agentColorById = new Map<AgentId, string>();
  availableAgents.forEach((agent, idx) => {
    agentColorById.set(
      agent.id,
      resolveAgentDotColor(agent.ui_meta?.icon_color, idx),
    );
  });

  const resolveNodeDotColor = (node: FlowNode, fallbackIdx: number): string => {
    if ('Input' in node.kind) {
      return isWorkspaceInputNode(node)
        ? 'var(--status-warning)'
        : 'var(--status-running)';
    }
    const agentId = getFlowNodeAgentId(node) ?? '';
    if (agentId.length > 0) {
      const matched = agentColorById.get(agentId);
      if (matched !== undefined) {
        return matched;
      }
    }
    return resolveAgentDotColor(null, fallbackIdx);
  };

  const resolveNodeTurnBadge = (nodeId: NodeId): string | null => {
    const turnId = effectiveTurnByNodeId.get(nodeId) ?? null;
    if (turnId === null) {
      return null;
    }
    return turnTitleById.get(turnId) ?? turnId;
  };

  const loopEntryMembersByLoopId = new Map<NodeId, NodeId[]>();
  for (const edge of edges) {
    if (
      edge.kind === 'Forward' &&
      edge.source_port === 'continue' &&
      loopGroupByControllerId.has(edge.source_node)
    ) {
      const list = loopEntryMembersByLoopId.get(edge.source_node);
      if (list === undefined) {
        loopEntryMembersByLoopId.set(edge.source_node, [edge.target_node]);
      } else if (!list.includes(edge.target_node)) {
        list.push(edge.target_node);
      }
    }
  }

  const wirelessInputsAcc = new Map<NodeId, NodeWirelessDataEntry[]>();
  const wirelessInputsSeen = new Map<NodeId, Set<string>>();
  const feedsAcc = new Map<NodeId, NodeWirelessDataEntry[]>();
  const feedsSeen = new Map<NodeId, Set<NodeId>>();
  const connectedDataPairs = new Set<string>();

  const recordWirelessInput = (
    recipientId: NodeId,
    dedupeKey: string,
    entry: NodeWirelessDataEntry,
  ): void => {
    let seenSources = wirelessInputsSeen.get(recipientId);
    let inList = wirelessInputsAcc.get(recipientId);
    if (seenSources === undefined || inList === undefined) {
      seenSources = new Set<string>();
      inList = [];
      wirelessInputsSeen.set(recipientId, seenSources);
      wirelessInputsAcc.set(recipientId, inList);
    }
    if (!seenSources.has(dedupeKey)) {
      seenSources.add(dedupeKey);
      inList.push(entry);
    }
  };

  edges.forEach((edge, idx) => {
    if (
      edge.kind !== 'Forward' ||
      edge.interaction === 'Conversation' ||
      edge.interaction === 'NextRound'
    ) {
      return;
    }
    const sourceNode = nodeById.get(edge.source_node);
    const targetNode = nodeById.get(edge.target_node);
    if (
      sourceNode === undefined ||
      targetNode === undefined ||
      'Start' in sourceNode.kind ||
      'End' in targetNode.kind
    ) {
      return;
    }

    connectedDataPairs.add(`${sourceNode.id}->${targetNode.id}`);
    const wireless = isDataEdgeWirelessInReadableMode({
      edge,
      hasTurns,
      nodeById,
      effectiveTurnByNodeId,
      internalLoopEdgeIds,
      workspaceFanOutTargets,
      externalAutoGateIds,
    });

    if ('Input' in sourceNode.kind) {
      let seenTargets = feedsSeen.get(sourceNode.id);
      let feedList = feedsAcc.get(sourceNode.id);
      if (seenTargets === undefined || feedList === undefined) {
        seenTargets = new Set<NodeId>();
        feedList = [];
        feedsSeen.set(sourceNode.id, seenTargets);
        feedsAcc.set(sourceNode.id, feedList);
      }
      if (!seenTargets.has(targetNode.id)) {
        seenTargets.add(targetNode.id);
        feedList.push({
          nodeId: targetNode.id,
          label: describeNodeAgent(targetNode, availableAgents).title,
          dataKindLabel: resolveNodeDataPayloadKind(
            targetNode,
            nodeById,
            loopGroupByControllerId,
            availableAgents,
          ),
          turnBadge: resolveNodeTurnBadge(targetNode.id),
          dotColor: resolveNodeDotColor(targetNode, idx),
          isWorkspace: false,
          wireless,
        });
      }
    }

    if (wireless) {
      const srcTurnId = effectiveTurnByNodeId.get(sourceNode.id) ?? null;
      const tgtTurnId = effectiveTurnByNodeId.get(targetNode.id) ?? null;
      const isCrossStepProducer =
        !('Input' in sourceNode.kind) &&
        srcTurnId !== null &&
        srcTurnId !== tgtTurnId;
      const upstreamStepOutput =
        isCrossStepProducer && srcTurnId !== null
          ? stepOutputByTurnId.get(srcTurnId)
          : undefined;

      const dedupeKey =
        upstreamStepOutput !== undefined && srcTurnId !== null
          ? `step:${srcTurnId}`
          : `node:${sourceNode.id}`;
      const entry: NodeWirelessDataEntry =
        upstreamStepOutput !== undefined
          ? {
              nodeId: sourceNode.id,
              label: upstreamStepOutput.name,
              dataKindLabel: upstreamStepOutput.kind,
              turnBadge: resolveNodeTurnBadge(sourceNode.id),
              dotColor: resolveNodeDotColor(sourceNode, idx),
              isWorkspace: false,
              wireless: true,
              isStepOutput: true,
            }
          : {
              nodeId: sourceNode.id,
              label: describeNodeAgent(sourceNode, availableAgents).title,
              dataKindLabel: resolveNodeDataPayloadKind(
                sourceNode,
                nodeById,
                loopGroupByControllerId,
                availableAgents,
              ),
              turnBadge: resolveNodeTurnBadge(sourceNode.id),
              dotColor: resolveNodeDotColor(sourceNode, idx),
              isWorkspace: isWorkspaceInputNode(sourceNode),
              wireless: true,
            };

      recordWirelessInput(targetNode.id, dedupeKey, entry);

      // When wireless data enters a LoopController, surface it on the loop's entry member agents
      if ('LoopController' in targetNode.kind) {
        const entryMembers = loopEntryMembersByLoopId.get(targetNode.id) ?? [];
        for (const memberId of entryMembers) {
          recordWirelessInput(memberId, dedupeKey, entry);
        }
      }
    }
  });

  // Sort wireless inputs so Workspace appears first, followed by upstream producers
  const wirelessInputsByNodeId = new Map<
    NodeId,
    readonly NodeWirelessDataEntry[]
  >();
  for (const [targetId, list] of wirelessInputsAcc) {
    const sorted = [...list].sort(
      (a, b) => Number(b.isWorkspace) - Number(a.isWorkspace),
    );
    wirelessInputsByNodeId.set(targetId, sorted);
  }

  const dataFeedsByInputId = new Map<NodeId, readonly NodeWirelessDataEntry[]>();
  for (const [inputId, list] of feedsAcc) {
    dataFeedsByInputId.set(inputId, list);
  }

  // Build 1-click Popover checklist candidates for Input cards (downstream consumers)
  const dataFeedCandidatesByInputId = new Map<
    NodeId,
    readonly NodeWirelessDataCandidate[]
  >();
  for (const inputNode of nodes) {
    if (!('Input' in inputNode.kind)) {
      continue;
    }
    const candidates: NodeWirelessDataCandidate[] = [];
    nodes.forEach((targetNode, idx) => {
      if (
        'Input' in targetNode.kind ||
        'Start' in targetNode.kind ||
        'End' in targetNode.kind ||
        !canNodesConnectWithDataPort(inputNode, targetNode)
      ) {
        return;
      }
      candidates.push({
        nodeId: targetNode.id,
        label: describeNodeAgent(targetNode, availableAgents).title,
        dataKindLabel: resolveNodeDataPayloadKind(
          targetNode,
          nodeById,
          loopGroupByControllerId,
          availableAgents,
        ),
        turnBadge: resolveNodeTurnBadge(targetNode.id),
        dotColor: resolveNodeDotColor(targetNode, idx),
        group: 'consumers',
        connected: connectedDataPairs.has(`${inputNode.id}->${targetNode.id}`),
      });
    });
    dataFeedCandidatesByInputId.set(inputNode.id, candidates);
  }

  // Build 1-click Popover checklist candidates for working Agent cards (upstream inputs & outputs)
  const dataInputCandidatesByNodeId = new Map<
    NodeId,
    readonly NodeWirelessDataCandidate[]
  >();
  for (const agentNode of nodes) {
    if (
      (!('Agent' in agentNode.kind) && !('Harness' in agentNode.kind)) ||
      (agentNode.ui_meta?.gate_role ?? null) !== null
    ) {
      continue;
    }
    const selfTurnId = effectiveTurnByNodeId.get(agentNode.id) ?? null;
    const selfTurnOrder =
      selfTurnId !== null ? (turnOrderById.get(selfTurnId) ?? null) : null;

    const candidates: NodeWirelessDataCandidate[] = [];
    nodes.forEach((sourceNode, idx) => {
      if (
        sourceNode.id === agentNode.id ||
        'Start' in sourceNode.kind ||
        'End' in sourceNode.kind ||
        'LoopController' in sourceNode.kind ||
        !canNodesConnectWithDataPort(sourceNode, agentNode)
      ) {
        return;
      }
      const isConnected = connectedDataPairs.has(
        `${sourceNode.id}->${agentNode.id}`,
      );
      const isInputSource = 'Input' in sourceNode.kind;

      if (!isInputSource && !isConnected && selfTurnOrder !== null) {
        const srcTurnId = effectiveTurnByNodeId.get(sourceNode.id) ?? null;
        const srcTurnOrder =
          srcTurnId !== null ? (turnOrderById.get(srcTurnId) ?? null) : null;
        if (srcTurnOrder !== null && srcTurnOrder > selfTurnOrder) {
          return;
        }
      }

      candidates.push({
        nodeId: sourceNode.id,
        label: describeNodeAgent(sourceNode, availableAgents).title,
        dataKindLabel: resolveNodeDataPayloadKind(
          sourceNode,
          nodeById,
          loopGroupByControllerId,
          availableAgents,
        ),
        turnBadge: resolveNodeTurnBadge(sourceNode.id),
        dotColor: resolveNodeDotColor(sourceNode, idx),
        group: isInputSource ? 'inputs' : 'outputs',
        connected: isConnected,
      });
    });
    dataInputCandidatesByNodeId.set(agentNode.id, candidates);
  }

  return {
    wirelessInputsByNodeId,
    dataInputCandidatesByNodeId,
    dataFeedsByInputId,
    dataFeedCandidatesByInputId,
  };
}

interface EntryInputsFrameBounds {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
  readonly nodeIds: readonly NodeId[];
}

function computeEntryInputsFrameBounds(
  nodes: readonly FlowNode[],
  effectiveTurnByNodeId: ReadonlyMap<NodeId, string | null>,
  knownTurnIds: ReadonlySet<string>,
): EntryInputsFrameBounds | null {
  const entryInputs = nodes.filter((node) => {
    if (!('Input' in node.kind)) {
      return false;
    }
    const turnId = effectiveTurnByNodeId.get(node.id) ?? null;
    return turnId === null || !knownTurnIds.has(turnId);
  });
  if (entryInputs.length === 0) {
    return null;
  }

  let minX = Number.POSITIVE_INFINITY;
  let minY = Number.POSITIVE_INFINITY;
  let maxRight = Number.NEGATIVE_INFINITY;
  let maxBottom = Number.NEGATIVE_INFINITY;

  for (const inputNode of entryInputs) {
    const dims = getNodeCardDimensions(inputNode);
    minX = Math.min(minX, inputNode.position.x);
    minY = Math.min(minY, inputNode.position.y);
    maxRight = Math.max(maxRight, inputNode.position.x + dims.width);
    maxBottom = Math.max(maxBottom, inputNode.position.y + dims.height);
  }

  const padX = 18;
  const padTop = 38;
  const padBottom = 18;
  return {
    x: minX - padX,
    y: minY - padTop,
    width: maxRight - minX + padX * 2,
    height: maxBottom - minY + padTop + padBottom,
    nodeIds: entryInputs.map((n) => n.id),
  };
}

function buildMacroSpineEdges(params: {
  readonly nodes: readonly FlowNode[];
  readonly edges: readonly FlowEdge[];
  readonly turnContainers: readonly TurnContainerLayout[];
  readonly stepOutputByTurnId: ReadonlyMap<string, FlowStepOutputSpec>;
  readonly entryInputsFrame: EntryInputsFrameBounds | null;
  readonly effectiveTurnByNodeId: ReadonlyMap<NodeId, string | null>;
  readonly loopGroupByControllerId: ReadonlyMap<NodeId, LoopExecutionGroup>;
  readonly loopParentMap: ReadonlyMap<NodeId, LoopExecutionGroup>;
  readonly liveTurnPositions: ReadonlyMap<string, NodePosition>;
  readonly availableAgents: readonly AgentProfile[];
  readonly skin: GraphSkin;
}): readonly Edge[] {
  const {
    nodes,
    edges,
    turnContainers,
    stepOutputByTurnId,
    entryInputsFrame,
    effectiveTurnByNodeId,
    loopGroupByControllerId,
    loopParentMap,
    liveTurnPositions,
    availableAgents,
    skin,
  } = params;

  if (turnContainers.length === 0) {
    return [];
  }

  const startNode = nodes.find((node) => 'Start' in node.kind);
  const endNode = nodes.find((node) => 'End' in node.kind);

  const turnIndexById = new Map<string, number>();
  for (let idx = 0; idx < turnContainers.length; idx += 1) {
    const layout = turnContainers[idx];
    if (layout !== undefined) {
      turnIndexById.set(layout.turn.id, idx);
    }
  }

  const externalGates: FlowNode[] = [];
  for (const node of nodes) {
    const turnId = effectiveTurnByNodeId.get(node.id) ?? null;
    if (isExternalAutoDecisionGate(node, turnId, loopParentMap.has(node.id))) {
      externalGates.push(node);
    }
  }

  const gatesByAfterTurnIndex = new Map<number, FlowNode[]>();
  for (const gate of externalGates) {
    let bestInTurnIndex: number | null = null;
    let bestOutTurnIndex: number | null = null;

    for (const edge of edges) {
      if (edge.kind !== 'Forward' || edge.interaction === 'NextRound') {
        continue;
      }
      if (edge.target_node === gate.id) {
        const srcTurnId = effectiveTurnByNodeId.get(edge.source_node) ?? null;
        if (srcTurnId !== null) {
          const idx = turnIndexById.get(srcTurnId);
          if (
            idx !== undefined &&
            (bestInTurnIndex === null || idx > bestInTurnIndex)
          ) {
            bestInTurnIndex = idx;
          }
        }
      }
      if (edge.source_node === gate.id) {
        const tgtTurnId = effectiveTurnByNodeId.get(edge.target_node) ?? null;
        if (tgtTurnId !== null) {
          const idx = turnIndexById.get(tgtTurnId);
          if (
            idx !== undefined &&
            (bestOutTurnIndex === null || idx < bestOutTurnIndex)
          ) {
            bestOutTurnIndex = idx;
          }
        }
      }
    }

    let afterTurnIndex: number;
    if (bestInTurnIndex !== null) {
      afterTurnIndex = bestInTurnIndex;
    } else if (bestOutTurnIndex !== null) {
      afterTurnIndex = bestOutTurnIndex - 1;
    } else {
      afterTurnIndex = -1;
      for (let idx = 0; idx < turnContainers.length; idx += 1) {
        const layout = turnContainers[idx];
        if (layout === undefined) {
          continue;
        }
        const pos = liveTurnPositions.get(layout.turn.id) ?? {
          x: layout.x,
          y: layout.y,
        };
        if (gate.position.x > pos.x + layout.width * 0.5) {
          afterTurnIndex = idx;
        }
      }
    }

    const bucket = gatesByAfterTurnIndex.get(afterTurnIndex);
    if (bucket === undefined) {
      gatesByAfterTurnIndex.set(afterTurnIndex, [gate]);
    } else {
      bucket.push(gate);
    }
  }

  for (const bucket of gatesByAfterTurnIndex.values()) {
    bucket.sort((a, b) =>
      Math.abs(a.position.y - b.position.y) >= 120
        ? a.position.y - b.position.y
        : a.position.x - b.position.x,
    );
  }

  const nodeById = new Map<NodeId, FlowNode>();
  for (const node of nodes) {
    nodeById.set(node.id, node);
  }

  const macroBlocks: MacroPipelineBlock[] = [];
  if (entryInputsFrame !== null) {
    macroBlocks.push({
      rfId: VISUAL_INPUTS_GROUP_ID,
      blockKind: 'inputs',
      turnId: null,
      gateNodeId: null,
      entryHandle: 'inputs-entry',
      exitHandle: 'inputs-exit',
      x: entryInputsFrame.x,
      y: entryInputsFrame.y,
      width: entryInputsFrame.width,
      height: entryInputsFrame.height,
      centerY: entryInputsFrame.y + entryInputsFrame.height / 2,
    });
  }
  const pushGateBlock = (gate: FlowNode): void => {
    macroBlocks.push({
      rfId: gate.id,
      blockKind: 'gate',
      turnId: null,
      gateNodeId: gate.id,
      entryHandle: '__visual_macro_in__',
      exitHandle: '__visual_macro_out__',
      x: gate.position.x,
      y: gate.position.y,
      width: 224,
      height: 112,
      centerY: gate.position.y + 56,
    });
  };

  for (const gate of gatesByAfterTurnIndex.get(-1) ?? []) {
    pushGateBlock(gate);
  }

  for (let idx = 0; idx < turnContainers.length; idx += 1) {
    const layout = turnContainers[idx];
    if (layout === undefined) {
      continue;
    }
    const pos = liveTurnPositions.get(layout.turn.id) ?? {
      x: layout.x,
      y: layout.y,
    };
    macroBlocks.push({
      rfId: `${TURN_BG_PREFIX}${layout.turn.id}`,
      blockKind: 'turn',
      turnId: layout.turn.id,
      gateNodeId: null,
      entryHandle: 'turn-entry',
      exitHandle: 'turn-exit',
      x: pos.x,
      y: pos.y,
      width: layout.width,
      height: layout.height,
      centerY: pos.y + layout.height / 2,
    });
    for (const gate of gatesByAfterTurnIndex.get(idx) ?? []) {
      pushGateBlock(gate);
    }
  }

  const blockIndexByNodeId = new Map<NodeId, number>();
  macroBlocks.forEach((block, blockIdx) => {
    if (block.blockKind === 'inputs' && entryInputsFrame !== null) {
      for (const inputId of entryInputsFrame.nodeIds) {
        blockIndexByNodeId.set(inputId, blockIdx);
      }
      return;
    }
    if (block.blockKind === 'gate' && block.gateNodeId !== null) {
      blockIndexByNodeId.set(block.gateNodeId, blockIdx);
      return;
    }
    if (block.blockKind === 'turn' && block.turnId !== null) {
      for (const node of nodes) {
        if ((effectiveTurnByNodeId.get(node.id) ?? null) === block.turnId) {
          blockIndexByNodeId.set(node.id, blockIdx);
        }
      }
    }
  });

  const spineEdges: Edge[] = [];
  const firstBlock = macroBlocks[0];
  const lastBlock = macroBlocks[macroBlocks.length - 1];

  if (startNode !== undefined && firstBlock !== undefined) {
    spineEdges.push({
      id: `${VISUAL_SPINE_PREFIX}start__${firstBlock.rfId}`,
      source: startNode.id,
      sourceHandle: 'out',
      target: firstBlock.rfId,
      targetHandle: firstBlock.entryHandle,
      type: 'smoothstep',
      selectable: false,
      deletable: false,
      focusable: false,
      zIndex: 4,
      ...edgePaint(skin.edges.spine),
    });
  }

  for (let idx = 0; idx < macroBlocks.length - 1; idx += 1) {
    const curr = macroBlocks[idx];
    const next = macroBlocks[idx + 1];
    if (curr === undefined || next === undefined) {
      continue;
    }
    const currStepOutput =
      curr.blockKind === 'turn' && curr.turnId !== null
        ? stepOutputByTurnId.get(curr.turnId)
        : undefined;
    let payloadLabel: string | undefined;
    if (currStepOutput !== undefined) {
      payloadLabel = currStepOutput.kind;
    } else if (curr.blockKind !== 'inputs') {
      const crossingPayloadKinds: string[] = [];
      for (const edge of edges) {
        if (
          edge.kind !== 'Forward' ||
          edge.interaction === 'Conversation' ||
          edge.interaction === 'NextRound'
        ) {
          continue;
        }
        const srcBlockIdx = blockIndexByNodeId.get(edge.source_node);
        const tgtBlockIdx = blockIndexByNodeId.get(edge.target_node);
        if (srcBlockIdx !== idx || tgtBlockIdx !== idx + 1) {
          continue;
        }
        const sourceNode = nodeById.get(edge.source_node);
        if (sourceNode === undefined || isWorkspaceInputNode(sourceNode)) {
          continue;
        }
        crossingPayloadKinds.push(
          resolveNodeDataPayloadKind(
            sourceNode,
            nodeById,
            loopGroupByControllerId,
            availableAgents,
          ),
        );
      }
      payloadLabel = formatMacroSpinePayloadLabel(crossingPayloadKinds);
    }

    const isRowWrap = next.x < curr.x && next.centerY - curr.centerY >= 140;
    const stepEdge: BuiltInEdge = {
      id: isRowWrap
        ? `${VISUAL_SPINE_PREFIX}wrap__${curr.rfId}__${next.rfId}`
        : `${VISUAL_SPINE_PREFIX}${String(idx)}__${curr.rfId}__${next.rfId}`,
      source: curr.rfId,
      sourceHandle: curr.exitHandle,
      target: next.rfId,
      targetHandle: next.entryHandle,
      type: 'smoothstep',
      pathOptions: { ...(isRowWrap ? skin.corners.spineWrap : skin.corners.spine) },
      selectable: false,
      deletable: false,
      focusable: false,
      zIndex: 4,
      ...(payloadLabel !== undefined
        ? { label: payloadLabel, ...edgeLabelProps(skin.labels.spine) }
        : {}),
      ...edgePaint(skin.edges.spine),
    };
    spineEdges.push(stepEdge);
  }

  if (endNode !== undefined && lastBlock !== undefined) {
    spineEdges.push({
      id: VISUAL_END_EDGE_ID,
      source: lastBlock.rfId,
      sourceHandle: lastBlock.exitHandle,
      target: endNode.id,
      targetHandle: 'visual-end-in',
      type: 'smoothstep',
      selectable: false,
      deletable: false,
      focusable: false,
      zIndex: 4,
      ...edgePaint(skin.edges.spineEnd),
    });
  }

  return spineEdges;
}

export function buildFlowCanvasTopology(
  input: FlowCanvasTopologyInput,
): FlowCanvasTopologyResult {
  const {
    graph,
    turnContainers,
    endTerminationTurnId,
    loopGroups,
    loopGroupByControllerId,
    loopParentMap,
    internalLoopEdgeIds,
    availableAgents,
    liveTurnPositions,
    selectedNodeId,
    selectedNodeIds,
    runningNodeIds,
    selectedEdgeId,
    highlightedAgentId,
    highlightedConsultNameLower,
    openCardPopover = null,
    openStepOutputTurnId = null,
    activeEdgeInteraction,
    activeTurnFilter,
    selectedStepId = null,
    activeRound,
    roundTurnSet,
    hideTalkLines,
    showAllDataWires = false,
    heatMode,
    isReadOnly = false,
    zoomTier = 'near',
    dropTargetTurnId = null,
    hoveredLogicalNodeId = null,
    hoveredAgentId = null,
    liveInstancePositions,
    registry,
    skin = BASE_GRAPH_SKIN,
    onAddStepInsideLoop,
    onSelectTurn,
    onAddAgentToTurn,
    onRenameTurn,
    onStepOutputPopoverOpenChange,
    onCardPopoverOpenChange,
    onFocusDataNode,
    onFocusConsultPartner,
  } = input;

  const { nodes, edges } = graph;
  const nodeById = new Map<NodeId, FlowNode>();
  for (const node of nodes) {
    nodeById.set(node.id, node);
  }

  const effectiveTurnByNodeId = buildEffectiveTurnByNodeId(nodes, loopParentMap);
  const knownTurnIds = new Set<string>(turnContainers.map((c) => c.turn.id));
  const entryInputsFrame = computeEntryInputsFrameBounds(
    nodes,
    effectiveTurnByNodeId,
    knownTurnIds,
  );

  const stepOutputByTurnId = new Map<string, FlowStepOutputSpec>();
  const conversationBadgeByTurnId = new Map<string, string>();
  for (const layout of turnContainers) {
    const memberNodes = layout.memberNodeIds
      .map((id) => nodeById.get(id))
      .filter((n): n is FlowNode => n !== undefined);
    stepOutputByTurnId.set(
      layout.turn.id,
      resolveFlowStepOutputSpec(layout.turn, memberNodes, availableAgents),
    );
    const explicitTurns = layout.turn.conversation_turns ?? null;
    if (explicitTurns !== null && explicitTurns >= 1) {
      conversationBadgeByTurnId.set(
        layout.turn.id,
        say(explicitTurns === 1 ? 'flowCanvas.conversation.one' : 'flowCanvas.conversation.other', { n: num(explicitTurns) }),
      );
    } else {
      const hasLoop = memberNodes.some((n) => 'LoopController' in n.kind);
      const hasIntraStepTalk =
        !hasLoop &&
        edges.some(
          (e) =>
            e.kind === 'Forward' &&
            e.interaction === 'Conversation' &&
            (effectiveTurnByNodeId.get(e.source_node) ?? null) ===
              layout.turn.id &&
            (effectiveTurnByNodeId.get(e.target_node) ?? null) ===
              layout.turn.id,
        );
      if (hasIntraStepTalk) {
        conversationBadgeByTurnId.set(layout.turn.id, 'Conversation');
      }
    }
  }
  const workspaceFanOutTargets = new Map<NodeId, Set<NodeId>>();
  for (const edge of edges) {
    const sourceNode = nodeById.get(edge.source_node);
    if (sourceNode !== undefined && isWorkspaceInputNode(sourceNode)) {
      let targets = workspaceFanOutTargets.get(sourceNode.id);
      if (targets === undefined) {
        targets = new Set<NodeId>();
        workspaceFanOutTargets.set(sourceNode.id, targets);
      }
      targets.add(edge.target_node);
    }
  }

  const externalAutoGateIds = new Set<NodeId>();
  for (const node of nodes) {
    const turnId = effectiveTurnByNodeId.get(node.id) ?? null;
    if (isExternalAutoDecisionGate(node, turnId, loopParentMap.has(node.id))) {
      externalAutoGateIds.add(node.id);
    }
  }

  const consultData = buildNodeConsultData({
    nodes,
    edges,
    turnContainers,
    effectiveTurnByNodeId,
    availableAgents,
    highlightedAgentId,
    highlightedConsultNameLower,
  });

  const wirelessData = buildNodeWirelessData({
    nodes,
    edges,
    turnContainers,
    stepOutputByTurnId,
    effectiveTurnByNodeId,
    loopGroupByControllerId,
    internalLoopEdgeIds,
    workspaceFanOutTargets,
    externalAutoGateIds,
    availableAgents,
  });

  const elevatedLoopId =
    openCardPopover !== null
      ? (loopParentMap.get(openCardPopover.nodeId)?.loopNodeId ?? null)
      : null;

  const hasTurnFilter =
    activeTurnFilter !== undefined && activeTurnFilter !== null;
  const hasRoundFilter = activeRound !== null;
  const hasActiveTurnFocus = hasTurnFilter || hasRoundFilter;
  const matchesFocusTurn = (turnId: string | null | undefined): boolean => {
    if (hasTurnFilter) {
      return turnId === activeTurnFilter;
    }
    if (hasRoundFilter) {
      return turnId !== undefined && turnId !== null && roundTurnSet.has(turnId);
    }
    return true;
  };

  const isNodeSelected = (flowNode: FlowNode): boolean => {
    if ('Start' in flowNode.kind || 'End' in flowNode.kind) {
      return false;
    }
    if (flowNode.id === selectedNodeId) {
      return true;
    }
    return selectedNodeIds?.has(flowNode.id) === true;
  };

  const inputsGroupNodes: PrometheonInputsGroupFlowNode[] =
    entryInputsFrame !== null
      ? [
          {
            id: VISUAL_INPUTS_GROUP_ID,
            type: 'prometheon-inputs-group',
            position: { x: entryInputsFrame.x, y: entryInputsFrame.y },
            zIndex: -1,
            selectable: false,
            draggable: false,
            focusable: false,
            className: hasActiveTurnFocus
              ? 'opacity-25 transition-opacity'
              : 'transition-opacity',
            data: {
              width: entryInputsFrame.width,
              height: entryInputsFrame.height,
              inputCount: entryInputsFrame.nodeIds.length,
              isTurnFaded: hasActiveTurnFocus,
            },
          },
        ]
      : [];

  const turnGroupNodes: PrometheonTurnGroupFlowNode[] = turnContainers.map(
    (layout) => {
      const livePosition = liveTurnPositions.get(layout.turn.id);
      const matchesTurn = matchesFocusTurn(layout.turn.id);
      const mergedConsultNames =
        consultData.consultNamesByTurnId.get(layout.turn.id) ??
        layout.consultAgentNames;
      const isOutputPopoverOpen = openStepOutputTurnId === layout.turn.id;
      return {
        id: `${TURN_BG_PREFIX}${layout.turn.id}`,
        type: 'prometheon-turn-group',
        position: livePosition ?? { x: layout.x, y: layout.y },
        zIndex: isOutputPopoverOpen ? 1000 : -1,
        selectable: false,
        draggable: !isReadOnly,
        dragHandle: '.turn-group-drag-handle',
        focusable: false,
        className: matchesTurn
          ? 'transition-opacity'
          : 'opacity-25 transition-opacity',
        data: {
          layout,
          active:
            activeTurnFilter === layout.turn.id ||
            selectedStepId === layout.turn.id ||
            roundTurnSet.has(layout.turn.id),
          isTurnFaded: !matchesTurn,
          isDropTarget: dropTargetTurnId === layout.turn.id,
          stepOutputSpec: stepOutputByTurnId.get(layout.turn.id),
          conversationBadgeLabel: conversationBadgeByTurnId.get(layout.turn.id),
          isOutputPopoverOpen,
          onOutputPopoverOpenChange: onStepOutputPopoverOpenChange,
          consultAgentNames: mergedConsultNames,
          onSelectTurn,
          onAddAgentToTurn,
          addAgentDisabled: availableAgents.length === 0,
          onRenameTurn,
        },
      };
    },
  );

  const pipelineProjection = projectPipelineLayout(graph);
  const turnTitleById = new Map<string, string>((graph.ui_meta?.turns ?? []).map((t) => [t.id, t.title]));
  const turnContainerById = new Map<string, TurnContainerLayout>(turnContainers.map((c) => [c.turn.id, c]));
  const secondaryCursorByTurnId = new Map<string, number>();

  const loopPackageNodes: PrometheonLoopPackageFlowNode[] = [];
  const topLevelNodes: PrometheonStandardFlowNode[] = [];
  const packagedChildNodes: (
    | PrometheonStandardFlowNode
    | PrometheonVisualLoopRouterFlowNode
  )[] = [];
  const visualRouterLoopIds = new Set<NodeId>();

  const noopAddStep = (_loopNodeId: NodeId): void => undefined;
  const subflowNodeIds = new Set(nodes.filter((n) => 'SubFlow' in n.kind).map((n) => n.id));

  for (const flowNode of nodes) {
    const loopGroup = loopGroupByControllerId.get(flowNode.id);
    if (loopGroup !== undefined) {
      const matchesTurn =
        matchesFocusTurn(flowNode.ui_meta?.turn_id) ||
        loopGroup.memberNodeIds.some((memberId) =>
          matchesFocusTurn(effectiveTurnByNodeId.get(memberId)),
        );
      loopPackageNodes.push({
        id: flowNode.id,
        type: 'prometheon-loop-package',
        position: {
          x: loopGroup.bounds.x,
          y: loopGroup.bounds.y,
        },
        style: {
          width: loopGroup.bounds.width,
          height: loopGroup.bounds.height,
        },
        className: matchesTurn
          ? 'transition-opacity'
          : 'opacity-25 transition-opacity',
        zIndex: elevatedLoopId === flowNode.id ? 999 : 0,
        selected: isNodeSelected(flowNode),
        data: {
          flowNode,
          packagedStepCount: loopGroup.memberNodeIds.length,
          subflowMemberCount: loopGroup.memberNodeIds.filter((id) => subflowNodeIds.has(id)).length,
          isTurnFaded: !matchesTurn,
          onAddStepInsideLoop: onAddStepInsideLoop ?? noopAddStep,
        },
      });
      continue;
    }

    const flowNodeAgentInfo = describeNodeAgent(flowNode, availableAgents);
    const nodeAgentId = flowNodeAgentInfo.agentId ?? '';
    const nodeAgentNameLower = (
      flowNodeAgentInfo.state === 'resolved'
        ? flowNodeAgentInfo.agentName
        : flowNodeAgentInfo.title
    ).toLowerCase();
    const isSameAgentHighlighted =
      (hoveredLogicalNodeId !== null && hoveredLogicalNodeId === flowNode.id) ||
      (hoveredAgentId !== null &&
        hoveredAgentId.length > 0 &&
        nodeAgentId === hoveredAgentId) ||
      (highlightedAgentId !== null &&
        highlightedAgentId.length > 0 &&
        nodeAgentId === highlightedAgentId) ||
      (highlightedConsultNameLower !== undefined &&
        highlightedConsultNameLower !== null &&
        highlightedConsultNameLower.length > 0 &&
        nodeAgentNameLower === highlightedConsultNameLower);
    const isBoundaryAnchor =
      'Start' in flowNode.kind || 'End' in flowNode.kind;
    const activePopoverKind: CardPopoverKind | null =
      openCardPopover !== null && openCardPopover.nodeId === flowNode.id
        ? openCardPopover.kind
        : null;
    const isPopoverOpen = activePopoverKind !== null;
    const nodeConsultPartners = consultData.partnersByNodeId.get(flowNode.id);
    const nodeConsultCandidates = consultData.candidatesByNodeId.get(
      flowNode.id,
    );
    const nodeWirelessInputs = wirelessData.wirelessInputsByNodeId.get(
      flowNode.id,
    );
    const nodeDataInputCandidates =
      wirelessData.dataInputCandidatesByNodeId.get(flowNode.id);
    const nodeDataFeeds = wirelessData.dataFeedsByInputId.get(flowNode.id);
    const nodeDataFeedCandidates =
      wirelessData.dataFeedCandidatesByInputId.get(flowNode.id);

    const projectedInstances = pipelineProjection.instancesByLogicalNodeId.get(flowNode.id) ?? [];
    const instanceEntries: readonly {
      readonly instanceId: string;
      readonly logicalNodeId: NodeId;
      readonly turnId: string | null;
      readonly isPrimary: boolean;
      readonly siblingTurnIds: readonly string[];
      readonly taskOverride: string | null;
      readonly relativePosition: NodePosition;
    }[] = projectedInstances.length >= 2 ? projectedInstances : [{ instanceId: flowNode.id, logicalNodeId: flowNode.id, turnId: effectiveTurnByNodeId.get(flowNode.id) ?? null, isPrimary: true, siblingTurnIds: [], taskOverride: null, relativePosition: { x: 28, y: 54 } }];
    for (const inst of instanceEntries) {
      const instanceTurnId = inst.turnId;
      const matchesTurn = matchesFocusTurn(instanceTurnId);
      const alsoInStepTitles = inst.siblingTurnIds.map((tid) => turnTitleById.get(tid) ?? tid);
      const nodeData: PrometheonStandardNodeData = {
        flowNode: buildInstanceDisplayNode(flowNode, instanceTurnId, inst.isPrimary, inst.taskOverride),
        instanceId: inst.instanceId, logicalNodeId: flowNode.id, instanceTurnId, alsoInStepTitles, zoomTier,
        registry, rosterAgents: availableAgents, heatMode, isSameAgentHighlighted,
        consultPartners: nodeConsultPartners, consultCandidates: nodeConsultCandidates,
        wirelessDataInputs: nodeWirelessInputs, dataInputCandidates: nodeDataInputCandidates,
        dataFeeds: nodeDataFeeds, dataFeedCandidates: nodeDataFeedCandidates,
        showAllDataWires, hideTalkLines, isTurnFaded: !matchesTurn, openPopoverKind: activePopoverKind,
        onCardPopoverOpenChange, onFocusDataNode, onFocusConsultPartner,
      };
      const isSelectedInst = isNodeSelected(flowNode) || selectedNodeIds?.has(inst.instanceId) === true;
      const parentGroup = inst.isPrimary ? loopParentMap.get(flowNode.id) : undefined;
      if (parentGroup !== undefined) {
        packagedChildNodes.push({
          id: inst.instanceId, type: 'prometheon-node', parentId: parentGroup.loopNodeId,
          position: { x: flowNode.position.x - parentGroup.bounds.x, y: flowNode.position.y - parentGroup.bounds.y },
          className: matchesTurn ? 'transition-opacity' : 'opacity-25 transition-opacity',
          zIndex: isPopoverOpen ? 1000 : 10, selectable: !isBoundaryAnchor, selected: isSelectedInst, data: nodeData,
        });
        continue;
      }
      const livePos = liveInstancePositions?.get(inst.instanceId);
      const targetBox = instanceTurnId !== null ? turnContainerById.get(instanceTurnId) : undefined;
      let topPos: NodePosition = { x: flowNode.position.x, y: flowNode.position.y };
      if (livePos !== undefined) topPos = livePos;
      else if (!inst.isPrimary && targetBox !== undefined) {
        const idx = secondaryCursorByTurnId.get(instanceTurnId ?? '') ?? 0;
        secondaryCursorByTurnId.set(instanceTurnId ?? '', idx + 1);
        const hasTaskPos = flowNode.ui_meta?.turn_tasks?.some((t) => t.turn_id === instanceTurnId && t.position != null) === true;
        topPos = hasTaskPos ? { x: targetBox.x + inst.relativePosition.x, y: targetBox.y + inst.relativePosition.y } : { x: (targetBox.memberNodeIds.length > 0 ? targetBox.x + targetBox.width - 28 : targetBox.x + 28) + idx * 244, y: targetBox.y + 54 };
      }
      topLevelNodes.push({ id: inst.instanceId, type: 'prometheon-node', position: topPos, className: matchesTurn ? 'transition-opacity' : 'opacity-25 transition-opacity', zIndex: isPopoverOpen ? 1000 : 5, selectable: !isBoundaryAnchor, selected: isSelectedInst, data: nodeData });
    }
  }

  for (const group of loopGroups) {
    if (group.memberNodeIds.length === 0) {
      continue;
    }
    const hasExplicitLoopRouter = group.memberNodeIds.some(
      (memberId) => nodeById.get(memberId)?.ui_meta?.gate_role === 'LoopRouter',
    );
    if (hasExplicitLoopRouter) {
      continue;
    }
    visualRouterLoopIds.add(group.loopNodeId);
    const matchesLoopTurn =
      matchesFocusTurn(nodeById.get(group.loopNodeId)?.ui_meta?.turn_id) ||
      group.memberNodeIds.some((memberId) =>
        matchesFocusTurn(effectiveTurnByNodeId.get(memberId)),
      );
    packagedChildNodes.push({
      id: `${VISUAL_LOOP_ROUTER_PREFIX}${group.loopNodeId}`,
      type: 'prometheon-visual-loop-router',
      parentId: group.loopNodeId,
      position: {
        x: 16,
        y: Math.max(
          48,
          Math.round(group.bounds.height / 2) - VISUAL_ROUTER_HEIGHT / 2,
        ),
      },
      selectable: false,
      draggable: false,
      focusable: false,
      zIndex: 10,
      className: matchesLoopTurn
        ? 'transition-opacity'
        : 'opacity-25 transition-opacity',
      style: VISUAL_ROUTER_WRAPPER_STYLE,
      data: {
        loopNodeId: group.loopNodeId,
        isTurnFaded: !matchesLoopTurn,
      },
    });
  }

  const hasTurns = turnContainers.length > 0;

  const visibleRawEdges = edges.filter((edge) => {
    if (edge.id === selectedEdgeId) {
      return true;
    }
    // Conversation edges are represented directly by On-Card "Can talk" chips;
    // only render raw port-to-port Conversation wires when Data wires mode or Talk line authoring mode is active.
    if (edge.kind === 'Forward' && edge.interaction === 'Conversation') {
      if (hideTalkLines) {
        return false;
      }
      return showAllDataWires || activeEdgeInteraction === 'Conversation';
    }
    if (showAllDataWires) {
      return true;
    }
    if (edge.kind === 'LoopBack' || internalLoopEdgeIds.has(edge.id)) {
      return true;
    }
    if (edge.kind === 'Forward' && edge.interaction === 'NextRound') {
      return true;
    }

    const sourceNode = nodeById.get(edge.source_node);
    if (
      hasTurns &&
      sourceNode !== undefined &&
      'Start' in sourceNode.kind &&
      edge.kind === 'Forward'
    ) {
      return false;
    }

    return !isDataEdgeWirelessInReadableMode({
      edge,
      hasTurns,
      nodeById,
      effectiveTurnByNodeId,
      internalLoopEdgeIds,
      workspaceFanOutTargets,
      externalAutoGateIds,
    });
  });

  const rfEdges: Edge[] = visibleRawEdges.map((edge) => {
    const isSelected = edge.id === selectedEdgeId;
    const isInternal = internalLoopEdgeIds.has(edge.id);
    const isExecuting =
      runningNodeIds?.has(edge.source_node) === true ||
      runningNodeIds?.has(edge.target_node) === true;
    const base = toReactFlowEdge(edge, {
      isInternalLoopEdge: isInternal,
      selected: isSelected,
      executing: isExecuting,
      skin,
    });

    if (!showAllDataWires) {
      if (
        edge.kind === 'Forward' &&
        edge.source_port === 'continue' &&
        visualRouterLoopIds.has(edge.source_node)
      ) {
        return {
          ...base,
          source: `${VISUAL_LOOP_ROUTER_PREFIX}${edge.source_node}`,
          sourceHandle: 'router-out',
          type: 'smoothstep',
          ...edgePaint(isSelected ? skin.edges.routerOn.selected : skin.edges.routerOn.idle),
        };
      }

      if (
        edge.kind === 'LoopBack' &&
        visualRouterLoopIds.has(edge.target_node)
      ) {
        const targetGroup = loopGroupByControllerId.get(edge.target_node);
        const returnRailY =
          targetGroup !== undefined
            ? targetGroup.bounds.y + targetGroup.bounds.height - 10
            : undefined;
        return {
          ...base,
          target: `${VISUAL_LOOP_ROUTER_PREFIX}${edge.target_node}`,
          targetHandle: 'router-feedback',
          type: 'prometheon-loop-back',
          animated: false,
          data: {
            ...(base.data ?? {}),
            ...(returnRailY !== undefined ? { returnRailY } : {}),
          },
          ...edgePaint(isSelected ? skin.edges.routerBack.selected : skin.edges.routerBack.idle),
        };
      }
    }

    return base;
  });

  // Macro Pipeline Spine vs raw-wire Start/End visual anchors
  if (!showAllDataWires) {
    const spineEdges = buildMacroSpineEdges({
      nodes,
      edges,
      turnContainers,
      stepOutputByTurnId,
      entryInputsFrame,
      effectiveTurnByNodeId,
      loopGroupByControllerId,
      loopParentMap,
      liveTurnPositions,
      availableAgents,
      skin,
    });
    rfEdges.push(...spineEdges);
  } else {
    const startNode = nodes.find((node) => 'Start' in node.kind);
    const endNode = nodes.find((node) => 'End' in node.kind);
    const initialTurnContainer = turnContainers[0];
    const finalTurnContainer =
      (endTerminationTurnId !== null
        ? turnContainers.find(
            (container) => container.turn.id === endTerminationTurnId,
          )
        : undefined) ?? turnContainers[turnContainers.length - 1];

    if (
      startNode !== undefined &&
      initialTurnContainer !== undefined &&
      !edges.some((edge) => edge.source_node === startNode.id)
    ) {
      rfEdges.push({
        id: '__visual_start_to_initial_turn__',
        source: startNode.id,
        sourceHandle: 'out',
        target: `${TURN_BG_PREFIX}${initialTurnContainer.turn.id}`,
        targetHandle: 'turn-entry',
        type: 'smoothstep',
        selectable: false,
        deletable: false,
        focusable: false,
        zIndex: 4,
        ...edgePaint(skin.edges.anchor),
      });
    }

    if (endNode !== undefined && finalTurnContainer !== undefined) {
      rfEdges.push({
        id: VISUAL_END_EDGE_ID,
        source: `${TURN_BG_PREFIX}${finalTurnContainer.turn.id}`,
        sourceHandle: 'turn-exit',
        target: endNode.id,
        targetHandle: 'visual-end-in',
        type: 'smoothstep',
        selectable: false,
        deletable: false,
        focusable: false,
        zIndex: 4,
        ...edgePaint(skin.edges.anchorEnd),
      });
    }
  }

  const resolvedEdges: Edge[] = hasActiveTurnFocus
    ? rfEdges.map((edge) => {
        const resolveEndpointTurnId = (rfNodeId: string): string | null => {
          if (rfNodeId.startsWith(TURN_BG_PREFIX)) {
            return rfNodeId.slice(TURN_BG_PREFIX.length);
          }
          if (rfNodeId === VISUAL_INPUTS_GROUP_ID) {
            return null;
          }
          if (rfNodeId.startsWith(VISUAL_LOOP_ROUTER_PREFIX)) {
            return (
              effectiveTurnByNodeId.get(
                rfNodeId.slice(VISUAL_LOOP_ROUTER_PREFIX.length),
              ) ?? null
            );
          }
          const parsed = parseProjectedInstanceIdentity(rfNodeId);
          return parsed.turnId ?? effectiveTurnByNodeId.get(parsed.logicalNodeId) ?? null;
        };
        const srcMatches = matchesFocusTurn(resolveEndpointTurnId(edge.source));
        const tgtMatches = matchesFocusTurn(resolveEndpointTurnId(edge.target));
        if (srcMatches && tgtMatches) {
          return edge;
        }
        return {
          ...edge,
          className: cn(edge.className, 'opacity-25 transition-opacity'),
          style: {
            ...(edge.style ?? {}),
            opacity: 0.25,
          },
          data: {
            ...(edge.data ?? {}),
            turnFaded: true,
          },
        };
      })
    : rfEdges;

  return {
    rfNodes: [
      ...inputsGroupNodes,
      ...turnGroupNodes,
      ...loopPackageNodes,
      ...topLevelNodes,
      ...packagedChildNodes,
    ],
    rfEdges: resolvedEdges,
    appearancesByAgentId: consultData.appearancesByAgentId,
  };
}

function parseProjectedInstanceIdentity(rfNodeId: string): { readonly logicalNodeId: NodeId; readonly turnId: string | null } {
  const idx = rfNodeId.indexOf('::turn::');
  return idx > 0 ? { logicalNodeId: rfNodeId.slice(0, idx), turnId: rfNodeId.slice(idx + 8) } : { logicalNodeId: rfNodeId, turnId: null };
}

function getActiveTurnIdsForNode(node: FlowNode, validTurnIds: ReadonlySet<string>): string[] {
  const seen = new Set<string>();
  const primary = node.ui_meta?.turn_id?.trim() ?? '';
  if (primary.length > 0 && validTurnIds.has(primary)) seen.add(primary);
  for (const task of node.ui_meta?.turn_tasks ?? []) {
    const tId = task.turn_id.trim();
    if (tId.length > 0 && validTurnIds.has(tId)) seen.add(tId);
  }
  return [...seen];
}

function findContainingLoopGroup(groups: readonly LoopExecutionGroup[], point: NodePosition, excludeId: NodeId): LoopExecutionGroup | null {
  return groups.find((g) => g.loopNodeId !== excludeId && point.x >= g.bounds.x && point.x <= g.bounds.x + g.bounds.width && point.y >= g.bounds.y && point.y <= g.bounds.y + g.bounds.height) ?? null;
}

function buildInstanceDisplayNode(flowNode: FlowNode, turnId: string | null, isPrimary: boolean, taskOverride: string | null): FlowNode {
  if (isPrimary) return flowNode;
  const ui_meta = { ...(flowNode.ui_meta ?? {}), turn_id: turnId };
  if (taskOverride !== null && 'Agent' in flowNode.kind) {
    return { ...flowNode, kind: { Agent: { ...flowNode.kind.Agent, overrides: { ...(flowNode.kind.Agent.overrides ?? {}), main_prompt: taskOverride } } }, ui_meta };
  }
  return { ...flowNode, ui_meta };
}

function FlowCanvasInner(props: FlowCanvasProps): ReactElement {
  const { t } = useI18n();
  const {
    registry,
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
  const isLiveMode = mode === 'live';

  const { resolvedTheme } = useTheme();
  const [isViewMenuOpen, setIsViewMenuOpen] = useState<boolean>(false);
  // The same problems the editor's header counts: the flow's diagnostics, step rules included.
  const graphValidationErrorCount = useFlowGraphStore(
    (state) => state.validationDiagnostics.filter((d) => d.severity === 'error').length,
  );

  const flowId = useFlowGraphStore((state) => state.flowId);
  const flowName = useFlowGraphStore((state) => state.name);
  const flowDescription = useFlowGraphStore((state) => state.description);
  const flowUiMeta = useFlowGraphStore((state) => state.flowUiMeta);
  const nodes = useFlowGraphStore((state) => state.nodes);
  const edges = useFlowGraphStore((state) => state.edges);
  const selectedNodeId = useFlowGraphStore((state) => state.selectedNodeId);
  const canUndo = useFlowGraphStore((state) => state.undoStack.length > 0);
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
  const removeEdge = useFlowGraphStore((state) => state.removeEdge);
  const selectNode = useFlowGraphStore((state) => state.selectNode);
  const storeAgents = useAgentRosterStore((state) => state.agents);

  // Serialized running-node-IDs key prevents 30 Hz token/log updates from re-rendering FlowCanvas.
  const runningNodeIdsKey = useRunTelemetryStore((state) => {
    const runningIds: string[] = [];
    for (const [nodeId, runtime] of Object.entries(state.nodesById)) {
      if (runtime.status === 'Running') {
        runningIds.push(nodeId);
      }
    }
    if (runningIds.length === 0) {
      return '';
    }
    runningIds.sort();
    return runningIds.join('\0');
  });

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
  const [quickAddQuery, setQuickAddQuery] = useState<string>('');
  const [quickAddIndex, setQuickAddIndex] = useState<number>(0);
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

  const hasOverlap = useMemo<boolean>(
    () => turnRoundFlowEngine.hasNodeCardOverlap(currentGraph),
    [currentGraph],
  );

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
  const topology = useMemo<FlowCanvasTopologyResult>(
    () =>
      buildFlowCanvasTopology({
        graph: currentGraph,
        turnContainers,
        endTerminationTurnId,
        loopGroups,
        loopGroupByControllerId,
        loopParentMap,
        internalLoopEdgeIds,
        availableAgents,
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
        registry,
        skin: graphSkin,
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
      currentGraph,
      turnContainers,
      endTerminationTurnId,
      loopGroups,
      loopGroupByControllerId,
      loopParentMap,
      internalLoopEdgeIds,
      availableAgents,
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
      registry,
      graphSkin,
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
  // sizes are fed back here. Without them the nodes never carry `measured` and the
  // MiniMap (which reads dimensions from the node objects it is given) draws nothing.
  const [measuredNodeSizes, setMeasuredNodeSizes] = useState<
    ReadonlyMap<string, { readonly width: number; readonly height: number }>
  >(() => new Map());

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

      const hasDimensionChange = changes.some(
        (change) =>
          change.type === 'dimensions' && change.dimensions !== undefined,
      );
      if (hasDimensionChange) {
        setMeasuredNodeSizes((prev) => {
          let next: Map<
            string,
            { readonly width: number; readonly height: number }
          > | null = null;
          for (const change of changes) {
            if (change.type !== 'dimensions' || change.dimensions === undefined) {
              continue;
            }
            const { width, height } = change.dimensions;
            const known = (next ?? prev).get(change.id);
            if (
              known !== undefined &&
              known.width === width &&
              known.height === height
            ) {
              continue;
            }
            if (next === null) {
              next = new Map(prev);
            }
            next.set(change.id, { width, height });
          }
          return next ?? prev;
        });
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
    if (node.type !== 'prometheon-node') return;
    setHoveredNodeTarget({ flowId, logicalNodeId: node.data.logicalNodeId ?? node.data.flowNode.id, agentId: getFlowNodeAgentId(node.data.flowNode) });
  }, [flowId]);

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

  const handleNodeDrag = useCallback<OnNodeDrag<PrometheonFlowNode>>((_event, draggedNode): void => {
    if (isLiveMode) return;
    if (draggedNode.type !== 'prometheon-node') return;
    const absPos = resolveRfNodeAbsPosition(draggedNode);
    updateDropTargetForPoint({ x: absPos.x + 106, y: absPos.y + 42 });
  }, [isLiveMode, resolveRfNodeAbsPosition, updateDropTargetForPoint]);

  const handleNodeDragStop = useCallback<OnNodeDrag<PrometheonFlowNode>>((_event, draggedNode): void => {
    setDropTargetTurnState(null);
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

      setQuickAddQuery('');
      setQuickAddIndex(0);
      setQuickAddState({ left, top, flowPosition });
    },
    [isLiveMode, rfInstance, setQuickAddState],
  );

  // Focus-guarded power-user keyboard shortcuts
  useEffect(() => {
    function handleWindowKeyDown(event: globalThis.KeyboardEvent): void {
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
    }

    window.addEventListener('keydown', handleWindowKeyDown);
    return (): void => {
      window.removeEventListener('keydown', handleWindowKeyDown);
    };
  }, [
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
  ]);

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

  const quickAddItems = useMemo<readonly QuickAddItem[]>(() => {
    const agentItems: QuickAddItem[] = availableAgents.map((agent) => {
      const runtimeSubtitle =
        agent.runtime.runtime_kind === 'cli_harness'
          ? `${agent.runtime.provider} · ${agent.runtime.model}`
          : agent.runtime.source_path;
      return {
        kind: 'agent',
        id: `quick-agent-${agent.id}`,
        agent,
        label: agent.name,
        subtitle: `${agent.role} · ${runtimeSubtitle}`,
        testId: `quick-add-agent-${agent.id}`,
      };
    });
    const combined = [...QUICK_ADD_NODE_OPTIONS.map((o) => ({ ...o, label: t(o.label), subtitle: t(o.subtitle) })), ...agentItems];
    const query = quickAddQuery.trim().toLowerCase();
    if (query.length === 0) {
      return combined;
    }
    return combined.filter(
      (item) =>
        item.label.toLowerCase().includes(query) ||
        item.subtitle.toLowerCase().includes(query),
    );
  }, [availableAgents, quickAddQuery, t]);

  const clampedQuickAddIndex =
    quickAddItems.length === 0
      ? 0
      : Math.min(Math.max(0, quickAddIndex), quickAddItems.length - 1);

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

  const hudPositionClass =
    graphSkin.toolbar.position === 'bottom' ? 'bottom-3' : 'top-3';
  const hudAlignClass =
    graphSkin.toolbar.align === 'start'
      ? 'justify-start'
      : graphSkin.toolbar.align === 'end'
        ? 'justify-end'
        : 'justify-center';
  const useCustomHudLayout = !graphSkin.isBuiltin;

  const quickAddChrome = (
    <div className="pointer-events-auto flex items-center gap-1.5">
          {!isLiveMode ? (
            <button
              type="button"
              {...part('button', { variant: 'secondary', size: 'sm' })}
              data-testid="flow-canvas-quick-add-trigger"
              title={t('flowCanvas.quickAddTitle')}
              onClick={(): void => {
                if (quickAddState !== null) {
                  setQuickAddState(null);
                  return;
                }
                openQuickAddAt(16, 52, true);
              }}
              className="inline-flex h-8 cursor-pointer items-center gap-1.5 rounded-xl border border-border bg-popover/90 px-2.5 text-xs font-medium text-popover-foreground shadow-pop backdrop-blur-md transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
            >
              <Icon name="plus" className="h-3.5 w-3.5 text-primary" aria-hidden="true" />
              <span className="@max-4xl/canvas:sr-only">{t('flowCanvas.quickAdd')}</span>
              <Kbd>/</Kbd>
            </button>
          ) : null}

          {activeFlowCheckLabel !== null ? (
            <div
              data-testid="flow-canvas-check-chip"
              className="inline-flex h-8 items-center gap-1.5 rounded-xl bg-status-success/14 pr-1 pl-2.5 text-2xs font-medium text-status-success backdrop-blur-md"
            >
              <span>{activeFlowCheckLabel}</span>
              <button
                type="button"
                {...part('button', { variant: 'ghost', size: 'icon-sm' })}
                aria-label={t('flowCanvas.clearFocus')}
                onClick={(): void => {
                  setFlowCheckNotice(null);
                  setFocusedConsultTarget(null);
                  onChangeTurnFilter?.(null);
                  setInternalFocusedTurn({ flowId, turnId: null });
                }}
                className="inline-flex h-5 w-5 cursor-pointer items-center justify-center rounded-md text-status-success hover:bg-status-success/20"
              >
                <Icon name="x" className="h-3 w-3" aria-hidden="true" />
              </button>
            </div>
          ) : null}
        </div>
  );

  const hudChrome = (
        <div
          {...part('hud')}
          data-testid="flow-canvas-hud"
          data-hud-position={graphSkin.toolbar.position}
          data-hud-align={graphSkin.toolbar.align}
          className="pointer-events-auto flex flex-wrap items-center gap-0.5 rounded-xl border border-border bg-popover/90 p-1 text-popover-foreground shadow-pop backdrop-blur-md"
        >
          <span
            className="inline-flex h-6 items-center gap-1.5 px-1.5 text-2xs"
            title={
              graphValidationErrorCount === 0
                ? t('flowCanvas.validTitle')
                : t('flowCanvas.errorsTitle')
            }
          >
            <span
              aria-hidden="true"
              className={
                graphValidationErrorCount > 0
                  ? 'size-1.5 rounded-full bg-status-error'
                  : 'size-1.5 rounded-full bg-status-success'
              }
            />
            <span
              data-testid="toolbar-validation-status"
              className={
                graphValidationErrorCount > 0
                  ? 'font-medium text-status-error'
                  : 'font-medium text-foreground'
              }
            >
              {graphValidationErrorCount === 0
                ? t('flowGraph.toolbar.valid')
                : t(graphValidationErrorCount === 1 ? 'flowCanvas.errors.one' : 'flowCanvas.errors.other', { n: num(graphValidationErrorCount) })}
            </span>
            <span
              data-testid="toolbar-graph-counts"
              className="tabular-nums text-muted-foreground @max-4xl/canvas:hidden"
            >
              {`${t(nodes.length === 1 ? 'flowCanvas.nodes.one' : 'flowCanvas.nodes.other', { n: num(nodes.length) })} · ${t(edges.length === 1 ? 'flowGraph.toolbar.edges.one' : 'flowGraph.toolbar.edges.other', { count: num(edges.length) })}`}
            </span>
          </span>

          <span className="mx-0.5 h-4 w-px bg-border" aria-hidden="true" />

          {!isLiveMode && hasOverlap ? (
            <button
              type="button"
              {...part('button', { variant: 'ghost', size: 'xs' })}
              data-testid="flow-canvas-fix-overlap"
              onClick={handleTidyLayout}
              className="inline-flex h-6 cursor-pointer items-center gap-1 rounded-md bg-status-warning/14 px-2 text-2xs font-medium text-status-warning transition-colors hover:bg-status-warning/24"
            >
              <Icon name="alert-triangle" className="h-3 w-3" aria-hidden="true" />
              <span>{t('flowCanvas.overlapTidy')}</span>
            </button>
          ) : null}

          {!isLiveMode ? (
            <>
              <button
                type="button"
                {...part('button', { variant: 'ghost', size: 'icon-sm' })}
                data-testid="flow-canvas-undo"
                disabled={!canUndo}
                aria-label={t('flowGraph.toolbar.undo')}
                title={t('flowCanvas.undoTitle')}
                onClick={(): void => {
                  undoGraphMutation();
                }}
                className={HUD_ICON_BUTTON_CLASS}
              >
                <Icon name="undo-2" className="h-3.5 w-3.5" aria-hidden="true" />
              </button>

              <button
                type="button"
                {...part('button', { variant: 'ghost', size: 'xs' })}
                data-testid="flow-canvas-auto-layout"
                title={t('flowCanvas.tidyTitle')}
                onClick={handleTidyLayout}
                className={HUD_BUTTON_CLASS}
              >
                <Icon name="sparkles" className="h-3 w-3" aria-hidden="true" />
                <span className="@max-4xl/canvas:sr-only">{t('flowCanvas.tidy')}</span>
              </button>
            </>
          ) : null}

          <button
            type="button"
            {...part('button', { variant: 'ghost', size: 'xs' })}
            data-testid="flow-canvas-fit-view"
            title={t('flowGraph.toolbar.fitTitle')}
            onClick={handleFitView}
            className={HUD_BUTTON_CLASS}
          >
            <Icon name="maximize-2" className="h-3 w-3" aria-hidden="true" />
            <span className="@max-4xl/canvas:sr-only">{t('flowGraph.toolbar.fit')}</span>
          </button>

          <button
            type="button"
            {...part('button', { variant: 'ghost', size: 'xs' })}
            data-testid="flow-canvas-zoom-reset"
            title={t('flowCanvas.resetZoom')}
            onClick={handleZoomReset}
            className="inline-flex h-6 min-w-11 cursor-pointer items-center justify-center rounded-md px-1.5 text-2xs font-medium tabular-nums text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground"
          >
            {`${String(zoomPercent)}%`}
          </button>

          {!isLiveMode && onChangeEdgeMode !== undefined ? (
            <>
              <span className="mx-0.5 h-4 w-px bg-border" aria-hidden="true" />
              <div
                role="group"
                {...part('toggle-group', { size: 'xs' })}
                aria-label={t('flowGraph.toolbar.edgeMode')}
                title={t('flowCanvas.drawAs')}
                className="inline-flex items-center gap-0.5 rounded-md bg-muted p-0.5"
              >
                <button
                  type="button"
                  {...part('toggle-item', { size: 'xs', state: { pressed: edgeMode === 'Forward' && (edgeInteraction ?? 'OutputHandoff') === 'OutputHandoff' } })}
                  aria-pressed={
                    edgeMode === 'Forward' &&
                    (edgeInteraction ?? 'OutputHandoff') === 'OutputHandoff'
                  }
                  data-testid="edge-mode-forward"
                  title={t('flowCanvas.drawOutput')}
                  onClick={(): void => {
                    onChangeEdgeMode('Forward');
                    onChangeEdgeInteraction?.('OutputHandoff');
                  }}
                  className={
                    edgeMode === 'Forward' &&
                    (edgeInteraction ?? 'OutputHandoff') === 'OutputHandoff'
                      ? HUD_SEGMENT_ACTIVE_CLASS
                      : HUD_SEGMENT_CLASS
                  }
                >
                  <Icon name="arrow-right" className="h-3 w-3" aria-hidden="true" />
                  <span className="@max-4xl/canvas:sr-only">{t('flowCanvas.output')}</span>
                </button>
                <button
                  type="button"
                  {...part('toggle-item', { size: 'xs', state: { pressed: edgeMode === 'Forward' && edgeInteraction === 'Conversation' } })}
                  aria-pressed={
                    edgeMode === 'Forward' && edgeInteraction === 'Conversation'
                  }
                  data-testid="edge-mode-conversation"
                  title={t('flowCanvas.drawTalk')}
                  onClick={(): void => {
                    onChangeEdgeMode('Forward');
                    onChangeEdgeInteraction?.('Conversation');
                  }}
                  className={
                    edgeMode === 'Forward' && edgeInteraction === 'Conversation'
                      ? HUD_SEGMENT_ACTIVE_CLASS
                      : HUD_SEGMENT_CLASS
                  }
                >
                  <Icon name="message-square"
                    className={
                      edgeMode === 'Forward' &&
                      edgeInteraction === 'Conversation'
                        ? 'h-3 w-3 text-status-accent'
                        : 'h-3 w-3'
                    }
                    aria-hidden="true"
                  />
                  <span className="@max-4xl/canvas:sr-only">{t('glossary.talk-line.label')}</span>
                </button>
                <button
                  type="button"
                  {...part('toggle-item', { size: 'xs', state: { pressed: edgeMode === 'LoopBack' } })}
                  aria-pressed={edgeMode === 'LoopBack'}
                  data-testid="edge-mode-loopback"
                  title={t('flowCanvas.drawLoop')}
                  onClick={(): void => {
                    onChangeEdgeMode('LoopBack');
                  }}
                  className={
                    edgeMode === 'LoopBack'
                      ? HUD_SEGMENT_ACTIVE_CLASS
                      : HUD_SEGMENT_CLASS
                  }
                >
                  <Icon name="repeat"
                    className={
                      edgeMode === 'LoopBack'
                        ? 'h-3 w-3 text-status-warning'
                        : 'h-3 w-3'
                    }
                    aria-hidden="true"
                  />
                  <span className="@max-4xl/canvas:sr-only">{t('flowCanvas.loopBack')}</span>
                </button>
              </div>
            </>
          ) : null}

          <span className="mx-0.5 h-4 w-px bg-border" aria-hidden="true" />

          <Popover open={isViewMenuOpen} onOpenChange={setIsViewMenuOpen}>
            <button
              type="button"
              {...part('button', { variant: 'ghost', size: 'xs', state: { open: isViewMenuOpen } })}
              data-testid="flow-canvas-view-menu"
              aria-haspopup="menu"
              aria-expanded={isViewMenuOpen}
              title={t('flowCanvas.viewTitle')}
              onClick={(): void => {
                setIsViewMenuOpen((prev) => !prev);
              }}
              className={cn(
                HUD_BUTTON_CLASS,
                isViewMenuOpen || heatMode !== 'none' || hideTalkLines
                  ? 'bg-accent text-accent-foreground'
                  : null,
              )}
            >
              <Icon name="eye" className="h-3 w-3" aria-hidden="true" />
              <span className="@max-4xl/canvas:sr-only">{t('flowCanvas.view')}</span>
              <Icon name="chevron-down" className="h-3 w-3" aria-hidden="true" />
            </button>
            <PopoverContent
              align="end"
              testId="flow-canvas-view-popover"
              className="w-56 space-y-1 p-1.5"
            >
              <label
                htmlFor="flow-canvas-heat-select"
                className="flex items-center justify-between gap-2 rounded-md px-2 py-1.5 text-xs text-popover-foreground"
              >
                <span className="inline-flex items-center gap-2">
                  <Icon name="flame"
                    className="h-3.5 w-3.5 text-muted-foreground"
                    aria-hidden="true"
                  />
                  <span>{t('flowCanvas.heat')}</span>
                </span>
                <select
                  id="flow-canvas-heat-select"
                  {...part('field', { size: 'sm' })}
                  aria-label={t('flowCanvas.heatLabel')}
                  data-testid="flow-canvas-heat-select"
                  value={heatMode}
                  onChange={(event): void => {
                    const raw = event.currentTarget.value;
                    if (isFlowCanvasHeatMode(raw)) {
                      setHeatMode(raw);
                    }
                  }}
                  className="h-7 cursor-pointer rounded-md border border-input bg-field px-1.5 text-xs text-foreground transition-colors hover:border-border-strong focus:border-ring focus:ring-2 focus:ring-ring/25 focus:outline-none"
                >
                  <option value="none" className="bg-popover text-popover-foreground">
                    {t('flowCanvas.heatOff')}
                  </option>
                  <option
                    value="tokens"
                    className="bg-popover text-popover-foreground"
                  >
                    {t('flowCanvas.heatTokens')}
                  </option>
                  <option
                    value="iterations"
                    className="bg-popover text-popover-foreground"
                  >
                    {t('flowCanvas.heatRounds')}
                  </option>
                </select>
              </label>

              {onToggleHideTalkLines !== undefined ? (
                <button
                  type="button"
                  {...part('menu-item', { tone: 'neutral', state: { checked: hideTalkLines } })}
                  data-testid="toggle-talk-lines"
                  aria-pressed={hideTalkLines}
                  onClick={onToggleHideTalkLines}
                  className="flex w-full cursor-pointer items-center gap-2 rounded-md px-2 py-1.5 text-left text-xs text-popover-foreground transition-colors hover:bg-accent hover:text-accent-foreground"
                >
                  {hideTalkLines ? (
                    <Icon name="eye"
                      className="h-3.5 w-3.5 text-status-accent"
                      aria-hidden="true"
                    />
                  ) : (
                    <Icon name="eye-off"
                      className="h-3.5 w-3.5 text-muted-foreground"
                      aria-hidden="true"
                    />
                  )}
                  <span>
                    {t(hideTalkLines ? 'flowGraph.toolbar.talkLinesShow' : 'flowGraph.toolbar.talkLinesHide')}
                  </span>
                </button>
              ) : null}
            </PopoverContent>
          </Popover>

          {onChangeViewMode !== undefined ? (
            <div
              role="group"
              {...part('toggle-group', { size: 'xs' })}
              aria-label={t('flowCanvas.viewMode')}
              className="ml-0.5 inline-flex items-center gap-0.5 rounded-md bg-muted p-0.5"
            >
              <button
                type="button"
                {...part('toggle-item', { size: 'xs', state: { pressed: viewMode === 'graph' } })}
                data-testid="flow-view-mode-graph"
                aria-pressed={viewMode === 'graph'}
                onClick={(): void => {
                  onChangeViewMode('graph');
                }}
                className={
                  viewMode === 'graph'
                    ? HUD_SEGMENT_ACTIVE_CLASS
                    : HUD_SEGMENT_CLASS
                }
              >
                <Icon name="layout-grid" className="h-3 w-3" aria-hidden="true" />
                <span className="@max-4xl/canvas:sr-only">{t('flowCanvas.graph')}</span>
              </button>
              <button
                type="button"
                {...part('toggle-item', { size: 'xs', state: { pressed: viewMode === 'list' } })}
                data-testid="flow-view-mode-list"
                aria-pressed={viewMode === 'list'}
                onClick={(): void => {
                  onChangeViewMode('list');
                }}
                className={
                  viewMode === 'list'
                    ? HUD_SEGMENT_ACTIVE_CLASS
                    : HUD_SEGMENT_CLASS
                }
              >
                <Icon name="list" className="h-3 w-3" aria-hidden="true" />
                <span className="@max-4xl/canvas:sr-only">{t('flowCanvas.list')}</span>
              </button>
            </div>
          ) : null}
        </div>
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
      {useCustomHudLayout ? (
        <>
          {graphSkin.toolbar.position === 'top' && graphSkin.toolbar.align === 'start' ? (
            <div className="pointer-events-none absolute inset-x-3 top-3 z-20 flex flex-wrap items-start justify-start gap-2">
              {quickAddChrome}
              {hudChrome}
            </div>
          ) : (
            <>
              <div className="pointer-events-none absolute top-3 left-3 z-20 flex flex-wrap items-start gap-2">
                {quickAddChrome}
              </div>
              <div
                className={cn(
                  'pointer-events-none absolute inset-x-3 z-20 flex flex-wrap items-start gap-2',
                  hudPositionClass,
                  hudAlignClass,
                  graphSkin.toolbar.position === 'bottom' && graphSkin.toolbar.align === 'start'
                    ? 'pl-11'
                    : null,
                  graphSkin.toolbar.position === 'bottom' && graphSkin.toolbar.align === 'end'
                    ? 'pr-56'
                    : null,
                )}
              >
                {hudChrome}
              </div>
            </>
          )}
        </>
      ) : (
        <div className="pointer-events-none absolute inset-x-3 top-3 z-20 flex flex-wrap items-start justify-between gap-2">
          {quickAddChrome}
          {hudChrome}
        </div>
      )}

      {/* Empty Graph Onboarding Prompt */}
      {!isLiveMode && !hasWorkingNodes ? (
        <div className="pointer-events-none absolute inset-0 z-10 flex items-center justify-center p-6">
          <div
            {...part('popover', { state: 'open' })}
            data-testid="flow-canvas-empty-onboarding"
            className="pointer-events-auto flex max-w-sm flex-col items-center gap-3 rounded-xl border border-border bg-popover/95 p-5 text-center text-popover-foreground shadow-pop backdrop-blur-md"
          >
            <div className="space-y-1">
              <p className="text-sm font-semibold text-popover-foreground">
                {t('flowCanvas.emptyTitle')}
              </p>
              <p className="text-xs leading-relaxed text-muted-foreground">
                {t('flowCanvas.emptyBefore')} <Kbd>/</Kbd> {t('flowCanvas.emptyAfter')}
              </p>
            </div>
            <div className="flex items-center gap-2">
              <Button
                variant="primary"
                size="sm"
                testId="empty-onboarding-add-agent"
                onClick={(): void => {
                  handleEmptyOnboardingAdd('agent');
                }}
              >
                <Icon name="bot" className="h-3.5 w-3.5" aria-hidden="true" />
                <span>{t('flowCanvas.addAgent')}</span>
              </Button>
              <Button
                variant="secondary"
                size="sm"
                testId="empty-onboarding-add-input"
                onClick={(): void => {
                  handleEmptyOnboardingAdd('input');
                }}
              >
                <Icon name="file-input" className="h-3.5 w-3.5" aria-hidden="true" />
                <span>{t('flowCanvas.addInput')}</span>
              </Button>
            </div>
          </div>
        </div>
      ) : null}

      {/* Double-Click / Quick-Add Floating Command Popover */}
      {quickAddState !== null ? (
        <div
          {...part('command')}
          data-testid="flow-canvas-quick-add-popover"
          style={{
            left: `${String(quickAddState.left)}px`,
            top: `${String(quickAddState.top)}px`,
          }}
          className="absolute z-40 w-72 overflow-hidden rounded-xl border border-border bg-popover/95 text-popover-foreground shadow-pop backdrop-blur-md"
        >
          <div className="flex items-center gap-2 border-b border-border px-2.5 py-2">
            <Icon name="search"
              className="h-3.5 w-3.5 shrink-0 text-muted-foreground"
              aria-hidden="true"
            />
            <input
              type="text"
              {...part('command-input')}
              autoFocus
              aria-label={t('flowCanvas.quickAddSearch')}
              data-testid="flow-quick-add-search"
              value={quickAddQuery}
              onChange={(event): void => {
                setQuickAddQuery(event.currentTarget.value);
                setQuickAddIndex(0);
              }}
              onKeyDown={(event): void => {
                if (event.key === 'Escape') {
                  event.preventDefault();
                  event.stopPropagation();
                  setQuickAddState(null);
                } else if (event.key === 'ArrowDown') {
                  event.preventDefault();
                  if (quickAddItems.length > 0) {
                    setQuickAddIndex(
                      (clampedQuickAddIndex + 1) % quickAddItems.length,
                    );
                  }
                } else if (event.key === 'ArrowUp') {
                  event.preventDefault();
                  if (quickAddItems.length > 0) {
                    setQuickAddIndex(
                      (clampedQuickAddIndex - 1 + quickAddItems.length) %
                        quickAddItems.length,
                    );
                  }
                } else if (event.key === 'Enter') {
                  event.preventDefault();
                  const chosen = quickAddItems[clampedQuickAddIndex];
                  if (chosen !== undefined) {
                    insertQuickAddItem(chosen);
                  }
                }
              }}
              placeholder={t('flowCanvas.quickAddPlaceholder')}
              className="min-w-0 flex-1 bg-transparent text-xs text-popover-foreground placeholder:text-muted-foreground focus:outline-none"
            />
            <button
              type="button"
              {...part('button', { variant: 'ghost', size: 'icon-sm' })}
              aria-label={t('flowCanvas.quickAddClose')}
              data-testid="flow-quick-add-close"
              onClick={(): void => {
                setQuickAddState(null);
              }}
              className="inline-flex h-5 w-5 cursor-pointer items-center justify-center rounded-sm text-muted-foreground hover:bg-accent hover:text-accent-foreground"
            >
              <Icon name="x" className="h-3 w-3" aria-hidden="true" />
            </button>
          </div>
          <div
            role="listbox"
            aria-label={t('flowCanvas.quickAddItems')}
            className="prometheon-sidebar-scroll max-h-64 space-y-0.5 overflow-y-auto p-1.5"
          >
            {quickAddItems.length === 0 ? (
              <div className="px-2 py-4 text-center text-xs text-muted-foreground">
                {t('flowCanvas.noMatches')}
              </div>
            ) : (
              quickAddItems.map((item, idx) => {
                const isActive = idx === clampedQuickAddIndex;
                return (
                  <button
                    key={item.id}
                    type="button"
                    role="option"
                    {...part('row', { state: { selected: isActive } })}
                    aria-selected={isActive}
                    data-testid={item.testId}
                    onMouseEnter={(): void => {
                      setQuickAddIndex(idx);
                    }}
                    onClick={(): void => {
                      insertQuickAddItem(item);
                    }}
                    className={cn(
                      'flex w-full cursor-pointer items-center gap-2 rounded-lg px-2.5 py-1.5 text-left transition-colors',
                      isActive
                        ? 'bg-accent text-accent-foreground'
                        : 'text-popover-foreground hover:bg-accent/70',
                    )}
                  >
                    {item.kind === 'node' ? (
                      item.nodeKind === 'Input' ? (
                        <Icon name="file-input"
                          className="h-3.5 w-3.5 shrink-0 text-status-running"
                          aria-hidden="true"
                        />
                      ) : item.nodeKind === 'Agent' ? (
                        <Icon name="bot"
                          className="h-3.5 w-3.5 shrink-0 text-primary"
                          aria-hidden="true"
                        />
                      ) : item.nodeKind === 'LoopController' ? (
                        <Icon name="repeat"
                          className="h-3.5 w-3.5 shrink-0 text-status-warning"
                          aria-hidden="true"
                        />
                      ) : (
                        <Icon name="diamond"
                          className="h-3.5 w-3.5 shrink-0 text-muted-foreground"
                          aria-hidden="true"
                        />
                      )
                    ) : (
                      <span
                        aria-hidden="true"
                        className="h-2 w-2 shrink-0 rounded-full bg-status-running"
                      />
                    )}
                    <div className="min-w-0 flex-1">
                      <div className="truncate text-xs font-medium text-popover-foreground">
                        {item.label}
                      </div>
                      <div className="truncate text-3xs text-muted-foreground">
                        {item.subtitle}
                      </div>
                    </div>
                  </button>
                );
              })
            )}
          </div>
        </div>
      ) : null}

      {/* Floating Edge Quick-Action Bar */}
      {!isLiveMode && selectedEdge !== null ? (
        <div
          {...part('hud')}
          data-testid="flow-edge-quick-bar"
          className="absolute bottom-4 left-1/2 z-20 flex -translate-x-1/2 flex-wrap items-center gap-1 rounded-xl border border-border bg-popover/90 p-1 pl-3 text-popover-foreground shadow-pop backdrop-blur-md"
        >
          <span className="mr-1 text-xs font-medium text-popover-foreground">
            {`${nodeLabelById.get(selectedEdge.source_node) ?? selectedEdge.source_node} → ${nodeLabelById.get(selectedEdge.target_node) ?? selectedEdge.target_node}`}
          </span>

          <button
            type="button"
            {...part('toggle-item', { size: 'xs', state: { pressed: selectedEdge.kind === 'Forward' && (selectedEdge.interaction === undefined || selectedEdge.interaction === null || selectedEdge.interaction === 'OutputHandoff') } })}
            data-testid="edge-quick-mode-handoff"
            onClick={(): void => {
              useFlowGraphStore
                .getState()
                .updateEdgeModeAndInteraction(
                  selectedEdge.id,
                  'Forward',
                  'OutputHandoff',
                );
            }}
            className={
              selectedEdge.kind === 'Forward' &&
              (selectedEdge.interaction === undefined ||
                selectedEdge.interaction === null ||
                selectedEdge.interaction === 'OutputHandoff')
                ? 'inline-flex h-7 cursor-pointer items-center gap-1 rounded-md bg-primary/15 px-2 text-2xs font-semibold text-primary'
                : 'inline-flex h-7 cursor-pointer items-center gap-1 rounded-md px-2 text-2xs font-medium text-muted-foreground hover:bg-accent hover:text-accent-foreground'
            }
          >
            <Icon name="arrow-right" className="h-3 w-3" aria-hidden="true" />
            <span>{t('flowCanvas.output')}</span>
          </button>

          <button
            type="button"
            {...part('toggle-item', { size: 'xs', state: { pressed: selectedEdge.kind === 'Forward' && selectedEdge.interaction === 'Conversation' } })}
            data-testid="edge-quick-mode-talk"
            onClick={(): void => {
              useFlowGraphStore
                .getState()
                .updateEdgeModeAndInteraction(
                  selectedEdge.id,
                  'Forward',
                  'Conversation',
                );
            }}
            className={
              selectedEdge.kind === 'Forward' &&
              selectedEdge.interaction === 'Conversation'
                ? 'inline-flex h-7 cursor-pointer items-center gap-1 rounded-md bg-status-accent/15 px-2 text-2xs font-semibold text-status-accent'
                : 'inline-flex h-7 cursor-pointer items-center gap-1 rounded-md px-2 text-2xs font-medium text-muted-foreground hover:bg-accent hover:text-accent-foreground'
            }
          >
            <Icon name="message-square" className="h-3 w-3" aria-hidden="true" />
            <span>{t('glossary.talk-line.label')}</span>
          </button>

          <button
            type="button"
            {...part('toggle-item', { size: 'xs', state: { pressed: selectedEdge.kind === 'Forward' && selectedEdge.interaction === 'NextRound' } })}
            data-testid="edge-quick-mode-next-round"
            onClick={(): void => {
              useFlowGraphStore
                .getState()
                .updateEdgeModeAndInteraction(
                  selectedEdge.id,
                  'Forward',
                  'NextRound',
                );
            }}
            className={
              selectedEdge.kind === 'Forward' &&
              selectedEdge.interaction === 'NextRound'
                ? 'inline-flex h-7 cursor-pointer items-center gap-1 rounded-md bg-secondary px-2 text-2xs font-semibold text-secondary-foreground'
                : 'inline-flex h-7 cursor-pointer items-center gap-1 rounded-md px-2 text-2xs font-medium text-muted-foreground hover:bg-accent hover:text-accent-foreground'
            }
          >
            <Icon name="corner-down-right" className="h-3 w-3" aria-hidden="true" />
            <span>{t('flowCanvas.nextRound')}</span>
          </button>

          <button
            type="button"
            {...part('toggle-item', { size: 'xs', state: { pressed: selectedEdge.kind === 'LoopBack' } })}
            data-testid="edge-quick-mode-loopback"
            onClick={(): void => {
              useFlowGraphStore
                .getState()
                .updateEdgeModeAndInteraction(selectedEdge.id, 'LoopBack');
            }}
            className={
              selectedEdge.kind === 'LoopBack'
                ? 'inline-flex h-7 cursor-pointer items-center gap-1 rounded-md bg-status-warning/15 px-2 text-2xs font-semibold text-status-warning'
                : 'inline-flex h-7 cursor-pointer items-center gap-1 rounded-md px-2 text-2xs font-medium text-muted-foreground hover:bg-accent hover:text-accent-foreground'
            }
          >
            <Icon name="repeat" className="h-3 w-3" aria-hidden="true" />
            <span>{t('flowCanvas.loopBack')}</span>
          </button>

          <button
            type="button"
            {...part('button', { variant: 'ghost', size: 'xs' })}
            data-testid="edge-quick-delete"
            onClick={(): void => {
              removeEdge(selectedEdge.id);
              setSelectedEdgeId(null);
            }}
            className="ml-1 inline-flex h-7 cursor-pointer items-center gap-1 rounded-md px-2 text-2xs font-medium text-muted-foreground transition-colors hover:bg-destructive/12 hover:text-destructive"
          >
            <Icon name="trash-2" className="h-3 w-3" aria-hidden="true" />
            <span>{t('flowCanvas.deleteEdge')}</span>
          </button>
        </div>
      ) : null}

      {/* Safe Multi-Node & Last-Instance Deletion Confirmation AlertDialog */}
      <AlertDialog
        open={pendingMultiDeleteIds.length >= 2 || pendingLastInstanceDelete !== null}
        onOpenChange={(open): void => { if (!open) { setPendingMultiDeleteIds([]); setPendingLastInstanceDelete(null); } }}
      >
        <AlertDialogContent testId={pendingMultiDeleteIds.length >= 2 ? 'flow-multi-delete-confirm' : 'flow-last-instance-delete-confirm'}>
          <AlertDialogHeader>
            <AlertDialogTitle>
              {pendingMultiDeleteIds.length >= 2
                ? t('flowCanvas.deleteSelectedTitle', { n: num(pendingMultiDeleteIds.length) })
                : pendingLastInstanceDelete !== null ? t('flowCanvas.removeTitle', { name: pendingLastInstanceDelete.label }) : t('flowCanvas.removeAgentTitle')}
            </AlertDialogTitle>
            <AlertDialogDescription>
              {pendingMultiDeleteIds.length >= 2
                ? t('flowCanvas.deleteSelectedBody')
                : t(pendingLastInstanceDelete?.isMultiTurn === true ? 'flowCanvas.removeSharedBody' : 'flowCanvas.removeStepBody')}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <Button variant="secondary" size="sm" testId={pendingMultiDeleteIds.length >= 2 ? 'flow-multi-delete-cancel' : 'flow-last-instance-delete-cancel'} onClick={(): void => { setPendingMultiDeleteIds([]); setPendingLastInstanceDelete(null); }}>{t('ui.common.cancel')}</Button>
            <Button
              variant="danger"
              size="sm"
              testId={pendingMultiDeleteIds.length >= 2 ? 'flow-multi-delete-accept' : 'flow-last-instance-delete-accept'}
              onClick={(): void => {
                if (pendingMultiDeleteIds.length >= 2) {
                  deleteWorkingNodes(pendingMultiDeleteIds, false);
                  return;
                }
                const target = pendingLastInstanceDelete;
                setPendingLastInstanceDelete(null);
                if (target !== null) {
                  removeNode(target.nodeId); setSelectedInstanceTarget(null); clearMultiSelection();
                  toast.info(say('flowCanvas.nodeDeleted'), { action: { label: say('flowGraph.toolbar.undo'), onClick: (): void => { useFlowGraphStore.getState().undoGraphMutation(); } } });
                }
              }}
            >
              {pendingMultiDeleteIds.length >= 2 ? t('flowCanvas.deleteNodes', { n: num(pendingMultiDeleteIds.length) }) : t('flowCanvas.removeAgent')}
            </Button>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>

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
          nodeStrokeWidth={graphSkin.minimap.nodeStrokeWidth}
          nodeColor={getMiniMapNodeColor}
          maskColor={graphSkin.minimap.maskColor}
        />
      </ReactFlow>
    </div>
  );
}

export function FlowCanvas(props: FlowCanvasProps): ReactElement {
  return (
    <ReactFlowProvider>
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
    </ReactFlowProvider>
  );
}
