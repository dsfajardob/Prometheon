import { useEffect } from 'react';
import type { CSSProperties, ReactElement } from 'react';
import type { ThemeArtSlot, Value } from '@prometheon/contracts';
import { cn } from '../classNames';
import { useTheme } from '../theme';
import type { ResolvedTheme } from '../theme';
import { part } from '../theming/part';
import { useEffectsLevel, useThemeRuntime } from '../theming/runtime';
import { ensureFxStylesheet } from './effectsLevel';

/** Maximum backdrop opacity allowed under `reduced` effects (`assets.backdrop.reduced_max`). */
export const BACKDROP_REDUCED_MAX_OPACITY: number = 0.5;

export type ArtFit = 'cover' | 'contain' | 'tile' | 'stretch';
export type ArtRendering = 'auto' | 'pixelated';
export type ArtPosition =
  | 'center' | 'top' | 'bottom' | 'left' | 'right'
  | 'top-left' | 'top-right' | 'bottom-left' | 'bottom-right';
export type BackdropDrift = 'none' | 'slow';

export interface PictureArtConfig {
  readonly imageId: string;
  readonly rendering: ArtRendering;
  readonly fit: ArtFit;
  readonly position: ArtPosition;
}

export interface BackdropConfig extends PictureArtConfig {
  readonly opacity: number;
  readonly dim: number;
  readonly drift: BackdropDrift;
  readonly driftImageId: string | null;
  readonly driftSeconds: number;
}

export interface BackdropProps {
  readonly slot: ThemeArtSlot;
  readonly mode?: ResolvedTheme | undefined;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
}

