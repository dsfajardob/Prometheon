import type { SessionCard, TestRunReport, ThemeIconName } from '@prometheon/contracts';
import { formatTestDeltaLabel } from '@prometheon/inspectors';
import { getLocale, translate } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import { criteriaLines } from '../CardPanelAbout';
import { formatCardKindLabel } from '../sessionFormatters';
import type { BoardCardProp } from './types';

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

/** Which fact a chip carries, in the order the row shows them. */
export type CardChipId =
  | 'waits_on' | 'qa' | 'sent_back' | 'criteria' | 'tests' | 'loop' | 'wave' | 'kind' | 'auto_approved'
  | 'commits' | 'inside' | 'tag' | 'folder' | 'group' | 'size' | 'more';

/** How a chip is drawn: a borderless tinted fill, or the Badge primitive where the card used one. */
export type CardChipLook =
  | 'warning' | 'secondary' | 'secondary_warning' | 'secondary_success' | 'running' | 'folder' | 'group'
  | 'badge_danger' | 'badge_warning' | 'badge_neutral' | 'badge_warning_outline';

export interface CardChip {
  readonly id: CardChipId;
  /** Unique within the card. */
  readonly key: string;
  readonly text: string;
  readonly title: string | null;
  readonly testId: string | null;
  readonly icon: ThemeIconName | null;
  readonly look: CardChipLook;
}

/** What the chips need beyond the card. */
export interface CardChipsInput {
  readonly card: SessionCard;
  /** Codes of the cards it still waits on. */
  readonly unmetDeps: readonly string[];
  readonly wave: number;
  /** The card's test runs, newest first. */
  readonly testRuns: readonly TestRunReport[];
  /** How many sessions worked inside the card. */
  readonly insideCount: number;
  readonly severalFolders: boolean;
  readonly folderLabel: string | null;
  readonly props: Readonly<Record<BoardCardProp, boolean>>;
}

/** The chips a card shows, at most four; the rest are named by the `+N` chip. */
export interface CardChips {
  readonly shown: readonly CardChip[];
  readonly hidden: readonly CardChip[];
  /** The `+N` chip, when something did not fit. */
  readonly more: CardChip | null;
}

export const MAX_CARD_CHIPS = 4;

function chip(id: CardChipId, code: string, text: string, look: CardChipLook, extra: Partial<Pick<CardChip, 'title' | 'icon' | 'key'>> & { readonly testId?: string | null } = {}): CardChip {
  return {
    id,
    key: extra.key ?? id,
    text,
    title: extra.title ?? null,
    testId: extra.testId === undefined ? `board-card-${id.replaceAll('_', '-')}-${code}` : extra.testId,
    icon: extra.icon ?? null,
    look,
  };
}

/** The newest test run's line: "12/13", or the verdict when the runner gave no counts. */
function testsChip(code: string, run: TestRunReport): CardChip {
  const counted = run.parsed && run.total_count > 0;
  const text = counted ? `${String(run.passed_count)}/${String(run.total_count)}` : tr(run.passed ? 'testResults.passed' : 'invocation.failed');
  const sentence = counted ? tr('board.chip.tests', { passed: run.passed_count, total: run.total_count }) : text;
  const delta = formatTestDeltaLabel(run.delta);
  return chip('tests', code, text, run.passed ? 'secondary' : 'secondary_warning', { icon: 'flask-conical', title: delta === null ? sentence : `${sentence} · ${delta}` });
}

/**
 * The card's chips in the order of W8-BOARD §5.4: what holds it up first (always shown), then the
 * facts the Display options let the person hide. At most four; what does not fit goes in `+N`.
 */
