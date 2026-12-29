import type {
  BuiltinTheme, CompiledThemePack, ExtensionCompatibility, ExtensionCoreRange, FieldValidationError, InstallThemePackRequest,
  InstalledThemePack, ThemeAliasUse, ThemeAssetKind, ThemeAssetReport, ThemeBadAssetCause, ThemeCompiledAsset, ThemeContrastResult,
  ThemeLayerCount, ThemePackAsset, ThemePackId, ThemePackInstallRecord, ThemePackManifest, ThemePackMode, ThemePackNotice,
  ThemePackOrigin, ThemePackPreview, ThemePackRefusal, ThemePackReport, ThemePackRuntime, ThemePackSource, ThemePackTouch,
  ThemeRawCssCause, ThemeRawCssConsentRequest, ThemeRawCssNotice, ThemeRawCssReport, ThemeSizeUnit, ThemesListResponse, Value,
} from '@prometheon/contracts';
import { parseJsonValue } from './libraryApiClient';
import {
  Spec002ApiError, expectArray, expectBoolean, expectNumber, expectRecord, expectString, expectStringArray, isRecord, normalizeBaseUrl,
} from './wireHelpers';

/** A refusal of `/api/themes*`: the envelope's detail and fields, and the refusal the app words in its own language. */
export class ThemesApiError extends Spec002ApiError {
  readonly refusal: ThemePackRefusal | null;
  constructor(status: number, detail: string, fields: readonly FieldValidationError[], refusal: ThemePackRefusal | null) {
    super(status, detail, fields);
    this.name = 'ThemesApiError';
    this.refusal = refusal;
  }
}

/** Structural union accepting core `ThemePackSource` and one-link GitHub theme sources. */
export type ThemeInstallSource =
  | ThemePackSource
  | { readonly kind: 'github'; readonly url: string; readonly git_ref?: string | null };

/** Structural install request allowing `ThemeInstallSource` as `source`. */
export type ThemeInstallRequest = Omit<InstallThemePackRequest, 'source'> & {
  readonly source: ThemeInstallSource;
};

/**
 * The theme routes of the daemon (docs/plan/LINE-C-THEMES.md §6.5). A pack is data: every call is a plain
 * HTTP request, and every answer is read against the wire types, never taken on trust. Applying a theme
 * is the settings PATCH of `appearance.theme_pack`, which has no route here.
 */
export interface ThemesApiClient {
  /** `GET /api/themes`: the built-in look, the configured default and the installed packs. A read. */
  readonly list: () => Promise<ThemesListResponse>;
  /** `POST /api/themes/preview`: what installing the pack would bring, with its notice. Nothing is written. */
  readonly preview: (source: ThemeInstallSource) => Promise<ThemePackPreview>;
  /** `POST /api/themes` (201): installs the pack whose notice hash the user confirmed. */
  readonly install: (request: ThemeInstallRequest) => Promise<InstalledThemePack>;
  /** `GET /api/themes/{id}`: one installed pack, checked again on this read. */
  readonly get: (id: ThemePackId) => Promise<InstalledThemePack>;
  /** `GET /api/themes/{id}/compiled`: the stylesheet the host wrote, the runtime object and the assets. */
  readonly compiled: (id: ThemePackId) => Promise<CompiledThemePack>;
  /** `PUT /api/themes/{id}/raw-css`: records or withdraws the consent to this pack version's raw CSS. */
  readonly setRawCss: (id: ThemePackId, request: ThemeRawCssConsentRequest) => Promise<InstalledThemePack>;
  /** `DELETE /api/themes/{id}` (204). The app then wears the built-in look if this pack was worn. */
  readonly remove: (id: ThemePackId) => Promise<void>;
  /**
   * The address the page loads a pack's file from: the path an answer names for
   * `GET /api/themes/{id}/assets/{hash}.{ext}` or `GET /api/themes/{id}/raw/{hash}.css`, put after the
   * daemon's address, or a preview's `data:` picture, font or sound as it is. Anything else is null, so
   * the page never loads from an address an answer made up.
   */
  readonly address: (path: string) => string | null;
}

