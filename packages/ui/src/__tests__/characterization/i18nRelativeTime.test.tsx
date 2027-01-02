import type { ReactElement } from 'react';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  ENGLISH,
  ENGLISH_CATALOG,
  I18nProvider,
  LANGUAGE_PACK_STORAGE_KEY,
  LOCALE_STORAGE_KEY,
  RelativeTime,
  formatCurrency,
  formatDate,
  formatDateTime,
  formatDurationShort,
  formatNumber,
  formatRelative,
  formatRelativeTime,
  formatTime,
  getLanguagePack,
  getLocale,
  getStoredLocale,
  isLanguageTag,
  isMessageKey,
  pickBrowserLanguage,
  setLanguagePack,
  setLocale,
  subscribeLocale,
  syncLocaleFromStorage,
  translate,
  useI18n,
} from '../../index';
import type { LanguagePackMessages } from '../../index';

const NOW_UTC_MS = Date.UTC(2026, 5, 15, 12, 0, 0);

const PSEUDO_PACK: LanguagePackMessages = {
  language: 'qps',
  name: 'Pseudo',
  messages_hash: 'char_h1',
  messages: {
    'language.label': '[Language]',
    'language.changed': '[Speaking {language}]',
    'plans.count.session.one': '[{n} sesion-uno]',
    'plans.count.session.other': '[{n} sesion-muchos]',
    'home.activity.day.cards.one': '[{day} => {n} carta]',
    'home.activity.day.cards.other': '[{day} => {n} cartas]',
    // Must be rejected on hold() and fall back to English:
    'ui.theme.dark': '   ',
    'ui.theme.option': '[Mismatched {wrongPlaceholder}]',
    'nonexistent.key.from.old.pack': '[Ignored]',
  },
};

function resetI18nState(): void {
  localStorage.clear();
  setLanguagePack(null);
  setLocale(null);
  syncLocaleFromStorage();
  document.documentElement.lang = ENGLISH;
}

beforeEach(() => {
  resetI18nState();
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
  resetI18nState();
});

describe('formatRelativeTime and formatRelative characterization', () => {
  const MINUTE = 60_000;
  const HOUR = 60 * MINUTE;
  const DAY = 24 * HOUR;
  const WEEK = 7 * DAY;
  const MONTH = 30 * DAY;
  const YEAR = 365 * DAY;

  it.each([
    ['exact same instant', 0, 'now'],
    ['59.999s in the past stays sub-minute', -(MINUTE - 1), 'now'],
    ['59.999s in the future stays sub-minute', MINUTE - 1, 'now'],
    ['exact 1 minute ago', -MINUTE, '1 minute ago'],
    ['truncates toward zero before 2 minutes', -(2 * MINUTE - 1), '1 minute ago'],
    ['exact 1 minute ahead', MINUTE, 'in 1 minute'],
    ['truncates toward zero before +2 minutes', 2 * MINUTE - 1, 'in 1 minute'],
    ['5 minutes ago', -5 * MINUTE, '5 minutes ago'],
    ['1 hour ago', -HOUR, '1 hour ago'],
    ['23h 59m ago stays in hours', -(DAY - 1), '23 hours ago'],
    ['1 day ago uses auto phrasing', -DAY, 'yesterday'],
    ['1 day ahead uses auto phrasing', DAY, 'tomorrow'],
    ['6 days ago', -6 * DAY, '6 days ago'],
    ['1 week ago uses auto phrasing', -WEEK, 'last week'],
    ['1 week ahead uses auto phrasing', WEEK, 'next week'],
    ['1 month (30d) ago uses auto phrasing', -MONTH, 'last month'],
    ['1 month (30d) ahead uses auto phrasing', MONTH, 'next month'],
    ['364d 23h 59m ago stays in months below 365d threshold', -(YEAR - 1), '12 months ago'],
    ['1 year (365d) ago uses auto phrasing', -YEAR, 'last year'],
    ['2 years ahead', 2 * YEAR, 'in 2 years'],
  ] as const)('formats %s (%i ms) in English as "%s"', (_label, offsetMs, expected) => {
    const targetMs = NOW_UTC_MS + offsetMs;
    expect(formatRelativeTime(targetMs, NOW_UTC_MS, 'en')).toBe(expected);
    expect(formatRelative(targetMs, NOW_UTC_MS, 'en')).toBe(expected);
  });

  it('delegates to Intl.RelativeTimeFormat for explicit non-English locales and defaults to app locale', () => {
    const fiveMinAgo = NOW_UTC_MS - 5 * MINUTE;
    const expectedEs = new Intl.RelativeTimeFormat('es', { numeric: 'auto' }).format(-5, 'minute');
    expect(formatRelativeTime(fiveMinAgo, NOW_UTC_MS, 'es')).toBe(expectedEs);

    // Omitting locale uses the active app locale (`en` by default).
    expect(formatRelativeTime(fiveMinAgo, NOW_UTC_MS)).toBe('5 minutes ago');

    // Switching app locale changes omitted-locale output while explicit locale overrides it.
    setLanguagePack({
      language: 'es',
      name: 'Español',
      messages_hash: 'es_h1',
      messages: { 'language.label': 'Idioma' },
    });
    setLocale('es');
    expect(formatRelativeTime(fiveMinAgo, NOW_UTC_MS)).toBe(expectedEs);
    expect(formatRelativeTime(fiveMinAgo, NOW_UTC_MS, 'en')).toBe('5 minutes ago');
  });
});

