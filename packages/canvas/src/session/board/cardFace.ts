import type { AgentProfile, BoardColumn, CardId, FailureInfo, FolderDeliveryStatus, OpenGate, Session, SessionCard, SessionPipelineNodeSummary, TestRunReport } from '@prometheon/contracts';
import { isWaitingToResume, runningInvocationOf } from '@prometheon/domain';
import type { CardMove, RunningInvocation } from '@prometheon/domain';
import { getLocale, translate } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import type { HoverMark } from '../PlanDependencyOverlay';
import { cardLanding, cardRetestLine } from '../cardLanding';
import { formatBoardColumnLabel, formatTokensCompact } from '../sessionFormatters';
import { cardActionList } from './cardActions';
import { cardChips } from './cardChips';
import type { CardChip } from './cardChips';
import { cardLight } from './cardFacts';
import type { CardLight } from './cardFacts';
import { cardSignal } from './cardSignal';
import type { CardSignal } from './cardSignal';
import type { CardMenuOpen, CardMenuPoint } from './CardMenu';
import { dragStartRule } from './useBoardDrag';
import type { BoardDisplay, BoardFactsContext, CardActionId, CardActionItem } from './types';

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

/** How long a card has been in its column, from the Board's one clock: "5m", "2h", "under 1m". */
export function columnAge(enteredMs: number, nowMs: number): string {
  const minutes = Math.floor(Math.max(0, nowMs - enteredMs) / 60_000);
  if (minutes < 1) return 'under 1m';
  const hours = Math.floor(minutes / 60);
  return minutes < 60 ? `${String(minutes)}m` : hours < 24 ? `${String(hours)}h` : `${String(Math.floor(hours / 24))}d`;
}

/** A refusal shown under the signal line, in the daemon's words. */
export interface CardFaceError {
  readonly testId: string;
  readonly text: string;
  readonly detail: string | null;
}

/**
 * Everything a card face draws, as plain data: equal faces draw the same card, so the card skips
 * its render when `faceKey` did not change (W8-BOARD §5.14).
 */
export interface CardFace {
  readonly id: CardId;
  readonly code: string;
  readonly title: string;
  readonly column: BoardColumn;
  readonly stage: string;
  readonly light: CardLight;
  readonly lightLabel: string;
  readonly live: boolean;
  readonly chosenForRound: boolean;
  /** The round's tick, while a selection gate is open on a Backlog card that is not a draft. */
  readonly tick: { readonly checked: boolean } | null;
  readonly showKey: boolean;
  /** The time in the stage: short words, the sentence a reader hears, and the title with the tokens. */
  readonly age: { readonly text: string; readonly sentence: string; readonly title: string } | null;
  readonly agent: { readonly name: string; readonly id: string | null } | null;
  readonly signal: CardSignal | null;
  readonly chips: readonly CardChip[];
  readonly more: CardChip | null;
  readonly hiddenChips: readonly CardChip[];
  readonly menu: readonly CardActionItem[];
  /** The card's menu is open: on its `…` button (`point` null) or where it was right-clicked. */
  readonly menuOpen: boolean;
  readonly menuPoint: CardMenuPoint | null;
  /** The visible action of the signal line is waiting for the daemon. */
  readonly actionBusy: boolean;
  readonly draggable: boolean;
  readonly dragState: string | null;
  readonly cursor: boolean;
  readonly selected: boolean;
  readonly tabStop: boolean;
  readonly hoverMark: HoverMark | null;
  readonly sendBack: { readonly note: string; readonly busy: boolean } | null;
  readonly errors: readonly CardFaceError[];
  readonly invocationId: string | null;
  readonly failure: FailureInfo | null;
  readonly move: CardMove | null;
  readonly insideRuns: readonly SessionPipelineNodeSummary[];
  readonly ariaLabel: string;
}

