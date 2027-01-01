import { ALL_BOARD_COLUMNS } from '@prometheon/contracts';
import type { BoardColumn, SessionCard } from '@prometheon/contracts';
import { getLocalStorage } from '@prometheon/domain';
import { getLocale, translate } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import { cardChecksFailed, cardIsRunning, cardNeedsYou, cardTakenBack } from './cardFacts';
import { BOARD_CARD_PROPS, BOARD_DISPLAY_KEY, DEFAULT_BOARD_DISPLAY, NO_BOARD_FILTERS } from './types';
import type {
  BoardCardGroup,
  BoardCardProp,
  BoardColumns,
  BoardDisplay,
  BoardFactsContext,
  BoardFilters,
  BoardGroupBy,
  BoardNeed,
  BoardOrderBy,
} from './types';

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

const GROUPS: readonly BoardGroupBy[] = ['none', 'agent', 'round', 'folder'];
const ORDERS: readonly BoardOrderBy[] = ['plan', 'age', 'updated', 'key'];
const NEEDS: readonly BoardNeed[] = ['needs_you', 'running', 'checks_failed', 'taken_back'];

const isGroupBy = (value: unknown): value is BoardGroupBy => GROUPS.some((g) => g === value);
const isOrderBy = (value: unknown): value is BoardOrderBy => ORDERS.some((o) => o === value);

function fieldOf(record: unknown, name: string): unknown {
  if (typeof record !== 'object' || record === null) return undefined;
  return Object.entries(record).find(([key]) => key === name)?.[1];
}

/**
 * The Display choices, kept for every session in this browser. Read field by field: a missing,
 * unknown or broken field takes its default and the others keep what the person chose.
 */
export function readBoardDisplay(): BoardDisplay {
  let stored: unknown = null;
  try {
    stored = JSON.parse(getLocalStorage()?.getItem(BOARD_DISPLAY_KEY) ?? 'null');
  } catch {
    stored = null;
  }
  const groupBy = fieldOf(stored, 'groupBy');
  const orderBy = fieldOf(stored, 'orderBy');
  const showEmpty = fieldOf(stored, 'showEmptyStages');
  const hidden = fieldOf(stored, 'hiddenStages');
  const props = fieldOf(stored, 'props');
  const hiddenList: readonly unknown[] | null = Array.isArray(hidden) ? hidden : null;
  const hiddenStages = hiddenList === null
    ? DEFAULT_BOARD_DISPLAY.hiddenStages
    : ALL_BOARD_COLUMNS.filter((column) => column !== 'Backlog' && hiddenList.includes(column));
  const prop = (name: BoardCardProp): boolean => {
    const value = fieldOf(props, name);
    return typeof value === 'boolean' ? value : DEFAULT_BOARD_DISPLAY.props[name];
  };
  const propValues: Readonly<Record<BoardCardProp, boolean>> = {
    key: prop('key'), agent: prop('agent'), age: prop('age'), criteria: prop('criteria'), checks: prop('checks'),
    loop: prop('loop'), tags: prop('tags'), plan: prop('plan'), delivery: prop('delivery'), size: prop('size'),
  };
  return {
    groupBy: isGroupBy(groupBy) ? groupBy : DEFAULT_BOARD_DISPLAY.groupBy,
    orderBy: isOrderBy(orderBy) ? orderBy : DEFAULT_BOARD_DISPLAY.orderBy,
    showEmptyStages: typeof showEmpty === 'boolean' ? showEmpty : DEFAULT_BOARD_DISPLAY.showEmptyStages,
    hiddenStages,
    props: propValues,
  };
}

/** Keeps the Display choices; a browser that refuses storage keeps them for this visit only. */
export function writeBoardDisplay(display: BoardDisplay): void {
  try {
    getLocalStorage()?.setItem(BOARD_DISPLAY_KEY, JSON.stringify(display));
  } catch {
    // Nothing to do: the choice still holds while the Board is open.
  }
}

/** Whether the Display choices differ from the defaults (Reset is offered only then). */
export function displayDiffers(display: BoardDisplay): boolean {
  return display.groupBy !== DEFAULT_BOARD_DISPLAY.groupBy
    || display.orderBy !== DEFAULT_BOARD_DISPLAY.orderBy
    || display.showEmptyStages !== DEFAULT_BOARD_DISPLAY.showEmptyStages
    || display.hiddenStages.length > 0
    || BOARD_CARD_PROPS.some((prop) => display.props[prop] !== DEFAULT_BOARD_DISPLAY.props[prop]);
}

