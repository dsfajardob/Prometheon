import type { ReactElement } from 'react';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import {
  LANGUAGE_PACK_STORAGE_KEY,
  LOCALE_STORAGE_KEY,
  LanguagePicker,
  formatCurrency,
  formatDate,
  formatNumber,
  formatRelative,
  formatTime,
  getLanguagePack,
  getLocale,
  pickBrowserLanguage,
  setLanguagePack,
  setLocale,
  subscribeLocale,
  syncLocaleFromStorage,
  translate,
  useI18n,
} from './index';
import type { LanguagePackMessages } from './index';

/** A made-up pack: `qps` is a private-use code, so no test of the core reads a real language. */
const PSEUDO: LanguagePackMessages = {
  language: 'qps',
  name: 'Pseudo',
  messages_hash: 'h1',
  messages: {
    'language.label': '[Language]',
    'language.changed': '[{language} now]',
    // Left out: a blank message, other placeholders, a key the app does not have.
    'platform.runsOn': '  ',
    'duration.short.ms': '[{count} ms]',
    'no.such.key': '[nothing]',
  },
};

function browserLanguages(...languages: string[]): void {
  vi.spyOn(navigator, 'languages', 'get').mockReturnValue(languages);
}

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  localStorage.clear();
  syncLocaleFromStorage();
});

describe('translate', () => {
  it('lays the held pack over English, and every gap reads in English', () => {
    setLanguagePack(PSEUDO);
    expect(translate('qps', 'language.label')).toBe('[Language]');
    expect(translate('qps', 'language.changed', { language: 'Pseudo' })).toBe('[Pseudo now]');
    expect(translate('qps', 'platform.runsOn', { os: 'macOS' })).toBe('Prometheon runs on macOS.');
    expect(translate('qps', 'duration.short.ms', { n: 5 })).toBe('5ms');
    expect(translate('qps', 'glossary.loop.label')).toBe('Loop');
    // Another tag, or English, never reads the pack.
    expect(translate('en', 'language.label')).toBe('Language');
    expect(translate('pt-BR', 'language.label')).toBe('Language');
    expect(translate('en', 'language.changed', {})).toBe('The app now speaks {language}.');
  });
});

describe('the language on screen', () => {
  it('shows a chosen pack once its words are held, and keeps a tag with no pack while English shows', () => {
    setLocale('qps');
    expect(getLocale()).toBe('en');
    expect(localStorage.getItem(LOCALE_STORAGE_KEY)).toBe('qps');
    setLanguagePack(PSEUDO);
    expect(getLocale()).toBe('qps');
    expect(document.documentElement.lang).toBe('qps');

    // Gone: English at once, the copy is dropped, the saved tag stays.
    setLanguagePack(null);
    expect(getLocale()).toBe('en');
    expect(document.documentElement.lang).toBe('en');
    expect(localStorage.getItem(LANGUAGE_PACK_STORAGE_KEY)).toBeNull();
    expect(localStorage.getItem(LOCALE_STORAGE_KEY)).toBe('qps');
  });

  it('follows the browser while nothing is saved: the held pack when the browser asks for its language', () => {
    setLanguagePack(PSEUDO);
    browserLanguages('qps-XA', 'en');
    expect(syncLocaleFromStorage()).toBe('qps');
    browserLanguages('en-US', 'qps');
    expect(syncLocaleFromStorage()).toBe('en');
    setLocale('qps');
    expect(getLocale()).toBe('qps');
    setLocale('en');
    expect(getLocale()).toBe('en');
  });

  it.each([
    [['fr', 'pt-BR'], ['pt-BR', 'en'], 'pt-BR'],
    [['fr', 'pt-BR'], ['pt', 'fr'], 'pt-BR'],
    [['fr', 'fr-CA'], ['fr-BE'], 'fr'],
    [['zh-Hans-CN'], ['zh-hans-cn'], 'zh-Hans-CN'],
    [['fr'], ['en-GB', 'fr'], null],
    [['fr'], ['de', 'it'], null],
    [[], ['fr'], null],
  ] as const)('among %j, the browser languages %j pick %s', (tags, preferred, expected) => {
    expect(pickBrowserLanguage(tags, preferred)).toBe(expected);
  });

  it('draws again when the held words change under the same tag', () => {
    setLocale('qps');
    setLanguagePack(PSEUDO);
    const listener = vi.fn();
    const stop = subscribeLocale(listener);
    setLanguagePack({ ...PSEUDO, messages_hash: 'h2', messages: { 'language.label': '[Tongue]' } });
    stop();
    expect(listener).toHaveBeenCalledTimes(1);
    expect(translate('qps', 'language.label')).toBe('[Tongue]');
    expect(getLanguagePack()).toEqual({ language: 'qps', name: 'Pseudo', messages_hash: 'h2' });
  });

  it('first paint: a fresh start shows the kept copy before anything is fetched, and ignores a broken one', async () => {
    setLocale('qps');
    setLanguagePack(PSEUDO);
    vi.resetModules();
    const fresh = await import('./index');
    expect(fresh.getLocale()).toBe('qps');
    expect(fresh.translate('qps', 'language.label')).toBe('[Language]');

    localStorage.setItem(LANGUAGE_PACK_STORAGE_KEY, '{"language":"qps","messages":[]}');
    vi.resetModules();
    expect((await import('./index')).getLocale()).toBe('en');
  });

  it('a component re-renders in the new language at once', () => {
    function Label(): ReactElement {
      const { t } = useI18n();
      return <span data-testid="label">{t('language.label')}</span>;
    }
    render(<Label />);
    expect(screen.getByTestId('label').textContent).toBe('Language');
    act(() => { setLanguagePack(PSEUDO); setLocale('qps'); });
    expect(screen.getByTestId('label').textContent).toBe('[Language]');
  });
});