/** What the faces of one Board render share; built once per render. */
export interface CardFaceContext {
  readonly session: Session;
  readonly facts: BoardFactsContext;
  readonly display: BoardDisplay;
  readonly unmetDeps: ReadonlyMap<CardId, readonly string[]>;
  readonly waves: ReadonlyMap<CardId, number>;
  readonly moves: Readonly<Partial<Record<CardId, CardMove>>> | undefined;
  readonly failures: Readonly<Partial<Record<string, FailureInfo>>>;
  readonly testRuns: ReadonlyMap<CardId, readonly TestRunReport[]>;
  readonly insideRuns: ReadonlyMap<string, readonly SessionPipelineNodeSummary[]>;
  readonly deliveryFolders: readonly FolderDeliveryStatus[] | null | undefined;
  readonly severalFolders: boolean;
  readonly folderLabels: ReadonlyMap<string, string>;
  readonly agentsByName: ReadonlyMap<string, AgentProfile>;
  readonly running: readonly RunningInvocation[];
  readonly nowMs: number;
  readonly canRedo: boolean;
  readonly selectGateOpen: boolean;
  readonly ticked: ReadonlySet<CardId>;
  readonly cursorCode: string | null;
  readonly selectedId: CardId | null;
  /** The card that takes the Board's tab stop while no card is the cursor. */
  readonly tabStopCode: string | null;
  readonly hoverOf: (code: string) => HoverMark | undefined;
  readonly draggingId: CardId | null;
  readonly dragState: string | null;
  readonly sendBack: { readonly cardId: CardId; readonly note: string } | null;
  /** Actions in flight, by card. */
  readonly busy: ReadonlyMap<CardId, ReadonlySet<CardActionId>>;
  readonly errors: ReadonlyMap<CardId, readonly CardFaceError[]>;
  /** The one open card menu of the Board. */
  readonly menuOpen: CardMenuOpen | null;
}

const NO_RUNS: readonly SessionPipelineNodeSummary[] = Object.freeze([]);
const NO_TESTS: readonly TestRunReport[] = Object.freeze([]);
const NO_DEPS: readonly string[] = Object.freeze([]);
const NO_ERRORS: readonly CardFaceError[] = Object.freeze([]);

function gateOf(ctx: CardFaceContext, card: SessionCard): OpenGate | null {
  return ctx.facts.gateByCardId.get(card.id) ?? null;
}

/** A card's actions, as its menu, its keys and the side panel's menu list them. */
export function cardMenuOf(card: SessionCard, ctx: CardFaceContext): readonly CardActionItem[] {
  const move = ctx.moves?.[card.id] ?? null;
  return cardActionList({
    card,
    cards: ctx.session.cards,
    gate: gateOf(ctx, card),
    pendingQuestions: ctx.facts.pendingQuestions[card.id] ?? 0,
    selectGateOpen: ctx.selectGateOpen,
    ticked: ctx.ticked.has(card.id),
    canRedo: ctx.canRedo,
    moveReason: move !== null && move.to === card.column ? move.reason : null,
    busy: ctx.busy.get(card.id),
  });
}