/** The Display as the Board applies it: grouping by folder means nothing with one folder. */
export function displayFor(display: BoardDisplay, severalFolders: boolean): BoardDisplay {
  return display.groupBy === 'folder' && !severalFolders ? { ...display, groupBy: 'none' } : display;
}

/** Hides a stage (never the Backlog) or shows it again. */
export function withStageHidden(display: BoardDisplay, column: BoardColumn, hidden: boolean): BoardDisplay {
  if (column === 'Backlog') return display;
  const rest = display.hiddenStages.filter((c) => c !== column);
  const next = hidden ? ALL_BOARD_COLUMNS.filter((c) => c === column || rest.includes(c)) : rest;
  return { ...display, hiddenStages: next };
}

// Filters are kept per session for as long as the app runs: leaving the Board tab keeps them.
const filtersBySession = new Map<string, BoardFilters>();

export function readBoardFilters(sessionId: string): BoardFilters {
  return filtersBySession.get(sessionId) ?? NO_BOARD_FILTERS;
}

export function writeBoardFilters(sessionId: string, filters: BoardFilters): void {
  if (filtersActive(filters) || filters.text.length > 0) filtersBySession.set(sessionId, filters);
  else filtersBySession.delete(sessionId);
}

/** Whether a filter chip is applied (the search text is its own field and is not a chip). */
export function filtersActive(filters: BoardFilters): boolean {
  return filters.agents.length > 0 || filters.tags.length > 0 || filters.rounds.length > 0 || filters.needs.length > 0;
}

function matchesNeed(card: SessionCard, need: BoardNeed, ctx: BoardFactsContext): boolean {
  switch (need) {
    case 'needs_you': return cardNeedsYou(card, ctx);
    case 'running': return cardIsRunning(card, ctx);
    case 'checks_failed': return cardChecksFailed(card);
    case 'taken_back': return cardTakenBack(card);
    default: return need satisfies never;
  }
}

/**
 * The cards the filters let through: the text is found in the title or the key; a card matches
 * every property that has values, and any value inside one ('' among the agents is "No owner").
 */
export function filterCards(cards: readonly SessionCard[], filters: BoardFilters, ctx: BoardFactsContext): readonly SessionCard[] {
  const needle = filters.text.trim().toLowerCase();
  if (needle.length === 0 && !filtersActive(filters)) return cards;
  return cards.filter((card) => {
    if (needle.length > 0 && !card.title.toLowerCase().includes(needle) && !card.code.toLowerCase().includes(needle)) return false;
    if (filters.agents.length > 0 && !filters.agents.includes(card.assigned_agent_name ?? '')) return false;
    if (filters.tags.length > 0 && !card.tags.some((tag) => filters.tags.includes(tag))) return false;
    if (filters.rounds.length > 0 && !filters.rounds.includes(card.round)) return false;
    return filters.needs.length === 0 || filters.needs.some((need) => matchesNeed(card, need, ctx));
  });
}

/** A filter property of the menu and of its chip. */
export type BoardFilterProperty = 'agent' | 'tag' | 'round' | 'state';
export const BOARD_FILTER_PROPERTIES: readonly BoardFilterProperty[] = ['agent', 'tag', 'round', 'state'];

/** One value the filter menu offers: `value` is the agent name, the tag, the round or the need. */
export interface BoardFilterOption {
  readonly property: BoardFilterProperty;
  readonly value: string;
  readonly label: string;
  /** Cards that carry the value, before any filter. */
  readonly count: number;
}

const NEED_LABEL: Readonly<Record<BoardNeed, MessageKey>> = {
  needs_you: 'board.filter.state.needsYou',
  running: 'board.filter.state.running',
  checks_failed: 'board.filter.state.checksFailed',
  taken_back: 'board.takenBack',
};

export const FILTER_PROPERTY_LABEL: Readonly<Record<BoardFilterProperty, MessageKey>> = {
  agent: 'board.filter.agent',
  tag: 'board.filter.tag',
  round: 'board.filter.round',
  state: 'board.filter.state',
};

const byName = (a: string, b: string): number => a.localeCompare(b, getLocale());

/** The name of a card's owner, or "No owner". */
export function ownerLabel(name: string): string {
  return name.length > 0 ? name : tr('board.noOwner');
}

/**
 * The values offered for a property, read from the unfiltered cards (so a chip never hides its
 * own choices), with a value already chosen kept even when no card carries it any more. Agents in
 * name order with "No owner" last; tags in name order; rounds ascending; the states in their
 * order, "Taken back" only while a card is taken back or it is chosen.
 */
