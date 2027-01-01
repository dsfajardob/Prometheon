import { afterEach, describe, expect, it } from 'vitest';
import type { BoardColumn, CardId, SessionCard } from '@prometheon/contracts';
import {
  arrangeColumns,
  compareCardKeys,
  displayDiffers,
  displayFor,
  filterCards,
  filterOptions,
  propertyOffered,
  readBoardDisplay,
  readBoardFilters,
  shownStages,
  toggleFilterValue,
  withStageHidden,
  writeBoardDisplay,
  writeBoardFilters,
} from './boardView';
import { BOARD_DISPLAY_KEY, DEFAULT_BOARD_DISPLAY, NO_BOARD_FILTERS } from './types';
import type { BoardDisplay, BoardFactsContext, BoardFilters } from './types';

function card(code: string, overrides: Partial<SessionCard> = {}): SessionCard {
  return {
    id: `crd_${code}`,
    session_id: 'ses_view',
    code,
    title: `Card ${code}`,
    brief: '',
    column: 'Backlog',
    tags: [],
    depends_on_codes: [],
    author_name: 'You',
    round: 1,
    iteration: 1,
    max_iterations: 3,
    size: 'M',
    commits_count: 0,
    passed_qa_first_try: false,
    sent_back_count: 0,
    total_tokens: 0,
    updated_at_utc_ms: 1,
    ...overrides,
  };
}

const ctx = (overrides: Partial<BoardFactsContext> = {}): BoardFactsContext => ({
  sessionStatus: 'Running', workedNow: null, pendingQuestions: {}, gateByCardId: new Map(), ...overrides,
});
const filters = (overrides: Partial<BoardFilters>): BoardFilters => ({ ...NO_BOARD_FILTERS, ...overrides });
const codes = (cards: readonly SessionCard[]): string[] => cards.map((c) => c.code);
const display = (overrides: Partial<BoardDisplay>): BoardDisplay => ({ ...DEFAULT_BOARD_DISPLAY, ...overrides });

afterEach(() => { localStorage.clear(); });

describe('filterCards', () => {
  const cards = [
    card('K-1', { title: 'Download button', assigned_agent_name: 'Coder', tags: ['web'], round: 1 }),
    card('K-2', { title: 'API endpoint', assigned_agent_name: 'Tester', tags: ['api', 'web'], round: 2 }),
    card('K-12', { title: 'Docs', tags: ['docs'], round: 2 }),
  ];

  it('finds the text in the title or the key, whatever the case', () => {
    expect(codes(filterCards(cards, filters({ text: 'download' }), ctx()))).toEqual(['K-1']);
    expect(codes(filterCards(cards, filters({ text: ' k-1' }), ctx()))).toEqual(['K-1', 'K-12']);
    // No filter at all gives the same list back.
    expect(filterCards(cards, NO_BOARD_FILTERS, ctx())).toBe(cards);
  });

  it('matches any value inside a property and every property together; an empty owner is "No owner"', () => {
    expect(codes(filterCards(cards, filters({ agents: ['Coder', 'Tester'] }), ctx()))).toEqual(['K-1', 'K-2']);
    expect(codes(filterCards(cards, filters({ agents: [''] }), ctx()))).toEqual(['K-12']);
    expect(codes(filterCards(cards, filters({ tags: ['api', 'docs'] }), ctx()))).toEqual(['K-2', 'K-12']);
    expect(codes(filterCards(cards, filters({ tags: ['web'], rounds: [2] }), ctx()))).toEqual(['K-2']);
    expect(codes(filterCards(cards, filters({ agents: ['Coder'], rounds: [2] }), ctx()))).toEqual([]);
  });

  it('reads each State value from the card facts', () => {
    const asked = card('Q-1', { column: 'InProgress' });
    const worked = card('W-1', { column: 'InProgress' });
    const failed = card('F-1', { column: 'HumanReview', qa_not_passed_flag: true });
    const taken = card('T-1', { column: 'Done', taken_back_delivery_id: 'dlv_1' });
    const draft = card('D-1', { chat_draft: true });
    const all = [asked, worked, failed, taken, draft];
    const facts = ctx({ workedNow: new Set<CardId>([worked.id]), pendingQuestions: { [asked.id]: 1 } });
    expect(codes(filterCards(all, filters({ needs: ['needs_you'] }), facts))).toEqual(['Q-1', 'D-1']);
    expect(codes(filterCards(all, filters({ needs: ['running'] }), facts))).toEqual(['W-1']);
    expect(codes(filterCards(all, filters({ needs: ['checks_failed'] }), facts))).toEqual(['F-1']);
    expect(codes(filterCards(all, filters({ needs: ['taken_back'] }), facts))).toEqual(['T-1']);
    expect(codes(filterCards(all, filters({ needs: ['running', 'checks_failed'] }), facts))).toEqual(['W-1', 'F-1']);
  });
});

