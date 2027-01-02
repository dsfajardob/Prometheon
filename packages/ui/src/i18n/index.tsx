import { useEffect } from 'react';
import type { ReactElement, ReactNode } from 'react';
import { FIELD_CLASS, cn } from '../classNames';
import {
  LANGUAGE_PACK_STORAGE_KEY,
  LOCALE_STORAGE_KEY,
  syncLocaleFromStorage,
  useI18n,
} from './store';
import type { Locale } from './types';

export {
  ENGLISH,
  ENGLISH_CATALOG,
  ENGLISH_NAME,
  LANGUAGE_PACK_STORAGE_KEY,
  LOCALE_STORAGE_KEY,
  formatDurationShort,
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
} from './store';
export type {
  ActiveLanguagePack,
  LanguagePackMessages,
  UseI18nResult,
} from './store';

export interface I18nProviderProps {
  readonly children: ReactNode;
}

/** Follows the kept choice and copy across tabs and, while no choice is kept, the browser's language. */
export function I18nProvider(props: I18nProviderProps): ReactElement {
  useEffect(() => {
    syncLocaleFromStorage();
    const onStorage = (event: StorageEvent): void => {
      if (event.key === null || event.key === LOCALE_STORAGE_KEY || event.key === LANGUAGE_PACK_STORAGE_KEY) syncLocaleFromStorage();
    };
    const onLanguage = (): void => {
      syncLocaleFromStorage();
    };
    window.addEventListener('storage', onStorage);
    window.addEventListener('languagechange', onLanguage);
    return (): void => {
      window.removeEventListener('storage', onStorage);
      window.removeEventListener('languagechange', onLanguage);
    };
  }, []);
  return <>{props.children}</>;
}

/** One language the picker lists. */
export interface LanguageChoice {
  readonly tag: Locale;
  /** The language named in itself. */
  readonly name: string;
  /** False for a pack this version cannot use, or a saved tag with no pack: listed, never chosen. */
  readonly usable: boolean;
  /** Read after the name, in the app's language: why it cannot be chosen, or what to know first. */
  readonly note?: string | undefined;
}

export interface LanguagePickerProps {
  /** Spread from `SettingRow`'s control props, which label the select. */
  readonly id?: string | undefined;
  readonly 'aria-labelledby'?: string | undefined;
  readonly 'aria-describedby'?: string | undefined;
  /** English first, then the installed packs. */
  readonly languages: readonly LanguageChoice[];
  readonly value: Locale;
  /** Called with a usable language other than `value`; switching and saving are the caller's. */
  readonly onChange: (next: Locale) => void;
  readonly disabled?: boolean | undefined;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
}

/** Lists English and the installed languages under their own names; one that cannot be used is shown greyed. */
export function LanguagePicker(props: LanguagePickerProps): ReactElement {
  const { languages, value, onChange, disabled = false, className, testId = 'language-picker', ...control } = props;
  const { t } = useI18n();
  return (
    <select
      {...control}
      {...(control['aria-labelledby'] === undefined ? { 'aria-label': t('language.label') } : {})}
      data-testid={testId}
      disabled={disabled}
      value={value}
      className={cn(FIELD_CLASS, 'max-w-64', className)}
      onChange={(e): void => {
        const next = languages.find((l) => l.usable && l.tag === e.currentTarget.value);
        if (next !== undefined && next.tag !== value) onChange(next.tag);
      }}
    >
      {languages.map((l) => (
        <option key={l.tag} value={l.tag} disabled={!l.usable} {...(l.note === undefined ? { lang: l.tag } : {})}>
          {l.note === undefined ? l.name : `${l.name} · ${l.note}`}
        </option>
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
  formatRelativeTime,
  formatTime,
} from './formatters';
export type { DateTimeOptions } from './formatters';
export type { Catalog, Locale, MessageKey, MessageParams } from './types';