const UNSAFE_CSS_URL_CHAR = /["'()\\\r\n]/u;
const POSITION_MAP: Readonly<Record<ArtPosition, string>> = {
  center: 'center', top: 'top', bottom: 'bottom', left: 'left', right: 'right',
  'top-left': 'left top', 'top-right': 'right top', 'bottom-left': 'left bottom', 'bottom-right': 'right bottom',
};
const FIT_VALUES: readonly ArtFit[] = ['cover', 'contain', 'tile', 'stretch'];
const POSITION_KEYS: readonly ArtPosition[] = [
  'center', 'top', 'bottom', 'left', 'right', 'top-left', 'top-right', 'bottom-left', 'bottom-right',
];
const FIT_SIZE_MAP: Readonly<Record<Exclude<ArtFit, 'tile'>, string>> = {
  cover: 'cover', contain: 'contain', stretch: '100% 100%',
};

export function isJsonRecord(value: unknown): value is Readonly<Record<string, Value>> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

/** Rejects characters that could escape a CSS `url("...")` value. */
export function isSafeCssUrl(url: string): boolean {
  return url.length > 0 && !UNSAFE_CSS_URL_CHAR.test(url);
}

export function resolvePerModeString(value: Value | undefined, mode: ResolvedTheme): string | null {
  if (typeof value === 'string') return value.length > 0 ? value : null;
  if (!isJsonRecord(value)) return null;
  const candidate = value[mode];
  return typeof candidate === 'string' && candidate.length > 0 ? candidate : null;
}

export function resolvePerModeNumber(
  value: Value | undefined, mode: ResolvedTheme, fallback: number, min: number, max: number,
): number {
  const raw = isJsonRecord(value) ? value[mode] : value;
  return typeof raw === 'number' && Number.isFinite(raw) ? Math.min(Math.max(raw, min), max) : fallback;
}

export function parseArtFit(value: Value | undefined): ArtFit {
  if (typeof value !== 'string') return 'cover';
  return FIT_VALUES.find((fit) => fit === value) ?? 'cover';
}

export function parseArtRendering(value: Value | undefined): ArtRendering {
  return value === 'pixelated' ? 'pixelated' : 'auto';
}

export function parseArtPosition(value: Value | undefined): ArtPosition {
  if (typeof value !== 'string') return 'center';
  return POSITION_KEYS.find((pos) => pos === value) ?? 'center';
}

export function cssBackgroundPosition(position: ArtPosition): string {
  return POSITION_MAP[position];
}

export function cssBackgroundSize(fit: ArtFit): string | undefined {
  return fit === 'tile' ? undefined : FIT_SIZE_MAP[fit];
}

export function parsePictureArtConfig(raw: Value | undefined, mode: ResolvedTheme): PictureArtConfig | null {
  if (!isJsonRecord(raw)) return null;
  const imageId = resolvePerModeString(raw['image'], mode);
  if (imageId === null) return null;
  return {
    imageId,
    rendering: parseArtRendering(raw['rendering']),
    fit: parseArtFit(raw['fit']),
    position: parseArtPosition(raw['position']),
  };
}

export function parseBackdropConfig(raw: Value | undefined, mode: ResolvedTheme): BackdropConfig | null {
  const picture = parsePictureArtConfig(raw, mode);
  if (picture === null || !isJsonRecord(raw)) return null;
  return {
    ...picture,
    opacity: resolvePerModeNumber(raw['opacity'], mode, 0.5, 0, 1),
    dim: resolvePerModeNumber(raw['dim'], mode, 0, 0, 0.6),
    drift: raw['drift'] === 'slow' ? 'slow' : 'none',
    driftImageId: resolvePerModeString(raw['drift_image'], mode),
    driftSeconds: resolvePerModeNumber(raw['drift_seconds'], mode, 80, 40, 120),
  };
}

function layerStyle(url: string, config: BackdropConfig, animationName?: string, extraOpacity?: number): CSSProperties {
  const bgSize = cssBackgroundSize(config.fit);
  return {
    backgroundImage: `url("${url}")`,
    backgroundRepeat: config.fit === 'tile' ? 'repeat' : 'no-repeat',
    backgroundPosition: cssBackgroundPosition(config.position),
    ...(bgSize !== undefined ? { backgroundSize: bgSize } : {}),
    ...(extraOpacity !== undefined ? { opacity: extraOpacity } : {}),
    ...(animationName !== undefined ? {
      animationName, animationDuration: `${config.driftSeconds}s`,
      animationTimingFunction: 'ease-in-out', animationIterationCount: 'infinite',
      animationDirection: 'alternate', willChange: 'transform',
    } : {}),
  };
}

/** Draws a backdrop slot's picture for the mode with fit, opacity and dim veil; drifts two layers at `full`. */
export function Backdrop(props: BackdropProps): ReactElement | null {
  const { slot, mode, className, testId } = props;
  const runtime = useThemeRuntime();
  const effectsLevel = useEffectsLevel();
  const { resolvedTheme } = useTheme();
  const config = parseBackdropConfig(runtime.art[slot], mode ?? resolvedTheme);
  const rawPrimaryUrl = config === null ? null : runtime.assetUrl(config.imageId);
  const primaryUrl = rawPrimaryUrl !== null && isSafeCssUrl(rawPrimaryUrl) ? rawPrimaryUrl : null;
  const rawDriftUrl = config !== null && config.driftImageId !== null ? runtime.assetUrl(config.driftImageId) : null;
  const driftUrl = rawDriftUrl !== null && isSafeCssUrl(rawDriftUrl) ? rawDriftUrl : primaryUrl;
  const hasBackdrop = config !== null && primaryUrl !== null;

  useEffect(() => {
    if (hasBackdrop) ensureFxStylesheet();
  }, [hasBackdrop]);

  if (config === null || primaryUrl === null) return null;

  const effectiveOpacity = effectsLevel === 'reduced' ? Math.min(config.opacity, BACKDROP_REDUCED_MAX_OPACITY) : config.opacity;
  const isDrifting = effectsLevel === 'full' && config.drift === 'slow';
  const pixelated = config.rendering === 'pixelated' ? 'prometheon-fx-pixelated' : undefined;

  return (
    <div
      {...part('app-backdrop')}
      aria-hidden="true"
      data-testid={testId}
      data-fx-backdrop={slot}
      data-effects-active={isDrifting ? 'drift' : 'still'}
      className={cn('pointer-events-none absolute inset-0 overflow-hidden', className)}
    >
      <div data-backdrop-picture="" className="pointer-events-none absolute inset-0" style={{ opacity: effectiveOpacity }}>
        <div
          data-backdrop-layer="primary"
          className={cn('pointer-events-none absolute inset-0', pixelated)}
          style={layerStyle(primaryUrl, config, isDrifting ? 'prometheon-fx-drift-a' : undefined)}
        />
        {isDrifting && driftUrl !== null && (
          <div
            data-backdrop-layer="drift"
            className={cn('pointer-events-none absolute inset-0', pixelated)}
            style={layerStyle(driftUrl, config, 'prometheon-fx-drift-b', 0.5)}
          />
        )}
      </div>
      {config.dim > 0 && (
        <div
          data-backdrop-dim=""
          className="prometheon-fx-backdrop-dim pointer-events-none absolute inset-0"
          style={{ opacity: config.dim }}
        />
      )}
    </div>
  );
}