/** Each closed list once: a value added to the generated type and missing here fails to compile. */
const MODES: Readonly<Record<ThemePackMode, true>> = { light: true, dark: true };
const TOUCHES: Readonly<Record<ThemePackTouch, true>> = {
  tokens: true, fonts: true, icons: true, parts: true, layout: true, graph: true, terminal: true, images: true, sounds: true, raw_css: true,
};
const ASSET_KINDS: Readonly<Record<ThemeAssetKind, true>> = { font: true, image: true, sound: true };
const ORIGINS: Readonly<Record<ThemePackOrigin, true>> = { user: true, bundled: true, dev: true };
const SIZE_UNITS: Readonly<Record<ThemeSizeUnit, true>> = { bytes: true, entries: true, pixels: true, seconds: true };
const BAD_ASSET_CAUSES: Readonly<Record<ThemeBadAssetCause, true>> = {
  wrong_format: true, animated: true, link: true, outside_pack: true, unlisted: true, missing: true,
};
const RAW_CSS_CAUSES: Readonly<Record<ThemeRawCssCause, true>> = { takes_address: true, malformed: true };

/** The two forms of a pack file's path (`ThemeCompiledAsset::path`, `raw_css_path`, `preview_path`). */
const PACK_PATH = /^\/api\/themes\/[a-z][a-z0-9_-]{1,39}\/(?:assets\/[A-Za-z0-9_-]+\.[A-Za-z0-9]+|raw\/[A-Za-z0-9_-]+\.css)$/u;
const DATA_URL = /^data:(?:image|font|audio)\/[A-Za-z0-9.+-]+(?:;[A-Za-z0-9=.+-]+)*,/u;

function pick<T extends string>(all: Readonly<Record<T, true>>, value: unknown, field: string): T {
  const hit = Object.keys(all).find((key): key is T => key === value);
  if (hit === undefined) throw new Error(`Invalid value for ${field}`);
  return hit;
}

const str = (r: Record<string, unknown>, k: string, f: string): string => expectString(r[k], `${f}.${k}`);
const num = (r: Record<string, unknown>, k: string, f: string): number => expectNumber(r[k], `${f}.${k}`);
/** A field the wire leaves out when it is empty: null for missing or null. */
const optStr = (r: Record<string, unknown>, k: string, f: string): string | null => (r[k] == null ? null : str(r, k, f));
const items = <T>(r: Record<string, unknown>, k: string, f: string, each: (v: unknown, at: string) => T): T[] =>
  expectArray(r[k], `${f}.${k}`).map((v, i) => each(v, `${f}.${k}[${String(i)}]`));
/** A list the wire leaves out when it is empty. */
const optItems = <T>(r: Record<string, unknown>, k: string, f: string, each: (v: unknown, at: string) => T): T[] =>
  (r[k] == null ? [] : items(r, k, f, each));
const modes = (r: Record<string, unknown>, k: string, f: string): ThemePackMode[] => items(r, k, f, (v, at) => pick(MODES, v, at));
const touches = (r: Record<string, unknown>, k: string, f: string): ThemePackTouch[] => items(r, k, f, (v, at) => pick(TOUCHES, v, at));

function parseJsonObject(v: unknown, f: string): { [key in string]: Value } {
  return Object.fromEntries(Object.entries(expectRecord(v, f)).map(([k, x]) => [k, parseJsonValue(x, `${f}.${k}`)]));
}

