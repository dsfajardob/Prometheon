import { create } from 'zustand';
import type { StoreApi, UseBoundStore } from 'zustand';
import { BUILTIN_THEME_ID } from '@prometheon/contracts';
import type {
  AppSettings, CompiledThemePack, EffectivePreferences, ThemeCompiledAsset, ThemePackId,
  ThemePackMode, ThemePackRefusal, ThemePackRuntime, ThemeSizeUnit, Value,
} from '@prometheon/contracts';
import { KEYBOARD_SHORTCUTS, getLocalStorage } from '@prometheon/domain';
import type { ThemePackFailure } from '@prometheon/domain';
import {
  announce, clearActiveThemePack, getLocale, isSafeThemeQuery, setEffectsLevel, translate,
} from '@prometheon/ui';
import type { MessageKey, MessageParams, ThemeAssetResolver } from '@prometheon/ui';
import { isValidThemeFaviconPath, syncThemeFavicon } from './themeFavicon';

/** Structural extension of `CompiledThemePack` carrying optional `app_icon_path`. */
export type CompiledThemePackWithIcon = CompiledThemePack & {
  readonly app_icon_path?: string | null;
};

/** First-paint copy of the active compiled theme pack (`index.html` reads it before React mounts). Never holds raw CSS. */
export const THEME_PACK_STORAGE_KEY: string = 'prometheon.themepack.v1';

const PACK_ID_RE = /^[a-z][a-z0-9_-]{1,39}$/u;
const PACK_ASSET_PATH_RE = /^\/api\/themes\/[a-z][a-z0-9_-]{1,39}\/assets\/[A-Za-z0-9_-]+\.[A-Za-z0-9]+$/u;

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

/** Strips `raw_css_path` so the first-paint copy never stores or loads raw CSS (§4.6, §6.7). */
export function sanitizeThemePackCopy(pack: CompiledThemePackWithIcon): CompiledThemePackWithIcon {
  const { raw_css_path: _omitted, ...copy } = pack;
  return copy;
}

function parseModes(raw: unknown): ThemePackMode[] | null {
  if (!Array.isArray(raw)) return null;
  const out: ThemePackMode[] = [];
  for (const item of raw) {
    if (item === 'light' || item === 'dark') out.push(item);
  }
  return out;
}

function parseAssets(raw: unknown): ThemeCompiledAsset[] {
  if (!Array.isArray(raw)) return [];
  const out: ThemeCompiledAsset[] = [];
  for (const item of raw) {
    if (!isRecord(item)) continue;
    const { id, hash, media_type: mediaType, path, generated } = item;
    if (typeof id === 'string' && typeof hash === 'string' && typeof mediaType === 'string' && typeof path === 'string') {
      out.push({ id, hash, media_type: mediaType, path, ...(generated === true ? { generated: true } : {}) });
    }
  }
  return out;
}

function parsePreloadFonts(raw: unknown): string[] {
  if (!Array.isArray(raw)) return [];
  return raw.filter((item): item is string => typeof item === 'string' && item.length > 0);
}

function parseJsonValue(raw: unknown): Value {
  if (raw === null || typeof raw === 'boolean' || typeof raw === 'number' || typeof raw === 'string') return raw;
  if (Array.isArray(raw)) return raw.map(parseJsonValue);
  if (isRecord(raw)) return Object.fromEntries(Object.entries(raw).map(([k, v]) => [k, parseJsonValue(v)]));
  return null;
}

function parseJsonSection(raw: unknown): { [key in string]: Value } | null {
  if (!isRecord(raw)) return null;
  return Object.fromEntries(Object.entries(raw).map(([k, v]) => [k, parseJsonValue(v)]));
}

function parseRuntime(raw: Record<string, unknown>): ThemePackRuntime {
  const slots = parseJsonSection(raw['slots']);
  const graph = parseJsonSection(raw['graph']);
  const terminal = parseJsonSection(raw['terminal']);
  const icons = parseJsonSection(raw['icons']);
  const art = parseJsonSection(raw['art']);
  const sounds = parseJsonSection(raw['sounds']);
  const annotations = Array.isArray(raw['annotations'])
    ? raw['annotations'].filter((item): item is string => typeof item === 'string')
    : null;
  return {
    ...(slots !== null ? { slots } : {}),
    ...(annotations !== null ? { annotations } : {}),
    ...(graph !== null ? { graph } : {}),
    ...(terminal !== null ? { terminal } : {}),
    ...(icons !== null ? { icons } : {}),
    ...(art !== null ? { art } : {}),
    ...(sounds !== null ? { sounds } : {}),
  };
}

