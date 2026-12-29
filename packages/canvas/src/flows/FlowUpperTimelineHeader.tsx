import { useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from 'react';
import type { KeyboardEvent, ReactElement } from 'react';
import { describeNodeAgent, stepAfterCadence, stepSegment, stepWaitsForMe } from '@prometheon/contracts';
import type {
  AgentProfile,
  FlowNode,
  FlowRoundDef,
  FlowTurnDef,
  NodeId,
  NodeRuntimeState,
  ValidationSeverity,
} from '@prometheon/contracts';
import {
  formatFlowStepOutputBadge,
  getTurnContainerTone,
  resolveFlowStepOutputSpec,
  useAgentRosterStore,
  useFlowGraphStore,
  useRunTelemetryStore,
} from '@prometheon/domain';
import type { RunTelemetryStoreState, TurnContainerTone } from '@prometheon/domain';
import { Icon, formatNumber, part, translate, useI18n } from '@prometheon/ui';
import type { Locale, MessageKey, MessageParams } from '@prometheon/ui';
import { FlowRepeatDrawer } from './FlowRepeatDrawer';
import { FlowRoundsManagerPopover } from './FlowRoundsManagerPopover';
import { stepNameRefusalText } from './validationWords';
import { useStepHoverStore } from './stepHoverStore';

export interface FlowUpperTimelineHeaderProps {
  readonly activeTurnFilter: string | null;
  readonly selectedStepId?: string | null | undefined;
  readonly onSelectTurn: (turnId: string | null) => void;
  readonly activeRoundFilter?: string | null | undefined;
  readonly onSelectRound?: ((roundId: string | null) => void) | undefined;
  readonly rosterAgents?: readonly AgentProfile[] | undefined;
  /** Clears the step filter (and round focus) so every step shows on the canvas. */
  readonly onShowAllSteps?: (() => void) | undefined;
  /** Called with the id of a step created through "Add step" (e.g. to open it for naming). */
  readonly onStepAdded?: ((stepId: string) => void) | undefined;
  readonly isValidationPanelOpen?: boolean | undefined;
  readonly onToggleValidationPanel?: (() => void) | undefined;
}

type TimelineSegment =
  | {
      readonly kind: 'round';
      readonly sortOrder: number;
      readonly tieBreak: number;
      readonly round: FlowRoundDef;
      readonly turns: readonly FlowTurnDef[];
    }
  | {
      readonly kind: 'turn';
      readonly sortOrder: number;
      readonly tieBreak: number;
      readonly turn: FlowTurnDef;
    };

/** What a step looks like while (or after) a run: derived from its agents' node status. */
type StepRunState = 'idle' | 'running' | 'done' | 'failed';

interface StepPreviewAnchor {
  readonly stepId: string;
  readonly left: number;
}

const STEP_PREVIEW_WIDTH_PX = 272;
const STEP_PREVIEW_EDGE_GAP_PX = 8;
const RUN_STATE_ENTRY_SEPARATOR = '\u0000';
const RUN_STATE_FIELD_SEPARATOR = '\u0001';

function parseTurnNumber(turn: FlowTurnDef, fallbackIndex: number): string {
  const match = /^(\d+)\b/.exec(turn.title.trim());
  if (match !== null && match[1] !== undefined) {
    return match[1];
  }
  return String(turn.order_index > 0 ? turn.order_index : fallbackIndex + 1);
}

function parseTurnShortName(turn: FlowTurnDef): string {
  const trimmed = turn.title.trim();
  const stripped = trimmed.replace(/^\d+\s+/, '').trim();
  return stripped.length > 0 ? stripped : trimmed;
}

interface StepRunMembersEntry {
  readonly turnId: string;
  readonly agentMemberIds: readonly NodeId[];
  readonly otherMemberIds: readonly NodeId[];
}

const stepRunStateKeyCache = new WeakMap<
  Readonly<Record<string, NodeRuntimeState>>,
  WeakMap<readonly StepRunMembersEntry[], string>
>();

function summarizeStepRunState(
  entry: StepRunMembersEntry,
  nodesById: Readonly<Record<string, NodeRuntimeState>>,
): StepRunState {
  const { agentMemberIds, otherMemberIds } = entry;
  let finishedCount = 0;
  let isRunning = false;
  for (let idx = 0; idx < agentMemberIds.length; idx += 1) {
    const id = agentMemberIds[idx];
    if (id === undefined) continue;
    const status = nodesById[id]?.status;
    if (status === 'Failed') {
      return 'failed';
    }
    if (status === 'Running') {
      isRunning = true;
    } else if (status === 'Succeeded' || status === 'Skipped') {
      finishedCount += 1;
    }
  }
  if (isRunning) {
    return 'running';
  }
  for (let idx = 0; idx < otherMemberIds.length; idx += 1) {
    const id = otherMemberIds[idx];
    if (id === undefined) continue;
    if (nodesById[id]?.status === 'Running') {
      return 'running';
    }
  }
  return agentMemberIds.length > 0 && finishedCount === agentMemberIds.length
    ? 'done'
    : 'idle';
}

function computeStepRunStateKey(
  nodesById: Readonly<Record<string, NodeRuntimeState>>,
  stepRunMembers: readonly StepRunMembersEntry[],
): string {
  if (stepRunMembers.length === 0) {
    return '';
  }
  let byMembers = stepRunStateKeyCache.get(nodesById);
  const cached = byMembers?.get(stepRunMembers);
  if (cached !== undefined) {
    return cached;
  }
  let key = '';
  for (let idx = 0; idx < stepRunMembers.length; idx += 1) {
    const entry = stepRunMembers[idx];
    if (entry === undefined) continue;
    const runState = summarizeStepRunState(entry, nodesById);
    if (runState !== 'idle') {
      key =
        key.length === 0
          ? `${entry.turnId}${RUN_STATE_FIELD_SEPARATOR}${runState}`
          : `${key}${RUN_STATE_ENTRY_SEPARATOR}${entry.turnId}${RUN_STATE_FIELD_SEPARATOR}${runState}`;
    }
  }
  if (byMembers === undefined) {
    byMembers = new WeakMap<readonly StepRunMembersEntry[], string>();
    stepRunStateKeyCache.set(nodesById, byMembers);
  }
  byMembers.set(stepRunMembers, key);
  return key;
}

function parseStepRunStates(key: string): ReadonlyMap<string, StepRunState> {
  const map = new Map<string, StepRunState>();
  if (key.length === 0) {
    return map;
  }
  for (const entry of key.split(RUN_STATE_ENTRY_SEPARATOR)) {
    const separatorIndex = entry.lastIndexOf(RUN_STATE_FIELD_SEPARATOR);
    if (separatorIndex <= 0) {
      continue;
    }
    const state = entry.slice(separatorIndex + 1);
    if (state === 'running' || state === 'done' || state === 'failed') {
      map.set(entry.slice(0, separatorIndex), state);
    }
  }
  return map;
}

/** Same tint family as the step's frame on the canvas, so the two read as one thing. */
function getToneNodeClass(tone: TurnContainerTone): string {
  switch (tone) {
    case 'slate':
      // Translucent ink so the neutral node still reads on the hover and selected fills.
      return 'bg-foreground/8 text-foreground';
    case 'violet':
      return 'bg-foreground/15 text-foreground';
    default:
      return tone satisfies never;
  }
}

function getStepNodeClass(input: {
  readonly tone: TurnContainerTone;
  readonly isSelected: boolean;
  readonly isEmpty: boolean;
  readonly runState: StepRunState;
}): string {
  const { tone, isSelected, isEmpty, runState } = input;
  if (runState === 'failed') {
    return 'bg-status-error text-primary-foreground';
  }
  if (runState === 'done') {
    return 'bg-status-success text-primary-foreground';
  }
  if (isSelected) {
    return 'bg-primary-solid text-primary-solid-foreground shadow-primary';
  }
  if (isEmpty) {
    return 'border border-dashed border-border-strong text-muted-foreground';
  }
  return getToneNodeClass(tone);
}

/** When a step marked before or after the card rounds runs; `null` for a step of the rounds. */
function stepMarkLabel(turn: FlowTurnDef): MessageKey | null {
  const segment = stepSegment(turn);
  switch (segment) {
    case 'before':
      return 'flowGraph.timeline.onceBefore';
    case 'main':
      return null;
    case 'after':
      return stepAfterCadence(turn) === 'session_end' ? 'flowGraph.timeline.onceAtEnd' : 'flowGraph.timeline.afterEachRound';
    default:
      return segment satisfies never;
  }
}

function describeStepRuns(
  turn: FlowTurnDef,
  members: readonly FlowNode[],
  t: (key: MessageKey, params?: MessageParams) => string,
  locale: Locale,
): readonly string[] {
  const mark = stepMarkLabel(turn);
  const lines: string[] = mark !== null ? [t(mark)] : [];
  const conversationTurns = turn.conversation_turns ?? 0;
  if (conversationTurns > 0) {
    lines.push(
      t(conversationTurns === 1 ? 'flowGraph.timeline.conversation.one' : 'flowGraph.timeline.conversation.other', { count: formatNumber(conversationTurns, locale) }),
    );
  }
  for (const member of members) {
    if ('LoopController' in member.kind) {
      const rounds = member.kind.LoopController.policy.max_iterations;
      lines.push(
        t(rounds === 1 ? 'flowGraph.timeline.repeats.one' : 'flowGraph.timeline.repeats.other', { count: formatNumber(rounds, locale) }),
      );
    }
  }
  if (lines.length === 0) {
    lines.push(t('flowGraph.timeline.singlePass'));
  }
  return lines;
}

/** A gate after the step, or with `waits` the stop before a step that waits for the person. */
function TimelineGateDiamond(props: {
  readonly turn: FlowTurnDef;
  readonly className?: string | undefined;
  readonly waits?: boolean | undefined;
}): ReactElement | null {
  const { turn, className = 'mx-1', waits = false } = props;
  const { t } = useI18n();
  if (waits ? !stepWaitsForMe(turn) : turn.gate == null || turn.gate.kind === 'pre_turn_wait_for_me') return null;
  const prompt = turn.gate?.prompt?.trim() ?? '';
  const title = waits
    ? t('flowGraph.timeline.waitTitle', { step: turn.title })
    : `${t('glossary.gate.label')} (${turn.gate?.kind ?? ''})${prompt.length > 0 ? `: ${prompt}` : ''}`;
  return (
    <span
      data-testid={`timeline-${waits ? 'wait' : 'gate'}-diamond-${turn.id}`}
      data-gate-kind={waits ? 'wait_for_me' : turn.gate?.kind}
      title={title}
      className={`relative inline-flex size-4 shrink-0 items-center justify-center ${className}`}
    >
      <span aria-hidden="true" className="size-2.5 rotate-45 rounded-xs border border-status-warning/75 bg-status-warning/18" />
      <span className="sr-only">{title}</span>
    </span>
  );
}

function StepRail(props: {
  readonly tone?: 'default' | 'done' | undefined;
  readonly withArrow?: boolean | undefined;
  readonly gateTurn?: FlowTurnDef | undefined;
  /** The step after the rail: its Wait for me stop sits here, before it starts. */
  readonly waitTurn?: FlowTurnDef | undefined;
}): ReactElement {
  const { tone = 'default', withArrow = true, gateTurn, waitTurn } = props;
  const lineClass = tone === 'done' ? 'bg-status-success/70' : 'bg-border-strong';
  const arrowClass = tone === 'done' ? 'text-status-success' : 'text-muted-foreground/70';
  const hasGate = (gateTurn?.gate != null && gateTurn.gate.kind !== 'pre_turn_wait_for_me') || (waitTurn !== undefined && stepWaitsForMe(waitTurn));
  return (
    <span aria-hidden={hasGate ? undefined : true} className="flex min-w-6 max-w-24 flex-1 items-center">
      <span className={`h-px min-w-0 flex-1 transition-colors ${lineClass}`} />
      {gateTurn !== undefined ? <TimelineGateDiamond turn={gateTurn} /> : null}
      {waitTurn !== undefined ? <TimelineGateDiamond turn={waitTurn} waits /> : null}
      {hasGate ? <span className={`h-px min-w-1 flex-1 transition-colors ${lineClass}`} /> : null}
      {withArrow ? <Icon name="chevron-right" className={`-ml-2 h-3 w-3 shrink-0 transition-colors ${arrowClass}`} /> : null}
    </span>
  );
}

export function FlowUpperTimelineHeader(
  props: FlowUpperTimelineHeaderProps,
): ReactElement {
  const {
    activeTurnFilter,
    selectedStepId,
    onSelectTurn,
    activeRoundFilter,
    onSelectRound,
    rosterAgents,
    onShowAllSteps,
    onStepAdded,
    isValidationPanelOpen = false,
    onToggleValidationPanel,
  } = props;

  const flowUiMeta = useFlowGraphStore((state) => state.flowUiMeta);
  const { locale, t } = useI18n();
  const nodes = useFlowGraphStore((state) => state.nodes);
  const edges = useFlowGraphStore((state) => state.edges);
  const validationDiagnostics = useFlowGraphStore((state) => state.validationDiagnostics);
  const isValidatingDraft = useFlowGraphStore((state) => state.isValidatingDraft);
  const storeAgents = useAgentRosterStore((state) => state.agents);
  const effectiveRosterAgents = rosterAgents ?? storeAgents;

  const rootRef = useRef<HTMLDivElement>(null);
  const scrollerRef = useRef<HTMLDivElement>(null);
  const railRef = useRef<HTMLDivElement>(null);
  const [scrollEdges, setScrollEdges] = useState<{
    readonly canScrollLeft: boolean;
    readonly canScrollRight: boolean;
  }>({ canScrollLeft: false, canScrollRight: false });
  const [isRoundsManagerOpen, setIsRoundsManagerOpen] =
    useState<boolean>(false);
  const [focusedRoundId, setFocusedRoundId] = useState<string | null>(null);
  const [previewAnchor, setPreviewAnchor] = useState<StepPreviewAnchor | null>(
    null,
  );
  // Rename in place: the step's title becomes a field; its refusal floats under it like the preview.
  const [renaming, setRenaming] = useState<
    (StepPreviewAnchor & { readonly draft: string; readonly error: string | null }) | null
  >(null);
  const skipRenameBlurRef = useRef<boolean>(false);
  const focusStepIdRef = useRef<string | null>(null);
  const renameErrorId = useId();

  // After a move or a rename the step keeps the focus, wherever its button now sits.
  useLayoutEffect(() => {
    const stepId = focusStepIdRef.current;
    if (stepId === null) return;
    focusStepIdRef.current = null;
    railRef.current?.querySelectorAll<HTMLButtonElement>('button[data-step-node="true"]').forEach((button) => {
      if (button.dataset.stepId === stepId) button.focus();
    });
  });

  const sortedTurns = useMemo<readonly FlowTurnDef[]>(() => {
    const turns = flowUiMeta?.turns ?? [];
    return [...turns].sort((a, b) => a.order_index - b.order_index);
  }, [flowUiMeta]);

  const sortedRounds = useMemo<readonly FlowRoundDef[]>(() => {
    const rounds = flowUiMeta?.rounds ?? [];
    return [...rounds].sort((a, b) => a.order_index - b.order_index);
  }, [flowUiMeta]);

  const membersByTurnId = useMemo<ReadonlyMap<string, readonly FlowNode[]>>(
    () => {
      const map = new Map<string, FlowNode[]>();
      for (const node of nodes) {
        const turnId = node.ui_meta?.turn_id;
        if (turnId !== undefined && turnId !== null && turnId.length > 0) {
          const list = map.get(turnId);
          if (list === undefined) {
            map.set(turnId, [node]);
          } else {
            list.push(node);
          }
        }
      }
      return map;
    },
    [nodes],
  );

  const turnIndexById = useMemo<ReadonlyMap<string, number>>(() => {
    const map = new Map<string, number>();
    sortedTurns.forEach((turn, idx) => {
      map.set(turn.id, idx);
    });
    return map;
  }, [sortedTurns]);

  const { errorCount, warningCount, validationByTurnId } = useMemo(() => {
    const nodeTurnById = new Map<string, string>(nodes.flatMap((n) => (n.ui_meta?.turn_id != null ? [[n.id, n.ui_meta.turn_id]] : [])));
    const byTurn = new Map<string, { severity: ValidationSeverity; count: number }>();
    let errors = 0; let warnings = 0;
    for (const d of validationDiagnostics) {
      if (d.severity === 'error') errors += 1; else warnings += 1;
      const tid = d.turn_id ?? (d.node_id != null ? nodeTurnById.get(d.node_id) : undefined) ?? (d.loop_id != null ? nodeTurnById.get(d.loop_id) : undefined);
      if (tid == null) continue;
      const cur = byTurn.get(tid);
      byTurn.set(tid, { severity: cur?.severity === 'error' || d.severity === 'error' ? 'error' : 'warning', count: (cur?.count ?? 0) + 1 });
    }
    return { errorCount: errors, warningCount: warnings, validationByTurnId: byTurn };
  }, [nodes, validationDiagnostics]);

  const stepRunMembers = useMemo<readonly StepRunMembersEntry[]>(
    () =>
      sortedTurns.map((turn) => {
        const members = membersByTurnId.get(turn.id) ?? [];
        const agentMemberIds: NodeId[] = [];
        const otherMemberIds: NodeId[] = [];
        for (const member of members) {
          if ('Agent' in member.kind || 'Harness' in member.kind) {
            agentMemberIds.push(member.id);
          } else {
            otherMemberIds.push(member.id);
          }
        }
        return {
          turnId: turn.id,
          agentMemberIds,
          otherMemberIds,
        };
      }),
    [sortedTurns, membersByTurnId],
  );

  const selectStepRunStateKey = useCallback(
    (state: RunTelemetryStoreState): string =>
      computeStepRunStateKey(state.nodesById, stepRunMembers),
    [stepRunMembers],
  );

  // WeakMap-memoized by `(nodesById, stepRunMembers)` so 30 Hz log/live-text updates
  // resolve in O(1) without scanning turns, and the header only re-renders on transitions.
  const stepRunStateKey = useRunTelemetryStore(selectStepRunStateKey);

  const stepRunStateById = useMemo<ReadonlyMap<string, StepRunState>>(
    () => parseStepRunStates(stepRunStateKey),
    [stepRunStateKey],
  );

  const timelineSegments = useMemo<readonly TimelineSegment[]>(() => {
    const segments: TimelineSegment[] = [];
    const assignedTurnIds = new Set<string>();

    for (const round of sortedRounds) {
      const roundTurnIdSet = new Set(round.turn_ids);
      const memberTurns = sortedTurns.filter((turn) => {
        if (!roundTurnIdSet.has(turn.id) || assignedTurnIds.has(turn.id)) {
          return false;
        }
        assignedTurnIds.add(turn.id);
        return true;
      });
      const firstMember = memberTurns[0];
      const sortOrder =
        firstMember !== undefined
          ? firstMember.order_index
          : 100_000 + round.order_index;

      segments.push({
        kind: 'round',
        sortOrder,
        tieBreak: round.order_index,
        round,
        turns: memberTurns,
      });
    }

    for (const turn of sortedTurns) {
      if (!assignedTurnIds.has(turn.id)) {
        segments.push({
          kind: 'turn',
          sortOrder: turn.order_index,
          tieBreak: turn.order_index,
          turn,
        });
      }
    }

    segments.sort(
      (left, right) =>
        left.sortOrder - right.sortOrder || left.tieBreak - right.tieBreak,
    );
    return segments;
  }, [sortedRounds, sortedTurns]);

  const nextRoundConnectors = useMemo(() => {
    const turnById = new Map<string, FlowTurnDef>(sortedTurns.map((turn) => [turn.id, turn]));
    const nodeTurnById = new Map<string, string>();
    for (const node of nodes) {
      const tId = node.ui_meta?.turn_id;
      if (tId !== undefined && tId !== null && tId.length > 0) nodeTurnById.set(node.id, tId);
    }
    const items: { readonly id: string; readonly detail: string; readonly targetTurnId: string | null }[] = [];
    for (const edge of edges) {
      if (edge.kind === 'Forward' && edge.interaction === 'NextRound') {
        const srcTitle = turnById.get(nodeTurnById.get(edge.source_node) ?? '')?.title;
        const tgtTurnId = nodeTurnById.get(edge.target_node) ?? null;
        const tgtTitle = tgtTurnId !== null ? turnById.get(tgtTurnId)?.title : undefined;
        items.push({
          id: edge.id,
          detail: srcTitle !== undefined && tgtTitle !== undefined ? `${srcTitle} → ${tgtTitle}` : translate(locale, 'flowGraph.timeline.returnNextRound'),
          targetTurnId: tgtTurnId,
        });
      }
    }
    if (items.length === 0) {
      const loopNode = nodes.find((n) => 'LoopController' in n.kind);
      if (edges.some((e) => e.kind === 'LoopBack') || loopNode !== undefined || sortedRounds.some((r) => r.turn_ids.length > 0)) {
        const loopTurnId = loopNode !== undefined ? (nodeTurnById.get(loopNode.id) ?? null) : null;
        const loopTurnTitle = loopTurnId !== null ? turnById.get(loopTurnId)?.title : undefined;
        const maxIter = loopNode !== undefined && 'LoopController' in loopNode.kind ? loopNode.kind.LoopController.policy.max_iterations : null;
        items.push({
          id: 'active-loop-next-round',
          detail: loopTurnTitle !== undefined && maxIter !== null ? `${loopTurnTitle} · ${translate(locale, maxIter === 1 ? 'flowGraph.timeline.upTo.one' : 'flowGraph.timeline.upTo.other', { count: formatNumber(maxIter, locale) })}` : (loopTurnTitle ?? translate(locale, 'flowGraph.timeline.activeLoop')),
          targetTurnId: loopTurnId,
        });
      }
    }
    return items;
  }, [edges, locale, nodes, sortedRounds, sortedTurns]);

  const lastSegmentTurn = useMemo<FlowTurnDef | undefined>(() => {
    for (let idx = timelineSegments.length - 1; idx >= 0; idx -= 1) {
      const seg = timelineSegments[idx];
      if (seg?.kind === 'turn') return seg.turn;
      const lastInner = seg?.turns[seg.turns.length - 1];
      if (lastInner !== undefined) return lastInner;
    }
    return undefined;
  }, [timelineSegments]);

  const syncScrollEdges = useCallback((): void => {
    const scroller = scrollerRef.current;
    if (scroller === null) {
      return;
    }
    const canScrollLeft = scroller.scrollLeft > 1;
    const canScrollRight =
      scroller.scrollLeft + scroller.clientWidth < scroller.scrollWidth - 1;
    setScrollEdges((prev) =>
      prev.canScrollLeft === canScrollLeft &&
      prev.canScrollRight === canScrollRight
        ? prev
        : { canScrollLeft, canScrollRight },
    );
  }, []);

  // Long flows scroll sideways: fade the edge that hides more steps. Watching both the
  // scroller (window resizes) and the rail (steps added, renamed, removed) keeps it right.
  useEffect(() => {
    syncScrollEdges();
    const scroller = scrollerRef.current;
    const rail = railRef.current;
    if (
      scroller === null ||
      rail === null ||
      typeof ResizeObserver === 'undefined'
    ) {
      return undefined;
    }
    const observer = new ResizeObserver(() => {
      syncScrollEdges();
    });
    observer.observe(scroller);
    observer.observe(rail);
    return (): void => {
      observer.disconnect();
    };
  }, [syncScrollEdges]);

  // Never leave a canvas frame lit after the timeline goes away.
  useEffect(() => {
    return (): void => {
      useStepHoverStore.getState().setHoveredStepId(null);
    };
  }, []);

  const anchorLeft = (element: HTMLElement): number => {
    const rootRect = rootRef.current?.getBoundingClientRect();
    const stepRect = element.getBoundingClientRect();
    const rawLeft = rootRect !== undefined ? stepRect.left - rootRect.left : 0;
    const maxLeft =
      rootRect !== undefined
        ? Math.max(
            STEP_PREVIEW_EDGE_GAP_PX,
            rootRect.width - STEP_PREVIEW_WIDTH_PX - STEP_PREVIEW_EDGE_GAP_PX,
          )
        : rawLeft;
    return Math.min(Math.max(STEP_PREVIEW_EDGE_GAP_PX, rawLeft), maxLeft);
  };

  const openStepPreview = (stepId: string, element: HTMLElement): void => {
    setPreviewAnchor({ stepId, left: anchorLeft(element) });
    useStepHoverStore.getState().setHoveredStepId(stepId);
  };

  const closeStepPreview = (stepId: string): void => {
    setPreviewAnchor((prev) => (prev?.stepId === stepId ? null : prev));
    const hoverStore = useStepHoverStore.getState();
    if (hoverStore.hoveredStepId === stepId) {
      hoverStore.setHoveredStepId(null);
    }
  };

  const dismissStepPreview = (): void => {
    setPreviewAnchor(null);
    useStepHoverStore.getState().setHoveredStepId(null);
  };

  const otherStepNames = (stepId: string): string[] =>
    sortedTurns.filter((other) => other.id !== stepId).map((other) => other.title);

  // A name an older flow kept against the rule says why at once.
  const beginRename = (turn: FlowTurnDef, element: HTMLElement): void => {
    skipRenameBlurRef.current = false;
    dismissStepPreview();
    setRenaming({ stepId: turn.id, left: anchorLeft(element), draft: turn.title, error: stepNameRefusalText(turn.title, otherStepNames(turn.id)) });
  };

  /** Closes the field without a second commit from its blur, and gives the focus back to the step. */
  const endRename = (stepId: string): void => {
    skipRenameBlurRef.current = true;
    focusStepIdRef.current = stepId;
    setRenaming(null);
  };

  /** One place earlier or later in the step order; nothing at the ends. */
  const moveStep = (stepId: string, delta: -1 | 1): void => {
    const to = (turnIndexById.get(stepId) ?? -1) + delta;
    if (to < 0 || to >= sortedTurns.length) return;
    focusStepIdRef.current = stepId;
    useFlowGraphStore.getState().moveFlowTurn(stepId, to);
  };

  // F2 renames the focused step; Alt+←/→ move it. The canvas keys use no Alt and no F2.
  const handleStepKeyDown = (turn: FlowTurnDef, event: KeyboardEvent<HTMLButtonElement>): void => {
    const arrow = event.key === 'ArrowLeft' ? -1 : event.key === 'ArrowRight' ? 1 : 0;
    if (event.key === 'F2') {
      event.preventDefault();
      beginRename(turn, event.currentTarget);
    } else if (arrow !== 0 && event.altKey && !event.metaKey && !event.ctrlKey && !event.shiftKey) {
      event.preventDefault();
      event.stopPropagation();
      moveStep(turn.id, arrow);
    }
  };

  const handleRailKeyDown = (event: KeyboardEvent<HTMLDivElement>): void => {
    if (
      event.key !== 'ArrowRight' &&
      event.key !== 'ArrowLeft' &&
      event.key !== 'Home' &&
      event.key !== 'End'
    ) {
      return;
    }
    const stepButtons = Array.from(
      event.currentTarget.querySelectorAll<HTMLButtonElement>(
        'button[data-step-node="true"]',
      ),
    );
    const currentIndex = stepButtons.findIndex(
      (button) => button === document.activeElement,
    );
    if (currentIndex === -1) {
      return;
    }
    event.preventDefault();
    const lastIndex = stepButtons.length - 1;
    const nextIndex =
      event.key === 'Home'
        ? 0
        : event.key === 'End'
          ? lastIndex
          : event.key === 'ArrowRight'
            ? Math.min(lastIndex, currentIndex + 1)
            : Math.max(0, currentIndex - 1);
    stepButtons[nextIndex]?.focus();
  };

  const hasRoundFilter =
    activeRoundFilter !== undefined && activeRoundFilter !== null;
  const isAllStepsSelected = activeTurnFilter === null && !hasRoundFilter;

  const renderStepNode = (
    turn: FlowTurnDef,
    fallbackIndex: number,
  ): ReactElement => {
    const members = membersByTurnId.get(turn.id) ?? [];
    const isSelected =
      activeTurnFilter === turn.id || selectedStepId === turn.id;
    const isEmpty = members.length === 0;
    const runState = stepRunStateById.get(turn.id) ?? 'idle';
    const stepNumber = parseTurnNumber(turn, fallbackIndex);
    const shortName = parseTurnShortName(turn);
    const stepOutput = resolveFlowStepOutputSpec(
      turn,
      members,
      effectiveRosterAgents,
    );
    const stepOutputLabel = formatFlowStepOutputBadge(stepOutput);
    const tone = getTurnContainerTone(
      turnIndexById.get(turn.id) ?? fallbackIndex,
    );
    const hasLoop = members.some((member) => 'LoopController' in member.kind);
    const isConversation = (turn.conversation_turns ?? 0) > 0;
    const turnDiag = validationByTurnId.get(turn.id);
    const markLabel = stepMarkLabel(turn);

    // Same box as the step's button, so nothing on the rail moves while the name is written.
    if (renaming !== null && renaming.stepId === turn.id) {
      return (
        <div key={turn.id} data-testid={`timeline-turn-${turn.id}`} className="flex shrink-0 items-center gap-2 rounded-lg bg-primary/10 py-1 pr-2.5 pl-1">
          <span aria-hidden="true" className={`flex size-7 shrink-0 items-center justify-center rounded-full text-2xs font-semibold tabular-nums ${getStepNodeClass({ tone, isSelected: true, isEmpty, runState })}`}>
            {stepNumber}
          </span>
          <span className="flex min-w-0 flex-col gap-0.5">
            <input
              {...part('field', { size: 'xs', state: { invalid: renaming.error !== null } })}
              type="text"
              autoFocus
              data-testid={`timeline-turn-rename-${turn.id}`}
              aria-label={t('flowGraph.timeline.stepName', { n: stepNumber })}
              aria-invalid={renaming.error !== null}
              aria-describedby={renaming.error !== null ? renameErrorId : undefined}
              value={renaming.draft}
              onChange={(event): void => {
                const draft = event.currentTarget.value;
                setRenaming({ ...renaming, draft, error: stepNameRefusalText(draft, otherStepNames(turn.id)) });
              }}
              onKeyDown={(event): void => {
                if (event.key === 'Enter') {
                  event.preventDefault();
                  const refusal = useFlowGraphStore.getState().renameFlowTurn(turn.id, renaming.draft);
                  if (refusal === null) endRename(turn.id);
                  else setRenaming({ ...renaming, error: refusal });
                } else if (event.key === 'Escape') {
                  event.preventDefault();
                  endRename(turn.id);
                }
              }}
              onBlur={(): void => {
                if (skipRenameBlurRef.current) return;
                // Leaving keeps a name the store takes; a refused one changes nothing.
                useFlowGraphStore.getState().renameFlowTurn(turn.id, renaming.draft);
                setRenaming(null);
              }}
              className={`h-4 w-[132px] rounded-sm bg-field px-1 text-xs font-semibold text-foreground ring-1 outline-none focus:ring-2 ${renaming.error !== null ? 'ring-status-error/70' : 'ring-ring/50'}`}
            />
            <span className="max-w-[168px] truncate font-mono text-3xs leading-3 text-muted-foreground">{stepOutputLabel}</span>
          </span>
        </div>
      );
    }

    return (
      <button
        {...part('step-rail-node', { variant: tone === 'slate' ? 'plain' : 'tinted', status: runState, state: { selected: isSelected, ran: runState === 'done' } })}
        key={turn.id}
        type="button"
        data-testid={`timeline-turn-${turn.id}`}
        data-step-id={turn.id}
        aria-keyshortcuts="F2 Alt+ArrowLeft Alt+ArrowRight"
        onKeyDown={(event): void => { handleStepKeyDown(turn, event); }}
        onDoubleClick={(event): void => { beginRename(turn, event.currentTarget); }}
        data-step-node="true"
        data-step-tone={tone}
        data-step-run-state={runState}
        data-validation-severity={turnDiag?.severity ?? 'none'}
        aria-pressed={isSelected}
        onClick={(): void => {
          onSelectTurn(
            isSelected && activeTurnFilter === turn.id ? null : turn.id,
          );
        }}
        onMouseEnter={(event): void => {
          openStepPreview(turn.id, event.currentTarget);
        }}
        onMouseLeave={(): void => {
          closeStepPreview(turn.id);
        }}
        onFocus={(event): void => {
          openStepPreview(turn.id, event.currentTarget);
        }}
        onBlur={(): void => {
          closeStepPreview(turn.id);
        }}
        className={
          isSelected
            ? 'group flex shrink-0 cursor-pointer items-center gap-2 rounded-lg bg-primary/10 py-1 pr-2.5 pl-1 text-left transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50'
            : 'group flex shrink-0 cursor-pointer items-center gap-2 rounded-lg py-1 pr-2.5 pl-1 text-left transition-colors hover:bg-accent/70 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50'
        }
      >
        <span
          aria-hidden="true"
          className={`relative flex size-7 shrink-0 items-center justify-center rounded-full text-2xs font-semibold tabular-nums transition-[background-color,color,box-shadow,transform] duration-150 group-hover:scale-105 ${getStepNodeClass(
            { tone, isSelected, isEmpty, runState },
          )}`}
        >
          {runState === 'running' ? (
            <span className="absolute -inset-[3px] animate-pulse rounded-full ring-2 ring-status-running/70" />
          ) : null}
          {runState === 'done' ? (
            <Icon name="check" className="h-3.5 w-3.5" strokeWidth={3} />
          ) : runState === 'failed' ? (
            <Icon name="x" className="h-3.5 w-3.5" strokeWidth={3} />
          ) : (
            stepNumber
          )}
        </span>

        <span className="flex min-w-0 flex-col gap-0.5">
          <span className="flex min-w-0 items-center gap-1.5">
            <span
              data-testid={`timeline-turn-label-${turn.id}`}
              className={
                isSelected
                  ? 'max-w-[132px] truncate text-xs font-semibold text-foreground'
                  : isEmpty
                    ? 'max-w-[132px] truncate text-xs font-medium text-muted-foreground'
                    : 'max-w-[132px] truncate text-xs font-medium text-foreground'
              }
            >
              <span className="sr-only">{`${stepNumber} `}</span>
              {shortName}
            </span>
            {markLabel !== null ? (
              <span {...part('badge', { tone: 'neutral' })} data-testid={`timeline-turn-mark-${turn.id}`} className="shrink-0 whitespace-nowrap rounded-sm bg-muted px-1 py-px text-3xs font-medium text-muted-foreground">
                {t(markLabel)}
              </span>
            ) : null}
            {hasLoop ? (
              <Icon name="repeat"
                className="h-3 w-3 shrink-0 text-status-warning"
                aria-hidden="true"
              />
            ) : null}
            {isConversation ? (
              <Icon name="message-square"
                className="h-3 w-3 shrink-0 text-status-accent"
                aria-hidden="true"
              />
            ) : null}
            {turnDiag !== undefined ? (
              <span
                data-testid={`timeline-turn-validation-${turn.id}`}
                title={t(`flowGraph.validation.${turnDiag.severity === 'error' ? 'errors' : 'warnings'}.${turnDiag.count === 1 ? 'one' : 'other'}`, { count: formatNumber(turnDiag.count, locale) })}
                className={`inline-flex shrink-0 items-center gap-0.5 rounded-sm px-1 py-px text-3xs font-semibold tabular-nums ${turnDiag.severity === 'error' ? 'bg-status-error/14 text-status-error' : 'bg-status-warning/14 text-status-warning'}`}
              >
                {turnDiag.severity === 'error' ? <Icon name="alert-circle" className="h-2.5 w-2.5" aria-hidden="true" /> : <Icon name="alert-triangle" className="h-2.5 w-2.5" aria-hidden="true" />}
                <span>{String(turnDiag.count)}</span>
              </span>
            ) : null}
          </span>
          <span
            title={stepOutputLabel}
            className="flex max-w-[168px] min-w-0 items-center gap-1.5 font-mono text-3xs leading-3 text-muted-foreground"
          >
            <span
              aria-hidden="true"
              className="size-1.5 shrink-0 rounded-xs bg-muted-foreground/60"
            />
            <span className="inline-flex min-w-0 items-center">
              <span className="min-w-0 truncate">{stepOutput.name}</span>
              <span aria-hidden="true" className="shrink-0 px-1">
                {' · '}
              </span>
              <span className="shrink-0 whitespace-nowrap">
                {stepOutput.kind}
              </span>
            </span>
          </span>
        </span>
      </button>
    );
  };

  const previewTurn =
    previewAnchor !== null
      ? (sortedTurns.find((turn) => turn.id === previewAnchor.stepId) ?? null)
      : null;
  const previewMembers =
    previewTurn !== null ? (membersByTurnId.get(previewTurn.id) ?? []) : [];
  const previewAgentNames = previewMembers
    .filter((member) => 'Agent' in member.kind || 'Harness' in member.kind)
    .map((member) => describeNodeAgent(member, effectiveRosterAgents).title);

  return (
    <>
      <div
        {...part('step-rail')}
        ref={rootRef}
        data-testid="flow-upper-timeline"
        className="relative z-30 flex shrink-0 items-center justify-between gap-3 border-b border-border bg-background px-3 pb-2"
      >
        <div
          ref={scrollerRef}
          onScroll={(): void => {
            dismissStepPreview();
            syncScrollEdges();
          }}
          className="prometheon-sidebar-scroll flex min-w-0 flex-1 items-center gap-2 overflow-x-auto py-0.5"
        >
          <h2 className="sr-only">{t('flowGraph.timeline.dag')}</h2>

          <button
            {...part('chip', { state: { pressed: isAllStepsSelected } })}
            type="button"
            data-testid="flow-turn-filter-all"
            aria-pressed={isAllStepsSelected}
            title={t('flowGraph.timeline.allStepsTitle')}
            onClick={(): void => {
              if (onShowAllSteps !== undefined) {
                onShowAllSteps();
                return;
              }
              onSelectTurn(null);
              onSelectRound?.(null);
            }}
            className={
              isAllStepsSelected
                ? 'inline-flex h-7 shrink-0 cursor-pointer items-center gap-1.5 rounded-md bg-primary/14 px-2 text-xs font-medium text-foreground transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50'
                : 'inline-flex h-7 shrink-0 cursor-pointer items-center gap-1.5 rounded-md px-2 text-xs font-medium text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50'
            }
          >
            <span>{t('flowGraph.timeline.allSteps')}</span>
            <span
              data-testid="flow-turn-filter-all-count"
              className="tabular-nums text-muted-foreground"
            >
              {String(sortedTurns.length)}
            </span>
          </button>

          {!isAllStepsSelected ? (
            <button
              {...part('chip')}
              type="button"
              data-testid="timeline-focus-all-turns"
              title={t('flowGraph.timeline.clearFocus')}
              onClick={(): void => {
                if (onShowAllSteps !== undefined) {
                  onShowAllSteps();
                  return;
                }
                onSelectTurn(null);
                onSelectRound?.(null);
              }}
              className="inline-flex h-7 shrink-0 cursor-pointer items-center gap-1 rounded-md border border-border bg-card px-2 text-xs font-medium text-foreground transition-colors hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
            >
              <Icon name="x" className="h-3 w-3 text-muted-foreground" aria-hidden="true" />
              <span>{t('flowGraph.timeline.allTurns')}</span>
            </button>
          ) : null}

          {/* The rail: Start cap, one numbered node per step, an add-step node, End cap. */}
          <div
            ref={railRef}
            role="group"
            aria-label={t('flowGraph.timeline.rail')}
            onKeyDown={handleRailKeyDown}
            className="flex min-w-min flex-1 flex-col gap-1"
          >
            <div className="flex min-w-min flex-1 items-center">
            <span
              {...part('pill', { tone: 'neutral' })}
              aria-hidden="true"
              title={t('flowGraph.timeline.start')}
              className="flex size-5 shrink-0 items-center justify-center rounded-full bg-secondary text-muted-foreground"
            >
              <Icon name="play" className="h-2.5 w-2.5" fill="currentColor" />
            </span>

            {timelineSegments.map((segment, segIndex) => {
              let previousTurn: FlowTurnDef | undefined;
              for (let back = segIndex - 1; back >= 0; back -= 1) {
                const candidate = timelineSegments[back];
                if (candidate === undefined) {
                  continue;
                }
                if (candidate.kind === 'turn') {
                  previousTurn = candidate.turn;
                  break;
                }
                const lastInRound = candidate.turns[candidate.turns.length - 1];
                if (lastInRound !== undefined) {
                  previousTurn = lastInRound;
                  break;
                }
              }
              const isPreviousDone =
                previousTurn !== undefined &&
                stepRunStateById.get(previousTurn.id) === 'done';

              return (
                <div
                  key={
                    segment.kind === 'round'
                      ? `seg-round-${segment.round.id}`
                      : `seg-turn-${segment.turn.id}`
                  }
                  className="flex max-w-max flex-[1_1_auto] items-center"
                >
                  <StepRail
                    tone={isPreviousDone ? 'done' : 'default'}
                    gateTurn={previousTurn}
                    waitTurn={segment.kind === 'turn' ? segment.turn : segment.turns[0]}
                  />

                  {segment.kind === 'round' ? (
                    <div
                      data-testid={`timeline-round-container-${segment.round.id}`}
                      className={
                        activeRoundFilter === segment.round.id
                          ? 'flex flex-col gap-1 rounded-lg border border-dashed border-status-warning/65 bg-status-warning/8 px-1.5 py-1 transition-colors'
                          : 'flex flex-col gap-1 rounded-lg border border-dashed border-border-strong px-1.5 py-1 transition-colors'
                      }
                    >
                      <div className="flex items-center justify-between gap-2 px-0.5">
                        <button
                          {...part('chip', { tone: 'warning', state: { pressed: activeRoundFilter === segment.round.id } })}
                          type="button"
                          data-testid={`timeline-round-${segment.round.id}`}
                          aria-pressed={activeRoundFilter === segment.round.id}
                          onClick={(): void => {
                            const next =
                              activeRoundFilter === segment.round.id
                                ? null
                                : segment.round.id;
                            onSelectRound?.(next);
                            useFlowGraphStore
                              .getState()
                              .setActiveFlowRound(segment.round.id);
                          }}
                          title={t('flowGraph.timeline.focusRound', { round: `${segment.round.short_label} · ${segment.round.title}` })}
                          className={
                            activeRoundFilter === segment.round.id
                              ? 'inline-flex cursor-pointer items-center gap-1.5 rounded-sm bg-status-warning/14 px-1.5 py-0.5 text-3xs font-semibold text-status-warning transition-colors'
                              : 'inline-flex cursor-pointer items-center gap-1.5 rounded-sm px-1.5 py-0.5 text-3xs font-medium text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground'
                          }
                        >
                          <span className="font-mono font-semibold text-status-warning">
                            {`${segment.round.short_label} · ${segment.round.title}`}
                          </span>
                          <span className="inline-flex items-center gap-0.5 text-4xs text-muted-foreground">
                            <Icon name="repeat"
                              className="h-2.5 w-2.5 text-status-warning"
                              aria-hidden="true"
                            />
                            <span>
                              {segment.round.auto_advance
                                ? 'repeat pass · auto'
                                : 'repeat pass'}
                            </span>
                          </span>
                        </button>
                      </div>

                      {segment.turns.length > 0 ? (
                        <div className="flex items-center">
                          {segment.turns.map((turn, innerIdx) => {
                            const prevInnerTurn = innerIdx > 0 ? segment.turns[innerIdx - 1] : undefined;
                            return (
                              <div key={turn.id} className="flex items-center">
                                {innerIdx > 0 ? (
                                  <span className="flex items-center">
                                    <span className="h-px w-4 shrink-0 border-t border-dashed border-border-strong" aria-hidden="true" />
                                    {prevInnerTurn !== undefined ? <TimelineGateDiamond turn={prevInnerTurn} className="mx-0.5" /> : null}
                                    <TimelineGateDiamond turn={turn} waits className="mx-0.5" />
                                  </span>
                                ) : null}
                                {renderStepNode(turn, turnIndexById.get(turn.id) ?? innerIdx)}
                              </div>
                            );
                          })}
                        </div>
                      ) : (
                        <button
                          {...part('button', { variant: 'ghost', size: 'xs' })}
                          type="button"
                          onClick={(): void => {
                            setFocusedRoundId(segment.round.id);
                            setIsRoundsManagerOpen(true);
                          }}
                          className="cursor-pointer rounded-md px-2 py-1.5 text-3xs text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
                        >
                          {t('flowGraph.timeline.roundEmpty')}
                        </button>
                      )}
                    </div>
                  ) : (
                    renderStepNode(
                      segment.turn,
                      turnIndexById.get(segment.turn.id) ?? segIndex,
                    )
                  )}
                </div>
              );
            })}

            <StepRail withArrow={false} gateTurn={lastSegmentTurn} />

            <button
              {...part('button', { variant: 'ghost', size: 'sm' })}
              type="button"
              data-testid="timeline-add-turn"
              onClick={(): void => {
                const nextIndex = sortedTurns.length + 1;
                const created = useFlowGraphStore
                  .getState()
                  .addFlowTurn(`${String(nextIndex)} Step ${String(nextIndex)}`);
                onStepAdded?.(created.id);
                // Bring the new node (and this button) back into view on long flows.
                requestAnimationFrame(() => {
                  const scroller = scrollerRef.current;
                  if (scroller !== null) {
                    scroller.scrollLeft = scroller.scrollWidth;
                  }
                });
              }}
              aria-label={t('flowGraph.timeline.addStep')}
              title={t('flowGraph.timeline.addStepTitle')}
              className="group flex shrink-0 cursor-pointer items-center gap-2 rounded-lg p-1 text-left transition-colors hover:bg-accent/70 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
            >
              <span
                aria-hidden="true"
                className="flex size-7 shrink-0 items-center justify-center rounded-full border border-dashed border-border-strong text-muted-foreground transition-[border-color,color,transform] duration-150 group-hover:scale-105 group-hover:border-primary group-hover:text-primary"
              >
                <Icon name="plus" className="h-3.5 w-3.5" />
              </span>
              {timelineSegments.length === 0 ? (
                <span className="text-xs font-medium text-muted-foreground transition-colors group-hover:text-foreground">
                  {t('flowGraph.timeline.addFirstStep')}
                </span>
              ) : null}
            </button>

            <StepRail withArrow={false} />

            <span
              {...part('pill', { tone: 'neutral' })}
              aria-hidden="true"
              title={t('flowGraph.timeline.end')}
              className="flex size-5 shrink-0 items-center justify-center rounded-sm bg-secondary text-muted-foreground"
            >
              <Icon name="square" className="h-2.5 w-2.5" fill="currentColor" />
            </span>
            </div>

            {nextRoundConnectors.length > 0 ? (
              <div className="flex flex-wrap items-center gap-2 px-5">
                {nextRoundConnectors.map((connector) => (
                  <button
                    {...part('chip', { tone: 'warning', state: { disabled: connector.targetTurnId === null } })}
                    key={connector.id}
                    type="button"
                    data-testid="timeline-next-round-connector"
                    disabled={connector.targetTurnId === null}
                    onClick={(): void => {
                      if (connector.targetTurnId !== null) {
                        onSelectTurn(connector.targetTurnId);
                      }
                    }}
                    className="inline-flex h-5 cursor-pointer items-center gap-1.5 rounded-full border border-dashed border-status-warning/65 bg-status-warning/8 px-2 text-3xs font-medium text-status-warning transition-colors hover:bg-status-warning/16 disabled:cursor-default disabled:hover:bg-status-warning/8"
                  >
                    <Icon name="corner-down-left" className="h-2.5 w-2.5 shrink-0" aria-hidden="true" />
                    <span>{t('flowGraph.timeline.nextRound')}</span>
                    <span className="text-muted-foreground">{connector.detail}</span>
                  </button>
                ))}
              </div>
            ) : null}
          </div>
        </div>

        {scrollEdges.canScrollLeft ? (
          <span
            aria-hidden="true"
            data-testid="timeline-fade-left"
            className="pointer-events-none absolute inset-y-0 left-3 w-10 bg-linear-to-r from-background to-transparent"
          />
        ) : null}
        {scrollEdges.canScrollRight ? (
          <span
            aria-hidden="true"
            data-testid="timeline-fade-right"
            className={
              sortedRounds.length > 0
                ? 'pointer-events-none absolute inset-y-0 right-[8.5rem] w-10 bg-linear-to-l from-background to-transparent'
                : 'pointer-events-none absolute inset-y-0 right-3 w-10 bg-linear-to-l from-background to-transparent'
            }
          />
        ) : null}

        <div className="flex shrink-0 items-center gap-1.5">
          {onToggleValidationPanel !== undefined ? (
            <button
              {...part('chip', { tone: errorCount > 0 ? 'danger' : warningCount > 0 ? 'warning' : 'neutral', state: { pressed: isValidationPanelOpen } })}
              type="button" data-testid="flow-validation-status-pill" aria-expanded={isValidationPanelOpen}
              onClick={onToggleValidationPanel} title={t('flowGraph.timeline.toggleValidation')}
              className={`inline-flex h-7 cursor-pointer items-center gap-1.5 rounded-md border px-2 text-xs font-medium tabular-nums transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50 ${
                errorCount > 0 ? 'border-status-error/45 bg-status-error/12 text-status-error hover:bg-status-error/20'
                  : warningCount > 0 ? 'border-status-warning/45 bg-status-warning/12 text-status-warning hover:bg-status-warning/20'
                  : 'border-border bg-card text-foreground hover:bg-accent'
              }`}
            >
              {errorCount > 0 ? <Icon name="alert-circle" className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
                : warningCount > 0 ? <Icon name="alert-triangle" className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
                : <Icon name="check-circle-2" className="h-3.5 w-3.5 shrink-0 text-status-success" aria-hidden="true" />}
              <span>
                {[...(errorCount > 0 ? ['errors' as const] : []), ...(warningCount > 0 ? ['warnings' as const] : [])]
                  .map((noun) => { const n = noun === 'errors' ? errorCount : warningCount; return t(`flowGraph.validation.${noun}.${n === 1 ? 'one' : 'other'}`, { count: formatNumber(n, locale) }); })
                  .join(' · ') || t(isValidatingDraft ? 'flowGraph.validation.checking' : 'flowGraph.toolbar.valid')}
              </span>
            </button>
          ) : null}

          {sortedRounds.length > 0 ? (
            <button
              {...part('button', { variant: 'ghost', size: 'sm', state: { open: isRoundsManagerOpen } })}
              type="button"
              data-testid="timeline-define-rounds"
              aria-expanded={isRoundsManagerOpen}
              onClick={(): void => {
                setFocusedRoundId(null);
                setIsRoundsManagerOpen((prev) => !prev);
              }}
              className={
                isRoundsManagerOpen
                  ? 'inline-flex h-7 cursor-pointer items-center gap-1 rounded-md bg-status-warning/14 px-2.5 text-xs font-medium text-status-warning transition-colors'
                  : 'inline-flex h-7 cursor-pointer items-center gap-1 rounded-md px-2.5 text-xs font-medium text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground'
              }
            >
              <Icon name="help-circle"
                className="h-3 w-3 text-status-warning"
                aria-hidden="true"
              />
              <span>{t('flowGraph.timeline.legacyRounds')}</span>
            </button>
          ) : null}
          <FlowRepeatDrawer agents={effectiveRosterAgents} />
        </div>

        {renaming !== null && renaming.error !== null ? (
          <p
            {...part('tooltip')}
            id={renameErrorId}
            role="alert"
            data-testid="timeline-rename-error"
            style={{ left: `${String(renaming.left)}px`, maxWidth: `${String(STEP_PREVIEW_WIDTH_PX)}px` }}
            className="pointer-events-none absolute top-full z-40 mt-1.5 rounded-md bg-popover px-2.5 py-1.5 text-2xs leading-4 text-status-error shadow-pop"
          >
            {renaming.error}
          </p>
        ) : null}

        {previewAnchor !== null && previewTurn !== null && renaming === null ? (
          <div
            {...part('popover', { state: 'open' })}
            data-testid="timeline-step-preview"
            role="tooltip"
            style={{
              left: `${String(previewAnchor.left)}px`,
              width: `${String(STEP_PREVIEW_WIDTH_PX)}px`,
            }}
            className="pointer-events-none absolute top-full z-40 mt-1.5 flex flex-col gap-2.5 rounded-lg border border-border bg-popover p-3 text-popover-foreground shadow-pop"
          >
            <div className="flex flex-col gap-1">
              <span className="text-xs font-semibold tracking-tight text-foreground">
                {previewTurn.title}
              </span>
              {previewTurn.description.trim().length > 0 ? (
                <span className="line-clamp-2 text-2xs leading-4 text-muted-foreground">
                  {previewTurn.description}
                </span>
              ) : null}
            </div>

            <dl className="grid grid-cols-[auto_1fr] gap-x-3 gap-y-1.5 text-2xs leading-4">
              <dt className="text-muted-foreground">{t('flowGraph.timeline.agents')}</dt>
              <dd className="min-w-0 text-foreground">
                {previewAgentNames.length > 0
                  ? previewAgentNames.join(', ')
                  : t('flowGraph.timeline.noAgents')}
              </dd>
              <dt className="text-muted-foreground">{t('flowGraph.timeline.runs')}</dt>
              <dd className="min-w-0 text-foreground">
                {describeStepRuns(previewTurn, previewMembers, t, locale).join(' · ')}
              </dd>
              <dt className="text-muted-foreground">{t('flowGraph.timeline.handover')}</dt>
              <dd className="min-w-0 truncate font-mono text-2xs text-foreground">
                {formatFlowStepOutputBadge(
                  resolveFlowStepOutputSpec(
                    previewTurn,
                    previewMembers,
                    effectiveRosterAgents,
                  ),
                )}
              </dd>
            </dl>

            <span className="text-2xs leading-4 text-muted-foreground">
              {t('flowGraph.timeline.previewHint')}
            </span>
          </div>
        ) : null}
      </div>

      <FlowRoundsManagerPopover
        isOpen={isRoundsManagerOpen}
        focusedRoundId={focusedRoundId}
        activeRoundFilter={activeRoundFilter}
        onSelectRound={onSelectRound}
        onClose={(): void => {
          setIsRoundsManagerOpen(false);
        }}
      />
    </>
  );
}
