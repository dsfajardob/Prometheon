import { create } from 'zustand';
import type { StoreApi, UseBoundStore } from 'zustand';
import type {
  ExtensionCompatibility, FieldValidationError, InstallLanguagePackRequest, InstalledLanguagePack, LanguageCatalog,
  LanguageCatalogResponse, LanguagePackFile, LanguagePackManifest, LanguagePackNotice, LanguagePackPreview,
  LanguagePackRefusal, LanguagePackReport, LanguagePackSource, LanguageTag, LanguagesListResponse,
} from '@prometheon/contracts';
import {
  Spec002ApiError, expectArray, expectBoolean, expectNumber, expectRecord, expectString, expectStringArray, isRecord, normalizeBaseUrl,
} from './wireHelpers';

/** A refusal of `/api/languages*`: the envelope's detail and fields, plus the refusal the app words itself. */
export class LanguagesApiError extends Spec002ApiError {
  readonly refusal: LanguagePackRefusal | null;
  constructor(status: number, detail: string, fields: readonly FieldValidationError[], refusal: LanguagePackRefusal | null) {
    super(status, detail, fields);
    this.name = 'LanguagesApiError';
    this.refusal = refusal;
  }
}

/** The six language routes of the daemon (docs/LANGUAGES.md §4). A pack is data: nothing here runs it. */
export interface LanguagesApiClient {
  /** English and the installed packs, each checked again against this version's English. */
  readonly list: () => Promise<LanguagesListResponse>;
  /** What installing would bring; nothing is written. */
  readonly preview: (source: LanguagePackSource) => Promise<LanguagePackPreview>;
  /** `201` for a new install, `200` when this very content was installed already. */
  readonly install: (request: InstallLanguagePackRequest) => Promise<InstalledLanguagePack>;
  readonly get: (tag: LanguageTag) => Promise<InstalledLanguagePack>;
  /** Only the messages this version can use, with the hash the app keeps its copy under. */
  readonly catalog: (tag: LanguageTag) => Promise<LanguageCatalogResponse>;
  readonly remove: (tag: LanguageTag) => Promise<void>;
}

const str = (r: Record<string, unknown>, k: string, f: string): string => expectString(r[k], `${f}.${k}`);
const num = (r: Record<string, unknown>, k: string, f: string): number => expectNumber(r[k], `${f}.${k}`);
const strs = (r: Record<string, unknown>, k: string, f: string): string[] => expectStringArray(r[k], `${f}.${k}`);
/** A field the wire may leave out; its type takes `null` too. */
const opt = (r: Record<string, unknown>, k: string, f: string): string | null => (r[k] == null ? null : str(r, k, f));

function parseManifest(v: unknown, f: string): LanguagePackManifest {
  const r = expectRecord(v, f);
  const core = expectRecord(r['core'], `${f}.core`);
  return {
    schema_version: num(r, 'schema_version', f), language: str(r, 'language', f), name: str(r, 'name', f),
    english_name: opt(r, 'english_name', f), version: str(r, 'version', f), author: str(r, 'author', f),
    homepage: opt(r, 'homepage', f), license: opt(r, 'license', f),
    core: { min: str(core, 'min', `${f}.core`), max: opt(core, 'max', `${f}.core`) }, catalog: str(r, 'catalog', f),
  };
}

function parseCatalog(v: unknown, f: string): LanguageCatalog {
  return Object.fromEntries(Object.entries(expectRecord(v, f)).map(([key, text]) => [key, expectString(text, `${f}.${key}`)]));
}

function parseCompatibility(v: unknown, f: string): ExtensionCompatibility {
  const r = expectRecord(v, f);
  switch (r['status']) {
    case 'compatible': return { status: 'compatible' };
    case 'outdated': return { status: 'outdated', core: str(r, 'core', f), max: str(r, 'max', f) };
    case 'needs_newer_core': return { status: 'needs_newer_core', core: str(r, 'core', f), min: str(r, 'min', f) };
    case 'unsupported_schema_version': return { status: 'unsupported_schema_version', schema_version: num(r, 'schema_version', f) };
    default: throw new Error(`Invalid ExtensionCompatibility for ${f}`);
  }
}