export function cardChips(input: CardChipsInput): CardChips {
  const { card, props } = input;
  const code = card.code;
  const all: CardChip[] = [];
  if (input.unmetDeps.length > 0) {
    const [first = '', ...rest] = input.unmetDeps;
    all.push(chip('waits_on', code, rest.length > 0 ? `${first} +${String(rest.length)}` : first, 'warning', {
      testId: `board-card-blocked-deps-${code}`, icon: 'hourglass', title: tr('session.stand.waitingOn', { name: input.unmetDeps.join(', ') }),
    }));
  }
  if (card.qa_not_passed_flag === true) all.push(chip('qa', code, tr('board.light.qaNotPassed'), 'badge_danger'));
  if (card.sent_back_count > 0) all.push(chip('sent_back', code, `${tr('board.sendBack.done')} ${String(card.sent_back_count)}`, 'badge_warning'));
  const criteria = criteriaLines(card.acceptance_criteria).length;
  if (props.criteria && criteria > 0) {
    const passed = card.qa_passed === true;
    const count = tr(criteria === 1 ? 'board.criteria.one' : 'board.criteria.other', { count: criteria });
    all.push(chip('criteria', code, String(criteria), passed ? 'secondary_success' : 'secondary', {
      icon: passed ? 'check' : 'list', title: passed ? `${count} · ${tr('board.chip.checksPassed')}` : count,
    }));
  }
  const newest = input.testRuns[0];
  if (props.checks && newest !== undefined) all.push(testsChip(code, newest));
  const ran = card.column !== 'Backlog' || card.iteration > 1 || card.total_tokens > 0;
  if (props.loop && ran && card.max_iterations > 1) {
    all.push(chip('loop', code, `${String(card.iteration)}/${String(card.max_iterations)}`, 'secondary', { icon: 'repeat', title: tr('board.loop', { n: card.iteration, max: card.max_iterations }) }));
  }
  if (props.plan) {
    if (card.column === 'Backlog' && card.chat_draft !== true) all.push(chip('wave', code, tr('board.wave', { n: input.wave }), 'running'));
    const kind = formatCardKindLabel(card.kind);
    if (kind !== null) all.push(chip('kind', code, kind, 'badge_neutral'));
    if (card.auto_approved === true) all.push(chip('auto_approved', code, tr('board.autoApproved'), 'badge_warning_outline', { icon: 'zap', title: tr('board.autoApprovedHint') }));
  }
  if (props.delivery && card.commits_count > 0) {
    const branch = card.branch_name ?? '';
    all.push(chip('commits', code, String(card.commits_count), 'secondary', {
      icon: 'git-commit-horizontal',
      title: tr(card.commits_count === 1 ? 'board.chip.commits.one' : 'board.chip.commits.other', { n: card.commits_count, branch }),
    }));
  }
  if (input.insideCount > 0) {
    all.push(chip('inside', code, String(input.insideCount), 'secondary', {
      icon: 'layers', title: tr(input.insideCount === 1 ? 'handover.workedInside.one' : 'handover.workedInside.other', { n: input.insideCount }),
    }));
  }
  if (props.tags) for (const tag of card.tags) all.push(chip('tag', code, tag, 'secondary', { key: `tag:${tag}`, testId: null }));
  if (props.plan) {
    if (input.severalFolders && card.folder_id != null && card.folder_id !== '') {
      all.push(chip('folder', code, input.folderLabel ?? card.folder_id, 'folder', { icon: 'folder' }));
    }
    if (card.group_id != null && card.group_id !== '') all.push(chip('group', code, card.group_id, 'group', { testId: `board-card-group-id-${code}`, icon: 'link-2' }));
  }
  if (props.size) all.push(chip('size', code, card.size, 'secondary'));
  if (all.length <= MAX_CARD_CHIPS) return { shown: all, hidden: [], more: null };
  // The `+N` chip takes the fourth place: three facts and the count of the rest.
  const shown = all.slice(0, MAX_CARD_CHIPS - 1);
  const hidden = all.slice(MAX_CARD_CHIPS - 1);
  const list = hidden.map((c) => c.title ?? c.text).join(', ');
  return {
    shown,
    hidden,
    more: chip('more', code, `+${String(hidden.length)}`, 'secondary', { title: tr('board.chip.more', { n: hidden.length, list }) }),
  };
}
