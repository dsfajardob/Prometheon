import { useSyncExternalStore } from 'react';
import { en } from './en';
import type { Catalog, Locale, MessageKey, MessageParams } from './types';

/** The language built into the app. Every other language is a pack the user installs (D-092). */
export const ENGLISH: Locale = 'en';
/** English named in itself, as the language picker lists it. */
export const ENGLISH_NAME: string = 'English';
/** The language chosen on this browser, as a tag; none follows the browser. `packages/canvas/index.html` reads it too. */
export const LOCALE_STORAGE_KEY: string = 'prometheon.locale.v1';
/**
 * The first-paint copy of the active pack: its served messages kept with their `messages_hash`, so
 * the next start shows the language before the daemon answers. `packages/canvas/index.html` reads it too.
 */
export const LANGUAGE_PACK_STORAGE_KEY: string = 'prometheon.locale.pack.v1';

/** The English catalog: every message the app knows, and the words of any message a pack lacks. */
export const ENGLISH_CATALOG: Catalog = en;

/** `language[-Script][-REGION]` in its usual case: what `locale.language` saves (docs/LANGUAGES.md §1.2). */
const TAG_SHAPE = /^[a-z]{2,3}(?:-[A-Z][a-z]{3})?(?:-(?:[A-Z]{2}|\d{3}))?$/u;

export function isLanguageTag(value: unknown): value is Locale {
  return typeof value === 'string' && TAG_SHAPE.test(value);
}

/** Whether `key` is one of the app's messages. */
export function isMessageKey(key: string): key is MessageKey {
  return Object.hasOwn(en, key);
}

/** The served messages of an installed pack; `GET /api/languages/{tag}/catalog` answers this shape. */
export interface LanguagePackMessages {
  readonly language: Locale;
  /** The language named in itself. */
  readonly name: string;
  readonly messages_hash: string;
  readonly messages: Readonly<Record<string, string>>;
}

/** The pack whose words are laid over English, without its messages. */
export interface ActiveLanguagePack {
  readonly language: Locale;
  readonly name: string;
  readonly messages_hash: string;
}

interface HeldPack extends ActiveLanguagePack {
  readonly messages: ReadonlyMap<string, string>;
}

interface I18nSnapshot {
  readonly locale: Locale;
  /** The shown pack's hash, so a pack whose words changed under the same tag draws again. */
  readonly hash: string | null;
}

const placeholders = (text: string): string => [...text.matchAll(/\{(\w+)\}/gu)].map((m) => m[1] ?? '').sort().join(' ');

/**
 * The messages English can take from a pack: known keys, not blank, with exactly the English
 * placeholders. The daemon serves only those; a copy kept from an older version may hold others.
 */
function hold(language: unknown, name: unknown, hash: unknown, entries: Iterable<readonly [string, unknown]>): HeldPack | null {
  if (!isLanguageTag(language) || language === ENGLISH || typeof name !== 'string' || typeof hash !== 'string') return null;
  const messages = new Map<string, string>();
  for (const [key, text] of entries) {
    if (isMessageKey(key) && typeof text === 'string' && text.trim() !== '' && placeholders(text) === placeholders(en[key])) {
      messages.set(key, text);
    }
  }
  return { language, name, messages_hash: hash, messages };
}

function parsePackCopy(raw: string | null): HeldPack | null {
  if (raw === null) return null;
  try {
    const copy: unknown = JSON.parse(raw);
    if (typeof copy !== 'object' || copy === null) return null;
    const messages: unknown = Reflect.get(copy, 'messages');
    if (typeof messages !== 'object' || messages === null || Array.isArray(messages)) return null;
    const entries: [string, unknown][] = Object.entries(messages);
    return hold(Reflect.get(copy, 'language'), Reflect.get(copy, 'name'), Reflect.get(copy, 'messages_hash'), entries);
  } catch {
    return null;
  }
}

/** The browser's languages, most wanted first. */
function browserLanguages(): readonly string[] {
  if (typeof navigator !== 'object') return [];
  return navigator.languages.length > 0 ? navigator.languages : [navigator.language];
}

/**
 * The installed pack the browser's languages ask for, or `null` for English: the first language
 * of the list that English or a pack answers wins, by its exact tag, then its bare language
 * (`es-MX` takes `es`), then any pack of that language (`pt` takes `pt-BR`).
 * The boot script of `packages/canvas/index.html` applies the same rule to the kept copy.
 */
export function pickBrowserLanguage(tags: readonly Locale[], preferred: readonly string[] = browserLanguages()): Locale | null {
  const lower = (tag: string): string => tag.toLowerCase();
  for (const wanted of preferred.map(lower)) {
    const base = wanted.split('-')[0] ?? wanted;
    const pick = tags.find((t) => lower(t) === wanted) ?? (base === ENGLISH ? undefined
      : tags.find((t) => lower(t) === base) ?? tags.find((t) => lower(t).split('-')[0] === base));
    if (pick !== undefined) return pick;
    if (base === ENGLISH) return null;
  }
  return null;
}

