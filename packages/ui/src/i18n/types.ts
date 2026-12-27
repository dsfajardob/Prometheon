import type { en } from './en';

/**
 * A language whose catalog is compiled into the app today. `locale.language` saves a language
 * tag (D-092), which may name a pack this build has no catalog for: `localeForSavedLanguage`
 * turns it into one of these.
 */
export type Locale = 'en' | 'es';

/** Every message the app says; English is the reference catalog. */
export type MessageKey = keyof typeof en;

/** One language's words for every message; `{name}` marks a value filled in at use. */
export type Catalog = Readonly<Record<MessageKey, string>>;

/** The values a message's `{name}` placeholders take. */
export type MessageParams = Readonly<Record<string, string | number>>;