function parseReport(v: unknown, f: string): LanguagePackReport {
  const r = expectRecord(v, f);
  return {
    english_keys: num(r, 'english_keys', f), translated: num(r, 'translated', f),
    missing: num(r, 'missing', f), missing_keys: strs(r, 'missing_keys', f),
    unknown: num(r, 'unknown', f), unknown_keys: strs(r, 'unknown_keys', f),
    mismatched: num(r, 'mismatched', f),
    placeholder_mismatches: expectArray(r['placeholder_mismatches'], `${f}.placeholder_mismatches`).map((m, i) => {
      const x = expectRecord(m, `${f}.placeholder_mismatches[${String(i)}]`);
      return { key: str(x, 'key', f), expected: strs(x, 'expected', f), found: strs(x, 'found', f) };
    }),
  };
}

function parseNotice(v: unknown, f: string): LanguagePackNotice {
  const r = expectRecord(v, f);
  return {
    language: str(r, 'language', f), name: str(r, 'name', f), version: str(r, 'version', f), author: str(r, 'author', f),
    reviewed_by_prometheon: expectBoolean(r['reviewed_by_prometheon'], `${f}.reviewed_by_prometheon`), notice_hash: str(r, 'notice_hash', f),
  };
}

function parseInstalled(v: unknown, f: string): InstalledLanguagePack {
  const r = expectRecord(v, f);
  const record = expectRecord(r['record'], `${f}.record`);
  return {
    manifest: parseManifest(r['manifest'], `${f}.manifest`), compatibility: parseCompatibility(r['compatibility'], `${f}.compatibility`),
    report: parseReport(r['report'], `${f}.report`),
    record: {
      installed_at_utc_ms: num(record, 'installed_at_utc_ms', `${f}.record`),
      confirmed_notice_hash: str(record, 'confirmed_notice_hash', `${f}.record`), content_hash: str(record, 'content_hash', `${f}.record`),
    },
    unusable_reason: opt(r, 'unusable_reason', f),
  };
}

function parseList(v: unknown): LanguagesListResponse {
  const r = expectRecord(v, 'LanguagesListResponse');
  const builtin = expectRecord(r['builtin'], 'builtin');
  return {
    core_version: str(r, 'core_version', 'LanguagesListResponse'),
    builtin: { language: str(builtin, 'language', 'builtin'), name: str(builtin, 'name', 'builtin'), keys: num(builtin, 'keys', 'builtin') },
    installed: expectArray(r['installed'], 'installed').map((p, i) => parseInstalled(p, `installed[${String(i)}]`)),
  };
}

function parsePreview(v: unknown): LanguagePackPreview {
  const r = expectRecord(v, 'LanguagePackPreview');
  return {
    manifest: parseManifest(r['manifest'], 'manifest'), compatibility: parseCompatibility(r['compatibility'], 'compatibility'),
    report: parseReport(r['report'], 'report'), notice: parseNotice(r['notice'], 'notice'),
    replaces_version: opt(r, 'replaces_version', 'LanguagePackPreview'), unchanged: r['unchanged'] === true,
  };
}

function parseCatalogResponse(v: unknown): LanguageCatalogResponse {
  const r = expectRecord(v, 'LanguageCatalogResponse');
  const f = 'LanguageCatalogResponse';
  return {
    language: str(r, 'language', f), name: str(r, 'name', f), version: str(r, 'version', f),
    messages_hash: str(r, 'messages_hash', f), messages: parseCatalog(r['messages'], `${f}.messages`),
  };
}

/** A single-file pack the user picked (`<tag>.prometheon-language-pack.json`), read for an inline install; the daemon checks the rest. */
export function parseLanguagePackFile(raw: unknown): LanguagePackFile {
  const r = expectRecord(raw, 'pack');
  return { manifest: parseManifest(r['manifest'], 'manifest'), catalog: parseCatalog(r['catalog'], 'catalog') };
}

