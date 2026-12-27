import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { en } from './en';
import { es } from './es';
import {
  LOCALE_STORAGE_KEY,
  LanguagePicker,
  formatCurrency,
  formatDate,
  formatNumber,
  formatRelative,
  formatTime,
  getLocale,
  localeForSavedLanguage,
  setLocale,
  syncLocaleFromStorage,
  translate,
} from './index';

function browserLanguage(language: string): void {
  vi.spyOn(navigator, 'language', 'get').mockReturnValue(language);
}

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  localStorage.clear();
  syncLocaleFromStorage();
});

describe('i18n store', () => {
  it.each([
    [null, null],
    [undefined, null],
    ['en', 'en'],
    ['es', 'es'],
    // A pack this build has no catalog for: English shows, and the saved tag is not touched.
    ['pt-BR', 'en'],
  ] as const)('shows the saved language %s as %s', (saved, expected) => {
    expect(localeForSavedLanguage(saved)).toBe(expected);
  });

  it.each([
    ['es-ES', 'es'],
    ['es', 'es'],
    ['ES-mx', 'es'],
    ['en-US', 'en'],
    ['fr-FR', 'en'],
  ] as const)('defaults to the browser language %s as %s', (language, expected) => {
    browserLanguage(language);
    expect(syncLocaleFromStorage()).toBe(expected);
    expect(document.documentElement.lang).toBe(expected);
  });

  it('keeps a choice over the browser language until it is cleared', () => {
    browserLanguage('en-US');
    setLocale('es');
    expect(localStorage.getItem(LOCALE_STORAGE_KEY)).toBe('es');
    expect(document.documentElement.lang).toBe('es');
    expect(syncLocaleFromStorage()).toBe('es');
    setLocale(null);
    expect(localStorage.getItem(LOCALE_STORAGE_KEY)).toBeNull();
    expect(getLocale()).toBe('en');
    expect(document.documentElement.lang).toBe('en');
  });
});

describe('translate', () => {
  it('matches the English catalog key for key and fills placeholders', () => {
    expect(Object.keys(es).sort()).toEqual(Object.keys(en).sort());
    expect(translate('es', 'language.changed', { language: 'Español' })).toBe(
      'La aplicación ahora habla Español.',
    );
    expect(translate('en', 'language.changed', {})).toBe('The app now speaks {language}.');
    expect(translate('en', 'language.label')).toBe('Language');
  });
});

describe('formatters', () => {
  const moment = new Date(2026, 11, 31, 15, 5).getTime();

  it.each([
    [formatDate(moment, 'en', { dateStyle: 'day_month_year' }), /^31 Dec 2026$/u],
    [formatDate(moment, 'es', { dateStyle: 'day_month_year' }), /^31 dic 2026$/u],
    [formatDate(moment, 'en', { dateStyle: 'month_day_year' }), /^Dec 31, 2026$/u],
    [formatDate(moment, 'es', { dateStyle: 'iso' }), /^2026-12-31$/u],
    [formatDate(moment, 'es', { dateStyle: 'system' }), /^31 dic 2026$/u],
    [formatTime(moment, 'en', { hourCycle: 'h24' }), /^15:05$/u],
    [formatTime(moment, 'en', { hourCycle: 'h12' }), /^03:05\sPM$/u],
    [formatRelative(moment - 5 * 60_000, moment, 'es'), /^hace 5 minutos$/u],
    [formatRelative(moment + 2 * 86_400_000, moment, 'en'), /^in 2 days$/u],
    [formatNumber(1_234_567.5, 'en'), /^1,234,567\.5$/u],
    [formatNumber(1_234_567.5, 'es'), /^1\.234\.567,5$/u],
    [formatCurrency(12_345.5, 'en'), /^\$12,345\.50$/u],
    [formatCurrency(12_345.5, 'es'), /^12\.345,50\sUS\$$/u],
  ])('writes %s', (written, expected) => {
    expect(written).toMatch(expected);
  });
});

describe('LanguagePicker', () => {
  it('switches between English and Spanish and reports the pick', () => {
    browserLanguage('en-US');
    syncLocaleFromStorage();
    const onChange = vi.fn();
    render(<LanguagePicker onChange={onChange} />);
    const picker = screen.getByTestId('language-picker');
    expect(picker.getAttribute('aria-label')).toBe('Language');
    expect(screen.getByRole('option', { name: 'Español' }).getAttribute('lang')).toBe('es');

    fireEvent.change(picker, { target: { value: 'es' } });
    expect(onChange).toHaveBeenCalledWith('es');
    expect(getLocale()).toBe('es');
    expect(localStorage.getItem(LOCALE_STORAGE_KEY)).toBe('es');
    expect(picker.getAttribute('aria-label')).toBe('Idioma');

    fireEvent.change(picker, { target: { value: 'en' } });
    expect(getLocale()).toBe('en');
    expect(document.documentElement.lang).toBe('en');
  });
});
