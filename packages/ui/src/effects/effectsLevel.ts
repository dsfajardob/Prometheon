import { useCallback, useEffect, useRef, useState } from 'react';
import type { DragEvent } from 'react';
import type { EffectsPreference } from '@prometheon/contracts';
import {
  detectSystemReducedEffects, resolveEffectsLevel, setEffectsLevel, useEffectsLevel, useThemeRuntime,
} from '../theming/runtime';
import type { ThemeEffectsLevel } from '../theming/runtime';

export const EFFECTS_PROBE_STORAGE_KEY: string = 'prometheon.effects.probe.v1';
export const EFFECTS_PROBE_FRAME_COUNT: number = 20;
export const EFFECTS_PROBE_MAX_MEDIAN_MS: number = 24;
export const FX_STYLE_ID: string = 'prometheon-fx-styles';

// `.prometheon-fx-backdrop-dim` is pure black per `assets.backdrop.drawn` in theme-contract.json
// and `theme_contrast.rs::composite_srgb(Srgb::BLACK, dim, over)`.
const FX_STATIC_CSS: string = [
  '.prometheon-fx-backdrop-dim { background-color: black; }',
  '.prometheon-fx-pixelated { image-rendering: pixelated; image-rendering: crisp-edges; }',
  '.prometheon-fx-drag-clone { position: fixed; top: -9999px; left: -9999px; margin: 0; pointer-events: none; z-index: -1; }',
  '@keyframes prometheon-fx-drift-a { 0% { transform: scale(1.08) translate3d(-2%, -1.5%, 0); } 100% { transform: scale(1.12) translate3d(2%, 1.5%, 0); } }',
  '@keyframes prometheon-fx-drift-b { 0% { transform: scale(1.1) translate3d(2%, -1%, 0); } 100% { transform: scale(1.06) translate3d(-2%, 2%, 0); } }',
  '@keyframes prometheon-fx-sprite-x { from { transform: translate3d(0, 0, 0); } to { transform: translate3d(-100%, 0, 0); } }',
  '@keyframes prometheon-fx-sprite-y { from { transform: translate3d(0, 0, 0); } to { transform: translate3d(0, -100%, 0); } }',
].join('\n');

/** Ensures the single host-owned effects `<style>` element is present in `<head>`. */
export function ensureFxStylesheet(): void {
  if (typeof document === 'undefined' || document.getElementById(FX_STYLE_ID) !== null) return;
  const style = document.createElement('style');
  style.id = FX_STYLE_ID;
  style.textContent = FX_STATIC_CSS;
  document.head.append(style);
}

function getStorage(): Storage | null {
  try {
    return typeof globalThis.localStorage === 'object' && globalThis.localStorage !== null
      ? globalThis.localStorage
      : null;
  } catch {
    return null;
  }
}

export function getStoredEffectsProbe(): ThemeEffectsLevel | null {
  try {
    const raw = getStorage()?.getItem(EFFECTS_PROBE_STORAGE_KEY) ?? null;
    return raw === 'full' || raw === 'reduced' ? raw : null;
  } catch {
    return null;
  }
}

export function setStoredEffectsProbe(level: ThemeEffectsLevel): void {
  try {
    getStorage()?.setItem(EFFECTS_PROBE_STORAGE_KEY, level);
  } catch {
    // Ignore storage write errors in restricted environments.
  }
}

export function clearStoredEffectsProbe(): void {
  try {
    getStorage()?.removeItem(EFFECTS_PROBE_STORAGE_KEY);
  } catch {
    // Ignore storage errors in restricted environments.
  }
}

/** Returns whether `?theme=safe` is present in the URL query string. */
export function isSafeThemeQuery(search?: string): boolean {
  try {
    const query = search ?? (typeof window !== 'undefined' ? window.location.search : '');
    return query.length > 0 && new URLSearchParams(query).get('theme') === 'safe';
  } catch {
    return false;
  }
}

