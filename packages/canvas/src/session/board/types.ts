import type { BoardColumn, CardId, OpenGate, SessionCard, SessionStatus } from '@prometheon/contracts';

/** How the cards inside each stage are grouped (groups sit inside the column, not as rows). */
export type BoardGroupBy = 'none' | 'agent' | 'round' | 'folder';
/** How the cards inside each stage (and each group) are ordered. */
export type BoardOrderBy = 'plan' | 'age' | 'updated' | 'key';
/** A fact the person may show or hide on the card face. */
export type BoardCardProp = 'key' | 'agent' | 'age' | 'criteria' | 'checks' | 'loop' | 'tags' | 'plan' | 'delivery' | 'size';
/** Every card-face property, in the order the Display popover lists them. */
export const BOARD_CARD_PROPS: readonly BoardCardProp[] = ['key', 'agent', 'age', 'criteria', 'checks', 'loop', 'tags', 'plan', 'delivery', 'size'];

/** The five tones a stage glyph and a card light take: who acts now. */
export type BoardTone = 'idle' | 'running' | 'success' | 'warning' | 'error';

/** What the Board shows, kept for every session (Display popover). */
export interface BoardDisplay {
  readonly groupBy: BoardGroupBy;
  readonly orderBy: BoardOrderBy;
  readonly showEmptyStages: boolean;
  /** Stages the person hid; never holds 'Backlog'. */
  readonly hiddenStages: readonly BoardColumn[];
  readonly props: Readonly<Record<BoardCardProp, boolean>>;
}
export const BOARD_DISPLAY_KEY = 'prometheon.board.display.v1';
/** No grouping, plan order, empty stages shown, nothing hidden, every fact on but the size. */
export const DEFAULT_BOARD_DISPLAY: BoardDisplay = {
  groupBy: 'none',
  orderBy: 'plan',
  showEmptyStages: true,
  hiddenStages: [],
  props: { key: true, agent: true, age: true, criteria: true, checks: true, loop: true, tags: true, plan: true, delivery: true, size: false },
};

/** The State filter's values. */
export type BoardNeed = 'needs_you' | 'running' | 'checks_failed' | 'taken_back';
/** Which cards are shown: a card matches every non-empty property, and any value inside one. */
export interface BoardFilters {
  readonly text: string;
  /** `assigned_agent_name` values; '' is "No owner". */
  readonly agents: readonly string[];
  readonly tags: readonly string[];
  readonly rounds: readonly number[];
  readonly needs: readonly BoardNeed[];
}
export const NO_BOARD_FILTERS: BoardFilters = { text: '', agents: [], tags: [], rounds: [], needs: [] };

/** What the pure rules need to know beyond the card. */
export interface BoardFactsContext {
  readonly sessionStatus: SessionStatus;
  /** Card ids of the session's active nodes; null when the answer had none. */
  readonly workedNow: ReadonlySet<CardId> | null;
  readonly pendingQuestions: Readonly<Partial<Record<CardId, number>>>;
  readonly gateByCardId: ReadonlyMap<CardId, OpenGate>;
}

/** One run of cards inside a column; `key: null` when the Board is not grouped. */
export interface BoardCardGroup { readonly key: string | null; readonly label: string | null; readonly cards: readonly SessionCard[] }
export type BoardColumns = ReadonlyMap<BoardColumn, readonly BoardCardGroup[]>;

export type CardActionId =
  | 'open' | 'view_changes' | 'answer' | 'review' | 'approve' | 'send_back' | 'accept_draft' | 'keep_running'
  | 'edit' | 'choose' | 'copy_key' | 'copy_branch'
  | 'return_to_backlog' | 'take_out_of_round' | 'retry_merge' | 'back_to_backlog' | 'delete';
export type CardActionGroup = 'open' | 'decide' | 'edit' | 'move' | 'danger';
/** One item of a card's actions menu (the `…` button, right-click, the keys and the panel read the same list). */
export interface CardActionItem {
  readonly id: CardActionId;
  readonly group: CardActionGroup;
  readonly label: string;
  /** Key caps as the shortcut list writes them (`['B']`). */
  readonly keys?: readonly string[];
  readonly destructive?: boolean;
  readonly disabled?: boolean;
  readonly testId: string;
}
