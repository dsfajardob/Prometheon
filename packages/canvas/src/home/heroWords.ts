import type { Session, ThemeSlotValues } from '@prometheon/contracts';
import { computeRunningNowStrips } from '@prometheon/domain';
import type { AttentionRow } from '@prometheon/domain';
import { formatNumber, translate } from '@prometheon/ui';
import type { Locale, MessageKey } from '@prometheon/ui';
import { isTopSession } from './SessionsInside';

/** Plural bucket matching the catalog's `.none`, `.one`, and `.other` keys. */
export type HeroPluralForm = 'none' | 'one' | 'other';
/** The hero wording voice selected by the `voice.hero` theme slot. */
export type HeroVoice = ThemeSlotValues['voice.hero'];
/** Semantic status of the hero's first line (`hero-numeral` and `hero-word`). */
export type HeroFirstStatus = 'running' | 'idle';
/** Semantic status of the hero's second line (`hero-line`). */
export type HeroSecondStatus = 'blocked' | 'failed' | 'idle';
/** One parsed run of the hero's first line: plain text, `{n}`, or `{word}...{word}`. */
export type HeroSegmentKind = 'text' | 'numeral' | 'word';

export interface HeroCounts {
  readonly running: number;
  readonly waiting: number;
  readonly failed: number;
}

export interface HeroTextSegment {
  readonly kind: HeroSegmentKind;
  readonly text: string;
}

/** Resolved keys, statuses, segments, and plain text for both lines of the Home hero. */
export interface HeroCopy {
  readonly firstKey: MessageKey;
  readonly firstStatus: HeroFirstStatus;
  readonly firstSegments: readonly HeroTextSegment[];
  readonly firstText: string;
  readonly secondKey: MessageKey;
  readonly secondStatus: HeroSecondStatus;
  readonly secondText: string;
}

const NUMBER_WORD_KEYS: readonly MessageKey[] = [
  'number.word.0', 'number.word.1', 'number.word.2', 'number.word.3', 'number.word.4',
  'number.word.5', 'number.word.6', 'number.word.7', 'number.word.8', 'number.word.9',
  'number.word.10', 'number.word.11', 'number.word.12',
];

const HERO_COUNT_KEYS: Readonly<Record<HeroPluralForm, MessageKey>> = {
  none: 'home.hero.count.none', one: 'home.hero.count.one', other: 'home.hero.count.other',
};
const HERO_RUNNING_KEYS: Readonly<Record<HeroPluralForm, MessageKey>> = {
  none: 'home.hero.running.none', one: 'home.hero.running.one', other: 'home.hero.running.other',
};
const HERO_WAITING_COUNT_KEYS: Readonly<Record<HeroPluralForm, MessageKey>> = {
  none: 'home.hero.waitingCount.none', one: 'home.hero.waitingCount.one', other: 'home.hero.waitingCount.other',
};
const HERO_FAILED_COUNT_KEYS: Readonly<Record<HeroPluralForm, MessageKey>> = {
  none: 'home.hero.failedCount.none', one: 'home.hero.failedCount.one', other: 'home.hero.failedCount.other',
};
const HERO_WAITING_KEYS: Readonly<Record<HeroPluralForm, MessageKey>> = {
  none: 'home.hero.waiting.none', one: 'home.hero.waiting.one', other: 'home.hero.waiting.other',
};
const HERO_FAILED_KEYS: Readonly<Record<HeroPluralForm, MessageKey>> = {
  none: 'home.hero.failed.none', one: 'home.hero.failed.one', other: 'home.hero.failed.other',
};

const FIRST_LINE_MARK_RE = /\{n\}|\{word\}([\s\S]*?)\{word\}/gu;
const STRAY_WORD_MARK_RE = /\{word\}/gu;

const safeCount = (count: number): number => (Number.isFinite(count) ? Math.max(0, Math.floor(count)) : 0);

/** Picks the `.none`, `.one`, or `.other` plural suffix for a non-negative count. */
export function heroPluralForm(count: number): HeroPluralForm {
  const safe = safeCount(count);
  return safe === 0 ? 'none' : safe === 1 ? 'one' : 'other';
}

/**
 * Formats a count for the hero: as a lower-case catalog number word (`0..12`) when `useWord` is
 * true, or as a localized figure otherwise.
 */
export function formatHeroNumber(count: number, locale: Locale, useWord: boolean): string {
  const safe = safeCount(count);
  if (useWord) {
    const key = NUMBER_WORD_KEYS[safe];
    if (key !== undefined) return translate(locale, key);
  }
  return formatNumber(safe, locale);
}

/** Upper-cases the first code point of `text` using `locale`, leaving the rest unchanged. */
export function capitalizeHeroStart(text: string, locale: Locale): string {
  const chars = Array.from(text);
  const first = chars[0];
  return first === undefined ? '' : first.toLocaleUpperCase(locale) + chars.slice(1).join('');
}