describe('filter values', () => {
  const cards = [
    card('K-1', { assigned_agent_name: 'Tester', tags: ['web'] }),
    card('K-2', { assigned_agent_name: 'Coder', tags: ['api', 'web'], round: 3 }),
    card('K-3'),
  ];

  it('lists agents in name order with "No owner" last, and counts the cards of each', () => {
    const agents = filterOptions(cards, 'agent', NO_BOARD_FILTERS, ctx());
    expect(agents.map((o) => [o.label, o.count])).toEqual([['Coder', 1], ['Tester', 1], ['No owner', 1]]);
    expect(filterOptions(cards, 'tag', NO_BOARD_FILTERS, ctx()).map((o) => [o.value, o.count])).toEqual([['api', 1], ['web', 2]]);
    expect(filterOptions(cards, 'round', NO_BOARD_FILTERS, ctx()).map((o) => o.label)).toEqual(['Round 1', 'Round 3']);
  });

  it('offers "Taken back" only while a card is taken back or it is chosen', () => {
    const states = (f: BoardFilters, list: readonly SessionCard[]): string[] => filterOptions(list, 'state', f, ctx()).map((o) => o.value);
    expect(states(NO_BOARD_FILTERS, cards)).toEqual(['needs_you', 'running', 'checks_failed']);
    expect(states(NO_BOARD_FILTERS, [...cards, card('T-1', { column: 'Done', taken_back_delivery_id: 'dlv_1' })])).toContain('taken_back');
    expect(states(filters({ needs: ['taken_back'] }), cards)).toContain('taken_back');
  });

  it('does not offer a property with nothing to choose between, unless it is filtered already', () => {
    const one = [card('K-1', { round: 1 }), card('K-2', { round: 1 })];
    expect(propertyOffered(filterOptions(one, 'round', NO_BOARD_FILTERS, ctx()), 'round', NO_BOARD_FILTERS)).toBe(false);
    expect(propertyOffered(filterOptions(one, 'tag', NO_BOARD_FILTERS, ctx()), 'tag', NO_BOARD_FILTERS)).toBe(false);
    const chosen = filters({ rounds: [1] });
    expect(propertyOffered(filterOptions(one, 'round', chosen, ctx()), 'round', chosen)).toBe(true);
  });

  it('ticks and unticks a value', () => {
    const once = toggleFilterValue(NO_BOARD_FILTERS, 'round', '2');
    expect(once.rounds).toEqual([2]);
    expect(toggleFilterValue(once, 'round', '2').rounds).toEqual([]);
    expect(toggleFilterValue(NO_BOARD_FILTERS, 'state', 'needs_you').needs).toEqual(['needs_you']);
    expect(toggleFilterValue(NO_BOARD_FILTERS, 'state', 'nonsense')).toBe(NO_BOARD_FILTERS);
  });

  it('keeps a session filters for the app run, and none for another session', () => {
    const chosen = filters({ agents: ['Coder'] });
    writeBoardFilters('ses_a', chosen);
    expect(readBoardFilters('ses_a')).toEqual(chosen);
    expect(readBoardFilters('ses_b')).toBe(NO_BOARD_FILTERS);
    writeBoardFilters('ses_a', NO_BOARD_FILTERS);
    expect(readBoardFilters('ses_a')).toBe(NO_BOARD_FILTERS);
  });
});

describe('arrangeColumns', () => {
  const label = (id: string): string => ({ fld_api: 'API', fld_web: 'Web' })[id] ?? id;
  const cards = [
    card('K-10', { column: 'InProgress', assigned_agent_name: 'Tester', round: 2, column_entered_at_utc_ms: 300, updated_at_utc_ms: 10, folder_id: 'fld_web' }),
    card('K-2', { column: 'InProgress', round: 1, updated_at_utc_ms: 30, folder_id: 'fld_api' }),
    card('K-9', { column: 'InProgress', assigned_agent_name: 'Coder', round: 2, column_entered_at_utc_ms: 100, updated_at_utc_ms: 20 }),
    card('K-1', { column: 'Done' }),
  ];
  const inProgress = (d: BoardDisplay): { key: string | null; label: string | null; codes: string[] }[] =>
    (arrangeColumns(cards, d, label).get('InProgress') ?? []).map((g) => ({ key: g.key, label: g.label, codes: codes(g.cards) }));

  it('keeps plan order by default, one group per stage, and no group for an empty stage', () => {
    expect(inProgress(DEFAULT_BOARD_DISPLAY)).toEqual([{ key: null, label: null, codes: ['K-10', 'K-2', 'K-9'] }]);
    expect(arrangeColumns(cards, DEFAULT_BOARD_DISPLAY, label).get('Blocked')).toEqual([]);
    expect(codes(arrangeColumns(cards, DEFAULT_BOARD_DISPLAY, label).get('Done')?.[0]?.cards ?? [])).toEqual(['K-1']);
  });

  it('orders by time in stage (unknown last), by last update and by natural key', () => {
    expect(inProgress(display({ orderBy: 'age' }))[0]?.codes).toEqual(['K-9', 'K-10', 'K-2']);
    expect(inProgress(display({ orderBy: 'updated' }))[0]?.codes).toEqual(['K-2', 'K-9', 'K-10']);
    expect(inProgress(display({ orderBy: 'key' }))[0]?.codes).toEqual(['K-2', 'K-9', 'K-10']);
    expect(compareCardKeys('K-2', 'K-10')).toBeLessThan(0);
  });

  it('groups by agent with "No owner" last, by round ascending, by folder with the default folder last', () => {
    expect(inProgress(display({ groupBy: 'agent', orderBy: 'key' }))).toEqual([
      { key: 'agent:Coder', label: 'Coder', codes: ['K-9'] },
      { key: 'agent:Tester', label: 'Tester', codes: ['K-10'] },
      { key: 'agent:', label: 'No owner', codes: ['K-2'] },
    ]);
    expect(inProgress(display({ groupBy: 'round' })).map((g) => [g.label, g.codes])).toEqual([['Round 1', ['K-2']], ['Round 2', ['K-10', 'K-9']]]);
    expect(inProgress(display({ groupBy: 'folder' })).map((g) => [g.label, g.codes])).toEqual([['API', ['K-2']], ['Web', ['K-10']], ['Default folder', ['K-9']]]);
    // With one folder, grouping by folder means nothing.
    expect(displayFor(display({ groupBy: 'folder' }), false).groupBy).toBe('none');
    expect(displayFor(display({ groupBy: 'folder' }), true).groupBy).toBe('folder');
  });
});

