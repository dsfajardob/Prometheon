import type { UiLanguage } from '@prometheon/contracts';
import type { en } from './en';

/** A language the app speaks: the one `locale.language` saves (D-068). */
export type Locale = UiLanguage;

/** Every message the app says; English is the reference catalog. */
export type MessageKey = keyof typeof en;

/** One language's words for every message; `{name}` marks a value filled in at use. */
export type Catalog = Readonly<Record<MessageKey, string>>;

/** The values a message's `{name}` placeholders take. */
export type MessageParams = Readonly<Record<string, string | number>>;
