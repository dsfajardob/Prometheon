import { Suspense, createContext, lazy, memo, useCallback, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import type { CSSProperties, ComponentType, ReactElement, RefObject } from 'react';
import type {
  AgentMessageRecord,
  AgentProfile,
  AssetCatalogId,
  AssetCatalogRecord,
  BreakpointTarget,
  ConversationRecord,
  HandoverRecord,
  HeldBreakpoint,
  InvocationRecord,
  LogLineEntry,
  NodeRuntimeState,
  NodeId,
  OpenGate,
  Session,
  SessionCard,
  SessionCodeNodeView,
  SessionId,
  SessionPipelineResponse,
  SessionTurn,
  SessionViewProps,
  TurnAgentExecution,
  TurnId,
  TurnStatus,
  YoloConfig,
} from '@prometheon/contracts';
import { agentFailureState, latestAssetVersions } from '@prometheon/contracts';
import { createAssetCatalogApiClient, formatReported, isAutoGate, isWaitingToResume, originNodeId, runningInvocationOf, sessionYoloSwitches, shownCount, useAgentRosterStore, useSessionStore } from '@prometheon/domain';
import type { AssetCatalogApiClient, DurableEventFrame, EventStreamClient, ExpandedPipeline, QueuedNode, RunningInvocation } from '@prometheon/domain';
import { loadHandoverDrawer } from '@prometheon/inspectors';
import { turnGateKind, useLiveYolo } from './SessionTurnLine';
import { SessionInvocationContext } from './sessionInvocationContext';
import { LiveOverflowNote } from './LiveNodeBadge';
import { AgentFace } from './talk/AgentFace';
import { TalkingLine } from './talk/TalkingLine';
import type { LiveTalk, SettledTalk, TalkPeer } from './talk/TalkingLine';
import { AgentRowFacts, formatAgentRowIds } from './graph/AgentRowFacts';
import { SessionStepPanel } from './graph/SessionStepPanel';
import type { StepDraft } from './graph/SessionStepPanel';
import { agentRowFactsOf, canTalkNamesOf, multiAgentSentenceOf, stepOutputLabelOf, triesOf } from './graph/agentSnapshot';
import type { AgentRowFactsData, MultiAgentSentence } from './graph/agentSnapshot';
import { STEP_CARD_MIN_HEIGHT, StepCardBack, stepCardBackFromTurn } from './graph/StepCardBack';
import { stepPersonCue } from './graph/stepPersonCue';
import type { StepBackTalkLine } from './graph/StepCardBack';
import { agentRunTotalsOf } from './graph/agentRunTotals';
import type { AgentRunTotals } from './graph/agentRunTotals';
import { InsideNodeMark } from './InsideNodeFrame';
import { buildNestedLayer, composeSessionTree, useLiveNestedPipeline } from './useLiveNestedPipeline';
import type { NestedOpenNode } from './useLiveNestedPipeline';
import { handoverChipsByTurn, handoverFlowName, useSessionHandovers } from './ChildHandoversSection';
import type { HandoverChip, SessionHandovers } from './ChildHandoversSection';
import { SubFlowFrameFlowNodeView } from '@prometheon/nodes';
import type { SubFlowFrameFlowNode } from '@prometheon/nodes';
import { resolveApiBaseUrl } from '../origin';
import { SessionGraphCodeRow, codeTimeouts } from './SessionCodeNodeParts';
import { useSessionCodeNodes } from './useSessionCodeNodes';
import { useRunningInvocations } from './LiveActivityLine';
import { conversationTurnNow } from './conversationTurn';
import type { ConversationTurnNow } from './conversationTurn';
import { useOfflineBundledAgents } from '../offlineDefinitions';
import {
  ConversationCounter,
  buildConversationLabeler,
  findTalkLineConversation,
  useConversations,
} from './ConversationThreadsPanel';
import {
  ActionMenu,
  Button,
  DrawerLayer,
  DrawerShell,
  DropdownMenuItem,
  FailureReasonLine,
  FlipCard,
  Icon,
  Popover,
  PopoverContent,
  PopoverTrigger,
  StatusIndicator,
  getLocale,
  part,
  toast,
  translate,
  useI18n,
  useTheme,
} from '@prometheon/ui';
import type { MessageKey, MessageParams, StatusShape } from '@prometheon/ui';
import {
  Background,
  Handle,
  Position,
  ReactFlow,
  ReactFlowProvider,
  useNodesInitialized,
  useReactFlow,
  useStore,
} from '@xyflow/react';
import type {
  Edge,
  FitViewOptions,
  Node,
  NodeChange,
  NodeProps,
  NodeTypes,
  Viewport,
} from '@xyflow/react';
import {
  formatDurationCompact,
  formatTokensCompact,
  formatTokensInteger,
  formatTurnOutputExpectation,
  formatTurnStatusLabel,
} from './sessionFormatters';
import { motionDuration } from '../settings/applySettings';
import {
  BASE_GRAPH_SKIN,
  edgeLabelProps,
  edgePaint,
  resolveEdgeStatePaint,
  resolvedEdgePaintProps,
  strokeProps,
  useGraphSkin,
} from '../flows/graphSkin';
import type { GraphSkin } from '../flows/graphSkin';
import { FLOW_EDGE_RENDERERS } from '../flows/FlowEdgeRenderers';
import type { ThemeEdgeState } from '@prometheon/contracts';

const BreakpointInspectorDrawer = lazy(() => import('./BreakpointInspectorDrawer'));
const LazyNodeInspectorDrawer = lazy(() => import('@prometheon/inspectors/drawer').then((m) => ({ default: m.NodeInspectorDrawer })));
const LazyHandoverDrawer = lazy(loadHandoverDrawer);
const NO_HOLDS: readonly HeldBreakpoint[] = [];
const NO_TREE_ASSETS: readonly AssetCatalogRecord[] = [];
const EMPTY_FRAME_COUNTS: ReadonlyMap<string, number> = new Map();
const MAX_HANDOVER_PROMPT_LOOKUPS = 8;
/** A message in the language in force; for text built outside a component. */
const trNow = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

interface PauseRow {
  readonly key: string;
  readonly target: BreakpointTarget;
  readonly label: string;
}

function sameTarget(a: BreakpointTarget, b: BreakpointTarget): boolean {
  return a.target === 'node' ? b.target === 'node' && a.node_id === b.node_id : b.target === 'card' && a.card_id === b.card_id;
}

/** The session's graph nodes (from the flow it launched) and its cards: where it can pause. */
function pauseRows(session: Session): { readonly nodes: readonly PauseRow[]; readonly cards: readonly PauseRow[] } {
  return {
    nodes: (session.launch_snapshot?.flow.agents ?? []).map((b) => ({ key: `node-${b.node_id}`, target: { target: 'node', node_id: b.node_id }, label: b.label })),
    cards: session.cards.map((c) => ({ key: `card-${c.id}`, target: { target: 'card', card_id: c.id }, label: `${c.code} ${c.title}` })),
  };
}

const PAUSE_ROW_CLASS = 'flex cursor-pointer items-center gap-2 rounded-sm px-1.5 py-1 text-xs text-popover-foreground hover:bg-accent';

/** A checklist of where the session pauses, before launch of a step or mid-run. */
function PauseChecklist(props: { readonly session: Session }): ReactElement {
  const { session } = props;
  const { t: tr } = useI18n();
  const targets = session.breakpoints ?? [];
  const stepMode = session.step_mode === true;
  const { nodes, cards } = pauseRows(session);
  const set = (next: readonly BreakpointTarget[], step?: boolean): void => {
    void useSessionStore.getState().setBreakpoints(session.id, next, step);
  };
  const toggle = (t: BreakpointTarget): void => {
    set(targets.some((x) => sameTarget(x, t)) ? targets.filter((x) => !sameTarget(x, t)) : [...targets, t]);
  };
  const section = (title: string, rows: readonly PauseRow[]): ReactElement | null => rows.length === 0 ? null : (
    <div className="space-y-0.5">
      <div className="px-1.5 text-2xs font-medium text-muted-foreground">{title}</div>
      {rows.map((row) => (
        <label key={row.key} className={PAUSE_ROW_CLASS}>
          <input type="checkbox" {...part('checkbox', { state: { checked: targets.some((t) => sameTarget(t, row.target)) } })} data-testid={`graph-pause-${row.key}`} checked={targets.some((t) => sameTarget(t, row.target))} onChange={() => { toggle(row.target); }} className="size-3.5 accent-primary" />
          <span className="truncate">{row.label}</span>
        </label>
      ))}
    </div>
  );
  return (
    <Popover>
      <PopoverTrigger testId="graph-pauses" ariaLabel={tr('graph.pauses.choose')} variant="ghost">
        <Icon name="pause-circle" className="size-3" />
        <span className="tabular-nums">{targets.length > 0 || stepMode ? tr('graph.pauses.count', { n: stepMode ? tr('graph.pauses.everyStepShort') : targets.length }) : tr('graph.pauses')}</span>
      </PopoverTrigger>
      <PopoverContent align="end" className="w-64 space-y-2 p-2.5">
        <p className="px-1.5 text-2xs text-muted-foreground">{tr('graph.pauses.hint')}</p>
        <label className={PAUSE_ROW_CLASS}>
          <input type="checkbox" {...part('checkbox', { state: { checked: stepMode } })} data-testid="graph-pause-every-step" checked={stepMode} onChange={() => { set(targets, !stepMode); }} className="size-3.5 accent-primary" />
          <span>{tr('graph.pauses.everyStep')}</span>
        </label>
        {section(tr('graph.pauses.step'), nodes)}
        {section(tr('graph.pauses.card'), cards)}
      </PopoverContent>
    </Popover>
  );
}

/** The nodes paused now, each opening the inspector drawer; a Needs you item opens its own. */
function HeldPauses(props: { readonly session: Session }): ReactElement | null {
  const { session } = props;
  const { t } = useI18n();
  const held = useSessionStore((s) => s.heldBreakpoints[session.id]) ?? NO_HOLDS;
  const notice = useSessionStore((s) => s.breakpointNotice);
  const focused = useSessionStore((s) => s.focusedBreakpointId);
  const [openId, setOpenId] = useState<string | null>(null);
  // A node can stay held after its pause was taken away (a breakpoint removed, or Continue
  // without pausing on a sibling), so the list is read whatever the session pauses at now:
  // on mount and whenever a Needs you item asks for a hold. Breakpoint events read it again.
  const holdReadTarget = useMemo(
    () => ({ sessionId: session.id, focusedBreakpointId: focused }),
    [session.id, focused],
  );
  useEffect(() => {
    const { sessionId } = holdReadTarget;
    void useSessionStore.getState().loadHeldBreakpoints(sessionId);
  }, [holdReadTarget]);
  if (held.length === 0) return null;
  const { nodes, cards } = pauseRows(session);
  const labelOf = (h: HeldBreakpoint): string =>
    [...cards, ...nodes].find((r) => sameTarget(r.target, h.held.target))?.label ??
    nodes.find((r) => r.target.target === 'node' && r.target.node_id === h.held.node_id)?.label ??
    h.held.node_id;
  const open = held.find((h) => h.breakpoint_id === (openId ?? focused));
  return (
    <div className="space-y-1">
      {held.map((h) => (
        <div key={h.breakpoint_id} data-testid={`graph-held-${h.breakpoint_id}`} className="flex items-center justify-between gap-2 rounded-md bg-status-warning/10 px-3 py-1.5 text-xs text-foreground">
          <span className="flex min-w-0 items-center gap-2">
            <Icon name="pause-circle" aria-hidden="true" className="size-3.5 shrink-0 text-status-warning" />
            <span className="truncate">{t('session.stand.pausedBefore', { step: labelOf(h) })}</span>
          </span>
          <Button variant="ghost" size="sm" testId={`graph-held-inspect-${h.breakpoint_id}`} onClick={() => { setOpenId(h.breakpoint_id); }}>{t('graph.inspect')}</Button>
        </div>
      ))}
      {open !== undefined ? (
        <DrawerLayer>
          <Suspense fallback={null}>
            <BreakpointInspectorDrawer
              key={open.breakpoint_id}
              held={open}
              label={labelOf(open)}
              notice={notice}
              onResolve={(action) => useSessionStore.getState().resolveBreakpoint(session.id, open.breakpoint_id, action)}
              onClose={() => { setOpenId(null); useSessionStore.getState().focusBreakpoint(null); }}
            />
          </Suspense>
        </DrawerLayer>
      ) : null}
    </div>
  );
}

export interface ActiveConsult {
  readonly key: string; readonly conversationId: string; readonly threadId: string;
  readonly fromNode: NodeId; readonly toNode: NodeId;
  readonly turnId?: TurnId | null | undefined;
  readonly fromInvocationId?: string | null | undefined; readonly consultInvocationId?: string | null | undefined;
  /** The first words of the question (the live event's `preview`, or the stored question). */
  readonly preview?: string | undefined;
}
export interface AgentConsultInfo {
  readonly asked: number; readonly answered: number; readonly active: boolean;
  readonly activeTargets: readonly string[]; readonly invocationId?: string | undefined;
  /** The consult this agent is in now, for its talking line. */
  readonly live?: LiveTalk | undefined;
  /** Who it talked with in this step, the latest first. */
  readonly settled?: readonly SettledTalk[] | undefined;
  /** The sub-agents its last finished run's record counts. */
  readonly subAgentCount?: number | undefined;
  /** How many of them failed, from the same record. */
  readonly subAgentsFailed?: number | undefined;
}

export interface SessionGraphViewProps {
  readonly session: Session;
  readonly agents?: readonly AgentProfile[] | undefined;
  readonly selectedTurnId: TurnId | null;
  readonly onSelectTurn: (turnId: TurnId) => void;
  readonly onOpenTurnTab: (turnId: TurnId) => void;
  readonly onOpenAddTurn: () => void;
  readonly activeConsults?: readonly ActiveConsult[] | undefined;
  readonly eventStreamClient?: EventStreamClient | null | undefined;
  readonly assetCatalogClient?: AssetCatalogApiClient | undefined;
  readonly invocations?: readonly InvocationRecord[] | undefined;
  readonly onInspectInvocation?: ((invocationId: string) => void) | undefined;
}

type ViewMode = 'graph' | 'list';
export type HeatMode = 'none' | 'tokens' | 'duration';
export type GraphFilterMode =
  | 'ALL'
  | { readonly turnId: TurnId }
  | { readonly round: number };

export interface NodePosition {
  readonly x: number;
  readonly y: number;
}

type FocusTarget =
  | { readonly kind: 'all'; readonly seq: number }
  | { readonly kind: 'turn'; readonly turnId: TurnId; readonly seq: number }
  | { readonly kind: 'round'; readonly round: number; readonly seq: number };

export type GraphTerminalNodeData = {
  readonly terminalKind: 'start' | 'end';
};

/** A Code node of a step card's turn, with when it is stopped (its time line says it). */
export interface GraphCodeNode {
  readonly view: SessionCodeNodeView;
  readonly timeoutSecs: number;
}

export type GraphTurnNodeData = {
  readonly turn: SessionTurn;
  readonly dimmed: boolean;
  readonly highlighted: boolean;
  readonly heatMode: HeatMode;
  readonly heatRatio: number;
  readonly showTalkLines: boolean;
  /** An open gate of the daemon waits on this turn. */
  readonly needsYou: boolean;
  /** YOLO decides this turn's gate by itself. */
  readonly autoGate?: boolean | undefined;
  /** One of this turn's agents works now (its row says so, a work run of the turn runs, or it holds cards). */
  readonly agentsRunning?: boolean | undefined;
  /** The session paused while this turn ran; it goes on when the session resumes. */
  readonly waitingToResume: boolean;
  /** The turn of the step's conversation that runs now (`conversationTurnNow`). */
  readonly conversationNow?: ConversationTurnNow | null | undefined;
  /** Agents of this turn waiting for a place to run: how many wait before each, by agent key. */
  readonly queueAhead?: Readonly<Record<string, number>> | undefined;
  /** Agents of this turn off the round's team (no card this round), by agent key. */
  readonly offRoundAgentKeys?: ReadonlySet<string> | undefined;
  /** The cards this turn's agents work on now, by agent key (the session's active nodes). */
  readonly activeCards?: Readonly<Record<string, ActiveAgentCards>> | undefined;
  readonly selectedAgentKey: string | null;
  readonly globalSelectedAgentKey?: string | null | undefined;
  readonly globalSelectedAgentName?: string | null | undefined;
  readonly verdictAgentKeys?: readonly string[] | undefined;
  /** Talk-line conversations of this turn, for live used/max counters on its chips. */
  readonly consultConversations?: readonly ConversationRecord[] | undefined;
  /** Per-agent asked/answered counts, active consult state, and latest invocation id. */
  readonly agentConsults?: Readonly<Record<string, AgentConsultInfo>> | undefined;
  /** Running invocations of this turn's agents by agent key (live badge), and the session's cards they may be on. */
  readonly live?: { readonly invocations: Readonly<Record<string, string>>; readonly cards: readonly SessionCard[] } | undefined;
  /** What each agent's row says beside its name (CLI, model, effort, time, tokens, tries), by agent key. */
  readonly agentFacts?: Readonly<Record<string, AgentRowFactsData>> | undefined;
  /** What each agent spent, added up from its own runs (its latest try), by agent key; absent: no run recorded. */
  readonly agentTotals?: Readonly<Record<string, AgentRunTotals>> | undefined;
  /** Who each agent may ask, from the session's talk lines, by agent key. */
  readonly canTalk?: Readonly<Record<string, readonly string[]>> | undefined;
  /** The step's declared output (`spec · Text`). */
  readonly outputLabel?: string | null | undefined;
  /** The profiles the faces are looked up in. */
  readonly agentProfiles?: readonly AgentProfile[] | undefined;
  /** Opens the step's talk (the Turn view). */
  readonly onOpenTalk?: ((turnId: TurnId) => void) | undefined;
  /** What its agents said to each other in this step, oldest first (the back's last lines). */
  readonly talk?: readonly StepBackTalkLine[] | undefined;
  readonly onInspect: (turnId: TurnId) => void;
  readonly onInspectAgent: (turnId: TurnId, agentKey: string) => void;
  readonly onInspectInvocation?: ((invocationId: string) => void) | undefined;
  readonly onJumpToConsultTarget?:
    | ((fromTurnId: TurnId, targetName: string) => void)
    | undefined;
  /** What the flow steps of this turn handed back (the newest each); a chip opens it. */
  readonly handovers?: readonly HandoverChip[] | undefined;
  /** The Code nodes of this turn (`GET /api/sessions/{id}/code-nodes`), each with when it is stopped. */
  readonly codeNodes?: readonly GraphCodeNode[] | undefined;
  readonly onOpenHandover?: ((childSessionId: SessionId) => void) | undefined;
};

export type GraphTerminalFlowNode = Node<
  GraphTerminalNodeData,
  'graph-terminal'
>;
export type GraphTurnFlowNode = Node<GraphTurnNodeData, 'graph-turn'>;

export type SessionGraphFlowNode =
  | GraphTerminalFlowNode
  | GraphTurnFlowNode
  | SubFlowFrameFlowNode;

export interface GraphTopology {
  readonly nodes: readonly SessionGraphFlowNode[];
  readonly edges: readonly Edge[];
}

export const GRAPH_TURN_CARD_WIDTH = 336;
export const GRAPH_COLUMN_SPACING = 486;
export const GRAPH_ROW_SPACING = 430;
export const GRAPH_ORIGIN_X = 160;
export const GRAPH_ORIGIN_Y = 48;
export const GRAPH_FIT_MIN_ZOOM = 0.3;
export const GRAPH_FIT_MAX_ZOOM = 1.2;
/**
 * The room a fit leaves around the cards: a tenth of the canvas on three sides, and at the top
 * enough to clear the floating HUD (its 12 px inset and 38 px height, plus a gap), so a fitted
 * card's title and status never sit under the HUD on a short canvas (under a failure banner, or
 * in a look with a tall header).
 */
export const GRAPH_FIT_PADDING: NonNullable<FitViewOptions['padding']> = { top: '60px', right: '10%', bottom: '10%', left: '10%' };

const GRAPH_FIT_VIEW_OPTIONS: FitViewOptions = {
  padding: GRAPH_FIT_PADDING,
  minZoom: GRAPH_FIT_MIN_ZOOM,
  maxZoom: GRAPH_FIT_MAX_ZOOM,
};

const TURNS_PER_ROW = 4;
const HUD_BUTTON_CLASS =
  'inline-flex h-7 cursor-pointer items-center gap-1 rounded-md px-2 text-2xs font-medium text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50 disabled:cursor-default disabled:opacity-50 disabled:hover:bg-transparent disabled:hover:text-muted-foreground';
const HUD_ICON_BUTTON_CLASS =
  'inline-flex size-7 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50';
const SEGMENT_ACTIVE_CLASS =
  'inline-flex h-6 cursor-pointer items-center gap-1 rounded-sm bg-card px-2 text-xs font-medium text-foreground shadow-card';
const SEGMENT_INACTIVE_CLASS =
  'inline-flex h-6 cursor-pointer items-center gap-1 rounded-sm px-2 text-xs font-medium text-muted-foreground transition-colors hover:text-foreground';
const PRO_OPTIONS = { hideAttribution: false } as const;
const TRANSPARENT_NODE_STYLE: CSSProperties = {
  background: 'transparent',
  border: 'none',
  padding: 0,
};

export interface AgentParticipationSummary {
  readonly turnIdsByAgentKey: ReadonlyMap<string, ReadonlySet<TurnId>>;
  readonly turnIdsByAgentName: ReadonlyMap<string, ReadonlySet<TurnId>>;
}

export function resolveTurnAgentKey(exec: TurnAgentExecution): string {
  return exec.agent_id ?? exec.agent_name;
}

export function computeAgentTurnParticipation(
  turns: readonly SessionTurn[],
): AgentParticipationSummary {
  const byKey = new Map<string, Set<TurnId>>();
  const byName = new Map<string, Set<TurnId>>();
  const namesByKey = new Map<string, Set<string>>();
  const keysByName = new Map<string, Set<string>>();

  const addTurnToMap = (
    map: Map<string, Set<TurnId>>,
    id: string,
    turnId: TurnId,
  ): void => {
    const existing = map.get(id);
    if (existing !== undefined) {
      existing.add(turnId);
    } else {
      map.set(id, new Set([turnId]));
    }
  };

  for (const turn of turns) {
    for (const exec of turn.agents) {
      const key = resolveTurnAgentKey(exec);
      const name = exec.agent_name.trim();
      addTurnToMap(byKey, key, turn.id);
      if (name.length > 0) {
        addTurnToMap(byName, name, turn.id);
        const linkedNames = namesByKey.get(key) ?? new Set<string>();
        linkedNames.add(name);
        namesByKey.set(key, linkedNames);
        const linkedKeys = keysByName.get(name) ?? new Set<string>();
        linkedKeys.add(key);
        keysByName.set(name, linkedKeys);
      }
      for (const rawTarget of exec.consult_targets) {
        const target = rawTarget.trim();
        if (target.length > 0) {
          addTurnToMap(byName, target, turn.id);
        }
      }
    }
  }

  const mergedByKey = new Map<string, Set<TurnId>>();
  for (const [key, turnSet] of byKey.entries()) {
    const combined = new Set<TurnId>(turnSet);
    const linkedNames = namesByKey.get(key);
    if (linkedNames !== undefined) {
      for (const name of linkedNames) {
        const nameTurns = byName.get(name);
        if (nameTurns !== undefined) {
          for (const id of nameTurns) {
            combined.add(id);
          }
        }
      }
    }
    mergedByKey.set(key, combined);
  }

  const mergedByName = new Map<string, Set<TurnId>>();
  for (const [name, turnSet] of byName.entries()) {
    const combined = new Set<TurnId>(turnSet);
    const linkedKeys = keysByName.get(name);
    if (linkedKeys !== undefined) {
      for (const key of linkedKeys) {
        const keyTurns = mergedByKey.get(key);
        if (keyTurns !== undefined) {
          for (const id of keyTurns) {
            combined.add(id);
          }
        }
      }
    }
    mergedByName.set(name, combined);
  }

  return {
    turnIdsByAgentKey: mergedByKey,
    turnIdsByAgentName: mergedByName,
  };
}

export function resolveAgentTurnCount(
  summary: AgentParticipationSummary,
  exec: TurnAgentExecution,
): number {
  const key = resolveTurnAgentKey(exec);
  const name = exec.agent_name.trim();
  const combined = new Set<TurnId>();
  const keyTurns = summary.turnIdsByAgentKey.get(key);
  if (keyTurns !== undefined) {
    for (const id of keyTurns) {
      combined.add(id);
    }
  }
  if (name.length > 0) {
    const nameTurns = summary.turnIdsByAgentName.get(name);
    if (nameTurns !== undefined) {
      for (const id of nameTurns) {
        combined.add(id);
      }
    }
  }
  return combined.size;
}

function deriveTurnFilterLabel(turn: SessionTurn, index: number): string {
  const match = /^(R\d+|\d+)\b/i.exec(turn.title.trim());
  if (match !== null && match[1] !== undefined) {
    return match[1].toUpperCase();
  }
  return String(index + 1);
}

function getAgentStatusDotClass(status: TurnStatus): string {
  switch (status) {
    case 'Done':
      return 'bg-status-success';
    case 'Running':
      return 'bg-status-running';
    case 'WaitingForYou':
      return 'bg-status-warning';
    case 'Failed':
      return 'bg-status-error';
    case 'Pending':
    case 'Skipped':
      return 'bg-status-idle';
    default: {
      const unreachable: never = status;
      return unreachable;
    }
  }
}

function getTurnStatusBadgeClass(status: TurnStatus): string {
  switch (status) {
    case 'Done':
      return 'bg-status-success/14 text-status-success';
    case 'Running':
      return 'bg-status-running/14 text-status-running';
    case 'WaitingForYou':
      return 'bg-status-warning/14 text-status-warning';
    case 'Failed':
      return 'bg-status-error/14 text-status-error';
    case 'Pending':
    case 'Skipped':
      return 'bg-secondary text-muted-foreground';
    default: {
      const unreachable: never = status;
      return unreachable;
    }
  }
}

const GraphTerminalNode: ComponentType<NodeProps<GraphTerminalFlowNode>> =
  memo(function GraphTerminalNodeInner(
    props: NodeProps<GraphTerminalFlowNode>,
  ): ReactElement {
    const { data } = props;
    const { t } = useI18n();
    const isStart = data.terminalKind === 'start';
    return (
      <div {...part('node-card', { kind: isStart ? 'start' : 'end' })} className="prometheon-node-card relative flex items-center gap-1.5 rounded-lg border border-border bg-card px-3 py-2 text-xs font-medium text-card-foreground shadow-card">
        <Handle
          type="target"
          position={Position.Left}
          id="in"
          className="!h-2 !w-2 !border-port-border !bg-port-bg"
        />
        {isStart ? (
          <>
            <Icon name="play" className="h-3 w-3 text-muted-foreground" />
            <span>{t('inspector.kind.Start')}</span>
          </>
        ) : (
          <>
            <Icon name="square" className="h-3 w-3 text-status-success" />
            <span>{t('inspector.kind.End')}</span>
          </>
        )}
        <Handle
          type="source"
          position={Position.Right}
          id="out"
          className="!h-2 !w-2 !border-port-border !bg-port-bg"
        />
      </div>
    );
  });

function getTurnHeatBorder(
  turn: SessionTurn,
  heatMode: HeatMode,
  heatRatio: number,
  highlighted: boolean,
): string {
  if (highlighted) {
    return 'border-border bg-card shadow-raised ring-2 ring-primary/50';
  }
  if (heatMode !== 'none' && heatRatio > 0.65) {
    return 'border-status-warning/60 bg-status-warning/10';
  }
  if (heatMode !== 'none' && heatRatio > 0.3) {
    return 'border-status-running/50 bg-status-running/10';
  }
  switch (turn.status) {
    case 'Running':
      return 'border-status-running/45 bg-card shadow-card';
    case 'WaitingForYou':
      return 'border-status-warning/45 bg-card shadow-card';
    case 'Failed':
      return 'border-status-error/45 bg-card shadow-card';
    case 'Done':
    case 'Pending':
    case 'Skipped':
      return 'border-border bg-card shadow-card';
    default: {
      const unreachable: never = turn.status;
      return unreachable;
    }
  }
}

/** An agent's status inside a step card: a glyph shape as well as a colour (`turnHeaderShape`). */
function renderAgentStatusIndicator(status: TurnStatus): ReactElement {
  return <StatusIndicator shape={turnHeaderShape(status)} />;
}

interface AgentProfileIndex {
  readonly byId: ReadonlyMap<string, AgentProfile>;
  readonly byNameLower: ReadonlyMap<string, AgentProfile>;
}

function buildAgentProfileIndex(
  agents: readonly AgentProfile[],
): AgentProfileIndex {
  const byId = new Map<string, AgentProfile>();
  const byNameLower = new Map<string, AgentProfile>();

  for (const profile of agents) {
    if (!byId.has(profile.id)) {
      byId.set(profile.id, profile);
    }
    const nameKey = profile.name.trim().toLowerCase();
    if (nameKey.length > 0 && !byNameLower.has(nameKey)) {
      byNameLower.set(nameKey, profile);
    }
  }
  return { byId, byNameLower };
}

function resolveAgentProfileForExec(
  exec: TurnAgentExecution,
  index: AgentProfileIndex,
): AgentProfile | undefined {
  if (exec.agent_id !== undefined && exec.agent_id !== null) {
    return index.byId.get(exec.agent_id);
  }
  const nameKey = exec.agent_name.trim().toLowerCase();
  return nameKey.length > 0 ? index.byNameLower.get(nameKey) : undefined;
}

function isVerifierAgent(
  exec: TurnAgentExecution,
  index: AgentProfileIndex,
): boolean {
  const profile = resolveAgentProfileForExec(exec, index);
  return profile !== undefined && profile.output_contract.kind === 'verdict';
}

function partitionLoopStageAgents(
  agents: readonly TurnAgentExecution[],
  verdictAgentKeys?: readonly string[],
): {
  readonly workers: readonly TurnAgentExecution[];
  readonly verifiers: readonly TurnAgentExecution[];
} {
  if (
    agents.length < 2 ||
    verdictAgentKeys === undefined ||
    verdictAgentKeys.length === 0
  ) {
    return { workers: agents, verifiers: [] };
  }
  const verifierKeySet = new Set(verdictAgentKeys);
  const verifiers = agents.filter((exec) =>
    verifierKeySet.has(resolveTurnAgentKey(exec)),
  );
  const workers = agents.filter(
    (exec) => !verifierKeySet.has(resolveTurnAgentKey(exec)),
  );
  if (workers.length === 0 || verifiers.length === 0) {
    return { workers: agents, verifiers: [] };
  }
  return { workers, verifiers };
}

function LoopConnectorSvg(props: {
  readonly mode: 'straight' | 'fork' | 'merge';
}): ReactElement {
  const { mode } = props;
  const line = strokeProps(useGraphSkin().session.stageLink);
  return (
    <svg
      viewBox="0 0 16 40"
      preserveAspectRatio="none"
      aria-hidden="true"
      className="h-9 w-2.5 shrink-0 text-muted-foreground"
    >
      {mode === 'straight' ? (
        <path
          d="M 0 20 L 16 20"
          fill="none"
          {...line}
        />
      ) : mode === 'fork' ? (
        <>
          <path
            d="M 0 20 C 7 20, 8 10, 16 10"
            fill="none"
            {...line}
          />
          <path
            d="M 0 20 C 7 20, 8 30, 16 30"
            fill="none"
            {...line}
          />
        </>
      ) : (
        <>
          <path
            d="M 0 10 C 8 10, 9 20, 16 20"
            fill="none"
            {...line}
          />
          <path
            d="M 0 30 C 8 30, 9 20, 16 20"
            fill="none"
            {...line}
          />
        </>
      )}
    </svg>
  );
}

function collectAgentConsultTargets(
  exec: TurnAgentExecution,
): readonly string[] {
  const targets: string[] = [];
  const seen = new Set<string>();
  for (const rawTarget of exec.consult_targets) {
    const target = rawTarget.trim();
    if (target.length > 0 && !seen.has(target)) {
      seen.add(target);
      targets.push(target);
    }
  }
  return targets;
}

/** A row's facts when the topology gave none: the model the turn recorded, its time and its tokens. */
function plainAgentFacts(exec: TurnAgentExecution, ran: boolean): AgentRowFactsData {
  return {
    provider: null, cli: null, model: exec.model_label, effort: null, durationMs: ran ? exec.duration_ms : 0,
    tokens: exec.tokens.input_tokens + exec.tokens.output_tokens, tries: 0, multiAgent: false,
  };
}

function getAgentButtonSurfaceClass(params: {
  readonly isPrimarySelected: boolean;
  readonly isSharedIdentityMatch: boolean;
  readonly baseClass: string;
}): string {
  const { isPrimarySelected, isSharedIdentityMatch, baseClass } = params;
  if (isPrimarySelected) {
    return 'bg-primary/14 ring-1 ring-primary/50';
  }
  if (isSharedIdentityMatch) {
    return 'bg-status-warning/10 ring-1 ring-status-warning/50';
  }
  return baseClass;
}

/** A step's status as a glyph shape: packs may give two statuses one colour, so the shape tells them apart. */
function turnHeaderShape(status: TurnStatus): StatusShape {
  switch (status) {
    case 'Done':
      return 'done';
    case 'Running':
      return 'running';
    case 'WaitingForYou':
      return 'blocked';
    case 'Failed':
      return 'failed';
    case 'Pending':
      return 'idle';
    case 'Skipped':
      return 'skipped';
    default:
      return status satisfies never;
  }
}

function renderTurnHeaderIcon(status: TurnStatus, testId: string): ReactElement {
  return <StatusIndicator shape={turnHeaderShape(status)} testId={testId} />;
}

/** Which step cards are turned over, kept above the nodes (their data is rebuilt on every live frame). */
interface TurnedCards {
  readonly ids: ReadonlySet<TurnId>;
  readonly setTurned: (turnId: TurnId, turned: boolean) => void;
}
const TurnedCardsContext = createContext<TurnedCards | null>(null);

const NO_CODE_NODES: readonly GraphCodeNode[] = [];

const GraphTurnNode: ComponentType<NodeProps<GraphTurnFlowNode>> = memo(
  function GraphTurnNodeInner(
    props: NodeProps<GraphTurnFlowNode>,
  ): ReactElement {
    const { data } = props;
    // The run the session's inspector shows: its Inspect reads as pressed, and pressing it again closes it.
    const inspectedInvocationId = useContext(SessionInvocationContext)?.inspectedInvocationId ?? null;
    const turnedCards = useContext(TurnedCardsContext);
    const {
      turn,
      dimmed,
      highlighted,
      heatMode,
      heatRatio,
      showTalkLines,
      selectedAgentKey,
      globalSelectedAgentKey = null,
      globalSelectedAgentName = null,
      verdictAgentKeys,
      consultConversations = [],
      agentConsults,
      queueAhead,
      offRoundAgentKeys,
      activeCards,
    } = data;
    const { t } = useI18n();
    // The last run each agent of the step ran live: right after it ends, its row keeps that run's
    // sub-agent badge until the record that counts them arrives (no flicker). Kept from earlier renders.
    const liveNow = data.live?.invocations;
    const [lastLiveRun, setLastLiveRun] = useState<Readonly<Record<string, string>>>({});
    if (liveNow !== undefined && Object.entries(liveNow).some(([key, id]) => lastLiveRun[key] !== id)) {
      setLastLiveRun((prev) => ({ ...prev, ...liveNow }));
    }
    const labelFor = buildConversationLabeler(turn.agents);
    const totalTokens = turn.tokens.input_tokens + turn.tokens.output_tokens;
    const doneAgents = turn.agents.filter((a) => a.status === 'Done').length;
    const codeNodes: readonly GraphCodeNode[] = data.codeNodes ?? NO_CODE_NODES;
    const hasLoop =
      turn.loop_label !== null &&
      turn.loop_label !== undefined &&
      turn.loop_label.trim().length > 0;
    const { workers, verifiers } = partitionLoopStageAgents(
      turn.agents,
      verdictAgentKeys,
    );
    // The well replaces the agents only while the step waits for the person (an open gate, or the
    // step itself waiting at a gate YOLO does not decide) and nothing in it runs; a step whose agent
    // still works shows that agent, with the gate as one line under them (FINDINGS #20).
    const personCue = stepPersonCue({
      needsYou: data.needsYou, humanGate: turn.human_gate, status: turn.status,
      autoGate: data.autoGate === true, agentsRunning: data.agentsRunning === true,
    });
    const waitsForPerson = personCue === 'waits';
    const renderedChipTargetsInTurn = new Set<string>();

    const isSharedAgentAppearance = (exec: TurnAgentExecution): boolean => {
      const key = resolveTurnAgentKey(exec);
      if (globalSelectedAgentKey !== null && key === globalSelectedAgentKey) {
        return true;
      }
      if (
        globalSelectedAgentName !== null &&
        exec.agent_name.trim() === globalSelectedAgentName.trim()
      ) {
        return true;
      }
      return false;
    };

    const renderAgentCardButton = (
      exec: TurnAgentExecution,
      variant: 'loop' | 'standard',
    ): ReactElement => {
      const agentKey = resolveTurnAgentKey(exec);
      const isAgentSelected = selectedAgentKey === agentKey;
      const isSharedMatch = !isAgentSelected && isSharedAgentAppearance(exec);
      const isLoopVariant = variant === 'loop';
      // Who it may ask: the session's talk lines (the daemon sends `consult_targets` empty).
      const execConsultTargets = data.canTalk?.[agentKey] ?? collectAgentConsultTargets(exec);
      const showCanTalkFooter = showTalkLines && execConsultTargets.length > 0;
      const offRound = offRoundAgentKeys?.has(agentKey) === true;
      const working = activeCards?.[agentKey];
      const consultInfo = agentConsults?.[agentKey];
      const talkSettled = consultInfo?.settled;
      const hasTalk = consultInfo?.live !== undefined || (talkSettled !== undefined && talkSettled.length > 0);
      const isConsultActive = consultInfo?.active === true;
      const liveInvocationId = data.live?.invocations[agentKey];
      // The run that runs now comes from the store's one list: the graph may have opened after its start.
      const agentInvocationId = liveInvocationId ?? consultInfo?.invocationId;
      // Its sub-agents: of the run that runs now, else of its last run in this turn; a run that just
      // ended stays until a record counts its sub-agents (the store drops its live count at the end).
      const endedRun = liveInvocationId === undefined ? lastLiveRun[agentKey] : undefined;
      const insideInvocationId = endedRun !== undefined && consultInfo?.subAgentCount == null ? endedRun : agentInvocationId;
      const insideRecorded = liveInvocationId !== undefined ? null
        : insideInvocationId === consultInfo?.invocationId ? { count: consultInfo?.subAgentCount, failed: consultInfo?.subAgentsFailed } : {};
      // In a failed step: the agent whose run failed says why; one that never ran says so.
      const failedAs = agentFailureState(turn, exec);
      const ownFailure = failedAs === 'failed' ? (exec.failure ?? null) : null;
      // A step's only agent failed for the step's own reason: the card's reason line says it once.
      const saidByStep = ownFailure !== null && turn.agents.length === 1 && turn.status === 'Failed' && turn.failure != null
        && turn.failure.kind === ownFailure.kind && turn.failure.summary === ownFailure.summary;
      const facts = data.agentFacts?.[agentKey] ?? plainAgentFacts(exec, failedAs !== 'not_run');
      const inspectButton = agentInvocationId !== undefined && data.onInspectInvocation !== undefined ? (
        <button type="button" {...part('button', { variant: 'secondary', size: 'xs' })} data-testid={`graph-agent-inspect-${turn.id}-${agentKey}`} aria-pressed={inspectedInvocationId === agentInvocationId} onClick={(e) => { e.stopPropagation(); data.onInspectInvocation?.(agentInvocationId); }} onKeyDown={(e) => { if (e.key === 'Enter' || e.key === ' ') e.stopPropagation(); }} className="inline-flex shrink-0 cursor-pointer items-center rounded-sm bg-secondary px-1.5 py-px text-4xs font-medium text-secondary-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/45">{t('graph.inspect')}</button>
      ) : null;
      // Who it talks with: while a consult runs, who asks whom and the first words; after, the peer and the count.
      const talkingLine = hasTalk ? (
        <TalkingLine live={consultInfo?.live} settled={talkSettled} onOpen={data.onOpenTalk === undefined ? undefined : () => { data.onOpenTalk?.(turn.id); }} testId={`graph-agent-talk-${turn.id}-${agentKey}`} />
      ) : null;
      return (
        <div
          key={agentKey}
          {...part('row', { state: { selected: isAgentSelected } })}
          role="button"
          tabIndex={0}
          data-testid={`graph-turn-agent-${turn.id}-${agentKey}`}
          data-off-round={offRound ? 'true' : undefined}
          data-consult-active={isConsultActive ? 'true' : undefined}
          onClick={(e) => {
            e.stopPropagation();
            data.onInspectAgent(turn.id, agentKey);
          }}
          onKeyDown={(e) => {
            if (e.key === 'Enter' || e.key === ' ') {
              e.preventDefault();
              e.stopPropagation();
              data.onInspectAgent(turn.id, agentKey);
            }
          }}
          // The row owns the ink (a theme may set the part's colour, e.g. on the selected row): the
          // agent's name inherits it, so a recoloured or inverted row keeps it readable.
          className={`w-full cursor-pointer text-left text-3xs text-card-foreground transition-colors hover:bg-accent/70 ${offRound ? 'opacity-50' : ''} ${
            isLoopVariant
              ? 'min-w-0 rounded-md px-2 py-1.5'
              : 'rounded-lg px-2.5 py-1.5'
          } ${isConsultActive ? 'ring-1 ring-status-accent/70' : ''} ${getAgentButtonSurfaceClass({
            isPrimarySelected: isAgentSelected,
            isSharedIdentityMatch: isSharedMatch,
            baseClass: isLoopVariant ? 'bg-card' : 'bg-secondary/70',
          })}`}
        >
          <div
            className={`flex items-center ${isLoopVariant ? 'gap-1' : 'gap-1.5'}`}
          >
            <AgentFace agentId={exec.agent_id ?? undefined} name={exec.agent_name} agents={data.agentProfiles} size={isLoopVariant ? 14 : 16} testId={`graph-agent-face-${turn.id}-${agentKey}`} />
            <span className="min-w-0 flex-1 truncate font-medium">
              {exec.agent_name}
            </span>
            {isLoopVariant ? null : inspectButton}
            {working !== undefined ? (
              <span
                data-testid={`graph-agent-light-${turn.id}-${agentKey}`}
                aria-hidden="true"
                className={`size-2 shrink-0 rounded-full bg-status-running ${turn.status === 'Running' ? 'motion-safe:animate-pulse' : ''}`}
              />
            ) : (
              renderAgentStatusIndicator(failedAs === 'not_run' ? 'Pending' : exec.status)
            )}
          </div>
          <AgentRowFacts
            facts={facts}
            compact={isLoopVariant}
            live={liveInvocationId === undefined ? undefined : { sessionId: turn.session_id, invocationId: liveInvocationId, cards: data.live?.cards ?? [], shownCardIds: working?.cards.slice(0, MAX_CARD_CHIPS).map((card) => card.id) }}
            testId={`graph-agent-facts-${turn.id}-${agentKey}`}
          />
          {ownFailure !== null ? (
            saidByStep ? null : <FailureReasonLine failure={ownFailure} testId={`graph-agent-reason-${turn.id}-${agentKey}`} className="mt-0.5 text-4xs" />
          ) : failedAs === 'not_run' ? (
            <span data-testid={`graph-agent-reason-${turn.id}-${agentKey}`} title={t('failure.agent.notRun')} className="mt-0.5 block truncate text-4xs text-current/70">
              {t('failure.agent.notRunLabel')}
            </span>
          ) : null}
          {insideInvocationId !== undefined ? <InsideNodeMark key={insideInvocationId} sessionId={turn.session_id} invocationId={insideInvocationId} nodeLabel={t('graph.agentInTurn', { agent: exec.agent_name, turn: turn.title })} testId={`graph-inside-${turn.id}-${agentKey}`} recorded={insideRecorded} running={liveInvocationId !== undefined} /> : null}
          {offRound ? (
            <span {...part('pill', { tone: 'neutral' })} data-testid={`graph-agent-off-round-${turn.id}-${agentKey}`} className="mt-0.5 inline-flex rounded-sm bg-muted px-1 py-px text-4xs text-muted-foreground">{t('graph.noCardThisRound')}</span>
          ) : null}
          {working !== undefined ? renderActiveCards(working, `${turn.id}-${agentKey}`) : null}
          {queueAhead?.[agentKey] !== undefined ? (
            <div data-testid={`graph-agent-queue-${turn.id}-${agentKey}`} className="mt-0.5 flex items-center gap-1 text-4xs text-current/70">
              <Icon name="clock" className="h-2.5 w-2.5 shrink-0" />
              <span className="truncate tabular-nums">{t('graph.queue', { n: queueAhead[agentKey] })}</span>
            </div>
          ) : null}
          {/* A narrow row keeps Inspect on the talking line's row; a full row has it beside the name. */}
          {isLoopVariant && (talkingLine !== null || inspectButton !== null) ? (
            <div className="mt-1 flex flex-wrap items-center justify-between gap-1 text-4xs">
              {talkingLine ?? <span />}
              {inspectButton}
            </div>
          ) : !isLoopVariant && talkingLine !== null ? (
            <div className="mt-1 flex min-w-0">{talkingLine}</div>
          ) : null}
          {showCanTalkFooter ? (
            <div
              data-testid={`graph-agent-can-talk-${turn.id}-${agentKey}`}
              data-consult-active={isConsultActive ? 'true' : undefined}
              className="mt-1.5 flex flex-wrap items-center gap-1"
            >
              <span className="inline-flex shrink-0 items-center gap-0.5 text-4xs font-medium text-status-accent">
                <Icon name="message-circle" className="h-2.5 w-2.5 shrink-0" />
                {!isLoopVariant ? <span>{t('graph.canTalk')}</span> : null}
              </span>
              {execConsultTargets.map((target) => {
                const isFirstOccurrence =
                  !renderedChipTargetsInTurn.has(target);
                renderedChipTargetsInTurn.add(target);
                const chipTestId = isFirstOccurrence
                  ? `graph-turn-consult-chip-${turn.id}-${target}`
                  : `graph-turn-consult-chip-${turn.id}-${agentKey}-${target}`;
                const isMatchedTarget =
                  globalSelectedAgentName !== null &&
                  globalSelectedAgentName.trim() === target;
                const isTargetActive = consultInfo?.activeTargets.includes(target) === true;
                const talkConversation = findTalkLineConversation(
                  consultConversations,
                  [exec.agent_id ?? '', exec.agent_name, agentKey],
                  target,
                  labelFor,
                );
                return (
                  <button
                    key={target}
                    type="button"
                    {...part('chip', { tone: 'accent', state: { selected: isTargetActive || isMatchedTarget } })}
                    data-testid={chipTestId}
                    data-consult-active={isTargetActive ? 'true' : undefined}
                    title={t('graph.jumpTo', { name: target })}
                    onClick={(e) => {
                      e.stopPropagation();
                      data.onJumpToConsultTarget?.(turn.id, target);
                    }}
                    onKeyDown={(e) => {
                      if (e.key === 'Enter' || e.key === ' ') {
                        e.preventDefault();
                        e.stopPropagation();
                        data.onJumpToConsultTarget?.(turn.id, target);
                      }
                    }}
                    className={`inline-flex max-w-[132px] cursor-pointer items-center gap-1 rounded-full px-1.5 py-px text-4xs font-medium transition-colors ${
                      isTargetActive
                        ? 'bg-status-accent/20 text-status-accent ring-1 ring-status-accent'
                        : isMatchedTarget
                          ? 'bg-status-accent/15 text-status-accent ring-1 ring-status-accent/50'
                          : 'bg-status-accent/10 text-card-foreground hover:bg-status-accent/18'
                    }`}
                  >
                    <span
                      aria-hidden="true"
                      className={`h-1 w-1 shrink-0 rounded-full bg-status-accent ${isTargetActive ? 'motion-safe:animate-pulse' : ''}`}
                    />
                    <span className="truncate">{target}</span>
                    {talkConversation !== null ? (
                      <ConversationCounter
                        conversation={talkConversation}
                        testId={`${chipTestId}-counter`}
                      />
                    ) : null}
                  </button>
                );
              })}
            </div>
          ) : null}
        </div>
      );
    };

    return (
      <div
        role="button"
        tabIndex={0}
        data-testid={`graph-node-${turn.id}`}
        data-selected={highlighted ? 'true' : 'false'}
        style={{ width: GRAPH_TURN_CARD_WIDTH }}
        onClick={() => {
          data.onInspect(turn.id);
        }}
        onKeyDown={(e) => {
          if (e.key === 'Enter' || e.key === ' ') {
            e.preventDefault();
            data.onInspect(turn.id);
          }
        }}
        className={`relative cursor-pointer text-left transition-opacity ${dimmed ? 'opacity-40' : 'opacity-100'}`}
      >
        <Handle
          type="target"
          position={Position.Left}
          id="in"
          className="!h-2 !w-2 !border-port-border !bg-port-bg"
        />
        <Handle
          type="target"
          position={Position.Bottom}
          id="loop-in"
          style={{ left: '16%' }}
          className="!h-2 !w-2 !border-port-border !bg-port-bg"
        />
        <Handle
          type="target"
          position={Position.Bottom}
          id="talk-in"
          style={{ left: '32%' }}
          className="!h-2 !w-2 !border-status-accent/60 !bg-status-accent/40"
        />
        {/* The whole card turns over on its button; the handles stay outside both faces, and the
            back takes the front's height (at least the least step card height, so a one-agent
            step's back has room), so nothing on the canvas moves. */}
        <FlipCard
          turned={turnedCards?.ids.has(turn.id) === true}
          minHeight={STEP_CARD_MIN_HEIGHT}
          onTurnedChange={(next) => { turnedCards?.setTurned(turn.id, next); }}
          label={turn.title}
          faceClassName={`prometheon-node-card rounded-xl border p-3 text-card-foreground ${getTurnHeatBorder(turn, heatMode, heatRatio, highlighted)}`}
          faceAttributes={{ 'data-selected': highlighted ? 'true' : 'false' }}
          testId={`graph-card-${turn.id}`}
          front={<>
        <div className="flex items-center justify-between gap-2">
          <div className="flex min-w-0 items-center gap-1.5">
            {renderTurnHeaderIcon(turn.status, `graph-turn-status-${turn.id}`)}
            <span className="truncate text-xs font-semibold text-card-foreground">
              {turn.title}
            </span>
          </div>
          {data.waitingToResume ? (
            <span
              data-testid={`graph-waiting-${turn.id}`}
              className="shrink-0 rounded-sm bg-status-warning/14 px-1.5 py-0.5 text-3xs font-medium text-status-warning"
            >
              {t('board.waitingToResume')}
            </span>
          ) : (
            <span className="shrink-0 text-3xs text-muted-foreground">
              {formatTurnStatusLabel(turn.status)}
            </span>
          )}
        </div>

        {/* The step's one line: its round past the first, progress, time and tokens; its declared output on the right. */}
        <div className="mt-1 flex min-w-0 items-center justify-between gap-2 text-3xs text-muted-foreground">
          <span data-testid={`graph-turn-figures-${turn.id}`} className="min-w-0 truncate tabular-nums">
            {turn.round > 1 ? `${t('session.round', { round: turn.round })} · ` : ''}
            {turn.agents.length > 0
              ? `${String(doneAgents)}/${String(turn.agents.length)}`
              : turn.output_spec.requirement}
            {turn.duration_ms > 0
              ? ` · ${formatDurationCompact(turn.duration_ms)}`
              : ''}
            {totalTokens > 0 ? ` · ${t('ui.tokens.total', { count: formatTokensCompact(totalTokens) })}` : ''}
            {data.conversationNow != null ? ` · ${t('session.conversationTurn', { now: data.conversationNow.now, total: data.conversationNow.total })}` : ''}
          </span>
          {data.outputLabel != null ? (
            <span data-testid={`graph-turn-output-${turn.id}`} title={t('graph.stepOutput', { output: data.outputLabel })} className="min-w-0 max-w-[55%] truncate font-mono">
              {`→ ${data.outputLabel}`}
            </span>
          ) : null}
        </div>
        {turn.status === 'Failed' && turn.failure != null ? (
          <FailureReasonLine failure={turn.failure} testId={`graph-turn-reason-${turn.id}`} className="mt-0.5 text-3xs" />
        ) : null}

        {waitsForPerson ? (
          <div {...part('well')} data-testid={`graph-gate-${turn.id}`} className="mt-2.5 flex items-center justify-between gap-2 rounded-md bg-secondary/70 px-2.5 py-2 text-2xs text-secondary-foreground">
            <div className="flex items-center gap-2">
              <Icon name="user" className="h-3.5 w-3.5 text-status-warning" />
              <span>{t(data.needsYou ? 'palette.needsYou' : 'graph.waitsForYou')}</span>
            </div>
            <StatusIndicator shape="blocked" />
          </div>
        ) : hasLoop ? (
          <div {...part('loop-frame')} className="mt-2.5 rounded-lg border border-dashed border-border-strong bg-muted/50 p-2.5">
            <div className="mb-2 flex items-center justify-between gap-2 text-3xs">
              <div className="flex items-center gap-1.5 font-medium text-card-foreground">
                <Icon name="repeat" className="h-3 w-3 text-status-warning" />
                <span>{turn.loop_label}</span>
                {turn.status === 'Done' ? (
                  <Icon name="check-circle-2" className="h-3 w-3 text-status-success" />
                ) : null}
              </div>
              <span className="text-4xs tabular-nums text-muted-foreground">
                {turn.status === 'Done'
                  ? t('graph.doneCount', { done: doneAgents, total: turn.agents.length })
                  : formatTurnStatusLabel(turn.status)}
              </span>
            </div>
            <div className="flex items-center gap-0.5">
              <div
                {...part('card')}
                data-testid={`session-graph-loop-router-${turn.id}`}
                className="flex shrink-0 items-center gap-0.5 rounded-md bg-card px-1.5 py-1 text-3xs font-medium text-card-foreground shadow-card"
              >
                <Icon name="repeat" className="h-2.5 w-2.5 text-muted-foreground" />
                <Icon name="play" className="h-2.5 w-2.5 text-foreground" />
                <span className="ml-0.5">{t('inspector.kind.Router')}</span>
              </div>
              {workers.length + codeNodes.length > 0 ? (
                <>
                  <LoopConnectorSvg
                    mode={workers.length + codeNodes.length > 1 ? 'fork' : 'straight'}
                  />
                  <div
                    data-testid={`session-graph-loop-workers-${turn.id}`}
                    className="flex min-w-0 flex-1 flex-col gap-1.5"
                  >
                    {workers.map((exec) => renderAgentCardButton(exec, 'loop'))}
                    {codeNodes.map((code) => <SessionGraphCodeRow key={code.view.node_id} view={code.view} turnId={turn.id} timeoutSecs={code.timeoutSecs} compact />)}
                  </div>
                </>
              ) : (
                <span className="ml-2 text-3xs text-muted-foreground">
                  {t('graph.noAgents')}
                </span>
              )}
              {verifiers.length > 0 ? (
                <>
                  <LoopConnectorSvg
                    mode={workers.length > 1 ? 'merge' : 'straight'}
                  />
                  <div
                    data-testid={`session-graph-loop-verifiers-${turn.id}`}
                    className="flex w-[88px] shrink-0 flex-col gap-1.5"
                  >
                    {verifiers.map((exec) =>
                      renderAgentCardButton(exec, 'loop'),
                    )}
                  </div>
                </>
              ) : null}
            </div>
          </div>
        ) : (
          <div className="mt-2.5 space-y-1.5">
            {turn.agents.map((exec) => renderAgentCardButton(exec, 'standard'))}
            {codeNodes.map((code) => <SessionGraphCodeRow key={code.view.node_id} view={code.view} turnId={turn.id} timeoutSecs={code.timeoutSecs} compact={false} />)}
          </div>
        )}
        {/* A gate the step has but does not wait at yet follows its agents: one line. */}
        {personCue === 'needs-line' ? (
          <div data-testid={`graph-needs-you-note-${turn.id}`} className="mt-2 flex items-center gap-1.5 text-3xs text-status-warning">
            <Icon name="user" aria-hidden="true" className="h-3 w-3 shrink-0" />
            <span className="truncate">{t('palette.needsYou')}</span>
          </div>
        ) : personCue === 'auto-gate' ? (
          <div data-testid={`graph-auto-gate-${turn.id}`} className="mt-2 flex items-center gap-1.5 text-3xs text-status-warning">
            <Icon name="diamond" aria-hidden="true" className="h-3 w-3 shrink-0 fill-status-warning/25" />
            <span className="truncate">{t('graph.autoGate')}</span>
          </div>
        ) : personCue === 'asks-line' ? (
          <div data-testid={`graph-gate-note-${turn.id}`} className="mt-2 flex items-center gap-1.5 text-3xs text-muted-foreground">
            <Icon name="user" aria-hidden="true" className="h-3 w-3 shrink-0" />
            <span className="truncate">{t('graph.asksYou')}</span>
          </div>
        ) : null}

        {data.handovers !== undefined && data.handovers.length > 0 ? (
          <div className="mt-2 flex flex-wrap gap-1">
            {data.handovers.map((chip) => (
              <button
                key={chip.childSessionId}
                type="button"
                {...part('chip', { tone: 'neutral' })}
                data-testid={`graph-handover-chip-${chip.childSessionId}`}
                title={t('graph.handedBack', { name: chip.label })}
                onClick={(e) => { e.stopPropagation(); data.onOpenHandover?.(chip.childSessionId); }}
                className="nodrag inline-flex h-5 max-w-full cursor-pointer items-center gap-1 rounded-sm bg-secondary px-1.5 text-3xs font-medium text-secondary-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
              >
                <span aria-hidden="true">⇢</span>
                <span className="truncate">{t('graph.handover', { name: chip.label })}</span>
                {chip.status === 'stopped' ? <span className="text-status-warning">{t('graph.stopped')}</span> : null}
              </button>
            ))}
          </div>
        ) : null}
          </>}
          renderBack={() => (
            <StepCardBack
              {...stepCardBackFromTurn(turn, (_exec, key) => {
                const facts = data.agentFacts?.[key];
                const totals = data.agentTotals?.[key];
                return {
                  ...(totals !== undefined ? { durationMs: totals.durationMs, tokensIn: totals.inputTokens, tokensOut: totals.outputTokens } : {}),
                  ...(facts?.cli != null ? { cli: facts.cli } : {}),
                  ...(facts?.model != null ? { model: facts.model } : {}),
                  ...(facts?.effort != null ? { effort: facts.effort } : {}),
                  ...(facts !== undefined ? { tries: facts.tries } : {}),
                  invocationId: data.live?.invocations[key] ?? agentConsults?.[key]?.invocationId,
                  running: data.live?.invocations[key] !== undefined,
                  subAgents: { count: agentConsults?.[key]?.subAgentCount, failed: agentConsults?.[key]?.subAgentsFailed },
                };
              })}
              talk={data.talk}
              onOpenTalk={data.onOpenTalk === undefined ? undefined : () => { data.onOpenTalk?.(turn.id); }}
            />
          )}
        />
        <Handle
          type="source"
          position={Position.Right}
          id="out"
          className="!h-2 !w-2 !border-port-border !bg-port-bg"
        />
        <Handle
          type="source"
          position={Position.Bottom}
          id="talk-out"
          style={{ left: '68%' }}
          className="!h-2 !w-2 !border-status-accent/60 !bg-status-accent/40"
        />
        <Handle
          type="source"
          position={Position.Bottom}
          id="loop-out"
          style={{ left: '84%' }}
          className="!h-2 !w-2 !border-port-border !bg-port-bg"
        />
      </div>
    );
  },
);

/** Chips shown on one agent before the rest are counted as '+N'. */
const MAX_CARD_CHIPS = 4;

function sentBackWords(times: number): string {
  if (times <= 0) return '';
  return trNow(times === 1 ? 'graph.sentBack.one' : 'graph.sentBack.other', { n: times });
}

function renderActiveCards(working: ActiveAgentCards, key: string): ReactElement {
  const more = working.cards.length - MAX_CARD_CHIPS;
  return (
    <div data-testid={`graph-agent-cards-${key}`} className="mt-1 flex flex-wrap items-center gap-1 text-4xs text-current/70">
      <span data-testid={`graph-agent-card-count-${key}`}>
        <span className="tabular-nums">{trNow(working.cards.length === 1 ? 'graph.cards.one' : 'plan.chainCards', { n: working.cards.length })}</span>
      </span>
      {working.cards.slice(0, MAX_CARD_CHIPS).map((card) => (
        <span
          key={card.id}
          data-testid={`graph-card-chip-${card.code}`}
          title={`${card.code}${card.max_iterations > 1 ? trNow('graph.loopOf', { n: card.iteration, max: card.max_iterations }) : ''}${sentBackWords(card.sent_back_count)}`}
          className="inline-flex items-center gap-0.5 rounded-sm bg-status-running/10 px-1 py-px font-mono tabular-nums text-current"
        >
          {card.code}{card.max_iterations > 1 ? ` ${String(card.iteration)}/${String(card.max_iterations)}` : ''}
          {card.sent_back_count > 0 ? (
            <span data-testid={`graph-card-sent-back-${card.code}`} className="inline-flex items-center text-status-warning">
              <Icon name="corner-up-left" aria-label={trNow('board.sendBack.done')} className="h-2.5 w-2.5" />
              {String(card.sent_back_count)}
            </span>
          ) : null}
        </span>
      ))}
      {more > 0 ? <span className="tabular-nums">+{String(more)}</span> : null}
    </div>
  );
}

// A running agent's invocation that runs now, by any of its names in this turn, from the store's running list.
function liveInvocationsOf(turn: SessionTurn, aliases: ReadonlyMap<string, ReadonlySet<string>> | undefined, running: readonly RunningInvocation[]): Readonly<Record<string, string>> {
  return Object.fromEntries(turn.agents.flatMap((exec) => {
    const key = resolveTurnAgentKey(exec), refs = aliases?.get(key);
    const id = exec.status === 'Running' && refs !== undefined ? runningInvocationOf(running, { turnId: turn.id, refs }) : null;
    return id !== null ? [[key, id] as const] : [];
  }));
}

const GRAPH_NODE_TYPES: NodeTypes = {
  'graph-terminal': GraphTerminalNode,
  'graph-turn': GraphTurnNode,
  'prometheon-subflow-frame': SubFlowFrameFlowNodeView,
};

function findTurnForConsultTarget(
  turns: readonly SessionTurn[],
  currentTurn: SessionTurn,
  targetName: string,
): { readonly turn: SessionTurn; readonly agent: TurnAgentExecution } | null {
  const afterTurns = turns.filter(
    (t) => t.order_index > currentTurn.order_index,
  );
  for (const turn of afterTurns) {
    const found = turn.agents.find((a) => a.agent_name === targetName);
    if (found !== undefined) {
      return { turn, agent: found };
    }
  }
  for (const turn of turns) {
    const found = turn.agents.find((a) => a.agent_name === targetName);
    if (found !== undefined) {
      return { turn, agent: found };
    }
  }
  return null;
}

type FlowAgentBinding = NonNullable<NonNullable<Session['launch_snapshot']>['flow']['agents']>[number];

interface TurnExecLookup {
  readonly byAgentId: ReadonlyMap<string, string>;
  readonly byAgentName: ReadonlyMap<string, string>;
}

function buildTurnExecLookup(turn: SessionTurn): TurnExecLookup {
  const byAgentId = new Map<string, string>();
  const byAgentName = new Map<string, string>();
  for (const exec of turn.agents) {
    const key = resolveTurnAgentKey(exec);
    if (exec.agent_id != null && !byAgentId.has(exec.agent_id)) {
      byAgentId.set(exec.agent_id, key);
    }
    if (!byAgentName.has(exec.agent_name)) {
      byAgentName.set(exec.agent_name, key);
    }
  }
  return { byAgentId, byAgentName };
}

function resolveAgentKeyFromBinding(
  binding: FlowAgentBinding | undefined,
  turn: SessionTurn,
  execLookup: TurnExecLookup,
): string | null {
  if (binding === undefined) return null;
  if ((binding.turn_id ?? null) !== null && (turn.step_id ?? null) !== null && binding.turn_id !== turn.step_id) return null;
  return (binding.agent_id ?? null) !== null
    ? (execLookup.byAgentId.get(binding.agent_id ?? '') ?? null)
    : (execLookup.byAgentName.get(binding.label) ?? null);
}

/**
 * Which agents of a running turn wait for a place to run, and how many wait before each. A
 * queued node is found through the session's launched flow: its binding names the agent and
 * the step it belongs to.
 */
export function computeQueueAhead(
  session: Session,
  turn: SessionTurn,
  queued: readonly QueuedNode[],
): Readonly<Record<string, number>> | undefined {
  if (turn.status !== 'Running' || queued.length === 0) return undefined;
  const bindingByNodeId = new Map<string, FlowAgentBinding>();
  for (const b of session.launch_snapshot?.flow.agents ?? []) {
    if (!bindingByNodeId.has(b.node_id)) bindingByNodeId.set(b.node_id, b);
  }
  const execLookup = buildTurnExecLookup(turn);
  const ahead: Record<string, number> = {};
  for (const q of queued) {
    const key = resolveAgentKeyFromBinding(bindingByNodeId.get(q.nodeId), turn, execLookup);
    if (key !== null) ahead[key] = Math.max(0, q.position - 1);
  }
  return Object.keys(ahead).length > 0 ? ahead : undefined;
}

/** What one agent of a turn works on now: the cards the daemon names. */
export interface ActiveAgentCards {
  readonly cards: readonly SessionCard[];
}

/**
 * The cards each agent of a turn works on now, from the session's active nodes: a node is found
 * through the launched flow's binding (its agent and step), as for the queue above. A finished
 * or skipped turn works on nothing.
 */
export function computeActiveCards(session: Session, turn: SessionTurn): Readonly<Record<string, ActiveAgentCards>> | undefined {
  const active = session.active_nodes ?? [];
  if (active.length === 0 || turn.status === 'Done' || turn.status === 'Skipped') return undefined;
  const bindingByNodeId = new Map<string, FlowAgentBinding>();
  for (const b of session.launch_snapshot?.flow.agents ?? []) {
    if (!bindingByNodeId.has(b.node_id)) bindingByNodeId.set(b.node_id, b);
  }
  const execLookup = buildTurnExecLookup(turn);
  const idsByAgent = new Map<string, Set<string>>();
  for (const node of active) {
    const key = resolveAgentKeyFromBinding(bindingByNodeId.get(node.node_id), turn, execLookup);
    if (key === null) continue;
    let ids = idsByAgent.get(key);
    if (ids === undefined) {
      ids = new Set<string>();
      idsByAgent.set(key, ids);
    }
    for (const id of node.card_ids) ids.add(id);
  }
  if (idsByAgent.size === 0) return undefined;
  // Single O(C) pass preserving session.cards order per agent.
  const cardsByAgent = new Map<string, SessionCard[]>();
  for (const key of idsByAgent.keys()) cardsByAgent.set(key, []);
  for (const card of session.cards) {
    for (const [key, ids] of idsByAgent) {
      if (ids.has(card.id)) cardsByAgent.get(key)?.push(card);
    }
  }
  return Object.fromEntries([...cardsByAgent].map(([key, cards]) => [key, { cards }]));
}

/**
 * The agents of a turn of the round's card step that no card of the round uses: their nodes,
 * found through the session's launched flow, are listed in `session.round_team.off_round_node_ids`.
 * Nothing is off the round while its cards are being chosen (`choosing`: a select gate is open).
 */
export function computeOffRoundAgentKeys(session: Session, turn: SessionTurn, choosing = false): ReadonlySet<string> | undefined {
  const team = session.round_team;
  if (choosing || team == null || team.off_round_node_ids.length === 0 || turn.round !== team.round) return undefined;
  const off = new Set(team.off_round_node_ids);
  const targetStepId = turn.step_id ?? null;
  const byAgentId = new Map<string, FlowAgentBinding[]>();
  const byLabel = new Map<string, FlowAgentBinding[]>();
  for (const b of session.launch_snapshot?.flow.agents ?? []) {
    if ((b.turn_id ?? null) !== targetStepId) continue;
    if (b.agent_id != null) {
      let list = byAgentId.get(b.agent_id);
      if (list === undefined) { list = []; byAgentId.set(b.agent_id, list); }
      list.push(b);
    } else {
      let list = byLabel.get(b.label);
      if (list === undefined) { list = []; byLabel.set(b.label, list); }
      list.push(b);
    }
  }
  // An agent on several nodes of the step is off the round only when every one of them is.
  const keys: string[] = [];
  for (const exec of turn.agents) {
    const matchedById = exec.agent_id != null ? byAgentId.get(exec.agent_id) : undefined;
    const matchedByLabel = byLabel.get(exec.agent_name);
    const total = (matchedById?.length ?? 0) + (matchedByLabel?.length ?? 0);
    if (
      total > 0 &&
      (matchedById === undefined || matchedById.every((b) => off.has(b.node_id))) &&
      (matchedByLabel === undefined || matchedByLabel.every((b) => off.has(b.node_id)))
    ) {
      keys.push(resolveTurnAgentKey(exec));
    }
  }
  return keys.length > 0 ? new Set(keys) : undefined;
}

interface LiveConsultRecord { readonly dedupKey: string; readonly conversationId: string; readonly sender: NodeId; readonly recipient: NodeId; readonly kind: 'question' | 'answer'; readonly turnId?: TurnId | null | undefined; readonly preview?: string | undefined; }
interface LiveConsultStreamState { readonly sessionId: SessionId; readonly active: readonly ActiveConsult[]; readonly records: readonly LiveConsultRecord[]; readonly invocationIdsByRef: Readonly<Record<string, string>>; }
interface TurnAgentMatch { readonly turn: SessionTurn; readonly exec: TurnAgentExecution; readonly agentKey: string; }

const EMPTY_STREAM_STATE = (sessionId: SessionId): LiveConsultStreamState => ({ sessionId, active: [], records: [], invocationIdsByRef: {} });
const pairIdOf = (a: string, b: string): string => (a <= b ? `${a}|${b}` : `${b}|${a}`);
const NO_HARNESS_NAMES: ReadonlyMap<string, string> = new Map();
/** What one agent of a step said with one peer: the questions both ways, the last answer, and when. */
interface TalkTally { readonly peer: TalkPeer; readonly questions: number; readonly answers: number; readonly lastAnswer?: string; readonly at: number }
const talkPeerOf = (m: TurnAgentMatch): TalkPeer => ({ agentId: m.exec.agent_id ?? undefined, name: m.exec.agent_name });
/** The first words of what an agent said, on one line, as long as a live event's `preview` (240 characters). */
const firstWords = (text: string): string => text.trim().replace(/\s+/g, ' ').slice(0, 240);
const readStr = (rec: Readonly<Record<string, unknown>>, key: string): string | null => { const v = rec[key]; return typeof v === 'string' && v.trim().length > 0 ? v.trim() : null; };
const makeTalkEdge = (src: TurnId, dst: TurnId, active: boolean, skin: GraphSkin): Edge => ({
  id: `talk-${src}-${dst}`, type: 'default', source: `graph-turn-${src}`, sourceHandle: 'talk-out', target: `graph-turn-${dst}`, targetHandle: 'talk-in',
  ...(active ? { animated: true } : {}), className: active ? 'graph-talk-line-edge graph-talk-line-active' : 'graph-talk-line-edge',
  style: strokeProps(active ? skin.session.talk.active : skin.session.talk.idle),
  data: active ? { isTalkLine: true, consultActive: true } : { isTalkLine: true },
});

export interface NodeSize { readonly width: number; readonly height: number }

const EMPTY_NODE_POSITIONS: ReadonlyMap<string, NodePosition> = new Map();
const EMPTY_NODE_SIZES: ReadonlyMap<string, NodeSize> = new Map();

/** The measured sizes after `changes`, by node id; `prev` itself when none changed. */
export function keepMeasuredSizes(prev: ReadonlyMap<string, NodeSize>, changes: readonly NodeChange<SessionGraphFlowNode>[]): ReadonlyMap<string, NodeSize> {
  let next: Map<string, NodeSize> | null = null;
  for (const change of changes) {
    if (change.type === 'remove') {
      if ((next ?? prev).has(change.id)) {
        next ??= new Map(prev);
        next.delete(change.id);
      }
      continue;
    }
    if (change.type !== 'dimensions' || change.dimensions === undefined) continue;
    const { width, height } = change.dimensions, old = (next ?? prev).get(change.id);
    if (old !== undefined && old.width === width && old.height === height) continue;
    next ??= new Map(prev);
    next.set(change.id, { width, height });
  }
  return next ?? prev;
}

/** The topology's nodes with the positions dragged and the sizes measured: a rebuilt node without its size stays hidden until it is measured again. */
export function withKeptLayout(nodes: readonly SessionGraphFlowNode[], positions: ReadonlyMap<string, NodePosition>, sizes: ReadonlyMap<string, NodeSize>): SessionGraphFlowNode[] {
  return nodes.map((node) => {
    const position = positions.get(node.id), measured = sizes.get(node.id);
    if (position === undefined && measured === undefined) return node;
    return { ...node, ...(position === undefined ? {} : { position }), ...(measured === undefined ? {} : { measured }) };
  });
}

/**
 * The consults asked now, from what is stored: a view opened late or reloaded saw no question go
 * by, so a question with no answer yet whose recipient runs a consult now is one.
 */
export function consultsAskedNow(messages: readonly AgentMessageRecord[], running: readonly RunningInvocation[]): ActiveConsult[] {
  const thread = (m: AgentMessageRecord): string => `${m.conversation_id}|${m.thread_id}`;
  const answered = new Set<string>();
  for (const m of messages) {
    if (m.kind === 'answer') answered.add(thread(m));
  }
  const consultByNodeId = new Map<string, RunningInvocation>();
  for (const r of running) {
    if (r.kind === 'consult' && r.nodeId !== null && !consultByNodeId.has(r.nodeId)) {
      consultByNodeId.set(r.nodeId, r);
    }
  }
  const out: ActiveConsult[] = [];
  for (const m of messages) {
    if (m.kind !== 'question' || answered.has(thread(m))) continue;
    const consult = consultByNodeId.get(m.recipient);
    if (consult === undefined) continue;
    const preview = firstWords(m.content);
    out.push({
      key: m.thread_id, conversationId: m.conversation_id, threadId: m.thread_id, fromNode: m.sender, toNode: m.recipient,
      consultInvocationId: consult.invocationId, ...(consult.turnId === null ? {} : { turnId: consult.turnId }),
      ...(m.invocation_id == null ? {} : { fromInvocationId: m.invocation_id }),
      ...(preview.length > 0 ? { preview } : {}),
    });
  }
  return out;
}

function applyConsultStreamFrame(prev: LiveConsultStreamState, frame: DurableEventFrame): LiveConsultStreamState {
  if (frame.stream !== 'session') return prev;
  const ev = frame.event, kind = frame.eventType;
  if (kind === 'consult_asked' || kind === 'consult.asked') {
    const fromNode = readStr(ev, 'from_node'), toNode = readStr(ev, 'to_node');
    if (fromNode === null || toNode === null) return prev;
    const conversationId = readStr(ev, 'conversation_id') ?? '', threadId = readStr(ev, 'thread_id') ?? '';
    const fromInv = readStr(ev, 'from_invocation_id') ?? frame.invocation_id, consultInv = readStr(ev, 'consult_invocation_id');
    const preview = readStr(ev, 'preview');
    const key = threadId.length > 0 ? threadId : `${conversationId}:${pairIdOf(fromNode, toNode)}`;
    const dedupKey = threadId.length > 0 ? `${conversationId}|${threadId}|question` : `seq:${String(frame.seq)}|question`;
    const item: ActiveConsult = { key, conversationId, threadId, fromNode, toNode, ...(frame.turn_id !== null ? { turnId: frame.turn_id } : {}), ...(fromInv !== null ? { fromInvocationId: fromInv } : {}), ...(consultInv !== null ? { consultInvocationId: consultInv } : {}), ...(preview !== null ? { preview: firstWords(preview) } : {}) };
    const records = prev.records.some((r) => r.dedupKey === dedupKey) ? prev.records : [...prev.records, { dedupKey, conversationId, sender: fromNode, recipient: toNode, kind: 'question' as const, ...(frame.turn_id !== null ? { turnId: frame.turn_id } : {}), ...(preview !== null ? { preview: firstWords(preview) } : {}) }];
    const invocationIdsByRef: Record<string, string> = { ...prev.invocationIdsByRef, ...(fromInv !== null ? { [fromNode]: fromInv } : {}), ...(consultInv !== null ? { [toNode]: consultInv } : {}) };
    return { ...prev, active: [...prev.active.filter((c) => c.key !== key), item], records, invocationIdsByRef };
  }
  if (kind === 'consult_answered' || kind === 'consult.answered') {
    const fromNode = readStr(ev, 'from_node'), toNode = readStr(ev, 'to_node');
    const conversationId = readStr(ev, 'conversation_id') ?? '', threadId = readStr(ev, 'thread_id') ?? '';
    const consultInv = readStr(ev, 'consult_invocation_id') ?? frame.invocation_id;
    const active = prev.active.filter((c) => !((threadId.length > 0 && c.threadId === threadId) || (fromNode !== null && toNode !== null && (conversationId.length === 0 || c.conversationId === conversationId) && pairIdOf(c.fromNode, c.toNode) === pairIdOf(fromNode, toNode))));
    const dedupKey = threadId.length > 0 ? `${conversationId}|${threadId}|answer` : `seq:${String(frame.seq)}|answer`;
    const answerPreview = readStr(ev, 'preview');
    const records = fromNode !== null && toNode !== null && !prev.records.some((r) => r.dedupKey === dedupKey)
      ? [...prev.records, { dedupKey, conversationId, sender: fromNode, recipient: toNode, kind: 'answer' as const, ...(frame.turn_id !== null ? { turnId: frame.turn_id } : {}), ...(answerPreview !== null ? { preview: firstWords(answerPreview) } : {}) }] : prev.records;
    return { ...prev, active, records, invocationIdsByRef: consultInv !== null && fromNode !== null ? { ...prev.invocationIdsByRef, [fromNode]: consultInv } : prev.invocationIdsByRef };
  }
  if (kind === 'invocation_finished') {
    const invId = readStr(ev, 'invocation_id') ?? frame.invocation_id;
    if (invId === null) return prev;
    return { ...prev, active: prev.active.filter((c) => c.consultInvocationId !== invId && c.fromInvocationId !== invId) };
  }
  return prev;
}

interface OrderedRefId {
  readonly id: string;
  readonly order: number;
}

const EMPTY_TURN_AGENT_MATCHES: readonly TurnAgentMatch[] = Object.freeze([]);

function buildTurnAgentAliases(session: Session, conversations: readonly ConversationRecord[]): ReadonlyMap<TurnId, ReadonlyMap<string, ReadonlySet<string>>> {
  const bindingsByAgentId = new Map<string, FlowAgentBinding[]>();
  const bindingsByLabel = new Map<string, FlowAgentBinding[]>();
  for (const b of session.launch_snapshot?.flow.agents ?? []) {
    if (b.agent_id != null) {
      let list = bindingsByAgentId.get(b.agent_id);
      if (list === undefined) { list = []; bindingsByAgentId.set(b.agent_id, list); }
      list.push(b);
    } else {
      let list = bindingsByLabel.get(b.label);
      if (list === undefined) { list = []; bindingsByLabel.set(b.label, list); }
      list.push(b);
    }
  }
  const convNodesByAgentId = new Map<string, Array<{ readonly stepId: string | null; readonly nodeId: string }>>();
  const pushConvNode = (agentId: string | null | undefined, stepId: string | null | undefined, nodeId: string): void => {
    if (agentId == null) return;
    let list = convNodesByAgentId.get(agentId);
    if (list === undefined) { list = []; convNodesByAgentId.set(agentId, list); }
    list.push({ stepId: stepId ?? null, nodeId });
  };
  for (const c of conversations) {
    pushConvNode(c.from_agent_id, c.step_id, c.from_node);
    pushConvNode(c.to_agent_id, c.step_id, c.to_node);
  }

  return new Map(session.turns.map((turn) => [turn.id, new Map(turn.agents.map((exec) => {
    const agentKey = resolveTurnAgentKey(exec), aliases = new Set<string>([agentKey]);
    if (exec.agent_id != null && exec.agent_id.trim().length > 0) aliases.add(exec.agent_id.trim());
    if (exec.agent_name.trim().length > 0) aliases.add(exec.agent_name.trim());
    const turnStepId = turn.step_id ?? null;
    const addMatchingBindings = (list: readonly FlowAgentBinding[] | undefined): void => {
      if (list === undefined) return;
      for (const b of list) {
        if ((b.turn_id ?? null) === null || turnStepId === null || b.turn_id === turnStepId) {
          aliases.add(b.node_id);
        }
      }
    };
    if (exec.agent_id != null) addMatchingBindings(bindingsByAgentId.get(exec.agent_id));
    addMatchingBindings(bindingsByLabel.get(exec.agent_name));
    if (exec.agent_id != null) {
      for (const entry of convNodesByAgentId.get(exec.agent_id) ?? []) {
        if (entry.stepId === null || entry.stepId === turn.id || (turnStepId !== null && entry.stepId === turnStepId)) {
          aliases.add(entry.nodeId);
        }
      }
    }
    return [agentKey, aliases] as const;
  }))]));
}

function buildMatchesByAlias(
  session: Session,
  aliasesByTurn: ReadonlyMap<TurnId, ReadonlyMap<string, ReadonlySet<string>>>,
): ReadonlyMap<string, readonly TurnAgentMatch[]> {
  const byAlias = new Map<string, TurnAgentMatch[]>();
  for (const turn of session.turns) {
    const turnAliases = aliasesByTurn.get(turn.id);
    if (turnAliases === undefined) continue;
    for (const exec of turn.agents) {
      const agentKey = resolveTurnAgentKey(exec);
      const aliases = turnAliases.get(agentKey);
      if (aliases === undefined) continue;
      const match: TurnAgentMatch = { turn, exec, agentKey };
      for (const alias of aliases) {
        let bucket = byAlias.get(alias);
        if (bucket === undefined) {
          bucket = [];
          byAlias.set(alias, bucket);
        }
        bucket.push(match);
      }
    }
  }
  return byAlias;
}

function resolveConsultPair(
  matchesByAlias: ReadonlyMap<string, readonly TurnAgentMatch[]>,
  conversationById: ReadonlyMap<string, ConversationRecord>,
  selectedTurnId: TurnId | null, fromNode: string, toNode: string, conversationId: string,
  eventTurnId?: TurnId | null,
): { readonly from: TurnAgentMatch | null; readonly to: TurnAgentMatch | null } {
  const conv = conversationById.get(conversationId);
  const fromMatches = matchesByAlias.get(fromNode) ?? EMPTY_TURN_AGENT_MATCHES;
  const toMatches = matchesByAlias.get(toNode) ?? EMPTY_TURN_AGENT_MATCHES;
  const stepMatch = (m: TurnAgentMatch): boolean => conv?.step_id != null && (m.turn.id === conv.step_id || m.turn.step_id === conv.step_id);
  const turnMatch = (m: TurnAgentMatch): boolean => eventTurnId != null && m.turn.id === eventTurnId;
  const coReside = fromMatches.some((f) => toMatches.some((t) => f.turn.id === t.turn.id));
  if (fromMatches.length > 0 && toMatches.length > 0) {
    let bestScore = -1, bestFrom: TurnAgentMatch | null = null, bestTo: TurnAgentMatch | null = null;
    for (const f of fromMatches) for (const t of toMatches) {
      const score = (turnMatch(f) ? 10 : 0) + (turnMatch(t) ? 10 : 0)
        + (f.exec.consult_targets.includes(t.exec.agent_name) || t.exec.consult_targets.includes(f.exec.agent_name) ? 4 : 0)
        + (stepMatch(f) ? 3 : 0) + (stepMatch(t) ? 3 : 0)
        + (coReside ? (f.turn.id === t.turn.id ? 3 : 0) : (f.turn.id !== t.turn.id && t.turn.order_index > f.turn.order_index ? 2 : 0))
        + (f.turn.id === selectedTurnId ? 1 : 0) + (t.turn.id === selectedTurnId ? 1 : 0);
      if (score > bestScore) { bestScore = score; bestFrom = f; bestTo = t; }
    }
    return { from: bestFrom, to: bestTo };
  }
  const pickOne = (list: readonly TurnAgentMatch[]): TurnAgentMatch | null => list.find(turnMatch) ?? list.find(stepMatch) ?? list.find((m) => m.turn.id === selectedTurnId) ?? list[0] ?? null;
  return { from: pickOne(fromMatches), to: pickOne(toMatches) };
}

function pickLatestRefId(
  aliases: ReadonlySet<string>,
  primary: ReadonlyMap<string, OrderedRefId> | undefined,
  secondary?: ReadonlyMap<string, OrderedRefId>,
): string | undefined {
  let best: OrderedRefId | undefined;
  for (const alias of aliases) {
    const a = primary?.get(alias);
    if (a !== undefined && (best === undefined || a.order > best.order)) best = a;
    const b = secondary?.get(alias);
    if (b !== undefined && (best === undefined || b.order > best.order)) best = b;
  }
  return best?.id;
}

export function buildSessionGraphTopology(params: {
  readonly session: Session;
  readonly filterMode: GraphFilterMode;
  readonly selectedTurnId: TurnId | null;
  readonly selectedAgentKey?: {
    readonly turnId: TurnId;
    readonly agentKey: string;
  } | null;
  readonly heatMode: HeatMode;
  readonly showTalkLines: boolean;
  readonly agents?: readonly AgentProfile[] | undefined;
  /** Conversations of the session, shown as counters on talk-line chips. */
  readonly selectedTurnConversations?: readonly ConversationRecord[] | undefined;
  readonly consultMessages?: readonly AgentMessageRecord[] | undefined;
  readonly liveConsultRecords?: readonly LiveConsultRecord[] | undefined;
  readonly activeConsults?: readonly ActiveConsult[] | undefined;
  readonly invocations?: readonly InvocationRecord[] | undefined;
  readonly liveInvocationIdsByRef?: Readonly<Record<string, string>> | undefined;
  /** The session's running invocations (the store's one source): the ones shown live. */
  readonly running?: readonly RunningInvocation[] | undefined;
  /** The open gates of the daemon; a turn one waits on shows "Needs you". */
  readonly gates?: readonly OpenGate[] | null | undefined;
  /** Nodes of the session waiting for a place to run, from its live events. */
  readonly queued?: readonly QueuedNode[] | undefined;
  /** The YOLO switches in force; missing means the ones the session keeps. */
  readonly yolo?: YoloConfig | undefined;
  readonly onInspect: (turnId: TurnId) => void;
  readonly onInspectAgent: (turnId: TurnId, agentKey: string) => void;
  readonly onInspectInvocation?: ((invocationId: string) => void) | undefined;
  readonly onJumpToConsultTarget?:
    | ((fromTurnId: TurnId, targetName: string) => void)
    | undefined;
  /** The paint; `BASE_GRAPH_SKIN` when not given. */
  readonly skin?: GraphSkin | undefined;
  /** CLI names by harness id (`GET /api/harnesses`), for the rows' `Claude Code · opus · high`. */
  readonly harnessNames?: ReadonlyMap<string, string> | undefined;
  /** Opens a step's talk (its talking lines' click). */
  readonly onOpenTalk?: ((turnId: TurnId) => void) | undefined;
}): GraphTopology {
  const {
    session,
    filterMode,
    selectedTurnId,
    selectedAgentKey = null,
    heatMode,
    showTalkLines,
    agents,
    selectedTurnConversations,
    consultMessages = [],
    liveConsultRecords = [],
    activeConsults = [],
    invocations = [],
    liveInvocationIdsByRef = {},
    running = [],
    gates,
    queued = [],
    yolo = sessionYoloSwitches(session),
    onInspect,
    onInspectAgent,
    onInspectInvocation,
    onJumpToConsultTarget,
    skin = BASE_GRAPH_SKIN,
    harnessNames = NO_HARNESS_NAMES,
    onOpenTalk,
  } = params;

  const conversations = selectedTurnConversations ?? [];
  const aliasesByTurn = buildTurnAgentAliases(session, conversations);
  const matchesByAlias = buildMatchesByAlias(session, aliasesByTurn);
  const conversationById = new Map<string, ConversationRecord>(conversations.map((c) => [c.id, c]));
  const consultInfoByTurn = new Map<TurnId, Record<string, { asked: number; answered: number; active: boolean; activeTargets: string[]; invocationId?: string; subAgentCount?: number; subAgentsFailed?: number; live?: LiveTalk; settled?: SettledTalk[] }>>();
  const ensureInfo = (turnId: TurnId, agentKey: string) => {
    const perTurn = consultInfoByTurn.get(turnId) ?? {};
    const entry = perTurn[agentKey] ?? { asked: 0, answered: 0, active: false, activeTargets: [] };
    perTurn[agentKey] = entry; consultInfoByTurn.set(turnId, perTurn); return entry;
  };
  const seenMsgKeys = new Set<string>();
  // Who talked with whom in each step, both sides, in the order the words were said: the rows' talking lines.
  const talkTallies = new Map<TurnId, Map<string, Map<string, TalkTally>>>();
  let talkSeq = 0;
  const talkByTurn = new Map<TurnId, StepBackTalkLine[]>();
  const tallyTalk = (self: TurnAgentMatch, peer: TurnAgentMatch, kind: 'question' | 'answer', text: string | undefined): void => {
    const peerKey = `${peer.turn.id}|${peer.agentKey}`;
    if (peerKey === `${self.turn.id}|${self.agentKey}`) return;
    let byAgent = talkTallies.get(self.turn.id);
    if (byAgent === undefined) { byAgent = new Map(); talkTallies.set(self.turn.id, byAgent); }
    let byPeer = byAgent.get(self.agentKey);
    if (byPeer === undefined) { byPeer = new Map(); byAgent.set(self.agentKey, byPeer); }
    const prev = byPeer.get(peerKey) ?? { peer: talkPeerOf(peer), questions: 0, answers: 0, at: talkSeq };
    const words = kind === 'answer' && text !== undefined ? firstWords(text) : '';
    byPeer.set(peerKey, {
      ...prev, at: talkSeq,
      ...(kind === 'question' ? { questions: prev.questions + 1 } : { answers: prev.answers + 1 }),
      ...(words.length > 0 ? { lastAnswer: words } : {}),
    });
  };
  const addCount = (dedupKey: string, convId: string, sender: NodeId, recipient: NodeId, kind: 'question' | 'answer', turnId?: TurnId | null, text?: string): void => {
    if (seenMsgKeys.has(dedupKey)) return;
    seenMsgKeys.add(dedupKey);
    talkSeq += 1;
    const pair = resolveConsultPair(matchesByAlias, conversationById, selectedTurnId, sender, recipient, convId, turnId);
    if (pair.from === null) return;
    const entry = ensureInfo(pair.from.turn.id, pair.from.agentKey);
    if (kind === 'question') entry.asked += 1; else entry.answered += 1;
    if (pair.to !== null) {
      tallyTalk(pair.from, pair.to, kind, text);
      tallyTalk(pair.to, pair.from, kind, text);
    }
    // The step's talk, for the back of its card: who said it (the sender), in the asker's step.
    const words = text === undefined ? '' : firstWords(text);
    const askerTurnId = kind === 'question' ? pair.from.turn.id : pair.to?.turn.id;
    if (words.length > 0 && askerTurnId !== undefined) {
      const lines = talkByTurn.get(askerTurnId) ?? [];
      lines.push({ id: dedupKey, speaker: talkPeerOf(pair.from), text: words });
      talkByTurn.set(askerTurnId, lines);
    }
  };
  const sortedMessages = [...consultMessages].sort((a, b) => a.created_at_utc_ms - b.created_at_utc_ms);
  for (const m of sortedMessages) addCount(`${m.conversation_id}|${m.thread_id}|${m.kind}`, m.conversation_id, m.sender, m.recipient, m.kind, undefined, m.content);
  for (const r of liveConsultRecords) addCount(r.dedupKey, r.conversationId, r.sender, r.recipient, r.kind, r.turnId, r.preview);
  for (const [turnId, byAgent] of talkTallies) {
    for (const [agentKey, byPeer] of byAgent) {
      ensureInfo(turnId, agentKey).settled = [...byPeer.values()].sort((a, b) => b.at - a.at).map((tally) => ({
        peer: tally.peer, questions: tally.questions > 0 ? tally.questions : tally.answers,
        ...(tally.lastAnswer !== undefined ? { lastAnswer: tally.lastAnswer } : {}),
      }));
    }
  }

  const activeEdgePairs = new Set<string>(), activeEdgeLinks: Array<{ readonly sourceTurnId: TurnId; readonly targetTurnId: TurnId }> = [];
  for (const c of activeConsults) {
    const pair = resolveConsultPair(matchesByAlias, conversationById, selectedTurnId, c.fromNode, c.toNode, c.conversationId, c.turnId);
    for (const [self, peer] of [[pair.from, pair.to], [pair.to, pair.from]] as const) {
      if (self === null) continue;
      const info = ensureInfo(self.turn.id, self.agentKey);
      info.active = true;
      if (peer !== null && !info.activeTargets.includes(peer.exec.agent_name)) info.activeTargets.push(peer.exec.agent_name);
    }
    if (pair.from !== null && pair.to !== null) {
      const preview = c.preview === undefined ? {} : { preview: c.preview };
      ensureInfo(pair.from.turn.id, pair.from.agentKey).live = { role: 'asks', peer: talkPeerOf(pair.to), ...preview };
      ensureInfo(pair.to.turn.id, pair.to.agentKey).live = { role: 'answers', peer: talkPeerOf(pair.from), ...preview };
    }
    if (pair.from !== null && pair.to !== null && pair.from.turn.id !== pair.to.turn.id) {
      const pid = pairIdOf(pair.from.turn.id, pair.to.turn.id);
      if (!activeEdgePairs.has(pid)) { activeEdgePairs.add(pid); activeEdgeLinks.push({ sourceTurnId: pair.from.turn.id, targetTurnId: pair.to.turn.id }); }
    }
  }

  // Single O(I log I + M log M + C) indexing pass replacing O(T * A * (M + I + C)) nested scans.
  const sortedInvocations = [...invocations].sort((a, b) => a.started_at_utc_ms - b.started_at_utc_ms);
  const invocationsById = new Map<string, InvocationRecord>();
  const latestInvByTurnAndRef = new Map<TurnId, Map<string, OrderedRefId>>();
  const latestUnturnedInvByRef = new Map<string, OrderedRefId>();
  for (let i = 0; i < sortedInvocations.length; i += 1) {
    const inv = sortedInvocations[i];
    if (inv === undefined) continue;
    invocationsById.set(inv.id, inv);
    const entry: OrderedRefId = { id: inv.id, order: i };
    if (inv.turn_id == null) {
      latestUnturnedInvByRef.set(inv.node_id, entry);
      latestUnturnedInvByRef.set(inv.agent_id, entry);
    } else {
      let byRef = latestInvByTurnAndRef.get(inv.turn_id);
      if (byRef === undefined) {
        byRef = new Map<string, OrderedRefId>();
        latestInvByTurnAndRef.set(inv.turn_id, byRef);
      }
      byRef.set(inv.node_id, entry);
      byRef.set(inv.agent_id, entry);
    }
  }
  const latestMsgInvBySender = new Map<string, OrderedRefId>();
  for (let i = 0; i < sortedMessages.length; i += 1) {
    const m = sortedMessages[i];
    if (m?.invocation_id != null) {
      latestMsgInvBySender.set(m.sender, { id: m.invocation_id, order: i });
    }
  }
  const latestConsultInvByRef = new Map<string, OrderedRefId>();
  for (let i = 0; i < activeConsults.length; i += 1) {
    const c = activeConsults[i];
    if (c === undefined) continue;
    if (c.fromInvocationId != null) {
      latestConsultInvByRef.set(c.fromNode, { id: c.fromInvocationId, order: i * 2 });
    }
    if (c.consultInvocationId != null) {
      latestConsultInvByRef.set(c.toNode, { id: c.consultInvocationId, order: i * 2 + 1 });
    }
  }

  for (const turn of session.turns) {
    const turnInvByRef = latestInvByTurnAndRef.get(turn.id);
    for (const [agentKey, aliases] of aliasesByTurn.get(turn.id)?.entries() ?? []) {
      let invId = pickLatestRefId(aliases, latestMsgInvBySender);
      for (const alias of aliases) {
        if (liveInvocationIdsByRef[alias] !== undefined) invId = liveInvocationIdsByRef[alias];
      }
      // A stored record wins over the run a consult event named: it may be newer.
      const storedInvId = pickLatestRefId(aliases, turnInvByRef, latestUnturnedInvByRef);
      if (storedInvId !== undefined) invId = storedInvId;
      const activeConsultInvId = pickLatestRefId(aliases, latestConsultInvByRef);
      if (activeConsultInvId !== undefined) invId = activeConsultInvId;
      if (invId === undefined) continue;
      const info = ensureInfo(turn.id, agentKey);
      const counted = invocationsById.get(invId)?.sub_agent_count, failed = invocationsById.get(invId)?.sub_agents_failed;
      info.invocationId = invId;
      if (counted != null) info.subAgentCount = counted;
      if (failed != null) info.subAgentsFailed = failed;
    }
  }

  const agentProfileIndex = buildAgentProfileIndex(agents ?? []);
  let choosingCards = false;
  const needsYouTurnIds = new Set<TurnId>();
  for (const gate of gates ?? []) {
    if (gate.session_id !== session.id) continue;
    if (gate.kind === 'select_items') choosingCards = true;
    if (gate.turn_id != null) needsYouTurnIds.add(gate.turn_id);
  }
  const turnsByAgentName = new Map<string, Array<{ readonly turn: SessionTurn; readonly agent: TurnAgentExecution }>>();
  for (const turn of session.turns) {
    for (const agent of turn.agents) {
      let list = turnsByAgentName.get(agent.agent_name);
      if (list === undefined) {
        list = [];
        turnsByAgentName.set(agent.agent_name, list);
      }
      list.push({ turn, agent });
    }
  }
  const findConsultTargetTurn = (
    currentTurn: SessionTurn,
    targetName: string,
  ): { readonly turn: SessionTurn; readonly agent: TurnAgentExecution } | null => {
    const candidates = turnsByAgentName.get(targetName);
    if (candidates === undefined || candidates.length === 0) return null;
    for (const candidate of candidates) {
      if (candidate.turn.order_index > currentTurn.order_index) return candidate;
    }
    return candidates[0] ?? null;
  };

  const fallbackJumpToConsultTarget = (
    fromTurnId: TurnId,
    targetName: string,
  ): void => {
    const currentTurn = session.turns.find((t) => t.id === fromTurnId);
    if (currentTurn === undefined) {
      return;
    }
    const match = findTurnForConsultTarget(
      session.turns,
      currentTurn,
      targetName,
    );
    if (match !== null) {
      onInspectAgent(match.turn.id, resolveTurnAgentKey(match.agent));
    }
  };
  const resolvedJumpToConsultTarget =
    onJumpToConsultTarget ?? fallbackJumpToConsultTarget;

  let globalSelectedAgentKey: string | null = null;
  let globalSelectedAgentName: string | null = null;
  if (selectedAgentKey !== null) {
    globalSelectedAgentKey = selectedAgentKey.agentKey;
    const sourceTurn = session.turns.find(
      (t) => t.id === selectedAgentKey.turnId,
    );
    const matchedExec = sourceTurn?.agents.find(
      (a) => resolveTurnAgentKey(a) === selectedAgentKey.agentKey,
    );
    if (matchedExec !== undefined) {
      globalSelectedAgentName = matchedExec.agent_name;
    } else {
      for (const t of session.turns) {
        const fallbackExec = t.agents.find(
          (a) => resolveTurnAgentKey(a) === selectedAgentKey.agentKey,
        );
        if (fallbackExec !== undefined) {
          globalSelectedAgentName = fallbackExec.agent_name;
          break;
        }
      }
      if (globalSelectedAgentName === null) {
        globalSelectedAgentName = selectedAgentKey.agentKey;
      }
    }
  }

  const maxTokens = session.turns.reduce(
    (acc, t) => Math.max(acc, t.tokens.input_tokens + t.tokens.output_tokens),
    1,
  );
  const maxDuration = session.turns.reduce(
    (acc, t) => Math.max(acc, t.duration_ms),
    1,
  );

  const nodes: SessionGraphFlowNode[] = [];
  const edges: Edge[] = [];

  nodes.push({
    id: 'graph-start',
    type: 'graph-terminal',
    position: { x: 24, y: 120 },
    draggable: false,
    selectable: false,
    style: TRANSPARENT_NODE_STYLE,
    data: { terminalKind: 'start' },
  });

  const sliceNodeId = selectedTurnId === null ? null : `graph-turn-${selectedTurnId}`;
  let prevSourceId = 'graph-start';
  let prevTurn: SessionTurn | undefined;
  let prevOutputLabel: string | null = null;

  session.turns.forEach((turn, idx) => {
    const row = Math.floor(idx / TURNS_PER_ROW);
    const col = idx % TURNS_PER_ROW;
    const x = GRAPH_ORIGIN_X + col * GRAPH_COLUMN_SPACING;
    const y = GRAPH_ORIGIN_Y + row * GRAPH_ROW_SPACING;

    const matchesFilter =
      filterMode === 'ALL' ||
      ('turnId' in filterMode && filterMode.turnId === turn.id) ||
      ('round' in filterMode && filterMode.round === turn.round);
    // Only the selected turn's slice is highlighted; filters dim, they never highlight.
    const highlighted = selectedTurnId === turn.id;

    const turnTokens = turn.tokens.input_tokens + turn.tokens.output_tokens;
    const heatRatio =
      heatMode === 'tokens'
        ? turnTokens / maxTokens
        : heatMode === 'duration'
          ? turn.duration_ms / maxDuration
          : 0;

    const activeAgentKeyForTurn =
      selectedAgentKey !== null && selectedAgentKey.turnId === turn.id
        ? selectedAgentKey.agentKey
        : null;

    const verdictAgentKeys = turn.agents
      .filter((exec) => isVerifierAgent(exec, agentProfileIndex))
      .map((exec) => resolveTurnAgentKey(exec));

    const turnConsults = consultInfoByTurn.get(turn.id);
    const turnNodeId = `graph-turn-${turn.id}`;
    const outputLabel = stepOutputLabelOf(session, turn);
    const agentFacts: Record<string, AgentRowFactsData> = {};
    const agentTotals: Record<string, AgentRunTotals> = {};
    const canTalk: Record<string, readonly string[]> = {};
    for (const exec of turn.agents) {
      const agentKey = resolveTurnAgentKey(exec);
      const refs = aliasesByTurn.get(turn.id)?.get(agentKey) ?? new Set([agentKey]);
      const ran = agentFailureState(turn, exec) !== 'not_run';
      const facts = agentRowFactsOf({
        session, turn, exec, profile: resolveAgentProfileForExec(exec, agentProfileIndex), harnessNames,
        tries: triesOf(invocations, turn.id, refs), ran,
      });
      // The turn's row of an agent carries the step's time: its own runs say what it spent.
      const totals = agentRunTotalsOf(invocations, turn.id, refs);
      if (totals !== null) agentTotals[agentKey] = totals;
      agentFacts[agentKey] = totals === null ? facts : { ...facts, durationMs: ran ? totals.durationMs : 0, tokens: totals.inputTokens + totals.outputTokens };
      const names = canTalkNamesOf(session, turn, exec, agents ?? []);
      if (names.length > 0) canTalk[agentKey] = names;
    }
    const activeCards = computeActiveCards(session, turn);
    nodes.push({
      id: turnNodeId,
      type: 'graph-turn',
      position: { x, y },
      draggable: true,
      selectable: true,
      style: TRANSPARENT_NODE_STYLE,
      data: {
        turn,
        dimmed: !matchesFilter,
        highlighted,
        heatMode,
        heatRatio,
        showTalkLines,
        needsYou: needsYouTurnIds.has(turn.id),
        autoGate: isAutoGate(turnGateKind(session, turn), yolo),
        agentsRunning: turn.agents.some((exec) => exec.status === 'Running')
          || running.some((r) => r.kind !== 'consult' && r.turnId === turn.id)
          || activeCards !== undefined,
        waitingToResume: isWaitingToResume(session, turn),
        conversationNow: conversationTurnNow(session, turn, running),
        queueAhead: computeQueueAhead(session, turn, queued),
        offRoundAgentKeys: computeOffRoundAgentKeys(session, turn, choosingCards),
        activeCards,
        selectedAgentKey: activeAgentKeyForTurn,
        globalSelectedAgentKey,
        globalSelectedAgentName,
        verdictAgentKeys,
        ...(turn.id === selectedTurnId && selectedTurnConversations !== undefined
          ? {
              consultConversations: selectedTurnConversations.filter((c) => {
                if (c.step_id != null) {
                  return c.step_id === turn.id || (turn.step_id != null && c.step_id === turn.step_id);
                }
                const turnAliases = aliasesByTurn.get(turn.id);
                if (turnAliases === undefined) return false;
                for (const aliases of turnAliases.values()) {
                  if (aliases.has(c.from_node) || aliases.has(c.to_node)) return true;
                }
                return false;
              }),
            }
          : {}),
        ...(turnConsults !== undefined ? { agentConsults: turnConsults } : {}),
        live: { cards: session.cards, invocations: liveInvocationsOf(turn, aliasesByTurn.get(turn.id), running) },
        agentFacts,
        agentTotals,
        canTalk,
        outputLabel,
        ...(talkByTurn.has(turn.id) ? { talk: talkByTurn.get(turn.id) } : {}),
        ...(agents !== undefined ? { agentProfiles: agents } : {}),
        ...(onOpenTalk !== undefined ? { onOpenTalk } : {}),
        onInspect,
        onInspectAgent,
        ...(onInspectInvocation !== undefined ? { onInspectInvocation } : {}),
        onJumpToConsultTarget: resolvedJumpToConsultTarget,
      },
    });

    const stepEdgeStates: ThemeEdgeState[] = [];
    const hasRunThrough =
      prevTurn === undefined
        ? turn.status !== 'Pending' && turn.status !== 'Skipped'
        : prevTurn.status === 'Done';
    if (hasRunThrough) stepEdgeStates.push('ran');
    if (sliceNodeId !== null && (prevSourceId === sliceNodeId || turnNodeId === sliceNodeId)) {
      stepEdgeStates.push('selected');
    }
    if (turn.status === 'Running') stepEdgeStates.push('running');
    if (turn.status === 'Failed') stepEdgeStates.push('failed');
    const stepPaint = skin.isBuiltin
      ? edgePaint(skin.edges.spine)
      : resolvedEdgePaintProps(resolveEdgeStatePaint(skin, 'step-order', stepEdgeStates), 14, 'normal');

    edges.push({
      id: `edge-${prevSourceId}-${turnNodeId}`,
      type: 'smoothstep',
      source: prevSourceId,
      sourceHandle: 'out',
      target: turnNodeId,
      targetHandle: 'in',
      ...(!skin.isBuiltin && turn.status === 'Running' ? { className: 'prometheon-edge-executing' } : {}),
      ...(!skin.isBuiltin ? { data: { themeEdgeKind: 'step-order', edgeStates: stepEdgeStates } } : {}),
      // The arrow between two steps carries what the first hands on (`spec · Text`).
      ...(prevTurn !== undefined && prevOutputLabel !== null ? { label: prevOutputLabel, ...edgeLabelProps(skin.labels.spine) } : {}),
      ...stepPaint,
    });

    if (
      showTalkLines &&
      (selectedTurnId === null || turn.id === selectedTurnId)
    ) {
      const targetTurnIds = new Set<TurnId>();
      for (const exec of turn.agents) {
        for (const rawTarget of exec.consult_targets) {
          const targetName = rawTarget.trim();
          if (targetName.length === 0) {
            continue;
          }
          const matchedTarget = findConsultTargetTurn(turn, targetName);
          if (matchedTarget !== null && matchedTarget.turn.id !== turn.id) {
            targetTurnIds.add(matchedTarget.turn.id);
          }
        }
      }

      for (const targetTurnId of targetTurnIds) {
        edges.push(makeTalkEdge(turn.id, targetTurnId, activeEdgePairs.has(pairIdOf(turn.id, targetTurnId)), skin));
      }
    }

    prevSourceId = turnNodeId;
    prevTurn = turn;
    prevOutputLabel = outputLabel;
  });

  if (showTalkLines && activeEdgeLinks.length > 0) {
    const existingTalkPairs = new Set(edges.filter((e) => e.id.startsWith('talk-')).map((e) => pairIdOf(e.source.replace(/^graph-turn-/, ''), e.target.replace(/^graph-turn-/, ''))));
    for (const link of activeEdgeLinks) {
      const pid = pairIdOf(link.sourceTurnId, link.targetTurnId);
      if (existingTalkPairs.has(pid)) continue;
      existingTalkPairs.add(pid);
      edges.push(makeTalkEdge(link.sourceTurnId, link.targetTurnId, true, skin));
    }
  }

  const loopTurns = session.turns.filter(
    (t) =>
      t.loop_label !== null &&
      t.loop_label !== undefined &&
      t.loop_label.trim().length > 0,
  );
  const firstLoop = loopTurns[0];
  const lastLoop = loopTurns[loopTurns.length - 1];
  if (
    firstLoop !== undefined &&
    lastLoop !== undefined &&
    firstLoop.id !== lastLoop.id
  ) {
    edges.push({
      id: 'edge-loop-next-round',
      type: 'smoothstep',
      source: `graph-turn-${lastLoop.id}`,
      sourceHandle: 'loop-out',
      target: `graph-turn-${firstLoop.id}`,
      targetHandle: 'loop-in',
      label: trNow('graph.nextRound'),
      ...edgeLabelProps(skin.session.nextRoundLabel),
      ...edgePaint(skin.session.nextRound),
    });
  }

  const lastIdx = Math.max(0, session.turns.length - 1);
  const endRow = Math.floor(lastIdx / TURNS_PER_ROW);
  const lastTurnCol = lastIdx % TURNS_PER_ROW;
  const endX =
    session.turns.length === 0
      ? 240
      : GRAPH_ORIGIN_X +
        lastTurnCol * GRAPH_COLUMN_SPACING +
        GRAPH_TURN_CARD_WIDTH +
        150;
  const endY = 120 + endRow * GRAPH_ROW_SPACING;

  nodes.push({
    id: 'graph-end',
    type: 'graph-terminal',
    position: { x: endX, y: endY },
    draggable: false,
    selectable: false,
    style: TRANSPARENT_NODE_STYLE,
    data: { terminalKind: 'end' },
  });
  const endEdgeStates: ThemeEdgeState[] = [];
  if (prevTurn !== undefined && prevTurn.status === 'Done') endEdgeStates.push('ran');
  if (sliceNodeId !== null && prevSourceId === sliceNodeId) endEdgeStates.push('selected');
  const endPaint = skin.isBuiltin
    ? edgePaint(skin.edges.spineEnd)
    : resolvedEdgePaintProps(resolveEdgeStatePaint(skin, 'step-order', endEdgeStates), 14, 'end');

  edges.push({
    id: `edge-${prevSourceId}-graph-end`,
    type: 'smoothstep',
    source: prevSourceId,
    sourceHandle: 'out',
    target: 'graph-end',
    targetHandle: 'in',
    ...(!skin.isBuiltin ? { data: { themeEdgeKind: 'step-order', edgeStates: endEdgeStates } } : {}),
    ...endPaint,
  });

  // The graph stays the same for every selection: the selected turn's slice (its node and the
  // flow edges into and out of it) is only drawn in the active edge colour.
  const styledEdges = edges.map((edge) =>
    sliceNodeId === null ||
    edge.id.startsWith('talk-') ||
    (!skin.isBuiltin && edge.id !== 'edge-loop-next-round') ||
    (edge.source !== sliceNodeId && edge.target !== sliceNodeId)
      ? edge
      : { ...edge, style: { ...edge.style, ...strokeProps(skin.session.slice) } },
  );

  return { nodes, edges: styledEdges };
}

/**
 * The Graph's least and largest heights; between them it takes the room its scroll area leaves
 * between what sits above it and the step panel below. The least still shows a step card with its
 * title, agents and Inspect (#34); under it the area scrolls, and the session page keeps the area
 * tall enough for it (`SessionWorkspace`).
 */
export const GRAPH_CANVAS_MIN_HEIGHT = 280;
export const GRAPH_CANVAS_MAX_HEIGHT = 760;
/** The Graph view's own bottom padding (`pb-6`): the canvas ends where the area's content does. */
const GRAPH_CANVAS_BOTTOM_GAP = 24;
/** A change of room, or of the cards' extent, smaller than this keeps the view where it is. */
const GRAPH_REFIT_STEP = 4;

/**
 * The canvas height for a scroll area `areaHeight` tall whose content puts the canvas `canvasTop`
 * from its top and holds `below` under it (the step panel, the gaps and the view's padding): the
 * room left between them, kept between the least and largest heights. `null` before anything is
 * laid out.
 */
export function fittedCanvasHeight(areaHeight: number, canvasTop: number, below: number = GRAPH_CANVAS_BOTTOM_GAP): number | null {
  if (!Number.isFinite(areaHeight) || !Number.isFinite(canvasTop) || !Number.isFinite(below) || areaHeight <= 0) return null;
  return Math.round(Math.min(GRAPH_CANVAS_MAX_HEIGHT, Math.max(GRAPH_CANVAS_MIN_HEIGHT, areaHeight - canvasTop - Math.max(GRAPH_CANVAS_BOTTOM_GAP, below))));
}

const selectFlowHeight = (state: { readonly height: number }): number => state.height;

/** How far right and down the measured cards reach (graph units): a fit is due again when it changes. */
function contentExtent(nodes: readonly SessionGraphFlowNode[]): { readonly right: number; readonly bottom: number } {
  let right = 0, bottom = 0;
  for (const node of nodes) {
    if (node.measured?.width === undefined || node.measured.height === undefined) continue;
    right = Math.max(right, node.position.x + node.measured.width);
    bottom = Math.max(bottom, node.position.y + node.measured.height);
  }
  return { right, bottom };
}

function scrollAreaOf(el: HTMLElement): HTMLElement | null {
  for (let node = el.parentElement; node !== null; node = node.parentElement) {
    const overflowY = getComputedStyle(node).overflowY;
    if (overflowY === 'auto' || overflowY === 'scroll') return node;
  }
  return null;
}

/**
 * The canvas height that keeps the Graph and the step panel under it inside the room its scroll
 * area leaves: a look whose header art and a failure banner take height above it would otherwise
 * leave the cards below the fold, where a wheel over the canvas zooms instead of scrolling (#34,
 * #40). Measured again when the area or what it holds changes size (the step panel opens, closes
 * or fills); `null` until measured.
 */
function useFittedCanvasHeight(canvas: RefObject<HTMLDivElement | null>): number | null {
  const [height, setHeight] = useState<number | null>(null);
  useLayoutEffect(() => {
    const el = canvas.current;
    if (el === null) return undefined;
    const area = scrollAreaOf(el);
    const view = el.parentElement;
    const measure = (): void => {
      const contentTop = area === null ? -window.scrollY : area.getBoundingClientRect().top - area.scrollTop;
      const rect = el.getBoundingClientRect();
      // What the Graph view holds under the canvas: its gap, the step panel and its own padding.
      const below = view === null ? GRAPH_CANVAS_BOTTOM_GAP : view.getBoundingClientRect().bottom - rect.bottom;
      const next = fittedCanvasHeight(area === null ? window.innerHeight : area.clientHeight, rect.top - contentTop, below);
      setHeight((prev) => (prev === next ? prev : next));
    };
    measure();
    const observer = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(measure);
    if (observer !== null) {
      observer.observe(area ?? document.documentElement);
      for (const child of Array.from(area?.children ?? [])) observer.observe(child);
      if (view !== null) observer.observe(view);
    }
    window.addEventListener('resize', measure);
    return (): void => {
      observer?.disconnect();
      window.removeEventListener('resize', measure);
    };
  }, [canvas]);
  return height;
}

function SessionGraphCanvasInner(props: {
  readonly sessionId: SessionId;
  readonly topology: GraphTopology;
  readonly turns: readonly SessionTurn[];
  readonly followActive: boolean;
  readonly focusTarget: FocusTarget | null;
  readonly onToggleFollow: () => void;
  readonly heatMode: HeatMode;
  readonly onHeatModeChange: (mode: HeatMode) => void;
  readonly showTalkLines: boolean;
  readonly onToggleTalkLines: () => void;
  readonly onEdgeClick?: ((edgeId: string) => void) | undefined;
}): ReactElement {
  const {
    sessionId,
    topology,
    turns,
    followActive,
    focusTarget,
    onToggleFollow,
    heatMode,
    onHeatModeChange,
    showTalkLines,
    onToggleTalkLines,
    onEdgeClick,
  } = props;
  const { resolvedTheme } = useTheme();
  const graphSkin = useGraphSkin();
  const reactFlow = useReactFlow<SessionGraphFlowNode>();

  const [zoomPercent, setZoomPercent] = useState<number>(100);
  // Whether the view is still the one the Graph chose (everything fitted): a change of room fits it
  // again. Panning or zooming by hand, or focusing a step or a round, keeps the person's view;
  // Fit, Tidy and "All turns" hand it back. Per session.
  const autoView = useRef<{ readonly sessionId: SessionId; readonly fitted: boolean }>({ sessionId, fitted: true });
  const keepPersonsView = useCallback((): void => { autoView.current = { sessionId, fitted: false }; }, [sessionId]);
  const fitEverything = useCallback((animate: boolean): void => {
    autoView.current = { sessionId, fitted: true };
    if (typeof reactFlow.fitView !== 'function') return;
    void reactFlow.fitView(animate ? { ...GRAPH_FIT_VIEW_OPTIONS, duration: motionDuration(240) } : GRAPH_FIT_VIEW_OPTIONS);
  }, [reactFlow, sessionId]);
  // The turned cards, per session: a card stays turned while live frames rebuild its node.
  const [turnedState, setTurnedState] = useState<{ readonly sessionId: SessionId; readonly ids: ReadonlySet<TurnId> }>(() => ({ sessionId, ids: new Set() }));
  const turnedCards = useMemo<TurnedCards>(() => ({
    ids: turnedState.sessionId === sessionId ? turnedState.ids : new Set(),
    setTurned: (turnId, next) => {
      setTurnedState((prev) => {
        const ids = new Set(prev.sessionId === sessionId ? prev.ids : []);
        if (next) ids.add(turnId); else ids.delete(turnId);
        return { sessionId, ids };
      });
    },
  }), [turnedState, sessionId]);
  const [customPositionsState, setCustomPositionsState] = useState<{
    readonly sessionId: SessionId;
    readonly map: ReadonlyMap<string, NodePosition>;
  }>(() => ({ sessionId, map: EMPTY_NODE_POSITIONS }));
  const [measuredSizesState, setMeasuredSizesState] = useState<{
    readonly sessionId: SessionId;
    readonly map: ReadonlyMap<string, NodeSize>;
  }>(() => ({ sessionId, map: EMPTY_NODE_SIZES }));

  const customPositions =
    customPositionsState.sessionId === sessionId
      ? customPositionsState.map
      : EMPTY_NODE_POSITIONS;
  const measuredSizes =
    measuredSizesState.sessionId === sessionId
      ? measuredSizesState.map
      : EMPTY_NODE_SIZES;

  const nodes = useMemo<SessionGraphFlowNode[]>(
    () => withKeptLayout(topology.nodes, customPositions, measuredSizes),
    [topology.nodes, customPositions, measuredSizes],
  );
  const edges = useMemo<Edge[]>(() => [...topology.edges], [topology.edges]);

  const handleNodesChange = useCallback(
    (changes: NodeChange<SessionGraphFlowNode>[]) => {
      setMeasuredSizesState((prevState) => {
        const base =
          prevState.sessionId === sessionId ? prevState.map : EMPTY_NODE_SIZES;
        const updated = keepMeasuredSizes(base, changes);
        if (updated === base) {
          return prevState.sessionId === sessionId
            ? prevState
            : { sessionId, map: EMPTY_NODE_SIZES };
        }
        return { sessionId, map: updated };
      });
      setCustomPositionsState((prevState) => {
        const base =
          prevState.sessionId === sessionId
            ? prevState.map
            : EMPTY_NODE_POSITIONS;
        let next: Map<string, NodePosition> | null = null;
        for (const change of changes) {
          if (change.type === 'remove') {
            if ((next ?? base).has(change.id)) {
              next ??= new Map(base);
              next.delete(change.id);
            }
            continue;
          }
          if (change.type === 'position' && change.position !== undefined) {
            next ??= new Map(base);
            next.set(change.id, {
              x: change.position.x,
              y: change.position.y,
            });
          }
        }
        if (next === null) {
          return prevState.sessionId === sessionId
            ? prevState
            : { sessionId, map: EMPTY_NODE_POSITIONS };
        }
        return { sessionId, map: next };
      });
    },
    [sessionId],
  );

  const handleViewportMove = useCallback(
    (_event: MouseEvent | TouchEvent | null, viewport: Viewport): void => {
      if (Number.isFinite(viewport.zoom) && viewport.zoom > 0) {
        const nextPct = Math.round(viewport.zoom * 100);
        setZoomPercent((prev) => (prev === nextPct ? prev : nextPct));
      }
    },
    [],
  );

  // A pan or zoom by hand (a gesture brings its event; the Graph's own fits bring none).
  const handleMoveStart = useCallback(
    (event: MouseEvent | TouchEvent | null): void => { if (event !== null) keepPersonsView(); },
    [keepPersonsView],
  );

  const activeFollowTurn = useMemo<SessionTurn | null>(
    () =>
      turns.find(
        (t) => t.status === 'Running' || t.status === 'WaitingForYou',
      ) ??
      turns[turns.length - 1] ??
      null,
    [turns],
  );

  useEffect(() => {
    if (!followActive || activeFollowTurn === null) {
      return;
    }
    if (typeof reactFlow.fitView !== 'function') {
      return;
    }
    void reactFlow.fitView({
      nodes: [{ id: `graph-turn-${activeFollowTurn.id}` }],
      padding: 0.35,
      duration: motionDuration(240),
    });
  }, [followActive, activeFollowTurn, reactFlow]);

  useEffect(() => {
    if (focusTarget === null || typeof reactFlow.fitView !== 'function') {
      return;
    }
    switch (focusTarget.kind) {
      case 'all':
        fitEverything(true);
        return;
      case 'turn':
        keepPersonsView();
        void reactFlow.fitView({
          nodes: [{ id: `graph-turn-${focusTarget.turnId}` }],
          padding: 0.25,
          minZoom: GRAPH_FIT_MIN_ZOOM,
          maxZoom: GRAPH_FIT_MAX_ZOOM,
          duration: motionDuration(240),
        });
        return;
      case 'round': {
        const matchingNodes = turns
          .filter((t) => t.round === focusTarget.round)
          .map((t) => ({ id: `graph-turn-${t.id}` }));
        if (matchingNodes.length > 0) {
          keepPersonsView();
          void reactFlow.fitView({
            nodes: matchingNodes,
            padding: 0.25,
            minZoom: GRAPH_FIT_MIN_ZOOM,
            maxZoom: GRAPH_FIT_MAX_ZOOM,
            duration: motionDuration(240),
          });
        }
        return;
      }
      default: {
        const unreachable: never = focusTarget;
        throw new Error(`Unhandled focus target: ${String(unreachable)}`);
      }
    }
  }, [focusTarget, turns, reactFlow, fitEverything, keepPersonsView]);

  const handleResetLayout = useCallback(() => {
    setCustomPositionsState({ sessionId, map: EMPTY_NODE_POSITIONS });
    fitEverything(true);
  }, [fitEverything, sessionId]);

  const { t } = useI18n();
  const activeConsultEdgeIds = topology.edges.filter((e) => e.id.startsWith('talk-') && e.animated === true).map((e) => e.id).join(',');
  // Talk lines to show or hide: a talk edge, or an agent with peers it may ask (its card's "Can talk").
  const hasTalkLines = topology.edges.some((e) => e.id.startsWith('talk-'))
    || topology.nodes.some((n) => n.type === 'graph-turn' && Object.keys(n.data.canTalk ?? {}).length > 0);
  const canvasRef = useRef<HTMLDivElement>(null);
  const fittedHeight = useFittedCanvasHeight(canvasRef);
  const nodesInitialized = useNodesInitialized();
  // The canvas height as the graph measured it: a fit reads that one.
  const flowHeight = useStore(selectFlowHeight);
  const content = useMemo(() => contentExtent(nodes), [nodes]);
  const fittedFor = useRef<{ readonly sessionId: SessionId; readonly height: number; readonly width: number; readonly bottom: number } | null>(null);
  // Once the cards are measured, and whenever the room changes (a banner comes or goes, the step
  // panel opens or closes below) or the cards grow (their runs and talk arrive), the view is fitted
  // again into the canvas as it is now (#40): the followed step while following, everything while
  // the view is still the Graph's own.
  useEffect(() => {
    if (flowHeight <= 0 || !nodesInitialized || typeof reactFlow.fitView !== 'function') return;
    const last = fittedFor.current;
    if (last !== null && last.sessionId === sessionId && Math.abs(last.height - flowHeight) < GRAPH_REFIT_STEP
      && Math.abs(last.width - content.right) < GRAPH_REFIT_STEP && Math.abs(last.bottom - content.bottom) < GRAPH_REFIT_STEP) return;
    fittedFor.current = { sessionId, height: flowHeight, width: content.right, bottom: content.bottom };
    if (followActive && activeFollowTurn !== null) {
      void reactFlow.fitView({ nodes: [{ id: `graph-turn-${activeFollowTurn.id}` }], padding: 0.35 });
    } else if (autoView.current.sessionId !== sessionId || autoView.current.fitted) {
      void reactFlow.fitView(GRAPH_FIT_VIEW_OPTIONS);
    }
  }, [flowHeight, content, nodesInitialized, reactFlow, sessionId, followActive, activeFollowTurn]);

  const canvasBgClass =
    graphSkin.backgroundMeta.pattern === 'transparent' ? 'bg-transparent' : 'bg-canvas';

  return (
    <div
      ref={canvasRef}
      data-testid="session-graph-canvas"
      data-active-consult-edges={activeConsultEdgeIds}
      style={fittedHeight === null ? undefined : { height: fittedHeight }}
      // Clipped, not hidden: an overflow-hidden box can still be scrolled (a focused or scrolled-to
      // card, a tall popover), which pushed the floating HUD out of the canvas (bug 46, bitfire).
      className={`relative ${fittedHeight === null ? 'h-[clamp(480px,60vh,760px)] min-h-[480px]' : ''} w-full overflow-clip rounded-lg border border-border ${canvasBgClass}`}
    >
      <div
        {...part('hud')}
        data-testid="session-graph-hud"
        className="absolute right-3 top-3 z-10 flex items-center gap-0.5 rounded-xl border border-border bg-popover/90 p-1 shadow-pop backdrop-blur-md"
      >
        <button
          type="button"
          {...part('button', { variant: 'ghost', size: 'xs', state: { pressed: followActive } })}
          data-testid="session-graph-follow"
          aria-pressed={followActive}
          title={t('graph.followTitle')}
          onClick={onToggleFollow}
          className={
            followActive
              ? `${HUD_BUTTON_CLASS} bg-status-success/14 text-status-success hover:bg-status-success/20 hover:text-status-success`
              : HUD_BUTTON_CLASS
          }
        >
          {t('graph.follow')}
        </button>
        {/* Tidy puts cards moved by hand back: with none moved it has nothing to do, and says so. */}
        <button
          type="button"
          {...part('button', { variant: 'ghost', size: 'xs' })}
          data-testid="session-graph-reset-layout"
          disabled={customPositions.size === 0}
          title={t(customPositions.size === 0 ? 'graph.tidyNothingMoved' : 'graph.tidyTitle')}
          onClick={handleResetLayout}
          className={HUD_BUTTON_CLASS}
        >
          <Icon name="rotate-ccw" className="size-3" />
          {t('graph.tidy')}
        </button>
        <button
          type="button"
          {...part('button', { variant: 'ghost', size: 'xs' })}
          data-testid="session-graph-fit"
          title={t('graph.fitTitle')}
          onClick={() => { fitEverything(true); }}
          className={HUD_BUTTON_CLASS}
        >
          <Icon name="maximize-2" className="size-3" />
          {t('flowGraph.toolbar.fit')}
        </button>
        <span aria-hidden="true" className="mx-0.5 h-4 w-px bg-border" />
        <button
          type="button"
          {...part('button', { variant: 'ghost', size: 'icon-sm' })}
          data-testid="session-graph-zoom-out"
          aria-label={t('graph.zoomOut')}
          title={t('graph.zoomOut')}
          onClick={() => {
            keepPersonsView();
            if (typeof reactFlow.zoomOut === 'function') {
              void reactFlow.zoomOut({ duration: motionDuration(160) });
            }
          }}
          className={HUD_ICON_BUTTON_CLASS}
        >
          <Icon name="minus" className="size-3" />
        </button>
        <button
          type="button"
          {...part('button', { variant: 'ghost', size: 'xs' })}
          data-testid="session-graph-zoom-reset"
          aria-label={t('graph.zoomReset')}
          title={t('graph.zoomReset')}
          onClick={() => {
            keepPersonsView();
            if (typeof reactFlow.zoomTo === 'function') {
              void reactFlow.zoomTo(1, { duration: motionDuration(180) });
            }
            setZoomPercent(100);
          }}
          className={`${HUD_BUTTON_CLASS} min-w-11 justify-center px-1.5 tabular-nums`}
        >
          {`${String(zoomPercent)}%`}
        </button>
        <button
          type="button"
          {...part('button', { variant: 'ghost', size: 'icon-sm' })}
          data-testid="session-graph-zoom-in"
          aria-label={t('graph.zoomIn')}
          title={t('graph.zoomIn')}
          onClick={() => {
            keepPersonsView();
            if (typeof reactFlow.zoomIn === 'function') {
              void reactFlow.zoomIn({ duration: motionDuration(160) });
            }
          }}
          className={HUD_ICON_BUTTON_CLASS}
        >
          <Icon name="plus" className="size-3" />
        </button>
        <span aria-hidden="true" className="mx-0.5 h-4 w-px bg-border" />
        <Popover>
          <PopoverTrigger
            testId="session-graph-view-options"
            ariaLabel={t('graph.viewOptions')}
            variant="ghost"
          >
            <Icon name="sliders-horizontal" className="size-3" />
            {t('graph.view')}
          </PopoverTrigger>
          <PopoverContent align="end" className="w-56 p-2.5">
            <div className="flex flex-col gap-2.5">
              <label className="flex flex-col gap-1">
                <span className="text-xs font-medium text-muted-foreground">
                  {t('graph.heat')}
                </span>
                <select
                  {...part('field', { size: 'sm' })}
                  aria-label={t('graph.heatLabel')}
                  value={heatMode}
                  onChange={(e) => {
                    const val = e.target.value;
                    if (
                      val === 'none' ||
                      val === 'tokens' ||
                      val === 'duration'
                    ) {
                      onHeatModeChange(val);
                    }
                  }}
                  className="h-8 w-full rounded-md border border-input bg-field px-2.5 text-xs text-foreground transition-colors hover:border-border-strong focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25"
                >
                  <option value="none">{t('graph.heat.none')}</option>
                  <option value="tokens">{t('graph.heat.tokens')}</option>
                  <option value="duration">{t('graph.heat.duration')}</option>
                </select>
              </label>
              {/* With no agent that may talk to another, hiding talk lines would hide nothing: said, not offered. */}
              <button
                type="button"
                {...part('button', { variant: 'ghost', size: 'sm', state: { pressed: !showTalkLines } })}
                data-testid="graph-toggle-talk-lines"
                aria-pressed={!showTalkLines}
                disabled={showTalkLines && !hasTalkLines}
                title={showTalkLines && !hasTalkLines ? t('graph.noTalkLines') : undefined}
                onClick={onToggleTalkLines}
                className="flex h-8 w-full items-center rounded-md px-2 text-left text-xs text-popover-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40 disabled:cursor-default disabled:opacity-50 disabled:hover:bg-transparent disabled:hover:text-popover-foreground"
              >
                {t(showTalkLines ? 'flowGraph.toolbar.talkLinesHide' : 'flowGraph.toolbar.talkLinesShow')}
              </button>
            </div>
          </PopoverContent>
        </Popover>
      </div>

      <div className="absolute inset-0">
        <TurnedCardsContext.Provider value={turnedCards}>
        <ReactFlow<SessionGraphFlowNode>
          nodes={nodes}
          edges={edges}
          nodeTypes={GRAPH_NODE_TYPES}
          edgeTypes={FLOW_EDGE_RENDERERS}
          data-port-shape={graphSkin.ports.shape}
          onNodesChange={handleNodesChange}
          onMove={handleViewportMove}
          onMoveStart={handleMoveStart}
          onEdgeClick={(_event, edge) => { onEdgeClick?.(edge.id); }}
          zoomOnDoubleClick={false}
          nodesDraggable
          nodesConnectable={false}
          elementsSelectable
          fitView
          fitViewOptions={GRAPH_FIT_VIEW_OPTIONS}
          minZoom={0.25}
          maxZoom={1.5}
          colorMode={resolvedTheme}
          proOptions={PRO_OPTIONS}
        >
          <Background {...graphSkin.background} />
        </ReactFlow>
        </TurnedCardsContext.Provider>
      </div>
    </div>
  );
}

type NestedOpen =
  | { readonly kind: 'session'; readonly sessionId: SessionId }
  | { readonly kind: 'handover'; readonly handover: HandoverRecord }
  | ({ readonly kind: 'node' } & NestedOpenNode);

function subtreeSessionIds(pipeline: SessionPipelineResponse, rootId: SessionId): ReadonlySet<SessionId> {
  const parentOf = new Map<SessionId, SessionId | null>(pipeline.nodes.map((n) => [n.session.session_id, n.session.parent_session_id ?? null]));
  const inside = new Set<SessionId>([rootId]);
  for (const n of pipeline.nodes) {
    for (let cur: SessionId | null = n.session.session_id, hops = 0; cur !== null && hops <= pipeline.nodes.length; cur = parentOf.get(cur) ?? null, hops += 1) {
      if (cur === rootId) { inside.add(n.session.session_id); break; }
    }
  }
  return inside;
}

export function countFrameAssets(
  composed: ExpandedPipeline, topSessionId: SessionId, pipeline: SessionPipelineResponse,
  cardFocus: Readonly<Record<SessionId, string | null>>, records: readonly AssetCatalogRecord[],
): ReadonlyMap<string, number> {
  const direct = new Map<SessionId, number>();
  for (const r of records) if (r.session_id != null) direct.set(r.session_id, (direct.get(r.session_id) ?? 0) + 1);
  if (direct.size === 0) return EMPTY_FRAME_COUNTS;
  const parentOf = new Map<SessionId, SessionId | null>();
  const pipelineByParentAndNode = new Map<SessionId, Map<string, SessionPipelineResponse['nodes'][number][]>>();
  for (const p of pipeline.nodes) {
    const parentId = p.session.parent_session_id ?? null;
    parentOf.set(p.session.session_id, parentId);
    const parentNodeId = p.session.parent_node_id;
    if (parentId === null || parentNodeId == null) continue;
    let byNode = pipelineByParentAndNode.get(parentId);
    if (byNode === undefined) {
      byNode = new Map<string, SessionPipelineResponse['nodes'][number][]>();
      pipelineByParentAndNode.set(parentId, byNode);
    }
    let bucket = byNode.get(parentNodeId);
    if (bucket === undefined) {
      bucket = [];
      byNode.set(parentNodeId, bucket);
    }
    bucket.push(p);
  }
  const totals = new Map<SessionId, number>();
  for (const [sid, n] of direct) {
    for (let cur: SessionId | null = sid, hops = 0; cur !== null && hops <= pipeline.nodes.length; cur = parentOf.get(cur) ?? null, hops += 1) {
      totals.set(cur, (totals.get(cur) ?? 0) + n);
    }
  }
  const chosen = new Map<string, SessionId>(), counts = new Map<string, number>();
  for (const n of composed.nodes) {
    if (n.kind === 'node') continue;
    const owner = n.frameId === null ? topSessionId : chosen.get(n.frameId);
    if (owner === undefined) continue;
    const candidates = pipelineByParentAndNode.get(owner)?.get(n.instance.logicalNodeId) ?? [];
    const byCard = new Map(candidates.flatMap((p) => (p.card_code == null ? [] : [[p.card_code, p] as const])));
    const focus = cardFocus[owner] ?? null;
    const mine = (focus === null ? undefined : byCard.get(focus)) ?? candidates.at(-1);
    if (mine === undefined) continue;
    chosen.set(n.id, mine.session.session_id);
    const total = totals.get(mine.session.session_id) ?? 0;
    if (total > 0) counts.set(n.id, total);
  }
  return counts;
}

function NestedHandoverDrawer(props: {
  readonly session: Session; readonly handovers: SessionHandovers; readonly childId: SessionId; readonly record?: HandoverRecord | undefined;
  readonly pipeline: SessionPipelineResponse | null; readonly treeAssets: readonly AssetCatalogRecord[]; readonly catalogClient: AssetCatalogApiClient | null; readonly onClose: () => void;
}): ReactElement | null {
  const { session, handovers, childId, pipeline, treeAssets, catalogClient, onClose } = props;
  const [writing, setWriting] = useState(false);
  const [promptsState, setPromptsState] = useState<{ readonly childId: SessionId; readonly map: Readonly<Record<string, string>> } | null>(null);
  const record = handovers.byChild.get(childId) ?? props.record;
  const childAssets = useMemo<readonly AssetCatalogRecord[]>(() => {
    if (treeAssets.length === 0) return NO_TREE_ASSETS;
    const scope = pipeline !== null ? subtreeSessionIds(pipeline, childId) : new Set<SessionId>([childId]);
    return treeAssets.filter((r) => r.session_id != null && scope.has(r.session_id));
  }, [treeAssets, pipeline, childId]);
  const promptIds = useMemo<string>(() => childAssets.filter((r) => r.made_by.by === 'try').slice(0, MAX_HANDOVER_PROMPT_LOOKUPS).map((r) => r.id).join('|'), [childAssets]);
  useEffect(() => {
    if (catalogClient === null || promptIds.length === 0) return undefined;
    let live = true;
    void Promise.all(promptIds.split('|').map(async (id): Promise<readonly [string, string] | null> => {
      try {
        const d = await catalogClient.getSessionAsset(session.id, id);
        const p = d.made?.source.from === 'picture' ? d.made.source.prompt.trim() : '';
        return p.length > 0 ? [id, p] as const : null;
      } catch { return null; }
    })).then((pairs) => { if (live) setPromptsState({ childId, map: Object.fromEntries(pairs.filter((p): p is readonly [string, string] => p !== null)) }); });
    return (): void => { live = false; };
  }, [catalogClient, session.id, childId, promptIds]);
  if (record === undefined) return null;
  const loop = record.parent_session_id !== session.id ? undefined : (session.launch_snapshot?.flow.loops ?? []).find((l) => l.member_node_ids.includes(record.parent_node_id));
  const write = (): void => {
    setWriting(true);
    void handovers.client.writeHandoverText(childId).then((s) => { handovers.put(s); }, (e: unknown) => { toast.error(e instanceof Error ? e.message : trNow('graph.noteNotWritten')); }).finally(() => { setWriting(false); });
  };
  const apiBaseUrl = resolveApiBaseUrl();
  const assetContentUrl = catalogClient !== null ? (id: AssetCatalogId): string => catalogClient.assetContentUrl(session.id, id) : undefined;
  return (
    <DrawerLayer>
      <Suspense fallback={null}>
        <LazyHandoverDrawer
          handover={record} flowName={handoverFlowName(session, record)} apiBaseUrl={apiBaseUrl} loopPassLimit={loop?.policy.max_iterations} catalogAssets={childAssets}
          assetContentUrl={assetContentUrl} assetPrompts={promptsState?.childId === childId ? promptsState.map : undefined}
          onWriteAsText={write} writingText={writing} onClose={onClose}
        />
      </Suspense>
    </DrawerLayer>
  );
}

/** Where a session inside the tree stands and what it counts; a frame's header opens it in place. */
function NestedSessionOverview(props: { readonly pipeline: SessionPipelineResponse; readonly sessionId: SessionId; readonly onOpen: (open: NestedOpen) => void; readonly onClose: () => void }): ReactElement | null {
  const p = props.pipeline.nodes.find((n) => n.session.session_id === props.sessionId);
  if (p === undefined) return null;
  const row = p.session;
  const facts: readonly (readonly [string, string])[] = [
    ...(p.card_code == null ? [] : [[trNow('glossary.card.label'), p.card_code] as const]),
    [trNow('session.waitingForYou'), String(row.waiting_count)], [trNow('workspacePages.col.cards'), String(row.cards_count)],
    [trNow('workspacePages.col.tokens'), formatTokensCompact(row.tokens.input_tokens + row.tokens.output_tokens)], [trNow('graph.active'), formatDurationCompact(row.active_ms)],
  ];
  return (
    <DrawerShell title={row.title} subtitle={p.summary} onClose={props.onClose} testId="nested-session-overview">
      <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1.5 text-xs">
        {facts.map(([term, value]) => [<dt key={`t-${term}`} className="text-muted-foreground">{term}</dt>, <dd key={`d-${term}`} className="tabular-nums text-foreground">{value}</dd>])}
      </dl>
      {p.handover != null ? <Button variant="secondary" size="sm" className="mt-3" testId="nested-session-handover" onClick={() => { if (p.handover != null) props.onOpen({ kind: 'handover', handover: p.handover }); }}>{trNow('graph.seeHandedBack')}</Button> : null}
    </DrawerShell>
  );
}

/** A node inside a frame: its newest run in that session, its log and its sub-agents. */
function NestedNodeDrawer(props: { readonly open: NestedOpenNode; readonly onInspectInvocation: ((invocationId: string) => void) | undefined; readonly onClose: () => void }): ReactElement {
  const { open } = props;
  const list = useSessionStore((state) => state.client?.listSessionInvocations);
  const [run, setRun] = useState<InvocationRecord | null>(null);
  useEffect(() => {
    if (list === undefined) return undefined;
    let live = true;
    list(open.sessionId).then((records) => {
      if (live) setRun(records.filter((r) => originNodeId(r.node_id) === open.node.id).toSorted((a, b) => a.started_at_utc_ms - b.started_at_utc_ms).at(-1) ?? null);
    }, () => undefined);
    return (): void => { live = false; };
  }, [list, open.sessionId, open.node.id]);
  const runtime: NodeRuntimeState = {
    nodeId: open.node.id, status: open.light === 'running' ? 'Running' : run === null ? 'Pending' : run.succeeded ? 'Succeeded' : 'Failed', iteration: run?.iteration ?? 0,
    tokenUsage: { input_tokens: run?.input_tokens ?? 0, output_tokens: run?.output_tokens ?? 0 }, quotaStatus: 'Healthy', breakReason: null, outputs: {}, logAsset: null,
    error: run?.error_message ?? null, invocationId: run?.id ?? null,
  };
  const at = run?.started_at_utc_ms ?? 0;
  const logs: LogLineEntry[] = [
    ...(run?.reasoning_text ?? '').split('\n').filter((text) => text.length > 0).map((text): LogLineEntry => ({ stream: 'Stdout', text, timestampUnixMs: at })),
    ...(run?.error_message == null ? [] : [{ stream: 'Stderr', text: run.error_message, timestampUnixMs: at } satisfies LogLineEntry]),
  ];
  return (
    <Suspense fallback={null}>
      <LazyNodeInspectorDrawer node={open.node} runtime={runtime} logs={logs} apiBaseUrl={resolveApiBaseUrl()} invocation={run} treePath={open.treePath} onInspectInvocation={props.onInspectInvocation} onClose={props.onClose} />
    </Suspense>
  );
}

/** The step arrow leaving each turn whose flow step handed back, with the child it opens (the turn's newest). */
/** What follows "Multi-agent · on" for the agent's CLI: how it is asked, or that it has no sub-agents. */
function multiAgentWords(sentence: MultiAgentSentence): string {
  switch (sentence.kind) {
    case 'asked':
      return ` · ${trNow('graph.multiAgent.asked', { cli: sentence.cli })}${sentence.quotaHeavy ? ` ${trNow('multiAgent.quotaHeavy')}` : ''}`;
    case 'none':
      return ` · ${trNow('graph.multiAgent.none', { cli: sentence.cli })}`;
    case 'unknown':
      return '';
    default:
      return sentence satisfies never;
  }
}

export function handoverExitEdges(topology: GraphTopology, chips: ReadonlyMap<TurnId, readonly HandoverChip[]>): ReadonlyMap<string, SessionId> {
  const out = new Map<string, SessionId>();
  for (const edge of topology.edges) {
    const last = edge.sourceHandle === 'out' && edge.source.startsWith('graph-turn-') ? chips.get(edge.source.slice('graph-turn-'.length))?.at(-1) : undefined;
    if (last !== undefined) out.set(edge.id, last.childSessionId);
  }
  return out;
}

export function SessionGraphView(props: SessionGraphViewProps): ReactElement {
  const {
    session,
    agents: agentsProp,
    selectedTurnId,
    onSelectTurn,
    onOpenTurnTab,
    onOpenAddTurn,
    activeConsults: activeConsultsProp,
    eventStreamClient: eventStreamClientProp,
    assetCatalogClient: assetCatalogClientProp,
    invocations: invocationsProp,
    onInspectInvocation: onInspectInvocationProp,
  } = props;
  const { t: tr } = useI18n();

  const invocationCtx = useContext(SessionInvocationContext);
  const effectiveOnInspectInvocation = onInspectInvocationProp ?? invocationCtx?.onInspectInvocation;
  const effectiveInvocations = invocationsProp ?? invocationCtx?.invocations;
  const storeEventStreamClient = useSessionStore((state) => state.eventStreamClient);
  const effectiveEventStreamClient = eventStreamClientProp ?? storeEventStreamClient;
  const [liveStreamState, setLiveStreamState] = useState<LiveConsultStreamState>(() => EMPTY_STREAM_STATE(session.id));
  const refreshTreeAssetsRef = useRef<(() => void) | null>(null);
  useEffect(() => {
    if (effectiveEventStreamClient === null) return undefined;
    const handle = effectiveEventStreamClient.openSessionStream(session.id, {
      onEvent: (frame): void => {
        setLiveStreamState((prev) => applyConsultStreamFrame(prev.sessionId === session.id ? prev : EMPTY_STREAM_STATE(session.id), frame));
        if (frame.stream === 'session' && frame.eventType === 'assets_collected') refreshTreeAssetsRef.current?.();
      },
    });
    return (): void => { handle.close(); };
  }, [effectiveEventStreamClient, session.id]);
  const scopedLiveState = liveStreamState.sessionId === session.id ? liveStreamState : null;

  const [filterMode, setFilterMode] = useState<GraphFilterMode>('ALL');
  const [viewMode, setViewMode] = useState<ViewMode>('graph');
  const [heatMode, setHeatMode] = useState<HeatMode>('none');
  const [showTalkLines, setShowTalkLines] = useState<boolean>(true);
  // A step's unsaved changes, kept per turn while the person looks at one of its agents.
  const [stepDrafts, setStepDrafts] = useState<ReadonlyMap<string, StepDraft>>(() => new Map());
  const [followActive, setFollowActive] = useState<boolean>(false);
  const [focusTarget, setFocusTarget] = useState<FocusTarget | null>(null);
  const [selectedAgentKey, setSelectedAgentKey] = useState<{
    readonly turnId: TurnId;
    readonly agentKey: string;
  } | null>(null);

  const distinctRounds = useMemo<readonly number[]>(() => {
    const set = new Set<number>();
    for (const turn of session.turns) {
      if (turn.round > 0) {
        set.add(turn.round);
      }
    }
    return Array.from(set).sort((a, b) => a - b);
  }, [session.turns]);

  // A step (its frame, its chip, its list row) opens the step panel; an agent row opens the agent's.
  const handleInspectTurn = useCallback(
    (turnId: TurnId) => {
      onSelectTurn(turnId);
      setSelectedAgentKey(null);
    },
    [onSelectTurn],
  );

  const handleInspectAgent = useCallback(
    (turnId: TurnId, agentKey: string) => {
      onSelectTurn(turnId);
      setSelectedAgentKey({ turnId, agentKey });
    },
    [onSelectTurn],
  );

  const handleJumpToConsultTarget = useCallback(
    (fromTurnId: TurnId, targetName: string) => {
      const currentTurn = session.turns.find((t) => t.id === fromTurnId);
      if (currentTurn === undefined) {
        return;
      }
      const match = findTurnForConsultTarget(
        session.turns,
        currentTurn,
        targetName,
      );
      if (match === null) {
        return;
      }
      const targetAgentKey = resolveTurnAgentKey(match.agent);
      onSelectTurn(match.turn.id);
      setSelectedAgentKey({
        turnId: match.turn.id,
        agentKey: targetAgentKey,
      });
      setFocusTarget((prev) => ({
        kind: 'turn',
        turnId: match.turn.id,
        seq: (prev?.seq ?? 0) + 1,
      }));
    },
    [session.turns, onSelectTurn],
  );

  const selectedTurn = session.turns.find((t) => t.id === selectedTurnId);
  const conversationsListing = useConversations(
    { sessionId: session.id },
    session.status === 'Running' || selectedTurn?.status === 'Running',
  );
  const selectedTurnConversations = conversationsListing?.conversations;
  const consultMessages = conversationsListing?.messages;

  const agentParticipation = useMemo<AgentParticipationSummary>(
    () => computeAgentTurnParticipation(session.turns),
    [session.turns],
  );

  const inspectedTurn =
    session.turns.find((t) => t.id === selectedTurnId) ??
    session.turns[0] ??
    null;

  const resolvedSelectedAgent = useMemo<TurnAgentExecution | null>(() => {
    if (inspectedTurn === null || inspectedTurn.agents.length === 0) {
      return null;
    }
    if (
      selectedAgentKey !== null &&
      selectedAgentKey.turnId === inspectedTurn.id
    ) {
      const matched = inspectedTurn.agents.find(
        (a) => resolveTurnAgentKey(a) === selectedAgentKey.agentKey,
      );
      if (matched !== undefined) {
        return matched;
      }
    }
    return null;
  }, [inspectedTurn, selectedAgentKey]);

  const effectiveSelectedAgentKey = useMemo<{
    readonly turnId: TurnId;
    readonly agentKey: string;
  } | null>(() => {
    if (inspectedTurn === null || resolvedSelectedAgent === null) {
      return null;
    }
    return {
      turnId: inspectedTurn.id,
      agentKey: resolveTurnAgentKey(resolvedSelectedAgent),
    };
  }, [inspectedTurn, resolvedSelectedAgent]);

  const selectedAgentTurnCount = useMemo<number>(() => {
    if (resolvedSelectedAgent === null) {
      return 0;
    }
    return resolveAgentTurnCount(agentParticipation, resolvedSelectedAgent);
  }, [agentParticipation, resolvedSelectedAgent]);

  const storeAgents = useAgentRosterStore((state) => state.agents);
  const harnesses = useAgentRosterStore((state) => state.harnesses);
  const harnessNames = useMemo<ReadonlyMap<string, string>>(
    () => new Map(harnesses.map((h) => [h.descriptor.harness_id, h.descriptor.display_name])),
    [harnesses],
  );
  const sessionClient = useSessionStore((state) => state.client);
  const gates = useSessionStore((state) => state.gates);
  const queued = useSessionStore((state) => state.queuedNodes[session.id]);
  const running = useRunningInvocations(session.id);
  const mergedActiveConsults = useMemo<readonly ActiveConsult[]>(() => {
    const live = scopedLiveState?.active ?? [];
    const keys = new Set(live.map((c) => c.key)), rest: ActiveConsult[] = [];
    for (const c of [...(activeConsultsProp ?? []), ...consultsAskedNow(consultMessages ?? [], running)]) if (!keys.has(c.key)) { keys.add(c.key); rest.push(c); }
    return [...rest, ...live];
  }, [activeConsultsProp, scopedLiveState, consultMessages, running]);
  const liveYolo = useLiveYolo(session);
  useEffect(() => {
    void useSessionStore.getState().loadGates();
  }, []);
  const offlineAgents = useOfflineBundledAgents(sessionClient);
  const resolvedAgents = useMemo<readonly AgentProfile[]>(() => {
    const primary = agentsProp ?? storeAgents;
    if (offlineAgents.length === 0) {
      return primary;
    }
    const seenIds = new Set<string>(primary.map((agent) => agent.id));
    return [...primary, ...offlineAgents.filter((agent) => !seenIds.has(agent.id))];
  }, [agentsProp, storeAgents, offlineAgents]);

  const graphSkin = useGraphSkin();
  const topology = useMemo(
    () =>
      buildSessionGraphTopology({
        session, filterMode, selectedTurnId, selectedAgentKey: effectiveSelectedAgentKey, heatMode, showTalkLines,
        agents: resolvedAgents, selectedTurnConversations, consultMessages, liveConsultRecords: scopedLiveState?.records,
        activeConsults: mergedActiveConsults, invocations: effectiveInvocations, liveInvocationIdsByRef: scopedLiveState?.invocationIdsByRef,
        running, gates, queued, yolo: liveYolo, onInspect: handleInspectTurn, onInspectAgent: handleInspectAgent,
        onInspectInvocation: effectiveOnInspectInvocation, onJumpToConsultTarget: handleJumpToConsultTarget, skin: graphSkin,
        harnessNames, onOpenTalk: onOpenTurnTab,
      }),
    [
      selectedTurnConversations, consultMessages, scopedLiveState, mergedActiveConsults, effectiveInvocations,
      effectiveOnInspectInvocation, running, gates, queued, liveYolo, session, filterMode, selectedTurnId,
      effectiveSelectedAgentKey, heatMode, showTalkLines, resolvedAgents, handleInspectTurn, handleInspectAgent, handleJumpToConsultTarget, graphSkin,
      harnessNames, onOpenTurnTab,
    ],
  );

  const pipeline = useLiveNestedPipeline(session);
  const effectiveAssetCatalogClient = useMemo<AssetCatalogApiClient | null>(
    () => assetCatalogClientProp ?? (sessionClient !== null ? createAssetCatalogApiClient(resolveApiBaseUrl()) : null),
    [assetCatalogClientProp, sessionClient],
  );
  const pipelineAssetKey = useMemo<string>(
    () => (pipeline === null ? '' : pipeline.nodes.map((n) => `${n.session.session_id}:${n.session.status}`).join('|')),
    [pipeline],
  );
  const [treeAssetsState, setTreeAssetsState] = useState<{ readonly sessionId: SessionId; readonly list: readonly AssetCatalogRecord[] } | null>(null);
  useEffect(() => {
    if (effectiveAssetCatalogClient === null || pipelineAssetKey.length === 0) return undefined;
    let live = true;
    const sid = session.id;
    const read = (): void => {
      effectiveAssetCatalogClient.listSessionAssets(sid, { tree: true }).then(
        (page) => { if (live) setTreeAssetsState({ sessionId: sid, list: latestAssetVersions(page.assets) }); },
        () => undefined,
      );
    };
    refreshTreeAssetsRef.current = read;
    read();
    return (): void => { live = false; if (refreshTreeAssetsRef.current === read) refreshTreeAssetsRef.current = null; };
  }, [effectiveAssetCatalogClient, session.id, pipelineAssetKey]);
  const treeAssets = treeAssetsState?.sessionId === session.id ? treeAssetsState.list : NO_TREE_ASSETS;
  const cardFocus = useSessionStore((state) => state.boardCardFocus);
  const [openFrames, setOpenFrames] = useState<Readonly<Record<string, boolean>>>({});
  const [nestedOpen, setNestedOpen] = useState<NestedOpen | null>(null);
  const topFlow = session.launch_snapshot?.flow;
  const tree = useMemo(() => composeSessionTree(topFlow, pipeline, openFrames), [topFlow, pipeline, openFrames]);
  const nested = useMemo(() => (tree === null || pipeline === null ? null : buildNestedLayer({
    composed: tree, session, pipeline, turnNodes: topology.nodes, bandGap: GRAPH_ROW_SPACING, originX: GRAPH_ORIGIN_X, cardFocus,
    onToggleFrame: (id, open) => { setOpenFrames((prev) => ({ ...prev, [id]: open })); },
    onOpenSession: (sessionId) => { setNestedOpen({ kind: 'session', sessionId }); },
    onOpenNode: (open) => { setNestedOpen({ kind: 'node', ...open }); },
    onSelectCard: (owner, code) => { useSessionStore.getState().focusBoardCard(owner, code); },
    skin: graphSkin,
  })), [tree, session, pipeline, topology.nodes, cardFocus, graphSkin]);
  const frameAssetCounts = useMemo<ReadonlyMap<string, number>>(
    () => (tree === null || pipeline === null || treeAssets.length === 0 ? EMPTY_FRAME_COUNTS : countFrameAssets(tree, session.id, pipeline, cardFocus, treeAssets)),
    [tree, session.id, pipeline, cardFocus, treeAssets],
  );
  const nestedNodes = useMemo(
    () => (nested === null ? null : frameAssetCounts.size === 0 ? nested.nodes : nested.nodes.map((node) => {
      const count = frameAssetCounts.get(node.id);
      return count !== undefined && count > 0 && node.data.live !== undefined
        ? { ...node, data: { ...node.data, live: { ...node.data.live, assetCount: count } } }
        : node;
    })),
    [nested, frameAssetCounts],
  );
  const handovers = useSessionHandovers(session, false);
  const handoverByChild = handovers.byChild;
  const openChildHandover = useCallback((childId: SessionId): void => {
    const handover = handoverByChild.get(childId);
    if (handover !== undefined) setNestedOpen({ kind: 'handover', handover });
  }, [handoverByChild]);
  const handoverChips = useMemo(() => handoverChipsByTurn(session, handoverByChild), [session, handoverByChild]);
  const exitEdges = useMemo(() => handoverExitEdges(topology, handoverChips), [topology, handoverChips]);
  const sessionCodeNodes = useSessionCodeNodes(session);
  const launchSnapshot = session.launch_snapshot;
  const timeouts = useMemo(() => codeTimeouts(launchSnapshot), [launchSnapshot]);
  // The views array stays the same while the answers are equal, so the step cards keep theirs.
  const codeNodesByTurn = useMemo(() => {
    const byTurn = new Map<string, GraphCodeNode[]>();
    for (const view of sessionCodeNodes.views) {
      if (view.turn_id == null) continue;
      const list = byTurn.get(view.turn_id) ?? [];
      list.push({ view, timeoutSecs: timeouts.get(view.node_id) ?? 300 });
      byTurn.set(view.turn_id, list);
    }
    return byTurn;
  }, [timeouts, sessionCodeNodes.views]);
  const shownTopology = useMemo<GraphTopology>(() => {
    const base: GraphTopology = handoverChips.size === 0 && codeNodesByTurn.size === 0 ? topology : {
      nodes: topology.nodes.map((n) => {
        if (n.type !== 'graph-turn') return n;
        const chips = handoverChips.get(n.data.turn.id);
        const codeNodes = codeNodesByTurn.get(n.data.turn.id);
        if (chips === undefined && codeNodes === undefined) return n;
        return {
          ...n,
          data: {
            ...n.data,
            ...(chips !== undefined ? { handovers: chips, onOpenHandover: openChildHandover } : {}),
            ...(codeNodes !== undefined ? { codeNodes } : {}),
          },
        };
      }),
      edges: topology.edges.map((e) => (exitEdges.has(e.id) ? { ...e, className: 'cursor-pointer', interactionWidth: 18, ariaLabel: trNow('graph.openHandover') } : e)),
    };
    return nested === null || nestedNodes === null ? base : { nodes: [...base.nodes, ...nestedNodes], edges: [...base.edges, ...nested.edges] };
  }, [topology, handoverChips, codeNodesByTurn, exitEdges, openChildHandover, nested, nestedNodes]);
  /** Every handover arrow opens the one drawer: one leaving a frame, or a turn's step arrow. */
  const handleEdgeClick = (edgeId: string): void => {
    const frameHandover = nested?.exits.get(edgeId);
    if (frameHandover !== undefined) { setNestedOpen({ kind: 'handover', handover: frameHandover }); return; }
    const childId = exitEdges.get(edgeId);
    if (childId !== undefined) openChildHandover(childId);
  };

  const selectedTurnNode = inspectedTurn === null ? null : topology.nodes.find((n): n is GraphTurnFlowNode => n.type === 'graph-turn' && n.data.turn.id === inspectedTurn.id) ?? null;
  const selectedAgentKeyNow = resolvedSelectedAgent === null ? null : resolveTurnAgentKey(resolvedSelectedAgent);
  const selectedAgentInfo = selectedAgentKeyNow === null ? undefined : selectedTurnNode?.data.agentConsults?.[selectedAgentKeyNow];
  const selectedAgentFacts = selectedAgentKeyNow === null ? undefined : selectedTurnNode?.data.agentFacts?.[selectedAgentKeyNow];
  // Its own runs' time and tokens (the turn's row carries the step's time); the turn's row when none is recorded.
  const selectedTotals = selectedAgentKeyNow === null ? undefined : selectedTurnNode?.data.agentTotals?.[selectedAgentKeyNow];
  const selectedSpent = selectedTotals !== undefined
    ? { durationMs: selectedAgentFacts?.durationMs ?? selectedTotals.durationMs, input: shownCount(selectedTotals.inputTokens, selectedTotals.reportedInput), output: shownCount(selectedTotals.outputTokens, selectedTotals.reportedOutput) }
    : {
      durationMs: resolvedSelectedAgent?.duration_ms ?? 0,
      input: resolvedSelectedAgent === null ? null : shownCount(resolvedSelectedAgent.tokens.input_tokens, resolvedSelectedAgent.reported_tokens?.input_tokens),
      output: resolvedSelectedAgent === null ? null : shownCount(resolvedSelectedAgent.tokens.output_tokens, resolvedSelectedAgent.reported_tokens?.output_tokens),
    };
  // Until the agent has ended, no figure stands for "none yet": its time and tokens show once they
  // are above zero, never as "—" or "0 in / 0 out" that read like a result.
  const selectedEnded = resolvedSelectedAgent !== null && (resolvedSelectedAgent.status === 'Done' || resolvedSelectedAgent.status === 'Failed' || resolvedSelectedAgent.status === 'Skipped');
  const showSelectedTime = selectedEnded || selectedSpent.durationMs > 0;
  const showSelectedTokens = selectedEnded || (selectedSpent.input ?? 0) > 0 || (selectedSpent.output ?? 0) > 0;
  const selectedCanTalk: readonly string[] = (selectedAgentKeyNow === null ? undefined : selectedTurnNode?.data.canTalk?.[selectedAgentKeyNow]) ?? resolvedSelectedAgent?.consult_targets ?? [];
  const selectedMultiAgent = selectedAgentFacts?.multiAgent === true
    ? multiAgentSentenceOf(harnesses.find((h) => h.descriptor.harness_id === selectedAgentFacts.provider)?.descriptor)
    : null;

  return (
    <div
      data-testid="session-view-graph"
      className="space-y-3 px-4 pt-2 pb-6 text-foreground"
    >
      {/* One compact bar: focus filter + Graph/List */}
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex min-w-0 flex-wrap items-center gap-2">
          <span className="text-xs text-muted-foreground">{tr('graph.focus')}</span>
          <div
            {...part('toggle-group', { size: 'xs' })}
            role="group"
            aria-label={tr('graph.focusLabel')}
            className="inline-flex flex-wrap gap-0.5 rounded-md bg-muted p-0.5"
          >
            <button
              type="button"
              {...part('toggle-item', { size: 'xs', state: { pressed: filterMode === 'ALL' } })}
              data-testid="graph-filter-all"
              aria-pressed={filterMode === 'ALL'}
              onClick={() => {
                setFilterMode('ALL');
                setFocusTarget((prev) => ({
                  kind: 'all',
                  seq: (prev?.seq ?? 0) + 1,
                }));
              }}
              className={
                filterMode === 'ALL'
                  ? SEGMENT_ACTIVE_CLASS
                  : SEGMENT_INACTIVE_CLASS
              }
            >
              {tr('flowGraph.timeline.allTurns')}
            </button>

            {session.turns.map((turn, index) => {
              const active =
                filterMode !== 'ALL' &&
                'turnId' in filterMode &&
                filterMode.turnId === turn.id;
              return (
                <button
                  key={turn.id}
                  type="button"
                  {...part('toggle-item', { size: 'xs', state: { pressed: active } })}
                  data-testid={`graph-filter-turn-${turn.id}`}
                  aria-pressed={active}
                  aria-label={tr('flowGraph.timeline.focusRound', { round: turn.title })}
                  title={turn.title}
                  onClick={() => {
                    setFilterMode({ turnId: turn.id });
                    handleInspectTurn(turn.id);
                    setFocusTarget((prev) => ({
                      kind: 'turn',
                      turnId: turn.id,
                      seq: (prev?.seq ?? 0) + 1,
                    }));
                  }}
                  className={`${active ? SEGMENT_ACTIVE_CLASS : SEGMENT_INACTIVE_CLASS} min-w-6 justify-center tabular-nums`}
                >
                  {deriveTurnFilterLabel(turn, index)}
                </button>
              );
            })}

            {distinctRounds.map((round) => {
              const active =
                filterMode !== 'ALL' &&
                'round' in filterMode &&
                filterMode.round === round;
              return (
                <button
                  key={round}
                  type="button"
                  {...part('toggle-item', { size: 'xs', state: { pressed: active } })}
                  data-testid={`graph-filter-round-${String(round)}`}
                  aria-pressed={active}
                  onClick={() => {
                    setFilterMode({ round });
                    setFocusTarget((prev) => ({
                      kind: 'round',
                      round,
                      seq: (prev?.seq ?? 0) + 1,
                    }));
                  }}
                  className={`${active ? SEGMENT_ACTIVE_CLASS : SEGMENT_INACTIVE_CLASS} tabular-nums`}
                >
                  {tr('session.round', { round })}
                </button>
              );
            })}
          </div>
        </div>

        <div className="flex items-center gap-2">
        <LiveOverflowNote />
        <PauseChecklist session={session} />
        <div
          {...part('toggle-group', { size: 'xs' })}
          role="group"
          aria-label={tr('graph.graphOrList')}
          className="inline-flex gap-0.5 rounded-md bg-muted p-0.5"
        >
          <button
            type="button"
            {...part('toggle-item', { size: 'xs', state: { pressed: viewMode === 'graph' } })}
            aria-pressed={viewMode === 'graph'}
            onClick={() => {
              setViewMode('graph');
            }}
            className={
              viewMode === 'graph' ? SEGMENT_ACTIVE_CLASS : SEGMENT_INACTIVE_CLASS
            }
          >
            <Icon name="network" className="size-3" />
            {tr('session.view.graph')}
          </button>
          <button
            type="button"
            {...part('toggle-item', { size: 'xs', state: { pressed: viewMode === 'list' } })}
            aria-pressed={viewMode === 'list'}
            onClick={() => {
              setViewMode('list');
            }}
            className={
              viewMode === 'list' ? SEGMENT_ACTIVE_CLASS : SEGMENT_INACTIVE_CLASS
            }
          >
            <Icon name="list" className="size-3" />
            {tr('ui.dataFieldType.list')}
          </button>
        </div>
        </div>
      </div>

      <HeldPauses session={session} />

      {/* Main Graph or List */}
      {viewMode === 'graph' ? (
        <ReactFlowProvider>
          <SessionGraphCanvasInner
            sessionId={session.id}
            topology={shownTopology}
            onEdgeClick={handleEdgeClick}
            turns={session.turns}
            followActive={followActive}
            focusTarget={focusTarget}
            onToggleFollow={() => {
              setFollowActive((prev) => !prev);
            }}
            heatMode={heatMode}
            onHeatModeChange={setHeatMode}
            showTalkLines={showTalkLines}
            onToggleTalkLines={() => {
              setShowTalkLines((prev) => !prev);
            }}
          />
        </ReactFlowProvider>
      ) : (
        <div
          data-testid="session-graph-list"
          className="overflow-x-auto text-foreground"
        >
          <table className="w-full border-collapse text-left text-xs">
            <thead>
              <tr className="text-2xs text-muted-foreground">
                <th className="px-3 py-2 font-medium">{tr('glossary.turn.label')}</th>
                <th className="px-3 py-2 font-medium">{tr('glossary.round.label')}</th>
                <th className="px-3 py-2 font-medium">{tr('workspacePages.col.status')}</th>
                <th className="px-3 py-2 font-medium">{tr('graph.outputExpectation')}</th>
                <th className="px-3 py-2 font-medium">{tr('shell.page.agents')}</th>
                <th className="px-3 py-2 text-right font-medium">{tr('turn.meta.duration')}</th>
                <th className="px-3 py-2 text-right font-medium">{tr('workspacePages.col.tokens')}</th>
              </tr>
            </thead>
            <tbody>
              {session.turns.map((turn) => {
                const tok =
                  turn.tokens.input_tokens + turn.tokens.output_tokens;
                return (
                  <tr
                    key={turn.id}
                    data-testid={`session-graph-list-row-${turn.id}`}
                    tabIndex={0}
                    aria-label={tr('graph.inspectTurn', { name: turn.title })}
                    onClick={() => {
                      handleInspectTurn(turn.id);
                    }}
                    onKeyDown={(e) => {
                      if (e.key !== 'Enter' && e.key !== ' ') return;
                      e.preventDefault();
                      handleInspectTurn(turn.id);
                    }}
                    className={`cursor-pointer border-t border-border transition-colors hover:bg-accent/50 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50 ${turn.id === selectedTurnId ? 'bg-primary/8' : ''}`}
                  >
                    <td className="px-3 py-2.5 font-medium text-foreground">
                      {turn.title}
                    </td>
                    <td className="px-3 py-2.5 tabular-nums text-muted-foreground">
                      {String(turn.round)}
                    </td>
                    <td className="px-3 py-2.5 text-foreground">
                      {formatTurnStatusLabel(turn.status)}
                    </td>
                    <td className="px-3 py-2.5 text-muted-foreground">
                      {formatTurnOutputExpectation(turn.output_spec)}
                    </td>
                    <td className="px-3 py-2.5 text-foreground">
                      {turn.agents.length > 0
                        ? turn.agents.map((a) => a.agent_name).join(', ')
                        : turn.human_gate
                          ? tr('newSession.humanGate')
                          : '—'}
                    </td>
                    <td className="px-3 py-2.5 text-right tabular-nums text-foreground">
                      {turn.duration_ms > 0
                        ? formatDurationCompact(turn.duration_ms)
                        : '—'}
                    </td>
                    <td className="px-3 py-2.5 text-right tabular-nums text-foreground">
                      {tok > 0 ? formatTokensCompact(tok) : '—'}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}

      {/* Interactive Turn & Agent Detail Panel */}
      {inspectedTurn !== null ? (
        <div
          {...part('panel')}
          data-testid="graph-inspector-strip"
          className="space-y-3 rounded-lg border border-border bg-card px-4 py-3.5 text-xs text-card-foreground shadow-card"
        >
          <div className="flex flex-wrap items-start justify-between gap-3">
            <div className="min-w-0 space-y-0.5">
              <div className="flex flex-wrap items-center gap-2">
                <span className="text-sm font-semibold tracking-tight text-foreground">
                  {inspectedTurn.title}
                </span>
                <span
                  className={`rounded-sm px-1.5 py-0.5 text-2xs font-medium ${getTurnStatusBadgeClass(inspectedTurn.status)}`}
                >
                  {formatTurnStatusLabel(inspectedTurn.status)}
                </span>
                {inspectedTurn.round > 0 ? (
                  <span className="text-2xs tabular-nums text-muted-foreground">
                    {tr('session.round', { round: inspectedTurn.round })}
                  </span>
                ) : null}
              </div>
              <div className="text-2xs tabular-nums text-muted-foreground">
                {formatTurnOutputExpectation(inspectedTurn.output_spec)}{' '}
                {/* No count before the first output: "No recorded outputs yet" beside it says so. */}
                {inspectedTurn.outputs.length > 0 ? <>&middot; {tr(inspectedTurn.outputs.length === 1 ? 'graph.outputs.one' : 'graph.outputs.other', { n: inspectedTurn.outputs.length })}{' '}</> : null}
                &middot;{' '}
                {tr(inspectedTurn.agents.length === 1 ? 'plans.count.agent.one' : 'plans.count.agent.other', { n: inspectedTurn.agents.length })}
                {inspectedTurn.duration_ms > 0 ? <>{' '}&middot; {tr('stepPanel.took', { time: formatDurationCompact(inspectedTurn.duration_ms) })}</> : null}
              </div>
            </div>

            <div className="flex items-center gap-1">
              <Button
                variant="secondary"
                size="sm"
                onClick={() => {
                  onOpenTurnTab(inspectedTurn.id);
                }}
              >
                {tr('graph.openInTurn')}
              </Button>
              <ActionMenu
                ariaLabel={tr('board.moreActions', { code: inspectedTurn.title })}
                testId="graph-inspector-menu"
              >
                <DropdownMenuItem
                  testId="graph-inspector-add-follow-up"
                  onSelect={onOpenAddTurn}
                >
                  {tr('graph.addFollowUp')}
                </DropdownMenuItem>
              </ActionMenu>
            </div>
          </div>

          {/* The step, then each of its agents: a chip opens its panel. */}
          {inspectedTurn.agents.length > 0 ? (
            <div role="group" aria-label={tr('shell.page.agents')} className="flex flex-wrap items-center gap-1">
              <button
                type="button"
                {...part('chip', { tone: 'neutral', state: { selected: resolvedSelectedAgent === null } })}
                data-testid="graph-inspector-step-chip"
                aria-pressed={resolvedSelectedAgent === null}
                onClick={() => {
                  handleInspectTurn(inspectedTurn.id);
                }}
                className={`inline-flex h-7 cursor-pointer items-center gap-1.5 rounded-md px-2.5 text-2xs font-medium transition-colors ${
                  resolvedSelectedAgent === null
                    ? 'bg-primary/14 text-foreground'
                    : 'text-muted-foreground hover:bg-accent hover:text-accent-foreground'
                }`}
              >
                <Icon name="layers" className="size-3" aria-hidden="true" />
                <span>{tr('stepPanel.stepChip')}</span>
              </button>
              {inspectedTurn.agents.map((exec) => {
                const agentKey = resolveTurnAgentKey(exec);
                const isSelected =
                  resolvedSelectedAgent !== null &&
                  resolveTurnAgentKey(resolvedSelectedAgent) === agentKey;
                return (
                  <button
                    key={agentKey}
                    type="button"
                    {...part('chip', { tone: 'neutral', state: { selected: isSelected } })}
                    data-testid={`graph-inspector-agent-chip-${agentKey}`}
                    aria-pressed={isSelected}
                    onClick={() => {
                      handleInspectAgent(inspectedTurn.id, agentKey);
                    }}
                    className={`inline-flex h-7 cursor-pointer items-center gap-1.5 rounded-md px-2.5 text-2xs font-medium transition-colors ${
                      isSelected
                        ? 'bg-primary/14 text-foreground'
                        : 'text-muted-foreground hover:bg-accent hover:text-accent-foreground'
                    }`}
                  >
                    <AgentFace agentId={exec.agent_id ?? undefined} name={exec.agent_name} agents={resolvedAgents} size={14} testId={`graph-inspector-agent-face-${agentKey}`} />
                    <span>{exec.agent_name}</span>
                    <span
                      aria-hidden="true"
                      className={`size-1.5 rounded-full ${getAgentStatusDotClass(exec.status)}`}
                    />
                  </button>
                );
              })}
            </div>
          ) : null}

          {resolvedSelectedAgent !== null ? (
            <div
              {...part('well')}
              data-testid="graph-agent-detail-panel"
              className="grid gap-4 rounded-md bg-muted/50 p-3 md:grid-cols-2"
            >
              <div className="min-w-0 space-y-2">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex flex-wrap items-center gap-2">
                    <AgentFace agentId={resolvedSelectedAgent.agent_id ?? undefined} name={resolvedSelectedAgent.agent_name} agents={resolvedAgents} size={20} testId="graph-agent-detail-face" />
                    <span className="text-xs font-semibold text-foreground">
                      {resolvedSelectedAgent.agent_name}
                    </span>
                    <span {...part('badge', { variant: 'secondary', tone: 'neutral' })} className="rounded-sm bg-secondary px-1.5 py-0.5 text-2xs text-secondary-foreground">
                      {resolvedSelectedAgent.agent_role}
                    </span>
                    {selectedAgentTurnCount >= 2 ? (
                      <span
                        data-testid="session-graph-same-agent-badge"
                        className="rounded-sm bg-status-warning/14 px-1.5 py-0.5 text-2xs font-medium tabular-nums text-status-warning"
                      >
                        {tr('graph.sameAgent', { n: selectedAgentTurnCount })}
                      </span>
                    ) : null}
                  </div>
                  <span
                    className={`rounded-sm px-1.5 py-0.5 text-2xs font-medium ${getTurnStatusBadgeClass(resolvedSelectedAgent.status)}`}
                  >
                    {formatTurnStatusLabel(resolvedSelectedAgent.status)}
                  </span>
                </div>

                <div className="flex flex-wrap items-center gap-3 text-2xs text-muted-foreground">
                  <span data-testid="graph-agent-detail-ids" className="inline-flex min-w-0 items-center gap-1 font-mono text-foreground">
                    <Icon name="cpu" className="size-3 shrink-0 text-muted-foreground" />
                    <span className="truncate">{(selectedAgentFacts === undefined ? '' : formatAgentRowIds(selectedAgentFacts, tr('summary.defaultModel'))) || resolvedSelectedAgent.model_label || tr('summary.defaultModel')}</span>
                  </span>
                  {showSelectedTime ? (
                    <span data-testid="graph-agent-detail-time" className="inline-flex items-center gap-1 tabular-nums">
                      <Icon name="clock" className="size-3 text-muted-foreground" />
                      {selectedSpent.durationMs > 0
                        ? formatDurationCompact(selectedSpent.durationMs)
                        : '—'}
                    </span>
                  ) : null}
                  {showSelectedTokens ? (
                    <span data-testid="graph-agent-detail-tokens" className="tabular-nums text-foreground">
                      {formatReported(selectedSpent.input, formatTokensInteger)}{' '}
                      {tr('inspector.facts.in')} /{' '}
                      {formatReported(selectedSpent.output, formatTokensInteger)}{' '}
                      {tr('inspector.facts.out')}
                    </span>
                  ) : null}
                  {selectedAgentInfo !== undefined && (selectedAgentInfo.asked > 0 || selectedAgentInfo.answered > 0) ? (
                    <span data-testid="graph-detail-consult-counts" className="tabular-nums text-muted-foreground">{`${tr('graph.asked', { n: selectedAgentInfo.asked })} · ${tr('graph.answered', { n: selectedAgentInfo.answered })}`}</span>
                  ) : null}
                  {selectedAgentInfo?.invocationId !== undefined && effectiveOnInspectInvocation !== undefined ? (
                    <Button variant="secondary" size="xs" testId="graph-detail-inspect-invocation" onClick={(): void => { if (selectedAgentInfo.invocationId !== undefined) effectiveOnInspectInvocation(selectedAgentInfo.invocationId); }}>{tr('inspector.inspectInvocation')}</Button>
                  ) : null}
                </div>

                {selectedMultiAgent !== null ? (
                  <p data-testid="graph-agent-multi-agent" className="text-2xs text-muted-foreground">
                    <span className="font-medium text-foreground">{tr('graph.multiAgent.on')}</span>
                    {multiAgentWords(selectedMultiAgent)}
                  </p>
                ) : null}

                {resolvedSelectedAgent.note !== null &&
                resolvedSelectedAgent.note !== undefined &&
                resolvedSelectedAgent.note.trim().length > 0 ? (
                  <p className="text-2xs text-muted-foreground">
                    {resolvedSelectedAgent.note}
                  </p>
                ) : null}

                {selectedCanTalk.length > 0 ? (
                  <div className="flex flex-wrap items-center gap-1.5 pt-0.5">
                    <span className="inline-flex items-center gap-1 text-2xs font-medium text-status-accent">
                      <Icon name="message-circle" className="size-3" />
                      {`${tr('graph.canTalk')}:`}
                    </span>
                    {selectedCanTalk.map((target) => {
                      const match = findTurnForConsultTarget(
                        session.turns,
                        inspectedTurn,
                        target,
                      );
                      return match !== null ? (
                        <button
                          key={target}
                          type="button"
                          {...part('chip', { tone: 'accent' })}
                          data-testid={`graph-consult-target-${target}`}
                          onClick={() => {
                            handleJumpToConsultTarget(inspectedTurn.id, target);
                          }}
                          className="inline-flex cursor-pointer items-center gap-1 rounded-sm bg-status-accent/14 px-2 py-0.5 text-2xs font-medium text-status-accent transition-colors hover:bg-status-accent/22"
                        >
                          <span>{target}</span>
                          <Icon name="arrow-right" className="size-2.5" />
                          <span className="opacity-85">{match.turn.title}</span>
                        </button>
                      ) : (
                        <span
                          key={target}
                          {...part('chip', { tone: 'neutral' })}
                          data-testid={`graph-consult-target-${target}`}
                          className="inline-flex items-center rounded-sm bg-secondary px-2 py-0.5 text-2xs text-muted-foreground"
                        >
                          {target}
                        </span>
                      );
                    })}
                  </div>
                ) : null}
              </div>

              <div className="min-w-0 space-y-1.5 border-t border-border pt-3 md:border-t-0 md:border-l md:pt-0 md:pl-4">
                <div className="text-xs font-medium text-muted-foreground">
                  {tr('graph.recordedOutputs')}
                </div>
                {inspectedTurn.outputs.length > 0 ? (
                  <ul className="space-y-2">
                    {inspectedTurn.outputs.map((output) => (
                      <li key={output.id}>
                        <div className="flex items-center justify-between gap-2">
                          <span className="font-medium text-foreground">
                            {output.label}
                          </span>
                          <span {...part('badge', { variant: 'secondary', tone: 'neutral' })} className="rounded-sm bg-secondary px-1.5 py-0.5 text-3xs text-secondary-foreground">
                            {output.kind}
                          </span>
                        </div>
                        <p className="mt-0.5 text-2xs text-muted-foreground">
                          {output.summary}
                        </p>
                      </li>
                    ))}
                  </ul>
                ) : (
                  <p className="text-2xs text-muted-foreground">
                    {tr('graph.noOutputs')}
                  </p>
                )}
              </div>
            </div>
          ) : (
            <SessionStepPanel
              key={inspectedTurn.id}
              session={session}
              turn={inspectedTurn}
              draft={stepDrafts.get(inspectedTurn.id) ?? null}
              onDraft={(next): void => {
                const turnId = inspectedTurn.id;
                setStepDrafts((was) => {
                  const map = new Map(was);
                  if (next === null) map.delete(turnId);
                  else map.set(turnId, next);
                  return map;
                });
              }}
            />
          )}
          {resolvedSelectedAgent === null && inspectedTurn.outputs.length > 0 ? (
            <div {...part('well')} className="space-y-1.5 rounded-md bg-muted/50 p-3">
              <div className="text-xs font-medium text-muted-foreground">
                {tr('graph.recordedOutputs')}
              </div>
              <ul className="space-y-2">
                {inspectedTurn.outputs.map((output) => (
                  <li key={output.id}>
                    <div className="flex items-center justify-between gap-2">
                      <span className="font-medium text-foreground">
                        {output.label}
                      </span>
                      <span {...part('badge', { variant: 'secondary', tone: 'neutral' })} className="rounded-sm bg-secondary px-1.5 py-0.5 text-3xs text-secondary-foreground">
                        {output.kind}
                      </span>
                    </div>
                    <p className="mt-0.5 text-2xs text-muted-foreground">
                      {output.summary}
                    </p>
                  </li>
                ))}
              </ul>
            </div>
          ) : null}
        </div>
      ) : null}

      {nestedOpen?.kind === 'handover' ? (
        <NestedHandoverDrawer
          session={session}
          handovers={handovers}
          childId={nestedOpen.handover.child_session_id}
          record={nestedOpen.handover}
          pipeline={pipeline}
          treeAssets={treeAssets}
          catalogClient={effectiveAssetCatalogClient}
          onClose={() => { setNestedOpen(null); }}
        />
      ) : nestedOpen === null || pipeline === null ? null : (
        <DrawerLayer>
          {nestedOpen.kind === 'session' ? <NestedSessionOverview pipeline={pipeline} sessionId={nestedOpen.sessionId} onOpen={setNestedOpen} onClose={() => { setNestedOpen(null); }} /> : null}
          {nestedOpen.kind === 'node' ? <NestedNodeDrawer key={`${nestedOpen.sessionId}/${nestedOpen.node.id}`} open={nestedOpen} onInspectInvocation={effectiveOnInspectInvocation} onClose={() => { setNestedOpen(null); }} /> : null}
        </DrawerLayer>
      )}
    </div>
  );
}

function SessionGraphPluginView(props: SessionViewProps): ReactElement {
  const {
    session,
    agents,
    selectedTurnId,
    onSelectTurn,
    onOpenView,
    onAddTurn,
  } = props;
  return (
    <SessionGraphView
      session={session}
      agents={agents}
      selectedTurnId={selectedTurnId}
      onSelectTurn={onSelectTurn}
      onOpenTurnTab={(turnId) => {
        onSelectTurn(turnId);
        onOpenView('turn');
      }}
      onOpenAddTurn={onAddTurn}
    />
  );
}

export default SessionGraphPluginView;
