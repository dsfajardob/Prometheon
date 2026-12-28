import type { LanguageTag } from '@prometheon/contracts';
import type { en } from './en';

/**
 * A language tag (D-092): `en` for the English built into the app, else the tag of an installed
 * language pack (`es`, `pt-BR`). A tag whose pack is missing shows English.
 */
export type Locale = LanguageTag;

/** Every message the app says; English is the reference catalog. */
export type MessageKey = keyof typeof en;

/** One language's words for every message; `{name}` marks a value filled in at use. */
export type Catalog = Readonly<Record<MessageKey, string>>;

/** The values a message's `{name}` placeholders take. */
export type MessageParams = Readonly<Record<string, string | number>>;