/**
 * Splits a first-line hero catalog template into plain text, `{n}` numeral, and `{word}...{word}`
 * state-word runs, capitalizing the first non-empty run when starting a line.
 */
export function parseHeroFirstLine(
  template: string,
  formattedNumber: string,
  locale: Locale,
): readonly HeroTextSegment[] {
  const raw: HeroTextSegment[] = [];
  let cursor = 0;

  for (const match of template.matchAll(FIRST_LINE_MARK_RE)) {
    const start = match.index;
    if (start > cursor) {
      const plain = template.slice(cursor, start).replace(STRAY_WORD_MARK_RE, '');
      if (plain.length > 0) raw.push({ kind: 'text', text: plain });
    }
    const token = match[0];
    const wordInner = match[1];
    if (token === '{n}') raw.push({ kind: 'numeral', text: formattedNumber });
    else if (wordInner !== undefined && wordInner.length > 0) raw.push({ kind: 'word', text: wordInner });
    cursor = start + token.length;
  }

  if (cursor < template.length) {
    const tail = template.slice(cursor).replace(STRAY_WORD_MARK_RE, '');
    if (tail.length > 0) raw.push({ kind: 'text', text: tail });
  }

  let capitalized = false;
  return raw.map((segment): HeroTextSegment => {
    if (capitalized || segment.text.length === 0) return segment;
    capitalized = true;
    return { kind: segment.kind, text: capitalizeHeroStart(segment.text, locale) };
  });
}

function pickFirstKey(voice: HeroVoice, plural: HeroPluralForm): MessageKey {
  switch (voice) {
    case 'sentence': return HERO_RUNNING_KEYS[plural];
    case 'count':
    case 'count-sentence': return HERO_COUNT_KEYS[plural];
    default: return voice satisfies never;
  }
}

function pickSecondKey(voice: HeroVoice, kind: 'waiting' | 'failed', plural: HeroPluralForm): MessageKey {
  switch (voice) {
    case 'count': return kind === 'failed' ? HERO_FAILED_COUNT_KEYS[plural] : HERO_WAITING_COUNT_KEYS[plural];
    case 'sentence':
    case 'count-sentence': return kind === 'failed' ? HERO_FAILED_KEYS[plural] : HERO_WAITING_KEYS[plural];
    default: return voice satisfies never;
  }
}

/** Purely computes both lines of the Home hero from counts, `voice.hero`, and `locale`. */
export function buildHeroCopy(counts: HeroCounts, voice: HeroVoice, locale: Locale): HeroCopy {
  const running = safeCount(counts.running);
  const waiting = safeCount(counts.waiting);
  const failed = safeCount(counts.failed);
  const useWord = voice === 'sentence';

  const firstKey = pickFirstKey(voice, heroPluralForm(running));
  const firstStatus: HeroFirstStatus = running > 0 ? 'running' : 'idle';
  const firstSegments = parseHeroFirstLine(translate(locale, firstKey), formatHeroNumber(running, locale, useWord), locale);
  const firstText = firstSegments.map((segment) => segment.text).join('');

  const secondKind: 'waiting' | 'failed' = waiting > 0 ? 'waiting' : failed > 0 ? 'failed' : 'waiting';
  const secondCount = waiting > 0 ? waiting : failed > 0 ? failed : 0;
  const secondStatus: HeroSecondStatus = waiting > 0 ? 'blocked' : failed > 0 ? 'failed' : 'idle';
  const secondKey = pickSecondKey(voice, secondKind, heroPluralForm(secondCount));
  const secondText = capitalizeHeroStart(
    translate(locale, secondKey, { n: formatHeroNumber(secondCount, locale, useWord) }),
    locale,
  );

  return { firstKey, firstStatus, firstSegments, firstText, secondKey, secondStatus, secondText };
}

/**
 * Counts top-level running, waiting, and failed sessions for the hero, deduplicating waiting
 * sessions against `useAttentionStore` items and keeping failed sessions out of the waiting count.
 */
export function countHeroSessions(
  sessions: readonly Session[],
  attentionItems: readonly Pick<AttentionRow, 'id' | 'session_id' | 'kind'>[] = [],
): HeroCounts {
  const top = sessions.filter(isTopSession);
  const running = computeRunningNowStrips(top, 0).length;
  const failedSessionIds = new Set<string>();
  const waitingKeys = new Set<string>();

  for (const session of top) {
    if (session.status === 'Failed') failedSessionIds.add(session.id);
    else if (session.status === 'NeedsYou' || session.status === 'BlockedNeedsYou') waitingKeys.add(session.id);
  }
  for (const item of attentionItems) {
    if (item.kind === 'FailedTurn' && item.session_id.length > 0 && failedSessionIds.has(item.session_id)) continue;
    waitingKeys.add(item.session_id.length > 0 ? item.session_id : item.id);
  }

  return { running, waiting: waitingKeys.size, failed: failedSessionIds.size };
}