describe('<RelativeTime> component characterization', () => {
  it('renders semantic <time> with ISO dateTime, tabular-nums, and reveals exact timestamp on focus and hover', () => {
    const targetMs = NOW_UTC_MS - 3 * 60 * 60_000;
    const dateTime = { dateStyle: 'iso' as const, hourCycle: 'h24' as const };

    render(
      <RelativeTime
        utcMs={targetMs}
        nowUtcMs={NOW_UTC_MS}
        locale="en"
        dateTime={dateTime}
        testId="rel-time"
      />,
    );

    const timeEl = screen.getByTestId('rel-time');
    expect(timeEl.tagName).toBe('TIME');
    expect(timeEl.getAttribute('datetime')).toBe(new Date(targetMs).toISOString());
    expect(timeEl.getAttribute('tabindex')).toBe('0');
    expect(timeEl.className).toContain('tabular-nums');
    expect(timeEl.textContent).toBe('3 hours ago');
    expect(screen.queryByRole('tooltip')).toBeNull();

    const expectedExact = formatDateTime(targetMs, 'en', dateTime);
    fireEvent.focus(timeEl);
    expect(screen.getByRole('tooltip').textContent).toBe(expectedExact);
    fireEvent.blur(timeEl);
    expect(screen.queryByRole('tooltip')).toBeNull();

    fireEvent.mouseEnter(timeEl);
    expect(screen.getByRole('tooltip').textContent).toBe(expectedExact);
    fireEvent.mouseLeave(timeEl);
    expect(screen.queryByRole('tooltip')).toBeNull();
  });

  it('captures mount time once when nowUtcMs is omitted and does not schedule per-instance ticking timers', () => {
    vi.useFakeTimers();
    vi.setSystemTime(NOW_UTC_MS);
    const targetMs = NOW_UTC_MS - 2 * 60_000;

    render(<RelativeTime utcMs={targetMs} locale="en" testId="rel-static" />);
    expect(screen.getByTestId('rel-static').textContent).toBe('2 minutes ago');
    expect(vi.getTimerCount()).toBe(0);

    act(() => {
      vi.advanceTimersByTime(10 * 60_000);
    });
    expect(screen.getByTestId('rel-static').textContent).toBe('2 minutes ago');
  });

  it('re-renders with updated language when app locale changes and locale prop is omitted', () => {
    const targetMs = NOW_UTC_MS - 2 * 86_400_000;
    render(<RelativeTime utcMs={targetMs} nowUtcMs={NOW_UTC_MS} testId="rel-live-locale" />);
    expect(screen.getByTestId('rel-live-locale').textContent).toBe('2 days ago');

    act(() => {
      setLanguagePack({
        language: 'es',
        name: 'Español',
        messages_hash: 'es_rel',
        messages: { 'language.label': 'Idioma' },
      });
      setLocale('es');
    });

    const expectedEs = new Intl.RelativeTimeFormat('es', { numeric: 'auto' }).format(-2, 'day');
    expect(screen.getByTestId('rel-live-locale').textContent).toBe(expectedEs);
  });
});