function parseCoreRange(v: unknown, f: string): ExtensionCoreRange {
  const r = expectRecord(v, f);
  const max = optStr(r, 'max', f);
  return { min: str(r, 'min', f), ...(max !== null ? { max } : {}) };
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

function parseAsset(v: unknown, f: string): ThemePackAsset {
  const r = expectRecord(v, f);
  const axes = r['axes'] == null ? [] : expectStringArray(r['axes'], `${f}.axes`);
  return { id: str(r, 'id', f), kind: pick(ASSET_KINDS, r['kind'], `${f}.kind`), file: str(r, 'file', f), ...(axes.length > 0 ? { axes } : {}) };
}

function parseManifest(v: unknown, f: string): ThemePackManifest {
  const r = expectRecord(v, f);
  const [description, homepage, license] = [optStr(r, 'description', f), optStr(r, 'homepage', f), optStr(r, 'license', f)];
  const [icons, vectors, rawCss, preview, appIcon] = [optStr(r, 'icons', f), optStr(r, 'vectors', f), optStr(r, 'raw_css', f), optStr(r, 'preview', f), optStr(r, 'app_icon', f)];
  const assets = optItems(r, 'assets', f, parseAsset);
  return {
    schema_version: num(r, 'schema_version', f), id: str(r, 'id', f), name: str(r, 'name', f),
    ...(description !== null ? { description } : {}),
    version: str(r, 'version', f), author: str(r, 'author', f),
    ...(homepage !== null ? { homepage } : {}), ...(license !== null ? { license } : {}),
    core: parseCoreRange(r['core'], `${f}.core`), contract: num(r, 'contract', f), modes: modes(r, 'modes', f), theme: str(r, 'theme', f),
    ...(icons !== null ? { icons } : {}), ...(vectors !== null ? { vectors } : {}), ...(rawCss !== null ? { raw_css: rawCss } : {}),
    touches: touches(r, 'touches', f), ...(assets.length > 0 ? { assets } : {}), ...(preview !== null ? { preview } : {}), ...(appIcon !== null ? { app_icon: appIcon } : {}),
  };
}

function parseContrast(v: unknown, f: string): ThemeContrastResult {
  const r = expectRecord(v, f);
  const part = optStr(r, 'part', f);
  return {
    mode: pick(MODES, r['mode'], `${f}.mode`), color: str(r, 'color', f), surface: str(r, 'surface', f),
    ...(part !== null ? { part } : {}), ratio: num(r, 'ratio', f), floor: num(r, 'floor', f),
  };
}

function parseLayerCount(v: unknown, f: string): ThemeLayerCount {
  const r = expectRecord(v, f);
  return { layer: pick(TOUCHES, r['layer'], `${f}.layer`), applied: num(r, 'applied', f) };
}

function parseAlias(v: unknown, f: string): ThemeAliasUse {
  const r = expectRecord(v, f);
  return { path: str(r, 'path', f), name: str(r, 'name', f) };
}

function parseAssetReport(v: unknown, f: string): ThemeAssetReport {
  const r = expectRecord(v, f);
  return { id: str(r, 'id', f), kind: pick(ASSET_KINDS, r['kind'], `${f}.kind`), bytes: num(r, 'bytes', f) };
}

function parseRawCssReport(v: unknown, f: string): ThemeRawCssReport {
  const r = expectRecord(v, f);
  return { bytes: num(r, 'bytes', f), used: expectBoolean(r['used'], `${f}.used`) };
}

function parseReport(v: unknown, f: string): ThemePackReport {
  const r = expectRecord(v, f);
  const ignored = r['ignored'] == null ? [] : expectStringArray(r['ignored'], `${f}.ignored`);
  const advisories = optItems(r, 'advisories', f, parseContrast);
  return {
    applied: items(r, 'applied', f, parseLayerCount), unknown: num(r, 'unknown', f),
    unknown_names: expectStringArray(r['unknown_names'], `${f}.unknown_names`),
    ...(ignored.length > 0 ? { ignored } : {}),
    aliased: num(r, 'aliased', f), aliases: items(r, 'aliases', f, parseAlias), contrast: items(r, 'contrast', f, parseContrast),
    ...(advisories.length > 0 ? { advisories } : {}), assets: items(r, 'assets', f, parseAssetReport),
    ...(r['raw_css'] != null ? { raw_css: parseRawCssReport(r['raw_css'], `${f}.raw_css`) } : {}),
  };
}

/** Every refusal the theme routes answer; one this client does not know is an error, never a guess. */
function parseRefusal(v: unknown, f: string): ThemePackRefusal {
  const r = expectRecord(v, f);
  const s = (k: string): string => str(r, k, f);
  const n = (k: string): number => num(r, k, f);
  switch (r['code']) {
    case 'unreadable': return { code: 'unreadable', detail: s('detail') };
    case 'unsafe_id': return { code: 'unsafe_id', id: s('id') };
    case 'builtin_theme': return { code: 'builtin_theme', id: s('id') };
    case 'unsupported_schema_version': return { code: 'unsupported_schema_version', schema_version: n('schema_version') };
    case 'invalid_manifest': return { code: 'invalid_manifest', field: s('field'), reason: s('reason') };
    case 'needs_newer_core': return { code: 'needs_newer_core', core: s('core'), min: s('min') };
    case 'too_large':
      return { code: 'too_large', path: s('path'), size: n('size'), max: n('max'), unit: pick(SIZE_UNITS, r['unit'], `${f}.unit`) };
    case 'invalid_value': return { code: 'invalid_value', path: s('path'), reason: s('reason') };
    case 'out_of_bounds':
      return { code: 'out_of_bounds', path: s('path'), min: n('min'), max: n('max'), ...(r['items'] === true ? { items: true } : {}) };
    case 'bad_asset': return { code: 'bad_asset', asset: s('asset'), cause: pick(BAD_ASSET_CAUSES, r['cause'], `${f}.cause`) };
    case 'low_contrast': return { code: 'low_contrast', pair: parseContrast(r['pair'], `${f}.pair`) };
    case 'touches_mismatch': return { code: 'touches_mismatch', stated: touches(r, 'stated', f), found: touches(r, 'found', f) };
    case 'secret_found': return { code: 'secret_found', location: s('location'), pattern_id: s('pattern_id') };
    case 'raw_css_invalid': return { code: 'raw_css_invalid', line: n('line'), cause: pick(RAW_CSS_CAUSES, r['cause'], `${f}.cause`) };
    case 'raw_css_off': return { code: 'raw_css_off' };
    case 'nothing_to_use': return { code: 'nothing_to_use' };
    case 'notice_not_confirmed': return { code: 'notice_not_confirmed' };
    case 'already_installed': return { code: 'already_installed', id: s('id') };
    case 'not_installed': return { code: 'not_installed', id: s('id') };
    case 'too_many_packs': return { code: 'too_many_packs', max: n('max') };
    default: throw new Error(`Invalid ThemePackRefusal for ${f}`);
  }
}

function parseRawCssNotice(v: unknown, f: string): ThemeRawCssNotice {
  const r = expectRecord(v, f);
  const css = optStr(r, 'css', f);
  return { bytes: num(r, 'bytes', f), notice_hash: str(r, 'notice_hash', f), ...(css !== null ? { css } : {}) };
}

function parseNotice(v: unknown, f: string): ThemePackNotice {
  const r = expectRecord(v, f);
  return {
    id: str(r, 'id', f), name: str(r, 'name', f), version: str(r, 'version', f), author: str(r, 'author', f),
    reviewed_by_prometheon: expectBoolean(r['reviewed_by_prometheon'], `${f}.reviewed_by_prometheon`),
    touches: touches(r, 'touches', f), modes: modes(r, 'modes', f), ignored: num(r, 'ignored', f),
    ...(r['raw_css'] != null ? { raw_css: parseRawCssNotice(r['raw_css'], `${f}.raw_css`) } : {}),
    notice_hash: str(r, 'notice_hash', f),
  };
}

function parseCompiledAsset(v: unknown, f: string): ThemeCompiledAsset {
  const r = expectRecord(v, f);
  return {
    id: str(r, 'id', f), hash: str(r, 'hash', f), media_type: str(r, 'media_type', f), path: str(r, 'path', f),
    ...(r['generated'] === true ? { generated: true } : {}),
  };
}

function parseRuntime(v: unknown, f: string): ThemePackRuntime {
  const r = expectRecord(v, f);
  const section = (k: string): { [key in string]: Value } | null => (r[k] == null ? null : parseJsonObject(r[k], `${f}.${k}`));
  const [slots, graph, terminal, icons, art, sounds] = [section('slots'), section('graph'), section('terminal'), section('icons'), section('art'), section('sounds')];
  return {
    ...(slots !== null ? { slots } : {}),
    ...(r['annotations'] != null ? { annotations: expectStringArray(r['annotations'], `${f}.annotations`) } : {}),
    ...(graph !== null ? { graph } : {}), ...(terminal !== null ? { terminal } : {}), ...(icons !== null ? { icons } : {}),
    ...(art !== null ? { art } : {}), ...(sounds !== null ? { sounds } : {}),
  };
}

function parseCompiled(v: unknown, f: string): CompiledThemePack {
  const r = expectRecord(v, f);
  const assets = optItems(r, 'assets', f, parseCompiledAsset);
  const preload = r['preload_fonts'] == null ? [] : expectStringArray(r['preload_fonts'], `${f}.preload_fonts`);
  const [rawCssPath, appIconPath] = [optStr(r, 'raw_css_path', f), optStr(r, 'app_icon_path', f)];
  return {
    id: str(r, 'id', f), version: str(r, 'version', f), modes: modes(r, 'modes', f), compiled_hash: str(r, 'compiled_hash', f),
    stylesheet: str(r, 'stylesheet', f), ...(assets.length > 0 ? { assets } : {}), ...(preload.length > 0 ? { preload_fonts: preload } : {}),
    runtime: parseRuntime(r['runtime'], `${f}.runtime`), ...(rawCssPath !== null ? { raw_css_path: rawCssPath } : {}),
    ...(appIconPath !== null ? { app_icon_path: appIconPath } : {}),
  };
}

function parsePreview(v: unknown, f: string): ThemePackPreview {
  const r = expectRecord(v, f);
  const [replacesVersion, replacesAuthor] = [optStr(r, 'replaces_version', f), optStr(r, 'replaces_author', f)];
  const newTouches = r['new_touches'] == null ? [] : touches(r, 'new_touches', f);
  return {
    manifest: parseManifest(r['manifest'], `${f}.manifest`), compatibility: parseCompatibility(r['compatibility'], `${f}.compatibility`),
    report: parseReport(r['report'], `${f}.report`), notice: parseNotice(r['notice'], `${f}.notice`),
    ...(replacesVersion !== null ? { replaces_version: replacesVersion } : {}),
    ...(replacesAuthor !== null ? { replaces_author: replacesAuthor } : {}),
    ...(newTouches.length > 0 ? { new_touches: newTouches } : {}),
    ...(r['unchanged'] === true ? { unchanged: true } : {}),
    ...(r['compiled'] != null ? { compiled: parseCompiled(r['compiled'], `${f}.compiled`) } : {}),
  };
}

function parseRecord(v: unknown, f: string): ThemePackInstallRecord {
  const r = expectRecord(v, f);
  const rawCssHash = optStr(r, 'confirmed_raw_css_notice_hash', f);
  return {
    installed_at_utc_ms: num(r, 'installed_at_utc_ms', f), confirmed_notice_hash: str(r, 'confirmed_notice_hash', f),
    content_hash: str(r, 'content_hash', f), origin: pick(ORIGINS, r['origin'], `${f}.origin`),
    ...(rawCssHash !== null ? { confirmed_raw_css_notice_hash: rawCssHash } : {}),
  };
}

function parseInstalled(v: unknown, f: string): InstalledThemePack {
  const r = expectRecord(v, f);
  const [compiledHash, previewPath, appIconPath] = [optStr(r, 'compiled_hash', f), optStr(r, 'preview_path', f), optStr(r, 'app_icon_path', f)];
  return {
    manifest: parseManifest(r['manifest'], `${f}.manifest`), compatibility: parseCompatibility(r['compatibility'], `${f}.compatibility`),
    report: parseReport(r['report'], `${f}.report`), record: parseRecord(r['record'], `${f}.record`),
    ...(compiledHash !== null ? { compiled_hash: compiledHash } : {}), ...(previewPath !== null ? { preview_path: previewPath } : {}),
    ...(appIconPath !== null ? { app_icon_path: appIconPath } : {}),
    ...(r['raw_css'] != null ? { raw_css: parseRawCssNotice(r['raw_css'], `${f}.raw_css`) } : {}),
    ...(r['unusable'] != null ? { unusable: parseRefusal(r['unusable'], `${f}.unusable`) } : {}),
  };
}

function parseBuiltin(v: unknown, f: string): BuiltinTheme {
  const r = expectRecord(v, f);
  return { id: str(r, 'id', f), name: str(r, 'name', f), modes: modes(r, 'modes', f) };
}

function parseList(v: unknown): ThemesListResponse {
  const f = 'ThemesListResponse';
  const r = expectRecord(v, f);
  const defaultPack = optStr(r, 'default_pack', f);
  return {
    core_version: str(r, 'core_version', f), contract_version: num(r, 'contract_version', f), builtin: parseBuiltin(r['builtin'], `${f}.builtin`),
    ...(defaultPack !== null ? { default_pack: defaultPack } : {}), installed: items(r, 'installed', f, parseInstalled),
  };
}

/** The envelope's field errors, kept where they are well formed. */
function parseFields(v: unknown): FieldValidationError[] {
  if (!Array.isArray(v)) return [];
  return v.flatMap((e): FieldValidationError[] => (isRecord(e) && typeof e['field'] === 'string' && typeof e['message'] === 'string'
    ? [{ field: e['field'], code: typeof e['code'] === 'string' ? e['code'] : 'invalid', message: e['message'] }] : []));
}

/** An error answer's refusal: null when it has none or one this client cannot read, so the detail still shows. */
function envelopeRefusal(v: unknown): ThemePackRefusal | null {
  if (v == null) return null;
  try { return parseRefusal(v, 'theme_refusal'); } catch { return null; }
}

export function createThemesApiClient(baseUrl: string): ThemesApiClient {
  const origin = normalizeBaseUrl(baseUrl);
  const base = `${origin}/api/themes`;
  const at = (id: ThemePackId): string => `${base}/${encodeURIComponent(id)}`;
  const send = async (url: string, method: string, body?: unknown): Promise<unknown> => {
    const init: RequestInit = body === undefined ? { method } : { method, headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) };
    const res = await fetch(url, init);
    const text = await res.text();
    let parsed: unknown = null;
    try { parsed = text.trim().length > 0 ? JSON.parse(text) : null; } catch { parsed = null; }
    if (res.ok) return parsed;
    const env = isRecord(parsed) ? parsed : {};
    const detail = typeof env['detail'] === 'string' ? env['detail'] : res.statusText || `HTTP ${String(res.status)}`;
    throw new ThemesApiError(res.status, detail, parseFields(env['fields']), envelopeRefusal(env['theme_refusal']));
  };
  return {
    list: async () => parseList(await send(base, 'GET')),
    preview: async (source) => parsePreview(await send(`${base}/preview`, 'POST', source), 'ThemePackPreview'),
    install: async (request) => parseInstalled(await send(base, 'POST', request), 'InstalledThemePack'),
    get: async (id) => parseInstalled(await send(at(id), 'GET'), 'InstalledThemePack'),
    compiled: async (id) => parseCompiled(await send(`${at(id)}/compiled`, 'GET'), 'CompiledThemePack'),
    setRawCss: async (id, request) => parseInstalled(await send(`${at(id)}/raw-css`, 'PUT', request), 'InstalledThemePack'),
    remove: async (id) => { await send(at(id), 'DELETE'); },
    address: (path) => {
      if (DATA_URL.test(path)) return path;
      return PACK_PATH.test(path) ? `${origin}${path}` : null;
    },
  };
}