describe('formatters', () => {
  const moment = new Date(2026, 11, 31, 15, 5).getTime();

  it.each([
    [formatDate(moment, 'en', { dateStyle: 'day_month_year' }), /^31 Dec 2026$/u],
    [formatDate(moment, 'en', { dateStyle: 'month_day_year' }), /^Dec 31, 2026$/u],
    [formatDate(moment, 'en', { dateStyle: 'iso' }), /^2026-12-31$/u],
    [formatTime(moment, 'en', { hourCycle: 'h24' }), /^15:05$/u],
    [formatTime(moment, 'en', { hourCycle: 'h12' }), /^03:05\sPM$/u],
    [formatRelative(moment + 2 * 86_400_000, moment, 'en'), /^in 2 days$/u],
    [formatNumber(1_234_567.5, 'en'), /^1,234,567\.5$/u],
    [formatCurrency(12_345.5, 'en'), /^\$12,345\.50$/u],
    // A pack's tag reaches Intl: the numbers follow the pack's language.
    [formatNumber(1_234_567.5, 'de'), /^1\.234\.567,5$/u],
  ])('writes %s', (written, expected) => {
    expect(written).toMatch(expected);
  });
});

describe('LanguagePicker', () => {
  it('lists each language under its own name; one that cannot be used is listed and cannot be chosen', () => {
    const onChange = vi.fn();
    render(
      <LanguagePicker
        value="en" onChange={onChange}
        languages={[
          { tag: 'en', name: 'English', usable: true },
          { tag: 'qps', name: 'Pseudo', usable: true },
          { tag: 'qpt', name: 'Pseudo Two', usable: false, note: 'needs Prometheon 9.0.0 or newer' },
        ]}
      />,
    );
    const picker = screen.getByTestId('language-picker');
    expect(picker.getAttribute('aria-label')).toBe('Language');
    const options = screen.getAllByRole('option');
    expect(options.map((o) => [o.textContent, o.getAttribute('lang'), o.hasAttribute('disabled')])).toEqual([
      ['English', 'en', false], ['Pseudo', 'qps', false], ['Pseudo Two · needs Prometheon 9.0.0 or newer', null, true],
    ]);
    fireEvent.change(picker, { target: { value: 'qpt' } });
    expect(onChange).not.toHaveBeenCalled();
    fireEvent.change(picker, { target: { value: 'qps' } });
    expect(onChange).toHaveBeenCalledWith('qps');
  });
});