describe('i18n translation, plural pairs, placeholders, and missing-key fallback', () => {
  it('substitutes single and multi placeholders, keeps unknown placeholders verbatim, and ignores extra params', () => {
    expect(translate('en', 'language.changed', { language: 'French' })).toBe(
      'The app now speaks French.',
    );
    expect(
      translate('en', 'ui.theme.compactTitle', {
        current: 'dark',
        resolved: 'dark',
        next: 'system',
        ignored: 'extra',
      }),
    ).toBe('Theme: dark (dark) — switch to system');

    // Missing params keep literal `{name}` tokens rather than outputting "undefined".
    expect(
      translate('en', 'ui.theme.compactTitle', { current: 'light' }),
    ).toBe('Theme: light ({resolved}) — switch to {next}');
  });

  it('resolves singular and plural catalog pairs in English and via active language packs', () => {
    expect(translate('en', 'plans.count.session.one', { n: 1 })).toBe('1 session');
    expect(translate('en', 'plans.count.session.other', { n: 4 })).toBe('4 sessions');
    expect(
      translate('en', 'home.activity.day.cards.one', { day: 'Mon', n: 1 }),
    ).toBe('Mon: 1 delivered card');
    expect(
      translate('en', 'home.activity.day.cards.other', { day: 'Mon', n: 3 }),
    ).toBe('Mon: 3 delivered cards');

    setLanguagePack(PSEUDO_PACK);
    expect(translate('qps', 'plans.count.session.one', { n: 1 })).toBe('[1 sesion-uno]');
    expect(translate('qps', 'plans.count.session.other', { n: 4 })).toBe('[4 sesion-muchos]');
    expect(
      translate('qps', 'home.activity.day.cards.one', { day: 'Lun', n: 1 }),
    ).toBe('[Lun => 1 carta]');
    expect(
      translate('qps', 'home.activity.day.cards.other', { day: 'Lun', n: 5 }),
    ).toBe('[Lun => 5 cartas]');
  });

  it('falls back to English for missing, blank, placeholder-mismatched, or inactive-locale pack keys', () => {
    setLanguagePack(PSEUDO_PACK);

    // Valid pack keys resolve from the pack.
    expect(translate('qps', 'language.label')).toBe('[Language]');
    expect(translate('qps', 'language.changed', { language: 'Pseudo' })).toBe('[Speaking Pseudo]');

    // Blank pack value falls back to English.
    expect(translate('qps', 'ui.theme.dark')).toBe(ENGLISH_CATALOG['ui.theme.dark']);

    // Placeholder-mismatched pack value is discarded during hold() and falls back to English.
    expect(translate('qps', 'ui.theme.option', { theme: 'Dark' })).toBe('Dark theme');

    // Keys omitted from pack fall back to English (never raw keys).
    expect(translate('qps', 'ui.dialog.close')).toBe('Close dialog');

    // Translating for English or an unloaded tag never reads another pack.
    expect(translate('en', 'language.label')).toBe('Language');
    expect(translate('fr', 'language.label')).toBe('Language');
  });

  it('validates BCP-47 tag shapes and rejects prototype keys in isMessageKey', () => {
    for (const valid of ['en', 'es', 'pt-BR', 'zh-Hans-CN', 'es-419', 'qps']) {
      expect(isLanguageTag(valid), valid).toBe(true);
    }
    for (const invalid of ['', 'e', 'EN', 'en_US', 'pt-br', '../es', 'english', 42, null, undefined]) {
      expect(isLanguageTag(invalid), String(invalid)).toBe(false);
    }

    expect(isMessageKey('language.label')).toBe(true);
    expect(isMessageKey('no.such.key')).toBe(false);
    expect(isMessageKey('toString')).toBe(false);
    expect(isMessageKey('constructor')).toBe(false);
    expect(isMessageKey('__proto__')).toBe(false);
  });

  it('formats short durations cleanly across sub-second, seconds, minutes, and non-finite inputs', () => {
    expect(formatDurationShort(Number.NaN, 'en')).toBe('0ms');
    expect(formatDurationShort(Number.POSITIVE_INFINITY, 'en')).toBe('0ms');
    expect(formatDurationShort(-250, 'en')).toBe('0ms');
    expect(formatDurationShort(0, 'en')).toBe('0ms');
    expect(formatDurationShort(849.6, 'en')).toBe('850ms');
    expect(formatDurationShort(2_400, 'en')).toBe('2.4s');
    expect(formatDurationShort(2_400, 'de')).toBe('2,4s');
    expect(formatDurationShort(63_000, 'en')).toBe('1m 3s');
    expect(formatDurationShort(119_499, 'en')).toBe('1m 59s');
    expect(formatDurationShort(119_500, 'en')).toBe('2m 0s');
    expect(formatDurationShort(119_999, 'en')).toBe('2m 0s');
    expect(formatDurationShort(120_000, 'en')).toBe('2m 0s');
  });

  it('formats dates, times, numbers, and currencies according to locale and Personal options', () => {
    const sampleLocal = new Date(2026, 6, 4, 9, 7).getTime();

    expect(formatDate(sampleLocal, 'en', { dateStyle: 'iso' })).toBe('2026-07-04');
    expect(formatDate(sampleLocal, 'en', { dateStyle: 'day_month_year' })).toBe('4 Jul 2026');
    expect(formatDate(sampleLocal, 'en', { dateStyle: 'month_day_year' })).toBe('Jul 4, 2026');
    expect(formatDate(sampleLocal, 'en', { dateStyle: 'system' })).toBe(
      new Intl.DateTimeFormat('en', { dateStyle: 'medium' }).format(sampleLocal),
    );
    expect(formatTime(sampleLocal, 'en', { hourCycle: 'h24' })).toBe('09:07');
    expect(formatTime(sampleLocal, 'en', { hourCycle: 'h12' })).toMatch(/^09:07\sAM$/u);
    expect(formatDateTime(sampleLocal, 'en', { dateStyle: 'iso', hourCycle: 'h24' })).toBe(
      '2026-07-04 09:07',
    );
    expect(formatNumber(9876.5, 'en', { maximumFractionDigits: 1 })).toBe('9,876.5');
    expect(formatCurrency(19.5, 'en')).toBe('$19.50');
    expect(formatCurrency(19.5, 'en', 'EUR')).toContain('19.50');
  });

  it('persists locale choice and pack copy under frozen localStorage keys and reacts to I18nProvider storage events', () => {
    function LocaleProbe(): ReactElement {
      const { locale, t } = useI18n();
      return (
        <div data-testid="i18n-probe" data-locale={locale}>
          {t('language.label')}
        </div>
      );
    }

    const listener = vi.fn<() => void>();
    const unsubscribe = subscribeLocale(listener);

    const { unmount } = render(
      <I18nProvider>
        <LocaleProbe />
      </I18nProvider>,
    );

    expect(getLocale()).toBe('en');
    expect(getStoredLocale()).toBeNull();
    expect(getLanguagePack()).toBeNull();

    // Simulate another tab writing both frozen localStorage keys and dispatching StorageEvent.
    localStorage.setItem(LOCALE_STORAGE_KEY, 'qps');
    localStorage.setItem(LANGUAGE_PACK_STORAGE_KEY, JSON.stringify(PSEUDO_PACK));

    act(() => {
      window.dispatchEvent(new StorageEvent('storage', { key: 'unrelated.key' }));
    });
    expect(getLocale()).toBe('en');

    act(() => {
      window.dispatchEvent(new StorageEvent('storage', { key: LANGUAGE_PACK_STORAGE_KEY }));
    });
    expect(getLocale()).toBe('qps');
    expect(getStoredLocale()).toBe('qps');
    expect(getLanguagePack()).toEqual({
      language: 'qps',
      name: 'Pseudo',
      messages_hash: 'char_h1',
    });
    expect(screen.getByTestId('i18n-probe').textContent).toBe('[Language]');
    expect(document.documentElement.lang).toBe('qps');
    expect(listener).toHaveBeenCalledTimes(1);

    // Clearing choice falls back to browser matching (`pickBrowserLanguage`) on `languagechange`.
    vi.spyOn(navigator, 'languages', 'get').mockReturnValue(['en-US']);
    localStorage.removeItem(LOCALE_STORAGE_KEY);
    act(() => {
      window.dispatchEvent(new Event('languagechange'));
    });
    expect(getLocale()).toBe('en');
    expect(pickBrowserLanguage(['qps'], ['qps-XA', 'en'])).toBe('qps');

    unsubscribe();
    unmount();

    // Unmounted provider must not react to further storage events.
    localStorage.setItem(LOCALE_STORAGE_KEY, 'qps');
    window.dispatchEvent(new StorageEvent('storage', { key: LOCALE_STORAGE_KEY }));
    expect(getLocale()).toBe('en');
  });
});