/** The structured refusal of a language route; `null` for a code this app does not know. */
function parseRefusal(v: unknown): LanguagePackRefusal | null {
  if (!isRecord(v)) return null;
  const f = 'language_refusal';
  const text = (k: string): string => str(v, k, f);
  const n = (k: string): number => num(v, k, f);
  try {
    switch (v['code']) {
      case 'unreadable': return { code: 'unreadable', detail: text('detail') };
      case 'unsafe_tag': return { code: 'unsafe_tag', tag: text('tag') };
      case 'builtin_language': return { code: 'builtin_language' };
      case 'unsupported_schema_version': return { code: 'unsupported_schema_version', schema_version: n('schema_version') };
      case 'invalid_manifest': return { code: 'invalid_manifest', field: text('field'), reason: text('reason') };
      case 'needs_newer_core': return { code: 'needs_newer_core', core: text('core'), min: text('min') };
      case 'manifest_too_large': return { code: 'manifest_too_large', bytes: n('bytes'), max: n('max') };
      case 'catalog_too_large': return { code: 'catalog_too_large', bytes: n('bytes'), max: n('max') };
      case 'pack_file_too_large': return { code: 'pack_file_too_large', bytes: n('bytes'), max: n('max') };
      case 'too_many_keys': return { code: 'too_many_keys', keys: n('keys'), max: n('max') };
      case 'invalid_key': return { code: 'invalid_key', key: text('key') };
      case 'message_too_long': return { code: 'message_too_long', key: text('key'), max: n('max') };
      case 'control_character': return { code: 'control_character', key: text('key') };
      case 'nothing_to_use': return { code: 'nothing_to_use' };
      case 'secret_found': return { code: 'secret_found', location: text('location'), pattern_id: text('pattern_id') };
      case 'notice_not_confirmed': return { code: 'notice_not_confirmed' };
      case 'already_installed': return { code: 'already_installed', language: text('language') };
      case 'not_installed': return { code: 'not_installed', language: text('language') };
      case 'too_many_packs': return { code: 'too_many_packs', max: n('max') };
      default: return null;
    }
  } catch {
    return null;
  }
}

function parseFields(v: unknown): FieldValidationError[] {
  if (!Array.isArray(v)) return [];
  return v.flatMap((e): FieldValidationError[] => (isRecord(e) && typeof e['field'] === 'string' && typeof e['message'] === 'string'
    ? [{ field: e['field'], code: typeof e['code'] === 'string' ? e['code'] : 'invalid', message: e['message'] }] : []));
}

export function createLanguagesApiClient(baseUrl: string): LanguagesApiClient {
  const base = `${normalizeBaseUrl(baseUrl)}/api/languages`;
  const at = (tag: string): string => `${base}/${encodeURIComponent(tag)}`;
  const send = async <T>(url: string, method: string, parse: (raw: unknown) => T, body?: unknown): Promise<T> => {
    const init: RequestInit = body === undefined ? { method } : { method, headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) };
    const res = await fetch(url, init);
    const text = await res.text();
    let parsed: unknown = null;
    try { parsed = text.trim().length > 0 ? JSON.parse(text) : null; } catch { parsed = null; }
    if (!res.ok) {
      const env = isRecord(parsed) ? parsed : {};
      const detail = typeof env['detail'] === 'string' ? env['detail'] : res.statusText || `HTTP ${String(res.status)}`;
      throw new LanguagesApiError(res.status, detail, parseFields(env['fields']), parseRefusal(env['language_refusal']));
    }
    return parse(parsed);
  };
  return {
    list: () => send(base, 'GET', parseList),
    preview: (source) => send(`${base}/preview`, 'POST', parsePreview, source),
    install: (request) => send(base, 'POST', (raw) => parseInstalled(raw, 'InstalledLanguagePack'), request),
    get: (tag) => send(at(tag), 'GET', (raw) => parseInstalled(raw, 'InstalledLanguagePack')),
    catalog: (tag) => send(`${at(tag)}/catalog`, 'GET', parseCatalogResponse),
    remove: (tag) => send(at(tag), 'DELETE', () => undefined),
  };
}

/** Whether the app may show a pack: it reads, and this version can use it (an outdated pack still can). */
export function isUsableLanguagePack(pack: InstalledLanguagePack): boolean {
  return pack.unusable_reason == null && (pack.compatibility.status === 'compatible' || pack.compatibility.status === 'outdated');
}

export interface LanguagesStoreState {
  /** `null` until the daemon first answers; a failed read keeps the last answer. */
  readonly list: LanguagesListResponse | null;
  readonly error: string | null;
  /** Reads the list; an answer that is not the latest request's is dropped. */
  readonly refresh: (client: LanguagesApiClient) => Promise<void>;
}

let latestRefresh = 0;

export const useLanguagesStore: UseBoundStore<StoreApi<LanguagesStoreState>> = create<LanguagesStoreState>((set) => ({
  list: null, error: null,
  refresh: async (client) => {
    const request = ++latestRefresh;
    try {
      const list = await client.list();
      if (request === latestRefresh) set({ list, error: null });
    } catch (err: unknown) {
      if (request === latestRefresh) set({ error: err instanceof Error ? err.message : String(err) });
    }
  },
}));
