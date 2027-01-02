import {
  createContext, createElement, useContext, useEffect, useLayoutEffect, useMemo, useSyncExternalStore,
} from 'react';
import type { ReactElement, ReactNode } from 'react';
import {
  THEME_ANNOTATION_ANCHORS, THEME_EDGE_ALL, THEME_EDGE_STATE_ORDER, THEME_SLOT_CHOICES,
  THEME_SLOT_DEFAULTS, THEME_SLOT_RANGES,
} from '@prometheon/contracts';
import type {
  CompiledThemePack, EffectsPreference, ThemeAnnotationAnchor, ThemeChoiceSlotName,
  ThemeNumberSlotName, ThemePackId, ThemePackMode, ThemeSlotName, ThemeSlotValues, Value,
} from '@prometheon/contracts';
import { cn } from '../classNames';
import { setThemeForcedMode, syncThemeColorMeta, useTheme } from '../themeModeStore';
import type { ResolvedTheme } from '../themeModeStore';
import { BUILTIN_THEME_RUNTIME } from './builtinRuntime.generated';
import { ResetProtectedLevel, slotFollowsTheme, useProtectedLevel } from './protectedContext';

/** The `<style>` id in `<head>` holding the active theme pack's compiled stylesheet. */
export const ACTIVE_THEME_STYLE_ID: string = 'prometheon-theme-pack-style';

/** The `<style>` id in `<head>` importing the active pack's raw CSS into `layer(pm-raw)` (§4.6). */
export const ACTIVE_THEME_RAW_STYLE_ID: string = 'prometheon-theme-raw-style';

/** Whether full visual effects (blur, glow, drift, sprites, animations) run on screen. */
export type ThemeEffectsLevel = 'full' | 'reduced';

/** Turns a compiled asset path into a browser URL or `null`; supplied by the host (HC6). */
export type ThemeAssetResolver = (path: string) => string | null;

/** A packaged or compiler-generated asset resolved to a browser URL. */
export interface ResolvedThemeAsset {
  readonly id: string;
  readonly hash: string;
  readonly mediaType: string;
  readonly url: string;
  readonly generated: boolean;
}

/** The wording choices the active theme picks among the host's catalog keys (D-111). */
export interface ThemeVoice {
  readonly hero: ThemeSlotValues['voice.hero'];
  readonly output: ThemeSlotValues['voice.output'];
}

/** Resolved runtime values of the active or previewed pack, laid over `BUILTIN_THEME_RUNTIME`. */
export interface ThemeRuntime {
  readonly packId: ThemePackId | null;
  readonly version: string | null;
  readonly compiledHash: string | null;
  readonly modes: readonly ThemePackMode[];
  readonly isBuiltin: boolean;
  readonly slots: ThemeSlotValues;
  readonly annotations: readonly ThemeAnnotationAnchor[];
  readonly graph: Readonly<Record<string, Value>>;
  readonly terminal: Readonly<Record<string, Value>>;
  readonly icons: Readonly<Record<string, Value>>;
  readonly art: Readonly<Record<string, Value>>;
  readonly sounds: Readonly<Record<string, Value>>;
  readonly assets: Readonly<Record<string, ResolvedThemeAsset>>;
  readonly assetUrl: (id: string) => string | null;
}

export interface ThemeRuntimeSnapshot {
  readonly pack: CompiledThemePack | null;
  readonly runtime: ThemeRuntime;
  readonly effectsLevel: ThemeEffectsLevel;
  readonly rawCssUrl: string | null;
  readonly rawCssSuspended: boolean;
}

export interface SetActiveThemePackOptions {
  readonly resolveAsset?: ThemeAssetResolver | undefined;
}

export interface ThemePreviewProviderProps {
  /** Compiled pack to preview, or `null` for the built-in `base` theme. */
  readonly pack: CompiledThemePack | null;
  /** Preview color mode; defaults to the active resolved mode (a one-mode pack uses its own). */
  readonly mode?: ResolvedTheme | undefined;
  readonly resolveAsset?: ThemeAssetResolver | undefined;
  readonly effectsLevel?: ThemeEffectsLevel | undefined;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
  readonly children: ReactNode;
}

