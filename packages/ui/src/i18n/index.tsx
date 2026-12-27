import { useEffect, useSyncExternalStore } from 'react';
import type { ReactElement, ReactNode } from 'react';
import { FIELD_CLASS, cn } from '../classNames';
import { announce } from '../LiveAnnouncer';
import { en } from './en';
import { es } from './es';
import type { Catalog, Locale, MessageKey, MessageParams } from './types';

/** The first-paint copy of the language; `packages/canvas/index.html` reads it too. */
export const LOCALE_STORAGE_KEY: string = 'prometheon.locale.v1';

export const CATALOGS: Readonly<Record<Locale, Catalog>> = { en, es };

/** Each language named in itself, so a person who cannot read the other one still finds theirs. */
export const LOCALE_NAMES: Readonly<Record<Locale, string>> = { en: 'English', es: 'Español' };

const LOCALES: readonly Locale[] = ['en', 'es'];

function isLocale(value: string | null): value is Locale {
  return LOCALES.some((l) => l === value);
}

/**
 * The language to show for the tag `locale.language` saves: none saved follows the browser
 * (`null`), and a tag with no catalog here shows English while the setting is kept (D-092).
 */
export function localeForSavedLanguage(tag: string | null | undefined): Locale | null {
  if (tag === null || tag === undefined) return null;
  return isLocale(tag) ? tag : 'en';
}

/** The browser's language: Spanish for any `es*`, English otherwise. */
export function detectBrowserLocale(): Locale {
  const language = typeof navigator === 'object' ? navigator.language : '';
  return language.toLowerCase().startsWith('es') ? 'es' : 'en';
}

/** The language the user chose on this browser, or `null` when it follows the browser. */
export function getStoredLocale(): Locale | null {
  try {
    const raw = globalThis.localStorage.getItem(LOCALE_STORAGE_KEY);
    return isLocale(raw) ? raw : null;
  } catch {
    return null;
  }
}

function applyLocaleToDocument(locale: Locale): void {
  if (typeof document !== 'undefined') document.documentElement.lang = locale;
}

let current: Locale = getStoredLocale() ?? detectBrowserLocale();
const listeners = new Set<() => void>();

function commit(next: Locale): void {
  applyLocaleToDocument(next);
  if (next === current) return;
  current = next;
  for (const listener of listeners) listener();
}

export function getLocale(): Locale {
  return current;
}

/** Switches the language at once and keeps the choice; `null` follows the browser again. */
export function setLocale(next: Locale | null): void {
  try {
    if (next === null) globalThis.localStorage.removeItem(LOCALE_STORAGE_KEY);
    else globalThis.localStorage.setItem(LOCALE_STORAGE_KEY, next);
  } catch {
    // A full or blocked storage only costs the first-paint copy.
  }
  commit(next ?? detectBrowserLocale());
}

/** Rereads the kept choice, as after another tab changed it or the browser's language changed. */
export function syncLocaleFromStorage(): Locale {
  commit(getStoredLocale() ?? detectBrowserLocale());
  return current;
}

/** Calls `listener` after every language change; returns the unsubscribe. */
export function subscribeLocale(listener: () => void): () => void {
  listeners.add(listener);
  return (): void => {
    listeners.delete(listener);
  };
}

/** The message in `locale`, each `{name}` replaced by its value; an unknown name stays as written. */
export function translate(locale: Locale, key: MessageKey, params?: MessageParams): string {
  const message = CATALOGS[locale][key];
  if (params === undefined) return message;
  return message.replace(/\{(\w+)\}/gu, (whole, name: string) => {
    const value = params[name];
    return value === undefined ? whole : String(value);
  });
}

/** A short span of time, "850ms", "2.4s" or "1m 3s" in English, with the units and decimal mark of `locale`. */
export function formatDurationShort(ms: number, locale: Locale): string {
  if (!Number.isFinite(ms) || ms < 0) return translate(locale, 'duration.short.ms', { n: 0 });
  if (ms < 1000) return translate(locale, 'duration.short.ms', { n: Math.round(ms) });
  if (ms < 60_000) {
    const n = new Intl.NumberFormat(locale, { minimumFractionDigits: 1, maximumFractionDigits: 1 }).format(ms / 1000);
    return translate(locale, 'duration.short.s', { n });
  }
  return translate(locale, 'duration.short.min', { m: Math.floor(ms / 60_000), s: Math.round((ms % 60_000) / 1000) });
}

export interface UseI18nResult {
  readonly locale: Locale;
  readonly t: (key: MessageKey, params?: MessageParams) => string;
  readonly setLocale: (next: Locale | null) => void;
}

export function useI18n(): UseI18nResult {
  const locale = useSyncExternalStore(subscribeLocale, getLocale, getLocale);
  return {
    locale,
    t: (key, params): string => translate(locale, key, params),
    setLocale,
  };
}

export interface I18nProviderProps {
  readonly children: ReactNode;
}

/** Follows the kept choice across tabs and, while none is kept, the browser's language. */
export function I18nProvider(props: I18nProviderProps): ReactElement {
  useEffect(() => {
    syncLocaleFromStorage();
    const sync = (): void => {
      syncLocaleFromStorage();
    };
    window.addEventListener('storage', sync);
    window.addEventListener('languagechange', sync);
    return (): void => {
      window.removeEventListener('storage', sync);
      window.removeEventListener('languagechange', sync);
    };
  }, []);
  return <>{props.children}</>;
}

export interface LanguagePickerProps {
  /** Spread from `SettingRow`'s control props, which label the select. */
  readonly id?: string | undefined;
  readonly 'aria-labelledby'?: string | undefined;
  readonly 'aria-describedby'?: string | undefined;
  /** Called after the switch with the language picked, to save it as `locale.language`. */
  readonly onChange?: ((next: Locale) => void) | undefined;
  readonly disabled?: boolean | undefined;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
}

/** Switches between English and Spanish at once. */
export function LanguagePicker(props: LanguagePickerProps): ReactElement {
  const { onChange, disabled = false, className, testId = 'language-picker', ...control } = props;
  const { locale, t } = useI18n();
  return (
    <select
      {...control}
      {...(control['aria-labelledby'] === undefined ? { 'aria-label': t('language.label') } : {})}
      data-testid={testId}
      disabled={disabled}
      value={locale}
      className={cn(FIELD_CLASS, 'max-w-48', className)}
      onChange={(e): void => {
        const next = e.currentTarget.value;
        if (!isLocale(next)) return;
        setLocale(next);
        announce(translate(next, 'language.changed', { language: LOCALE_NAMES[next] }));
        onChange?.(next);
      }}
    >
      {LOCALES.map((l) => (
        <option key={l} value={l} lang={l}>{LOCALE_NAMES[l]}</option>
      ))}
    </select>
  );
}

export {
  formatCurrency,
  formatDate,
  formatDateTime,
  formatNumber,
  formatRelative,
  formatTime,
} from './formatters';
export type { DateTimeOptions } from './formatters';
export type { Catalog, Locale, MessageKey, MessageParams } from './types';
