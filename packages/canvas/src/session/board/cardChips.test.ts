import { describe, expect, it } from 'vitest';
import type { SessionCard, TestRunReport } from '@prometheon/contracts';
import { makeCard } from '@prometheon/domain/testing';
import { cardChips, MAX_CARD_CHIPS } from './cardChips';
import type { CardChipsInput } from './cardChips';
import { BOARD_CARD_PROPS, DEFAULT_BOARD_DISPLAY } from './types';
import type { BoardCardProp } from './types';

function run(over: Partial<TestRunReport> = {}): TestRunReport {
  return {
    id: 'trs_1', session_id: 'ses_fixture_1', run_id: 'run_1', card_id: 'crd_C-1', turn_id: 'trn_1', folder_id: 'fld_1',
    iteration: 1, command: 'cargo test', passed: false, parsed: true, total_count: 13, passed_count: 12, failed_count: 1,
    skipped_count: 0, delta: { fixed: 2, broken: 1 }, entries: [], recorded_at_utc_ms: 1, ...over,
  };
}

const ALL_ON: Readonly<Record<BoardCardProp, boolean>> = { ...DEFAULT_BOARD_DISPLAY.props, size: true };

function input(card: SessionCard, more: Partial<CardChipsInput> = {}): CardChipsInput {
  return { card, unmetDeps: [], wave: 1, testRuns: [], insideCount: 0, severalFolders: false, folderLabel: null, props: ALL_ON, ...more };
}

/** A card with every fact a chip can carry. */
const FULL = makeCard({
  column: 'InProgress', qa_not_passed_flag: true, sent_back_count: 2, acceptance_criteria: 'One\nTwo\n\nThree',
  iteration: 2, max_iterations: 5, commits_count: 3, branch_name: 'prometheon/card-c1', tags: ['site'],
  folder_id: 'fld_api', group_id: 'grp_1', size: 'S', kind: 'integration', auto_approved: true,
});
const FULL_INPUT = input(FULL, { unmetDeps: ['K-2', 'K-3'], testRuns: [run()], insideCount: 2, severalFolders: true, folderLabel: 'api' });

function ids(chips: ReturnType<typeof cardChips>): readonly string[] {
  return [...chips.shown, ...chips.hidden].map((chip) => chip.key);
}

describe('the chip row (W8-BOARD §5.4)', () => {
  it('orders the chips as the table does', () => {
    expect(ids(cardChips(FULL_INPUT))).toEqual(['waits_on', 'qa', 'sent_back', 'criteria', 'tests', 'loop', 'kind', 'auto_approved', 'commits', 'inside', 'tag:site', 'folder', 'group', 'size']);
  });

  it('shows at most four: three facts and a +N chip that names the rest', () => {
    const chips = cardChips(FULL_INPUT);
    expect(chips.shown).toHaveLength(MAX_CARD_CHIPS - 1);
    expect(chips.more?.testId).toBe('board-card-more-C-1');
    expect(chips.more?.text).toBe(`+${String(chips.hidden.length)}`);
    expect(chips.more?.title?.startsWith(`${String(chips.hidden.length)} more: `)).toBe(true);
    expect(chips.more?.title).toContain('Loop 2/5');
    // Four fit without a +N.
    const four = cardChips(input(makeCard({ column: 'InProgress', qa_not_passed_flag: true, sent_back_count: 1, acceptance_criteria: 'One', max_iterations: 1 }), { unmetDeps: ['K-2'], props: DEFAULT_BOARD_DISPLAY.props }));
    expect([four.shown.length, four.more]).toEqual([4, null]);
  });

  it('says each fact in a few words, with the sentence in the title', () => {
    const shown = [...cardChips(FULL_INPUT).shown, ...cardChips(FULL_INPUT).hidden];
    const of = (key: string): readonly (string | null)[] => {
      const chip = shown.find((c) => c.key === key);
      return [chip?.text ?? null, chip?.title ?? null, chip?.testId ?? null];
    };
    expect(of('waits_on')).toEqual(['K-2 +1', 'Waiting on K-2, K-3', 'board-card-blocked-deps-C-1']);
    expect(of('qa')).toEqual(['QA not passed', null, 'board-card-qa-C-1']);
    expect(of('criteria')).toEqual(['3', '3 acceptance criteria', 'board-card-criteria-C-1']);
    expect(of('tests')).toEqual(['12/13', '12 of 13 tests passed · 2 fixed, 1 broke', 'board-card-tests-C-1']);
    expect(of('commits')).toEqual(['3', '3 commits on prometheon/card-c1', 'board-card-commits-C-1']);
    expect(of('inside')).toEqual(['2', 'Worked inside · 2 runs', 'board-card-inside-C-1']);
    expect(of('tag:site')).toEqual(['site', null, null]);
    expect(of('group')).toEqual(['grp_1', null, 'board-card-group-id-C-1']);
    expect(of('folder')[0]).toBe('api');
    // The newest run decides; a run without counts says its verdict.
    const unparsed = cardChips(input(FULL, { testRuns: [run({ parsed: false, passed: true, delta: null })], props: { ...ALL_ON, criteria: false } }));
    expect(unparsed.shown.find((c) => c.id === 'tests')?.text).toBe('Passed');
  });

  it('drops the chips of each display property that is off, and keeps the ones that are always shown', () => {
    const byProp: Readonly<Partial<Record<BoardCardProp, readonly string[]>>> = {
      criteria: ['criteria'], checks: ['tests'], loop: ['loop'], plan: ['kind', 'auto_approved', 'folder', 'group'], delivery: ['commits'], tags: ['tag:site'], size: ['size'],
    };
    const all = ids(cardChips(FULL_INPUT));
    for (const prop of BOARD_CARD_PROPS) {
      const off = ids(cardChips({ ...FULL_INPUT, props: { ...ALL_ON, [prop]: false } }));
      expect([prop, all.filter((id) => !off.includes(id))]).toEqual([prop, byProp[prop] ?? []]);
    }
    const none: Readonly<Record<BoardCardProp, boolean>> = { key: false, agent: false, age: false, criteria: false, checks: false, loop: false, tags: false, plan: false, delivery: false, size: false };
    expect(ids(cardChips({ ...FULL_INPUT, props: none }))).toEqual(['waits_on', 'qa', 'sent_back', 'inside']);
  });

  it('turns the criteria chip to passed only when the card passed its checks', () => {
    const look = (qa: boolean | null): readonly (string | null)[] => {
      const chip = cardChips(input(makeCard({ acceptance_criteria: 'One', qa_passed: qa }))).shown.find((c) => c.id === 'criteria');
      return [chip?.look ?? null, chip?.icon ?? null];
    };
    expect(look(true)).toEqual(['secondary_success', 'check']);
    expect(look(false)).toEqual(['secondary', 'list']);
    expect(look(null)).toEqual(['secondary', 'list']);
  });

  it('shows the wave on a Backlog card that is not a draft, and no loop before a card ran', () => {
    const props = DEFAULT_BOARD_DISPLAY.props;
    const backlog = cardChips(input(makeCard({ max_iterations: 3 }), { wave: 2, props }));
    expect(backlog.shown.map((c) => [c.id, c.text])).toEqual([['wave', 'Wave 2']]);
    expect(cardChips(input(makeCard({ chat_draft: true }), { wave: 2, props })).shown).toEqual([]);
    expect(cardChips(input(makeCard({ column: 'InProgress', max_iterations: 1 }), { props })).shown).toEqual([]);
    expect(cardChips(input(makeCard({ column: 'InProgress' }), { props })).shown.map((c) => c.text)).toEqual(['1/3']);
  });
});