/** Reads and validates the first-paint theme pack copy from `localStorage`, returning `null` if absent or invalid. */
export function readThemePackCopy(): CompiledThemePackWithIcon | null {
  let raw: unknown;
  try {
    const text = getLocalStorage()?.getItem(THEME_PACK_STORAGE_KEY);
    if (text == null || text.length === 0) return null;
    raw = JSON.parse(text);
  } catch {
    return null;
  }
  if (!isRecord(raw)) return null;
  const id = raw['id'];
  const version = raw['version'];
  const compiledHash = raw['compiled_hash'];
  const stylesheet = raw['stylesheet'];
  const modes = parseModes(raw['modes']);
  const runtime = raw['runtime'];
  if (
    typeof id !== 'string' || !PACK_ID_RE.test(id) || id === BUILTIN_THEME_ID ||
    typeof version !== 'string' || typeof compiledHash !== 'string' ||
    typeof stylesheet !== 'string' || modes === null || !isRecord(runtime)
  ) {
    return null;
  }
  const assets = parseAssets(raw['assets']);
  const preloadFonts = parsePreloadFonts(raw['preload_fonts']);
  const rawIconPath = raw['app_icon_path'];
  const appIconPath =
    typeof rawIconPath === 'string' && isValidThemeFaviconPath(rawIconPath) ? rawIconPath : undefined;
  return {
    id,
    version,
    modes,
    compiled_hash: compiledHash,
    stylesheet,
    ...(assets.length > 0 ? { assets } : {}),
    ...(preloadFonts.length > 0 ? { preload_fonts: preloadFonts } : {}),
    ...(appIconPath !== undefined ? { app_icon_path: appIconPath } : {}),
    runtime: parseRuntime(runtime),
  };
}

/** Persists or clears the first-paint theme pack copy, stripping any raw CSS path. */
export function writeThemePackCopy(pack: CompiledThemePackWithIcon | null): void {
  try {
    const storage = getLocalStorage();
    if (storage === null) return;
    if (pack === null || pack.id === BUILTIN_THEME_ID) {
      storage.removeItem(THEME_PACK_STORAGE_KEY);
      return;
    }
    storage.setItem(THEME_PACK_STORAGE_KEY, JSON.stringify(sanitizeThemePackCopy(pack)));
  } catch {
    // A full or blocked storage only costs the first-paint copy.
  }
}

/**
 * Resolves which theme pack id should be synced from the daemon:
 * - User chose `base` (`BUILTIN_THEME_ID`) -> `null` (never calls `GET /api/themes/base`, PACK-04 #10).
 * - User chose another pack id -> that id (missing/unusable records `activeFailure` while showing `base`).
 * - User never set `theme_pack` and `effective` is not loaded yet -> `undefined` (keep boot copy, zero flash).
 * - User never set `theme_pack` and `effective` is loaded -> configured default pack id if non-`base`, else `null`.
 */
export function targetThemePackId(
  file: AppSettings,
  effective: EffectivePreferences | null,
): ThemePackId | null | undefined {
  const chosen = file.appearance?.theme_pack;
  if (chosen != null && chosen.length > 0) {
    return chosen === BUILTIN_THEME_ID ? null : chosen;
  }
  if (effective === null) return undefined;
  const resolved = effective.settings.appearance?.theme_pack;
  if (resolved == null || resolved.length === 0 || resolved === BUILTIN_THEME_ID) {
    return null;
  }
  return resolved;
}