const SAFE_DATA_URL = /^data:(?:image|font|audio)\/[A-Za-z0-9.+-]+(?:;[A-Za-z0-9=.+-]+)*,/u;
const UNSAFE_CSS_URL_CHAR = /["'()\\\r\n]/u;
const BUILTIN_MODES: readonly ThemePackMode[] = ['light', 'dark'];
const EDGE_STATE_KEYS: ReadonlySet<string> = new Set(THEME_EDGE_STATE_ORDER);
const VALID_ANCHORS: ReadonlyMap<string, ThemeAnnotationAnchor> = new Map(
  THEME_ANNOTATION_ANCHORS.map((anchor) => [anchor, anchor]),
);
const EMPTY_RECORD: Readonly<Record<string, Value>> = Object.freeze({});
const EMPTY_ASSETS: Readonly<Record<string, ResolvedThemeAsset>> = Object.freeze({});

/** Allows preview `data:` URLs and refuses relative paths so `@prometheon/ui` never builds a daemon origin (HC6). */
const defaultAssetResolver: ThemeAssetResolver = (path) => (SAFE_DATA_URL.test(path) ? path : null);

function isJsonRecord(value: unknown): value is Readonly<Record<string, Value>> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function forcedModeOf(modes: readonly ThemePackMode[] | undefined): ResolvedTheme | null {
  return modes !== undefined && modes.length === 1 ? (modes[0] ?? null) : null;
}

type RawSlotMap = Readonly<Partial<Record<ThemeSlotName, Value>>>;

function pickChoice<S extends ThemeChoiceSlotName>(
  raw: RawSlotMap, slot: S, guarded: boolean,
): ThemeSlotValues[S] {
  if (guarded && !slotFollowsTheme('guarded', slot)) return THEME_SLOT_DEFAULTS[slot];
  const candidate = raw[slot];
  const choices: readonly ThemeSlotValues[S][] = THEME_SLOT_CHOICES[slot];
  for (const choice of choices) {
    if (choice === candidate) return choice;
  }
  return THEME_SLOT_DEFAULTS[slot];
}

function pickNumber(
  raw: RawSlotMap, slot: ThemeNumberSlotName, guarded: boolean,
): number {
  if (guarded && !slotFollowsTheme('guarded', slot)) return THEME_SLOT_DEFAULTS[slot];
  const v = raw[slot];
  const r = THEME_SLOT_RANGES[slot];
  return typeof v === 'number' && Number.isFinite(v) && v >= r.min && v <= r.max && (!r.integer || Number.isInteger(v))
    ? v
    : THEME_SLOT_DEFAULTS[slot];
}

function resolveSlots(raw: RawSlotMap | undefined, guarded = false): ThemeSlotValues {
  if (raw === undefined) return THEME_SLOT_DEFAULTS;
  const c = <S extends ThemeChoiceSlotName>(s: S): ThemeSlotValues[S] => pickChoice(raw, s, guarded);
  const n = (s: ThemeNumberSlotName): number => pickNumber(raw, s, guarded);
  return {
    'nav.model': c('nav.model'), 'nav.side': c('nav.side'), 'dock.labels': c('dock.labels'),
    'node.card': c('node.card'), 'node.ports': c('node.ports'), 'graph.loop.route': c('graph.loop.route'),
    'palette.model': c('palette.model'), 'palette.side': c('palette.side'),
    'hud.position': c('hud.position'), 'hud.align': c('hud.align'), 'toast.corner': c('toast.corner'),
    'inspector.side': c('inspector.side'), 'dialog.placement': c('dialog.placement'), 'page.width': c('page.width'),
    'home.layout': c('home.layout'), 'hero.art': c('hero.art'), 'home.sessions': c('home.sessions'),
    'tiles.columns': c('tiles.columns'), 'meter.quota': c('meter.quota'),
    'meter.low-zone': n('meter.low-zone'), 'meter.critical-zone': n('meter.critical-zone'),
    'meter.good-zone': n('meter.good-zone'), 'meter.turns': c('meter.turns'),
    'status.glyph': c('status.glyph'), 'status.label': c('status.label'), 'group.header': c('group.header'),
    'command.model': c('command.model'), 'kbd.hints': c('kbd.hints'), 'list.hotkeys': c('list.hotkeys'),
    'question.layout': c('question.layout'), 'question.art': c('question.art'), 'avatar.model': c('avatar.model'),
    'brand.model': c('brand.model'), 'stop.model': c('stop.model'),
    'voice.hero': c('voice.hero'), 'voice.output': c('voice.output'),
    annotations: c('annotations'), 'annotations.max-per-view': n('annotations.max-per-view'),
    'glass.max': n('glass.max'),
  };
}

function resolveAnnotations(raw: readonly string[] | null | undefined): readonly ThemeAnnotationAnchor[] {
  if (raw === undefined || raw === null) return THEME_ANNOTATION_ANCHORS;
  const seen = new Set<ThemeAnnotationAnchor>();
  const out: ThemeAnnotationAnchor[] = [];
  for (const name of raw) {
    const anchor = VALID_ANCHORS.get(name);
    if (anchor !== undefined && !seen.has(anchor)) {
      seen.add(anchor);
      out.push(anchor);
    }
  }
  return out;
}

/** Merges edge paint in contract `edge_all.rule` order (`base.all` < `base[k]` < `pack.all` < `pack[k]`), per state too. */
function mergeEdgeLayers(layers: readonly (Readonly<Record<string, Value>> | undefined)[]): Record<string, Value> {
  const merged: Record<string, Value> = {};
  for (const layer of layers) {
    if (layer === undefined) continue;
    for (const [key, value] of Object.entries(layer)) {
      if (EDGE_STATE_KEYS.has(key) && isJsonRecord(value)) {
        const prev = merged[key];
        merged[key] = isJsonRecord(prev) ? { ...prev, ...value } : { ...value };
      } else {
        merged[key] = value;
      }
    }
  }
  return merged;
}

function recordAt(obj: Readonly<Record<string, Value>> | undefined, key: string): Readonly<Record<string, Value>> | undefined {
  const value = obj?.[key];
  return isJsonRecord(value) ? value : undefined;
}

function mergeGraph(
  baseGraph: Readonly<Record<string, Value>> | undefined,
  packGraph: Readonly<Record<string, Value>> | undefined,
): Readonly<Record<string, Value>> {
  const baseEdges = recordAt(baseGraph, 'edges');
  const packEdges = recordAt(packGraph, 'edges');
  const baseAll = recordAt(baseEdges, THEME_EDGE_ALL);
  const packAll = recordAt(packEdges, THEME_EDGE_ALL);
  const mergedEdges: Record<string, Value> = {};
  for (const key of new Set<string>([...Object.keys(baseEdges ?? {}), ...Object.keys(packEdges ?? {})])) {
    mergedEdges[key] = key === THEME_EDGE_ALL
      ? mergeEdgeLayers([baseAll, packAll])
      : mergeEdgeLayers([baseAll, recordAt(baseEdges, key), packAll, recordAt(packEdges, key)]);
  }
  return {
    ...(baseGraph ?? {}),
    ...(packGraph ?? {}),
    background: { ...(recordAt(baseGraph, 'background') ?? {}), ...(recordAt(packGraph, 'background') ?? {}) },
    ports: { ...(recordAt(baseGraph, 'ports') ?? {}), ...(recordAt(packGraph, 'ports') ?? {}) },
    charts: { ...(recordAt(baseGraph, 'charts') ?? {}), ...(recordAt(packGraph, 'charts') ?? {}) },
    edges: mergedEdges,
  };
}

function mergeTerminal(
  baseTerminal: Readonly<Record<string, Value>> | undefined,
  packTerminal: Readonly<Record<string, Value>> | undefined,
): Readonly<Record<string, Value>> {
  const baseColors = recordAt(baseTerminal, 'colors');
  const packColors = recordAt(packTerminal, 'colors');
  const mergedColors: Record<string, Value> = {};
  for (const mode of BUILTIN_MODES) {
    const baseMode = recordAt(baseColors, mode);
    const packMode = recordAt(packColors, mode);
    if (baseMode !== undefined || packMode !== undefined) {
      mergedColors[mode] = { ...(baseMode ?? {}), ...(packMode ?? {}) };
    }
  }
  return { ...(baseTerminal ?? {}), ...(packTerminal ?? {}), colors: mergedColors };
}

function resolveAssets(pack: CompiledThemePack, resolveAsset: ThemeAssetResolver): Readonly<Record<string, ResolvedThemeAsset>> {
  const list = pack.assets;
  if (list === undefined || list.length === 0) return EMPTY_ASSETS;
  const map: Record<string, ResolvedThemeAsset> = {};
  for (const asset of list) {
    const url = resolveAsset(asset.path);
    if (url !== null) {
      map[asset.id] = { id: asset.id, hash: asset.hash, mediaType: asset.media_type, url, generated: asset.generated === true };
    }
  }
  return map;
}

/** Rewrites relative `url("<asset.path>")` entries in CSS when the host resolver maps them onto another origin. */
function resolveStylesheetUrls(pack: CompiledThemePack, resolveAsset: ThemeAssetResolver): string {
  const list = pack.assets;
  if (list === undefined || list.length === 0 || pack.stylesheet.length === 0) return pack.stylesheet;
  let css = pack.stylesheet;
  for (const asset of list) {
    if (!asset.path.startsWith('/')) continue;
    const url = resolveAsset(asset.path);
    if (url === null || url === asset.path || UNSAFE_CSS_URL_CHAR.test(url)) continue;
    const needle = `url("${asset.path}")`;
    if (css.includes(needle)) css = css.split(needle).join(`url("${url}")`);
  }
  return css;
}

const BUILTIN_RESOLVED_RUNTIME: ThemeRuntime = {
  packId: null, version: null, compiledHash: null, modes: BUILTIN_MODES, isBuiltin: true,
  slots: THEME_SLOT_DEFAULTS, annotations: THEME_ANNOTATION_ANCHORS,
  graph: mergeGraph(BUILTIN_THEME_RUNTIME.graph, undefined),
  terminal: mergeTerminal(BUILTIN_THEME_RUNTIME.terminal, undefined),
  icons: EMPTY_RECORD, art: EMPTY_RECORD, sounds: EMPTY_RECORD,
  assets: EMPTY_ASSETS, assetUrl: (): null => null,
};

/** Builds a complete `ThemeRuntime` for `pack` (or the built-in `base` theme when `pack` is `null`). */
export function resolveThemeRuntime(
  pack: CompiledThemePack | null,
  resolveAsset: ThemeAssetResolver = defaultAssetResolver,
): ThemeRuntime {
  if (pack === null) return BUILTIN_RESOLVED_RUNTIME;
  const assets = resolveAssets(pack, resolveAsset);
  return {
    packId: pack.id, version: pack.version, compiledHash: pack.compiled_hash,
    modes: pack.modes.length > 0 ? pack.modes : BUILTIN_MODES, isBuiltin: false,
    slots: resolveSlots(pack.runtime.slots),
    annotations: resolveAnnotations(pack.runtime.annotations),
    graph: mergeGraph(BUILTIN_THEME_RUNTIME.graph, pack.runtime.graph),
    terminal: mergeTerminal(BUILTIN_THEME_RUNTIME.terminal, pack.runtime.terminal),
    icons: pack.runtime.icons ?? EMPTY_RECORD,
    art: pack.runtime.art ?? EMPTY_RECORD,
    sounds: pack.runtime.sounds ?? EMPTY_RECORD,
    assets, assetUrl: (id: string): string | null => assets[id]?.url ?? null,
  };
}

/** Whether the OS currently requests reduced motion or reduced transparency. */
export function detectSystemReducedEffects(): boolean {
  try {
    if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') return false;
    return (
      window.matchMedia('(prefers-reduced-motion: reduce)').matches ||
      window.matchMedia('(prefers-reduced-transparency: reduce)').matches
    );
  } catch {
    return false;
  }
}

/** Resolves `appearance.effects` (`auto`, `full`, `reduced`) into the active level. */
export function resolveEffectsLevel(preference: EffectsPreference, probeReduced = false): ThemeEffectsLevel {
  switch (preference) {
    case 'reduced': return 'reduced';
    case 'full': return 'full';
    case 'auto': return probeReduced || detectSystemReducedEffects() ? 'reduced' : 'full';
    default: return preference satisfies never;
  }
}

function readDocumentEffectsLevel(): ThemeEffectsLevel {
  if (typeof document !== 'undefined') {
    const raw = document.documentElement.dataset['effects'];
    if (raw === 'full' || raw === 'reduced') return raw;
  }
  return detectSystemReducedEffects() ? 'reduced' : 'full';
}

type RuntimeListener = () => void;
const runtimeListeners = new Set<RuntimeListener>();
let activePack: CompiledThemePack | null = null;
let activeAssetResolver: ThemeAssetResolver = defaultAssetResolver;
let activeEffectsLevel: ThemeEffectsLevel = readDocumentEffectsLevel();
let activeRawCssUrl: string | null = null;
let rawCssSuspendCount = 0;
let currentSnapshot: ThemeRuntimeSnapshot = {
  pack: null,
  runtime: BUILTIN_RESOLVED_RUNTIME,
  effectsLevel: activeEffectsLevel,
  rawCssUrl: null,
  rawCssSuspended: false,
};

const emitRuntimeChange = (): void => { for (const listener of runtimeListeners) listener(); };
const getActiveAssetResolver = (): ThemeAssetResolver => activeAssetResolver;

function isSafeThemeSearch(): boolean {
  try {
    if (typeof window === 'undefined') return false;
    const search = window.location.search;
    return search.length > 0 && new URLSearchParams(search).get('theme') === 'safe';
  } catch {
    return false;
  }
}

/** Resolves a pack's raw CSS path via the host resolver; never loads in safe theme or from `data:` URLs (§4.6). */
function resolveRawCssUrl(pack: CompiledThemePack | null, resolveAsset: ThemeAssetResolver): string | null {
  if (pack === null || isSafeThemeSearch()) return null;
  const path = pack.raw_css_path;
  if (typeof path !== 'string' || path.length === 0 || !path.startsWith('/')) return null;
  const url = resolveAsset(path);
  if (url === null || url.length === 0 || UNSAFE_CSS_URL_CHAR.test(url)) return null;
  if (!url.startsWith('/') && !/^https?:\/\//u.test(url)) return null;
  return url;
}

function setRawStyleDisabled(style: HTMLStyleElement, disabled: boolean): void {
  if (disabled) {
    style.media = 'not all';
    style.disabled = true;
    if (style.sheet !== null) style.sheet.disabled = true;
    style.dataset['rawCssSuspended'] = 'true';
  } else {
    style.removeAttribute('media');
    style.disabled = false;
    if (style.sheet !== null) style.sheet.disabled = false;
    delete style.dataset['rawCssSuspended'];
  }
}

function syncRawCssStyleElement(
  pack: CompiledThemePack | null,
  rawCssUrl: string | null,
  suspended: boolean,
): void {
  if (typeof document === 'undefined') return;
  const existing = document.getElementById(ACTIVE_THEME_RAW_STYLE_ID);
  if (pack === null || rawCssUrl === null) {
    existing?.remove();
    return;
  }
  const nextCss = `@import url("${rawCssUrl}") layer(pm-raw);`;
  if (existing instanceof HTMLStyleElement) {
    existing.dataset['themePack'] = pack.id;
    if (existing.textContent !== nextCss) {
      if (suspended) setRawStyleDisabled(existing, true);
      existing.textContent = nextCss;
    }
    const compiled = document.getElementById(ACTIVE_THEME_STYLE_ID);
    if (
      compiled !== null &&
      compiled.parentNode === document.head &&
      (existing.compareDocumentPosition(compiled) & Node.DOCUMENT_POSITION_FOLLOWING) !== 0
    ) {
      if (suspended) setRawStyleDisabled(existing, true);
      document.head.append(existing);
    }
    setRawStyleDisabled(existing, suspended);
    return;
  }
  existing?.remove();
  const style = document.createElement('style');
  style.id = ACTIVE_THEME_RAW_STYLE_ID;
  style.dataset['themePack'] = pack.id;
  style.textContent = nextCss;
  if (suspended) setRawStyleDisabled(style, true);
  document.head.append(style);
  // Synchronize `style.sheet.disabled` once CSSOM attaches the sheet on append.
  setRawStyleDisabled(style, suspended);
}

function updateSnapshot(runtime: ThemeRuntime): void {
  currentSnapshot = {
    pack: activePack,
    runtime,
    effectsLevel: activeEffectsLevel,
    rawCssUrl: activeRawCssUrl,
    rawCssSuspended: rawCssSuspendCount > 0,
  };
}

function applyActivePackToDocument(pack: CompiledThemePack | null, resolveAsset: ThemeAssetResolver): void {
  if (typeof document === 'undefined') return;
  const root = document.documentElement;
  const existing = document.getElementById(ACTIVE_THEME_STYLE_ID);
  if (pack === null) {
    delete root.dataset['themePack'];
    existing?.remove();
    syncThemeColorMeta();
    return;
  }
  root.dataset['themePack'] = pack.id;
  const css = resolveStylesheetUrls(pack, resolveAsset);
  if (existing instanceof HTMLStyleElement) {
    existing.dataset['themePack'] = pack.id;
    existing.textContent = css;
    syncThemeColorMeta();
    return;
  }
  existing?.remove();
  const style = document.createElement('style');
  style.id = ACTIVE_THEME_STYLE_ID;
  style.dataset['themePack'] = pack.id;
  style.textContent = css;
  document.head.append(style);
  syncThemeColorMeta();
}

/** Applies or clears the active compiled theme pack on the page and notifies subscribers. */
export function setActiveThemePack(pack: CompiledThemePack | null, options?: SetActiveThemePackOptions): void {
  if (options?.resolveAsset !== undefined) activeAssetResolver = options.resolveAsset;
  activePack = pack;
  applyActivePackToDocument(pack, activeAssetResolver);
  activeRawCssUrl = resolveRawCssUrl(pack, activeAssetResolver);
  syncRawCssStyleElement(pack, activeRawCssUrl, rawCssSuspendCount > 0);
  setThemeForcedMode(pack === null ? null : forcedModeOf(pack.modes));
  updateSnapshot(resolveThemeRuntime(pack, activeAssetResolver));
  emitRuntimeChange();
}

/** Clears the active theme pack and restores the built-in `base` theme. */
export function clearActiveThemePack(): void { setActiveThemePack(null); }

/** Installs (or resets) the host asset URL resolver and re-resolves the active pack if present. */
export function setThemeAssetResolver(resolver: ThemeAssetResolver | null): void {
  const next = resolver ?? defaultAssetResolver;
  if (next === activeAssetResolver) return;
  activeAssetResolver = next;
  if (activePack !== null) {
    applyActivePackToDocument(activePack, activeAssetResolver);
    activeRawCssUrl = resolveRawCssUrl(activePack, activeAssetResolver);
    syncRawCssStyleElement(activePack, activeRawCssUrl, rawCssSuspendCount > 0);
    updateSnapshot(resolveThemeRuntime(activePack, activeAssetResolver));
  }
  emitRuntimeChange();
}

/** Sets `data-effects` on `<html>` and notifies `useEffectsLevel()` subscribers. */
export function setEffectsLevel(level: ThemeEffectsLevel): void {
  if (typeof document !== 'undefined') document.documentElement.dataset['effects'] = level;
  if (activeEffectsLevel === level) return;
  activeEffectsLevel = level;
  updateSnapshot(currentSnapshot.runtime);
  emitRuntimeChange();
}

/** Reads `data-effects` from `<html>` (falling back to OS preference) into the store. */
export function syncEffectsLevelFromDocument(): ThemeEffectsLevel {
  const next = readDocumentEffectsLevel();
  if (activeEffectsLevel !== next) {
    activeEffectsLevel = next;
    updateSnapshot(currentSnapshot.runtime);
    emitRuntimeChange();
  }
  return next;
}

/** Whether the active theme pack currently uses raw CSS (even while suspended by a trust surface). */
export function isRawCssActive(): boolean { return activeRawCssUrl !== null; }

/** Whether one or more locked surfaces or alert dialogs are currently suspending raw CSS. */
export function isRawCssSuspended(): boolean { return rawCssSuspendCount > 0; }

/** Whether the raw CSS stylesheet is currently active and enabled in the page. */
export function isRawCssEnabled(): boolean { return activeRawCssUrl !== null && rawCssSuspendCount === 0; }

/**
 * Suspends the raw CSS stylesheet until the returned idempotent release function is called (§4.6).
 * Nested and overlapping callers are reference-counted; the stylesheet re-enables only when the
 * last caller releases.
 */
export function acquireRawCssSuspension(): () => void {
  let released = false;
  rawCssSuspendCount += 1;
  if (rawCssSuspendCount === 1) {
    syncRawCssStyleElement(activePack, activeRawCssUrl, true);
    updateSnapshot(currentSnapshot.runtime);
    emitRuntimeChange();
  }
  return (): void => {
    if (released) return;
    released = true;
    rawCssSuspendCount = Math.max(0, rawCssSuspendCount - 1);
    if (rawCssSuspendCount === 0) {
      syncRawCssStyleElement(activePack, activeRawCssUrl, false);
      updateSnapshot(currentSnapshot.runtime);
      emitRuntimeChange();
    }
  };
}

/**
 * Suspends raw CSS for `<Protected level="locked">` and `AlertDialogContent` (§4.6).
 * Returns `false` on the initial render when raw CSS is currently enabled so the caller withholds
 * its DOM until `useLayoutEffect` disables the raw stylesheet synchronously before paint. A second
 * passive-effect token keeps the stylesheet disabled through DOM removal on unmount.
 */
export function useSuspendRawCss(suspend: boolean): boolean {
  const snapshot = useSyncExternalStore(subscribeThemeRuntime, getThemeRuntimeSnapshot, getThemeRuntimeSnapshot);
  const rawCssEnabled = snapshot.rawCssUrl !== null && !snapshot.rawCssSuspended;

  useLayoutEffect(() => {
    if (!suspend) return undefined;
    const release = acquireRawCssSuspension();
    return (): void => {
      release();
    };
  }, [suspend]);

  useEffect(() => {
    if (!suspend) return undefined;
    const release = acquireRawCssSuspension();
    return (): void => {
      release();
    };
  }, [suspend]);

  return !suspend || !rawCssEnabled;
}

/** React hook reporting whether the active pack currently uses raw CSS (including while suspended). */
export function useRawCssActive(): boolean {
  const snapshot = useSyncExternalStore(subscribeThemeRuntime, getThemeRuntimeSnapshot, getThemeRuntimeSnapshot);
  return snapshot.rawCssUrl !== null;
}

/** React hook reporting whether raw CSS is currently suspended by a locked surface or alert dialog. */
export function useRawCssSuspended(): boolean {
  const snapshot = useSyncExternalStore(subscribeThemeRuntime, getThemeRuntimeSnapshot, getThemeRuntimeSnapshot);
  return snapshot.rawCssSuspended;
}

export function getActiveThemePack(): CompiledThemePack | null { return activePack; }
export function getThemeRuntime(): ThemeRuntime { return currentSnapshot.runtime; }
export function getEffectsLevel(): ThemeEffectsLevel { return activeEffectsLevel; }
export function getThemeRuntimeSnapshot(): ThemeRuntimeSnapshot { return currentSnapshot; }

export function subscribeThemeRuntime(listener: RuntimeListener): () => void {
  runtimeListeners.add(listener);
  return (): void => { runtimeListeners.delete(listener); };
}

interface ThemePreviewContextValue {
  readonly runtime: ThemeRuntime;
  readonly effectsLevel: ThemeEffectsLevel | undefined;
}

const ThemePreviewContext = createContext<ThemePreviewContextValue | null>(null);
const previewStyles = new Map<string, { readonly element: HTMLStyleElement; count: number }>();

function retainPreviewStyle(packId: string, key: string, css: string): () => void {
  if (typeof document === 'undefined' || css.length === 0) return (): void => undefined;
  const existing = previewStyles.get(key);
  if (existing !== undefined) {
    existing.count += 1;
  } else {
    const element = document.createElement('style');
    element.dataset['themePreviewStyle'] = packId;
    element.textContent = css;
    document.head.append(element);
    previewStyles.set(key, { element, count: 1 });
  }
  return (): void => {
    const entry = previewStyles.get(key);
    if (entry === undefined) return;
    entry.count -= 1;
    if (entry.count <= 0) {
      entry.element.remove();
      previewStyles.delete(key);
    }
  };
}

/** Scopes another compiled theme (or `null` for `base`) to a subtree without disturbing the active pack. */
export function ThemePreviewProvider(props: ThemePreviewProviderProps): ReactElement {
  const { pack, mode, resolveAsset, effectsLevel, className, testId, children } = props;
  const { resolvedTheme } = useTheme();
  const storeResolver = useSyncExternalStore(subscribeThemeRuntime, getActiveAssetResolver, getActiveAssetResolver);
  const resolver = resolveAsset ?? storeResolver;

  const previewRuntime = useMemo((): ThemeRuntime => resolveThemeRuntime(pack, resolver), [pack, resolver]);
  const previewCss = useMemo((): string => (pack === null ? '' : resolveStylesheetUrls(pack, resolver)), [pack, resolver]);

  useLayoutEffect(() => {
    if (pack === null || previewCss.length === 0) return undefined;
    return retainPreviewStyle(pack.id, `${pack.id}:${pack.compiled_hash}:${previewCss}`, previewCss);
  }, [pack, previewCss]);

  const contextValue = useMemo(
    (): ThemePreviewContextValue => ({ runtime: previewRuntime, effectsLevel }),
    [previewRuntime, effectsLevel],
  );
  const effectiveMode: ResolvedTheme = (pack === null ? null : forcedModeOf(pack.modes)) ?? mode ?? resolvedTheme;
  const containerProps: Record<string, unknown> = {
    'data-theme': effectiveMode,
    className: cn(effectiveMode === 'dark' ? 'dark' : undefined, className),
    ...(pack !== null ? { 'data-theme-preview': pack.id } : {}),
    ...(effectsLevel !== undefined ? { 'data-effects': effectsLevel } : {}),
    ...(testId !== undefined ? { 'data-testid': testId } : {}),
  };

  return createElement(
    ResetProtectedLevel,
    null,
    createElement(ThemePreviewContext.Provider, { value: contextValue }, createElement('div', containerProps, children)),
  );
}

/** Reads the active (or previewed) runtime; locked surfaces always receive the built-in runtime. */
export function useThemeRuntime(): ThemeRuntime {
  const snapshot = useSyncExternalStore(subscribeThemeRuntime, getThemeRuntimeSnapshot, getThemeRuntimeSnapshot);
  const preview = useContext(ThemePreviewContext);
  const protectedLevel = useProtectedLevel();
  const raw = preview !== null ? preview.runtime : snapshot.runtime;

  return useMemo((): ThemeRuntime => {
    if (protectedLevel === 'locked') return BUILTIN_RESOLVED_RUNTIME;
    if (protectedLevel === 'guarded' && !raw.isBuiltin) {
      return { ...raw, slots: resolveSlots(raw.slots, true) };
    }
    return raw;
  }, [protectedLevel, raw]);
}

/** Reads a typed contract slot (`C6`), falling back to its default when unset or disallowed by `<Protected>`. */
export function useThemeSlot<S extends ThemeSlotName>(slot: S): ThemeSlotValues[S] {
  const runtime = useThemeRuntime();
  const protectedLevel = useProtectedLevel();
  return slotFollowsTheme(protectedLevel, slot) ? runtime.slots[slot] : THEME_SLOT_DEFAULTS[slot];
}

/** Reads the active theme's wording voices (`voice.hero` and `voice.output`, D-111). */
export function useThemeVoice(): ThemeVoice {
  const hero = useThemeSlot('voice.hero');
  const output = useThemeSlot('voice.output');
  return useMemo((): ThemeVoice => ({ hero, output }), [hero, output]);
}

/** Reads the active effects level (`full` or `reduced`), honouring any `ThemePreviewProvider` override. */
export function useEffectsLevel(): ThemeEffectsLevel {
  const snapshot = useSyncExternalStore(subscribeThemeRuntime, getThemeRuntimeSnapshot, getThemeRuntimeSnapshot);
  const preview = useContext(ThemePreviewContext);
  return preview?.effectsLevel ?? snapshot.effectsLevel;
}

/** Looks up the resolved URL of a packaged or compiler-generated theme asset by id, or `null`. */
export function useThemeAssetUrl(id: string | null | undefined): string | null {
  const runtime = useThemeRuntime();
  return id === null || id === undefined || id.length === 0 ? null : runtime.assetUrl(id);
}