export function filterOptions(cards: readonly SessionCard[], property: BoardFilterProperty, filters: BoardFilters, ctx: BoardFactsContext): readonly BoardFilterOption[] {
  const counts = new Map<string, number>();
  const add = (value: string): void => { counts.set(value, (counts.get(value) ?? 0) + 1); };
  switch (property) {
    case 'agent': {
      for (const card of cards) add(card.assigned_agent_name ?? '');
      for (const name of filters.agents) if (!counts.has(name)) counts.set(name, 0);
      const names = [...counts.keys()].sort((a, b) => (a === '' ? 1 : b === '' ? -1 : byName(a, b)));
      return names.map((value) => ({ property, value, label: ownerLabel(value), count: counts.get(value) ?? 0 }));
    }
    case 'tag': {
      for (const card of cards) for (const tag of new Set(card.tags)) add(tag);
      for (const tag of filters.tags) if (!counts.has(tag)) counts.set(tag, 0);
      return [...counts.keys()].sort(byName).map((value) => ({ property, value, label: value, count: counts.get(value) ?? 0 }));
    }
    case 'round': {
      for (const card of cards) add(String(card.round));
      for (const round of filters.rounds) if (!counts.has(String(round))) counts.set(String(round), 0);
      return [...counts.keys()].sort((a, b) => Number(a) - Number(b)).map((value) => ({ property, value, label: tr('session.round', { round: Number(value) }), count: counts.get(value) ?? 0 }));
    }
    case 'state':
      return NEEDS.flatMap((need): BoardFilterOption[] => {
        const count = cards.filter((card) => matchesNeed(card, need, ctx)).length;
        if (need === 'taken_back' && count === 0 && !filters.needs.includes(need)) return [];
        return [{ property, value: need, label: tr(NEED_LABEL[need]), count }];
      });
    default:
      return property satisfies never;
  }
}

/** Whether the menu lists a property: one with fewer than two values has nothing to choose between. */
export function propertyOffered(options: readonly BoardFilterOption[], property: BoardFilterProperty, filters: BoardFilters): boolean {
  return options.length > 1 || chosenValues(filters, property).length > 0;
}

/** The values chosen for a property, as the menu writes them. */
export function chosenValues(filters: BoardFilters, property: BoardFilterProperty): readonly string[] {
  switch (property) {
    case 'agent': return filters.agents;
    case 'tag': return filters.tags;
    case 'round': return filters.rounds.map(String);
    case 'state': return filters.needs;
    default: return property satisfies never;
  }
}

/** The filters with one value ticked or unticked. */
export function toggleFilterValue(filters: BoardFilters, property: BoardFilterProperty, value: string): BoardFilters {
  const flip = <T>(list: readonly T[], item: T): readonly T[] => (list.includes(item) ? list.filter((x) => x !== item) : [...list, item]);
  switch (property) {
    case 'agent': return { ...filters, agents: flip(filters.agents, value) };
    case 'tag': return { ...filters, tags: flip(filters.tags, value) };
    case 'round': {
      const round = Number(value);
      return Number.isInteger(round) ? { ...filters, rounds: flip(filters.rounds, round) } : filters;
    }
    case 'state': {
      const need = NEEDS.find((n) => n === value);
      return need === undefined ? filters : { ...filters, needs: flip(filters.needs, need) };
    }
    default: return property satisfies never;
  }
}

/** The filters without a property's values. */
export function clearFilterProperty(filters: BoardFilters, property: BoardFilterProperty): BoardFilters {
  switch (property) {
    case 'agent': return { ...filters, agents: [] };
    case 'tag': return { ...filters, tags: [] };
    case 'round': return { ...filters, rounds: [] };
    case 'state': return { ...filters, needs: [] };
    default: return property satisfies never;
  }
}

/** The words of a chosen value, as its chip shows it. */
export function chosenLabel(property: BoardFilterProperty, value: string): string {
  switch (property) {
    case 'agent': return ownerLabel(value);
    case 'tag': return value;
    case 'round': return tr('session.round', { round: Number(value) });
    case 'state': {
      const need = NEEDS.find((n) => n === value);
      return need === undefined ? value : tr(NEED_LABEL[need]);
    }
    default: return property satisfies never;
  }
}

const KEY_ORDER = new Intl.Collator('en', { numeric: true, sensitivity: 'base' });

/** Card keys in natural order: "K-2" before "K-10". */
export function compareCardKeys(a: string, b: string): number {
  return KEY_ORDER.compare(a, b);
}