/** Pure median of finite non-negative frame deltas in milliseconds (`0` when empty). */
export function computeMedianFrameMs(deltasMs: readonly number[]): number {
  const sorted = deltasMs.filter((ms) => Number.isFinite(ms) && ms >= 0).sort((a, b) => a - b);
  if (sorted.length === 0) return 0;
  const mid = Math.floor(sorted.length / 2);
  return sorted.length % 2 === 1 ? (sorted[mid] ?? 0) : ((sorted[mid - 1] ?? 0) + (sorted[mid] ?? 0)) / 2;
}

export interface EffectsProbeOptions {
  readonly frameCount?: number | undefined;
  readonly maxMedianMs?: number | undefined;
  readonly force?: boolean | undefined;
  readonly scheduleFrame?: ((callback: FrameRequestCallback) => number) | undefined;
}

let inflightProbe: Promise<ThemeEffectsLevel> | null = null;

/** Measures twenty animation frames once for `auto`, remembers the level, and deduplicates calls. */
export function runEffectsProbe(options?: EffectsProbeOptions): Promise<ThemeEffectsLevel> {
  const force = options?.force === true;
  if (!force) {
    const stored = getStoredEffectsProbe();
    if (stored !== null) return Promise.resolve(stored);
    if (inflightProbe !== null) return inflightProbe;
  }
  const schedule = options?.scheduleFrame ?? (
    typeof window !== 'undefined' && typeof window.requestAnimationFrame === 'function'
      ? (cb: FrameRequestCallback): number => window.requestAnimationFrame(cb)
      : null
  );
  if (schedule === null) return Promise.resolve('full');

  const targetFrames = Math.max(1, Math.floor(options?.frameCount ?? EFFECTS_PROBE_FRAME_COUNT));
  const maxMedianMs = options?.maxMedianMs ?? EFFECTS_PROBE_MAX_MEDIAN_MS;

  const probe = new Promise<ThemeEffectsLevel>((resolve) => {
    const deltas: number[] = [];
    let lastTs: number | null = null;
    const onFrame = (ts: number): void => {
      if (lastTs !== null) deltas.push(Math.max(0, ts - lastTs));
      lastTs = ts;
      if (deltas.length < targetFrames) {
        schedule(onFrame);
        return;
      }
      const level: ThemeEffectsLevel = computeMedianFrameMs(deltas) > maxMedianMs ? 'reduced' : 'full';
      setStoredEffectsProbe(level);
      resolve(level);
    };
    schedule(onFrame);
  }).finally(() => {
    if (inflightProbe === probe) inflightProbe = null;
  });

  if (!force) inflightProbe = probe;
  return probe;
}

export interface EnsureEffectsLevelOptions extends EffectsProbeOptions {
  readonly search?: string | undefined;
}

/** Resolves and applies `data-effects` on `<html>` from setting, safe query, OS prefs, and probe. */
export async function ensureEffectsLevel(
  preference: EffectsPreference,
  options?: EnsureEffectsLevelOptions,
): Promise<ThemeEffectsLevel> {
  if (isSafeThemeQuery(options?.search)) {
    setEffectsLevel('reduced');
    return 'reduced';
  }
  if (preference !== 'auto') {
    const level = resolveEffectsLevel(preference);
    setEffectsLevel(level);
    return level;
  }
  if (detectSystemReducedEffects()) {
    setEffectsLevel('reduced');
    return 'reduced';
  }
  const stored = options?.force === true ? null : getStoredEffectsProbe();
  const probed = stored ?? (await runEffectsProbe(options));
  const level = resolveEffectsLevel('auto', probed === 'reduced');
  setEffectsLevel(level);
  return level;
}