/** Keeps `<link rel="preload" as="font" data-theme-preload>` and `<link rel="icon" data-theme-favicon>` in sync with the active pack. */
export function syncFontPreloadLinks(
  pack: CompiledThemePackWithIcon | null,
  resolveAsset?: ThemeAssetResolver | null,
): void {
  syncThemeFavicon(pack?.app_icon_path, pack?.id, resolveAsset);
  if (typeof document === 'undefined') return;
  for (const existing of document.head.querySelectorAll('link[data-theme-preload]')) {
    existing.remove();
  }
  if (pack === null || pack.preload_fonts === undefined || pack.preload_fonts.length === 0) return;
  const assetsById = new Map((pack.assets ?? []).map((asset) => [asset.id, asset]));
  for (const fontId of pack.preload_fonts) {
    const asset = assetsById.get(fontId);
    if (asset === undefined || !PACK_ASSET_PATH_RE.test(asset.path)) continue;
    const href = resolveAsset != null ? resolveAsset(asset.path) : asset.path;
    if (href === null) continue;
    const link = document.createElement('link');
    link.rel = 'preload';
    link.as = 'font';
    if (asset.media_type.length > 0) link.type = asset.media_type;
    link.crossOrigin = 'anonymous';
    link.dataset['themePreload'] = pack.id;
    link.href = href;
    document.head.append(link);
  }
}

/** Removes `?theme=safe` from the current URL without reloading when the user leaves safe theme. */
export function clearSafeThemeQueryParam(): void {
  if (typeof window === 'undefined' || typeof window.history?.replaceState !== 'function') return;
  try {
    const url = new URL(window.location.href);
    if (url.searchParams.get('theme') !== 'safe') return;
    url.searchParams.delete('theme');
    const next = `${url.pathname}${url.search}${url.hash}`;
    window.history.replaceState(window.history.state, '', next);
  } catch {
    // Non-standard locations (e.g. opaque origins) leave the URL alone.
  }
}

export interface SafeThemeState {
  readonly active: boolean;
  readonly enter: () => void;
  readonly exit: () => void;
  readonly syncFromLocation: (search?: string) => void;
}

export const useSafeThemeStore: UseBoundStore<StoreApi<SafeThemeState>> = create<SafeThemeState>((set) => ({
  active: isSafeThemeQuery(),
  enter: (): void => { set({ active: true }); },
  exit: (): void => { set({ active: false }); },
  syncFromLocation: (search?: string): void => { set({ active: isSafeThemeQuery(search) }); },
}));

/** Switches to the built-in theme immediately without changing any saved setting (§4.5). */
export function enterSafeTheme(): void {
  clearActiveThemePack();
  setEffectsLevel('reduced');
  syncFontPreloadLinks(null);
  syncThemeFavicon(null, null);
  useSafeThemeStore.getState().enter();
  announce(translate(getLocale(), 'themes.safe.announce'));
}

/** Leaves safe theme mode and clears `?theme=safe` from the URL if present. */
export function exitSafeTheme(): void {
  clearSafeThemeQueryParam();
  useSafeThemeStore.getState().exit();
}

type TranslateFn = (key: MessageKey, params?: MessageParams) => string;

/** Formats a byte count using the theme catalog's unit keys. */
export function formatByteSize(bytes: number, t: TranslateFn): string {
  if (bytes >= 1024 * 1024) return t('themes.unit.mb', { n: Number((bytes / (1024 * 1024)).toFixed(1)) });
  if (bytes >= 1024) return t('themes.unit.kb', { n: Math.round(bytes / 1024) });
  return t(bytes === 1 ? 'themes.unit.bytes.one' : 'themes.unit.bytes.other', { n: bytes });
}

/** Formats the safe-theme keyboard shortcut for locked notices and warnings (§4.5, §4.6). */
export function formatSafeThemeKeys(): string {
  const shortcut = KEYBOARD_SHORTCUTS.find((item) => item.id === 'safe-theme');
  const keys = shortcut?.keys ?? ['Mod', 'Alt', '⇧', '0'];
  const isMac = typeof navigator !== 'undefined' && /Mac|iPhone|iPad/i.test(navigator.platform);
  return keys.map((key) => (key === 'Mod' ? (isMac ? '⌘' : 'Ctrl') : key)).join('+');
}

function formatLimitSize(value: number, unit: ThemeSizeUnit, t: TranslateFn): string {
  switch (unit) {
    case 'bytes':
      if (value >= 1024 * 1024) return t('themes.unit.mb', { n: Number((value / (1024 * 1024)).toFixed(1)) });
      if (value >= 1024) return t('themes.unit.kb', { n: Math.round(value / 1024) });
      return t(value === 1 ? 'themes.unit.bytes.one' : 'themes.unit.bytes.other', { n: value });
    case 'entries':
      return t(value === 1 ? 'themes.unit.entries.one' : 'themes.unit.entries.other', { n: value });
    case 'pixels':
      return t('themes.unit.pixels', { n: value });
    case 'seconds':
      return t(value === 1 ? 'themes.unit.seconds.one' : 'themes.unit.seconds.other', { n: value });
    default:
      return unit satisfies never;
  }
}