function ordered(cards: readonly SessionCard[], orderBy: BoardOrderBy): readonly SessionCard[] {
  switch (orderBy) {
    case 'plan':
      return cards;
    case 'age':
      // Longest in the stage first; a card that does not say when it entered goes last.
      return [...cards].sort((a, b) => (a.column_entered_at_utc_ms ?? Number.POSITIVE_INFINITY) - (b.column_entered_at_utc_ms ?? Number.POSITIVE_INFINITY));
    case 'updated':
      return [...cards].sort((a, b) => b.updated_at_utc_ms - a.updated_at_utc_ms);
    case 'key':
      return [...cards].sort((a, b) => compareCardKeys(a.code, b.code));
    default:
      return orderBy satisfies never;
  }
}

interface GroupKey { readonly key: string; readonly label: string; readonly rank: number; readonly sort: string | number }

function groupKeyOf(card: SessionCard, groupBy: Exclude<BoardGroupBy, 'none'>, folderLabel: (id: string) => string): GroupKey {
  switch (groupBy) {
    case 'agent': {
      const name = card.assigned_agent_name ?? '';
      return { key: `agent:${name}`, label: ownerLabel(name), rank: name === '' ? 1 : 0, sort: name };
    }
    case 'round':
      return { key: `round:${String(card.round)}`, label: tr('session.round', { round: card.round }), rank: 0, sort: card.round };
    case 'folder': {
      const id = card.folder_id ?? '';
      return { key: `folder:${id}`, label: id === '' ? tr('cardEdit.defaultFolder') : folderLabel(id), rank: id === '' ? 1 : 0, sort: id === '' ? '' : folderLabel(id) };
    }
    default:
      return groupBy satisfies never;
  }
}

/**
 * The cards of every stage, in the chosen order, and in groups when the Board is grouped: groups
 * in name order with "No owner" (or the default folder) last, rounds ascending. An ungrouped stage
 * with cards is one group keyed `null`; a stage without cards has no group.
 */
export function arrangeColumns(cards: readonly SessionCard[], display: BoardDisplay, folderLabel: (id: string) => string): BoardColumns {
  const byColumn = new Map<BoardColumn, SessionCard[]>();
  for (const card of cards) {
    const bucket = byColumn.get(card.column);
    if (bucket === undefined) byColumn.set(card.column, [card]);
    else bucket.push(card);
  }
  const result = new Map<BoardColumn, readonly BoardCardGroup[]>();
  for (const column of ALL_BOARD_COLUMNS) {
    const inColumn = ordered(byColumn.get(column) ?? [], display.orderBy);
    if (inColumn.length === 0) {
      result.set(column, []);
      continue;
    }
    const groupBy = display.groupBy;
    if (groupBy === 'none') {
      result.set(column, [{ key: null, label: null, cards: inColumn }]);
      continue;
    }
    const groups = new Map<string, { readonly head: GroupKey; readonly cards: SessionCard[] }>();
    for (const card of inColumn) {
      const head = groupKeyOf(card, groupBy, folderLabel);
      const group = groups.get(head.key);
      if (group === undefined) groups.set(head.key, { head, cards: [card] });
      else group.cards.push(card);
    }
    const sorted = [...groups.values()].sort((a, b) => {
      if (a.head.rank !== b.head.rank) return a.head.rank - b.head.rank;
      const x = a.head.sort;
      const y = b.head.sort;
      return typeof x === 'number' && typeof y === 'number' ? x - y : byName(String(x), String(y));
    });
    result.set(column, sorted.map((g) => ({ key: g.head.key, label: g.head.label, cards: g.cards })));
  }
  return result;
}

/**
 * Which stages the Board draws and which sit in the hidden-stages tray, both in stage order. A
 * stage is hidden when the person hid it, or when no card at all is in it and empty stages are
 * off; emptiness is read on every card before the filters, so typing a search never makes
 * columns jump. The Backlog is always shown.
 */
export function shownStages(allCards: readonly SessionCard[], display: BoardDisplay): { readonly shown: readonly BoardColumn[]; readonly hidden: readonly BoardColumn[] } {
  const occupied = new Set<BoardColumn>(allCards.map((card) => card.column));
  const shown: BoardColumn[] = [];
  const hidden: BoardColumn[] = [];
  for (const column of ALL_BOARD_COLUMNS) {
    const hide = column !== 'Backlog' && (display.hiddenStages.includes(column) || (!display.showEmptyStages && !occupied.has(column)));
    (hide ? hidden : shown).push(column);
  }
  return { shown, hidden };
}