/** The card's face: the pure rules of the signal line, the chips and the menu, in one object. */
export function cardFace(card: SessionCard, ctx: CardFaceContext): CardFace {
  const props = ctx.display.props;
  const light = cardLight(card, ctx.facts.sessionStatus, ctx.facts.workedNow);
  const live = light.tone === 'running';
  // The live line needs a run to follow: a card worked on with none known says its last move instead.
  const invocationId = live ? runningInvocationOf(ctx.running, { cardId: card.id }) : null;
  const lightLabel = tr(light.label);
  const stage = formatBoardColumnLabel(card.column);
  const gate = gateOf(ctx, card);
  const pending = ctx.facts.pendingQuestions[card.id] ?? 0;
  const move = ctx.moves?.[card.id] ?? null;
  // The reason and comment of the card's last move, while it is in the column the move took it to.
  const intoColumn = move !== null && move.to === card.column ? move : null;
  const failure = ctx.failures[card.id] ?? null;
  const signal = cardSignal({
    card,
    pendingQuestions: pending,
    gate,
    failure,
    move: intoColumn === null ? null : { reason: intoColumn.reason, comment: intoColumn.comment },
    waitingToResume: isWaitingToResume(ctx.session, card),
    canRedo: ctx.canRedo,
    landing: cardLanding(ctx.session, card, ctx.deliveryFolders),
    retest: cardRetestLine(card),
    live: invocationId !== null,
    lightLabel,
  });
  const insideRuns = ctx.insideRuns.get(card.code) ?? NO_RUNS;
  const folderId = card.folder_id ?? null;
  const chips = cardChips({
    card,
    unmetDeps: ctx.unmetDeps.get(card.id) ?? NO_DEPS,
    wave: ctx.waves.get(card.id) ?? 1,
    testRuns: ctx.testRuns.get(card.id) ?? NO_TESTS,
    insideCount: insideRuns.length,
    severalFolders: ctx.severalFolders,
    folderLabel: folderId === null ? null : (ctx.folderLabels.get(folderId) ?? null),
    props,
  });
  const ticked = ctx.ticked.has(card.id);
  const busy = ctx.busy.get(card.id);
  const menu = cardMenuOf(card, ctx);
  const entered = card.column_entered_at_utc_ms ?? null;
  const ageText = entered === null ? null : columnAge(entered, ctx.nowMs);
  const tokens = card.total_tokens > 0 ? `${formatTokensCompact(card.total_tokens)} tok` : null;
  const sentence = ageText === null ? null : tr('board.columnFor', { column: stage, age: ageText });
  const age = props.age && ageText !== null && sentence !== null
    ? { text: ageText, sentence, title: tokens === null ? sentence : `${sentence} · ${tokens}` }
    : null;
  const ownerName = card.assigned_agent_name ?? '';
  const agent = props.agent && ownerName !== '' ? { name: ownerName, id: ctx.agentsByName.get(ownerName.trim().toLowerCase())?.id ?? null } : null;
  const sendBack = ctx.sendBack !== null && ctx.sendBack.cardId === card.id && gate !== null && gate.kind !== 'approve_card'
    ? { note: ctx.sendBack.note, busy: busy?.has('send_back') === true }
    : null;
  const actionBusy = signal?.action != null && busy?.has(signal.action.id) === true;
  const spoken = [`${card.code}, ${card.title}.`, `${stage}.`, `${lightLabel}.`];
  if (signal !== null && signal.kind !== 'live') spoken.push(`${signal.text}.`);
  return {
    id: card.id,
    code: card.code,
    title: card.title,
    column: card.column,
    stage,
    light,
    lightLabel,
    live,
    chosenForRound: card.chosen_for_round === true,
    tick: ctx.selectGateOpen && card.column === 'Backlog' && card.chat_draft !== true ? { checked: ticked } : null,
    showKey: props.key,
    age,
    agent,
    signal,
    chips: chips.shown,
    more: chips.more,
    hiddenChips: chips.hidden,
    menu,
    menuOpen: ctx.menuOpen?.cardId === card.id,
    menuPoint: ctx.menuOpen?.cardId === card.id ? ctx.menuOpen.point : null,
    actionBusy,
    // A Done card may be picked up: the drag is refused at its start unless it can go back (§5.6).
    draggable: dragStartRule(card, ctx.canRedo) !== 'none',
    dragState: ctx.draggingId === card.id ? ctx.dragState : null,
    cursor: ctx.cursorCode === card.code,
    selected: ctx.selectedId === card.id,
    tabStop: ctx.cursorCode === null ? ctx.tabStopCode === card.code : ctx.cursorCode === card.code,
    hoverMark: ctx.hoverOf(card.code) ?? null,
    sendBack,
    errors: ctx.errors.get(card.id) ?? NO_ERRORS,
    invocationId,
    failure,
    move,
    insideRuns,
    ariaLabel: spoken.join(' '),
  };
}

/** The memo key of a face: equal keys draw equal cards. */
export function faceKey(face: CardFace): string {
  return JSON.stringify(face);
}