describe('shownStages', () => {
  const cards = [card('K-1'), card('K-2', { column: 'Done' }), card('K-3', { column: 'InProgress' })];
  const split = (d: BoardDisplay, list: readonly SessionCard[] = cards): { shown: readonly BoardColumn[]; hidden: readonly BoardColumn[] } => shownStages(list, d);

  it('shows every stage by default, in stage order', () => {
    expect(split(DEFAULT_BOARD_DISPLAY)).toEqual({ shown: ['Backlog', 'InProgress', 'ToTest', 'HumanReview', 'Done', 'Blocked'], hidden: [] });
  });

  it('hides empty stages when asked, reading emptiness before the filters, and never the Backlog', () => {
    expect(split(display({ showEmptyStages: false }))).toEqual({ shown: ['Backlog', 'InProgress', 'Done'], hidden: ['ToTest', 'HumanReview', 'Blocked'] });
    expect(split(display({ showEmptyStages: false }), [])).toEqual({ shown: ['Backlog'], hidden: ['InProgress', 'ToTest', 'HumanReview', 'Done', 'Blocked'] });
  });

  it('keeps a stage the person hid hidden though it has cards; the Backlog cannot be hidden', () => {
    const hid = withStageHidden(withStageHidden(DEFAULT_BOARD_DISPLAY, 'Done', true), 'Backlog', true);
    expect(hid.hiddenStages).toEqual(['Done']);
    expect(split(hid).hidden).toEqual(['Done']);
    expect(withStageHidden(hid, 'Done', false).hiddenStages).toEqual([]);
    expect(split(display({ hiddenStages: ['Backlog'] })).shown).toContain('Backlog');
  });
});

describe('readBoardDisplay', () => {
  it('falls back to the defaults when nothing, or something broken, is stored', () => {
    expect(readBoardDisplay()).toEqual(DEFAULT_BOARD_DISPLAY);
    localStorage.setItem(BOARD_DISPLAY_KEY, '{not json');
    expect(readBoardDisplay()).toEqual(DEFAULT_BOARD_DISPLAY);
    localStorage.setItem(BOARD_DISPLAY_KEY, '"a string"');
    expect(readBoardDisplay()).toEqual(DEFAULT_BOARD_DISPLAY);
  });

  it('keeps every valid field of an older or partly broken value and defaults the rest', () => {
    localStorage.setItem(BOARD_DISPLAY_KEY, JSON.stringify({
      groupBy: 'agent', orderBy: 'priority', showEmptyStages: 'no', hiddenStages: ['Backlog', 'Done', 'Nowhere', 'ToTest'], props: { size: true, key: 'yes', tags: false },
    }));
    const read = readBoardDisplay();
    expect(read.groupBy).toBe('agent');
    expect(read.orderBy).toBe('plan');
    expect(read.showEmptyStages).toBe(true);
    expect(read.hiddenStages).toEqual(['ToTest', 'Done']);
    expect(read.props).toEqual({ ...DEFAULT_BOARD_DISPLAY.props, size: true, tags: false });
  });

  it('reads back what it wrote, and says when it differs from the defaults', () => {
    const chosen = display({ groupBy: 'round', props: { ...DEFAULT_BOARD_DISPLAY.props, criteria: false } });
    writeBoardDisplay(chosen);
    expect(readBoardDisplay()).toEqual(chosen);
    expect(displayDiffers(chosen)).toBe(true);
    expect(displayDiffers(DEFAULT_BOARD_DISPLAY)).toBe(false);
  });
});