/** Keeps `data-effects` in sync with `preference`, running the `auto` probe at most once. */
export function useAutoEffectsProbe(
  preference: EffectsPreference,
  options?: EnsureEffectsLevelOptions,
): ThemeEffectsLevel {
  const level = useEffectsLevel();
  const search = options?.search;
  useEffect(() => {
    let active = true;
    void ensureEffectsLevel(preference, search === undefined ? undefined : { search }).then((resolved) => {
      if (active) setEffectsLevel(resolved);
    });
    return (): void => { active = false; };
  }, [preference, search]);
  return level;
}

export interface UseDragLookResult<T extends HTMLElement = HTMLElement> {
  readonly isDragging: boolean;
  readonly dragState: 'dragging' | undefined;
  readonly onDragStart: (event: DragEvent<T>) => void;
  readonly onDragEnd: () => void;
}

function prepareDragClone(source: HTMLElement): HTMLElement | null {
  const cloned = source.cloneNode(true);
  if (!(cloned instanceof HTMLElement)) return null;
  cloned.removeAttribute('id');
  cloned.removeAttribute('data-testid');
  for (const el of cloned.querySelectorAll('[id], [data-testid]')) {
    el.removeAttribute('id');
    el.removeAttribute('data-testid');
  }
  const states = (source.getAttribute('data-state') ?? '').split(/\s+/u).filter((t) => t.length > 0 && t !== 'dragging');
  states.push('dragging');
  cloned.setAttribute('aria-hidden', 'true');
  cloned.setAttribute('data-state', states.join(' '));
  cloned.classList.add('prometheon-fx-drag-clone');
  return cloned;
}

/** Gives a native drag source `dragging` state and a themed drag-image clone (skipped under `base`). */
export function useDragLook<T extends HTMLElement = HTMLElement>(): UseDragLookResult<T> {
  const runtime = useThemeRuntime();
  const [isDragging, setIsDragging] = useState(false);
  const cloneRef = useRef<HTMLElement | null>(null);
  const frameRef = useRef<number | null>(null);

  const removeClone = useCallback((): void => {
    if (frameRef.current !== null && typeof window !== 'undefined' && typeof window.cancelAnimationFrame === 'function') {
      window.cancelAnimationFrame(frameRef.current);
      frameRef.current = null;
    }
    cloneRef.current?.remove();
    cloneRef.current = null;
  }, []);

  useEffect(() => removeClone, [removeClone]);

  const onDragStart = useCallback((event: DragEvent<T>): void => {
    setIsDragging(true);
    removeClone();
    if (runtime.isBuiltin || typeof document === 'undefined' || typeof event.dataTransfer?.setDragImage !== 'function') return;
    const source = event.currentTarget;
    const cloned = prepareDragClone(source);
    if (cloned === null) return;
    ensureFxStylesheet();
    const rect = source.getBoundingClientRect();
    if (rect.width > 0) cloned.style.width = `${rect.width}px`;
    if (rect.height > 0) cloned.style.height = `${rect.height}px`;
    (source.closest('[data-theme-preview]') ?? document.body).append(cloned);
    cloneRef.current = cloned;
    const x = rect.width > 0 && Number.isFinite(event.clientX - rect.left) ? Math.min(Math.max(event.clientX - rect.left, 0), rect.width) : 0;
    const y = rect.height > 0 && Number.isFinite(event.clientY - rect.top) ? Math.min(Math.max(event.clientY - rect.top, 0), rect.height) : 0;
    event.dataTransfer.setDragImage(cloned, x, y);
    if (typeof window !== 'undefined' && typeof window.requestAnimationFrame === 'function') {
      frameRef.current = window.requestAnimationFrame(() => {
        frameRef.current = null;
        if (cloneRef.current === cloned) {
          cloned.remove();
          cloneRef.current = null;
        }
      });
    }
  }, [removeClone, runtime.isBuiltin]);

  const onDragEnd = useCallback((): void => {
    setIsDragging(false);
    removeClone();
  }, [removeClone]);

  return { isDragging, dragState: isDragging ? 'dragging' : undefined, onDragStart, onDragEnd };
}