/** The language chosen on this browser, or `null` when it follows the browser. */
export function getStoredLocale(): Locale | null {
  try {
    const raw = globalThis.localStorage.getItem(LOCALE_STORAGE_KEY);
    return isLanguageTag(raw) ? raw : null;
  } catch {
    return null;
  }
}

let chosen: Locale | null = getStoredLocale();
let held: HeldPack | null = null;
/** The copy as last read or written, so reading the same copy again parses nothing. */
let packRaw: string | null = null;

function syncPackFromStorage(): void {
  let raw: string | null = null;
  try {
    raw = globalThis.localStorage.getItem(LANGUAGE_PACK_STORAGE_KEY);
  } catch {
    // No storage: whatever is held stays.
    return;
  }
  if (raw === packRaw) return;
  packRaw = raw;
  held = parsePackCopy(raw);
}

/** The saved tag, else the browser's language, when the held pack is that language; English otherwise. */
function shownLocale(): Locale {
  if (held === null) return ENGLISH;
  const wanted = chosen ?? pickBrowserLanguage([held.language]);
  return wanted === held.language ? held.language : ENGLISH;
}

function shownSnapshot(): I18nSnapshot {
  const locale = shownLocale();
  return { locale, hash: locale === ENGLISH ? null : held?.messages_hash ?? null };
}

syncPackFromStorage();
let snapshot: I18nSnapshot = shownSnapshot();
const listeners = new Set<() => void>();

function commit(): void {
  const next = shownSnapshot();
  if (typeof document !== 'undefined') document.documentElement.lang = next.locale;
  if (next.locale === snapshot.locale && next.hash === snapshot.hash) return;
  snapshot = next;
  for (const listener of listeners) listener();
}

/** The language on screen: the chosen pack's tag once its words are held, else `en`. */
export function getLocale(): Locale {
  return snapshot.locale;
}

function getSnapshot(): I18nSnapshot {
  return snapshot;
}

/**
 * Keeps `next` as the language chosen on this browser and shows it at once when its pack's words
 * are held; `null` follows the browser again. A tag with no words held shows English and is kept.
 */
export function setLocale(next: Locale | null): void {
  try {
    if (next === null) globalThis.localStorage.removeItem(LOCALE_STORAGE_KEY);
    else globalThis.localStorage.setItem(LOCALE_STORAGE_KEY, next);
  } catch {
    // A full or blocked storage only costs the first-paint copy.
  }
  chosen = next;
  commit();
}

/** Holds a pack's served words, and keeps them as the first-paint copy; `null` lets go of them and English shows. */
export function setLanguagePack(pack: LanguagePackMessages | null): void {
  held = pack === null ? null : hold(pack.language, pack.name, pack.messages_hash, Object.entries(pack.messages));
  packRaw = held === null ? null : JSON.stringify({
    language: held.language, name: held.name, messages_hash: held.messages_hash, messages: Object.fromEntries(held.messages),
  });
  try {
    if (packRaw === null) globalThis.localStorage.removeItem(LANGUAGE_PACK_STORAGE_KEY);
    else globalThis.localStorage.setItem(LANGUAGE_PACK_STORAGE_KEY, packRaw);
  } catch {
    // A full or blocked storage only costs the first-paint copy.
  }
  commit();
}

/** The pack whose words are held, shown or not. */
export function getLanguagePack(): ActiveLanguagePack | null {
  return held === null ? null : { language: held.language, name: held.name, messages_hash: held.messages_hash };
}

/** Rereads the kept choice and copy, as after another tab changed them or the browser's language changed. */
export function syncLocaleFromStorage(): Locale {
  chosen = getStoredLocale();
  syncPackFromStorage();
  commit();
  return snapshot.locale;
}

/** Calls `listener` after every language change; returns the unsubscribe. */
export function subscribeLocale(listener: () => void): () => void {
  listeners.add(listener);
  return (): void => {
    listeners.delete(listener);
  };
}

/**
 * The message in `locale`: the held pack's words when it is that language, else English, so a gap
 * is always English and never a raw key. Each `{name}` is replaced by its value; an unknown name
 * stays as written.
 */
export function translate(locale: Locale, key: MessageKey, params?: MessageParams): string {
  const message = (held !== null && held.language === locale ? held.messages.get(key) : undefined) ?? en[key];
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
  const totalSeconds = Math.round(ms / 1000);
  return translate(locale, 'duration.short.min', { m: Math.floor(totalSeconds / 60), s: totalSeconds % 60 });
}

export interface UseI18nResult {
  readonly locale: Locale;
  readonly t: (key: MessageKey, params?: MessageParams) => string;
  readonly setLocale: (next: Locale | null) => void;
}

export function useI18n(): UseI18nResult {
  const { locale } = useSyncExternalStore(subscribeLocale, getSnapshot, getSnapshot);
  return {
    locale,
    t: (key, params): string => translate(locale, key, params),
    setLocale,
  };
}