/** Formats any typed theme pack refusal in the active UI language (`themes.refusal.*`). */
export function formatThemeRefusal(refusal: ThemePackRefusal, t: TranslateFn): string {
  switch (refusal.code) {
    case 'unreadable':
      return t('themes.refusal.unreadable', { detail: refusal.detail });
    case 'unsafe_id':
      return t('themes.refusal.unsafe_id', { id: refusal.id });
    case 'builtin_theme':
      return t('themes.refusal.builtin_theme', { id: refusal.id });
    case 'unsupported_schema_version':
      return t('themes.refusal.unsupported_schema_version', { schema_version: refusal.schema_version });
    case 'invalid_manifest':
      return t('themes.refusal.invalid_manifest', { field: refusal.field, reason: refusal.reason });
    case 'needs_newer_core':
      return t('themes.refusal.needs_newer_core', { core: refusal.core, min: refusal.min });
    case 'too_large':
      return t('themes.refusal.too_large', {
        path: refusal.path,
        size: formatLimitSize(refusal.size, refusal.unit, t),
        max: formatLimitSize(refusal.max, refusal.unit, t),
      });
    case 'invalid_value':
      return t('themes.refusal.invalid_value', { path: refusal.path, reason: refusal.reason });
    case 'out_of_bounds':
      return t(refusal.items === true ? 'themes.refusal.out_of_bounds.items' : 'themes.refusal.out_of_bounds', {
        path: refusal.path, min: refusal.min, max: refusal.max,
      });
    case 'bad_asset':
      return t(`themes.refusal.bad_asset.${refusal.cause}`, { asset: refusal.asset });
    case 'low_contrast': {
      const mode = t(`themes.mode.${refusal.pair.mode}`);
      const ratio = refusal.pair.ratio.toFixed(2);
      const floor = refusal.pair.floor.toFixed(1);
      return refusal.pair.part != null
        ? t('themes.refusal.low_contrast.part', {
            color: refusal.pair.color, surface: refusal.pair.surface, part: refusal.pair.part, mode, ratio, floor,
          })
        : t('themes.refusal.low_contrast', {
            color: refusal.pair.color, surface: refusal.pair.surface, mode, ratio, floor,
          });
    }
    case 'touches_mismatch': {
      const list = (items: readonly (keyof { [K in typeof refusal.stated[number]]: true })[]): string =>
        items.map((item) => t(`themes.touch.${item}`)).join(', ');
      return t('themes.refusal.touches_mismatch', { stated: list(refusal.stated), found: list(refusal.found) });
    }
    case 'secret_found':
      return t('themes.refusal.secret_found', { location: refusal.location, pattern_id: refusal.pattern_id });
    case 'raw_css_invalid':
      return t(`themes.refusal.raw_css_invalid.${refusal.cause}`, { line: refusal.line });
    case 'raw_css_off':
      return t('themes.refusal.raw_css_off');
    case 'nothing_to_use':
      return t('themes.refusal.nothing_to_use');
    case 'notice_not_confirmed':
      return t('themes.refusal.notice_not_confirmed');
    case 'already_installed':
      return t('themes.refusal.already_installed', { id: refusal.id });
    case 'not_installed':
      return t('themes.refusal.not_installed', { id: refusal.id });
    case 'too_many_packs':
      return t('themes.refusal.too_many_packs', { max: refusal.max });
    default:
      return refusal satisfies never;
  }
}

/**
 * Formats an `activeFailure` strictly from its typed `refusal` or catalog keys — never exposes
 * the raw English `detail` string (PACK-04 #10 ruling).
 */
export function formatThemeActiveFailure(name: string, failure: ThemePackFailure, t: TranslateFn): string {
  if (failure.refusal?.code === 'not_installed') {
    return t('themes.appearance.missing', { id: failure.refusal.id });
  }
  const reason = failure.refusal !== null
    ? formatThemeRefusal(failure.refusal, t)
    : t('themes.refusal.nothing_to_use');
  return t('themes.appearance.unusable', { name, reason });
}
