import { useEffect, useRef, useState } from 'react';
import type { CSSProperties, ReactElement, SyntheticEvent } from 'react';
import type { Value } from '@prometheon/contracts';
import { cn } from '../classNames';
import { useTheme } from '../theme';
import type { ResolvedTheme } from '../theme';
import { useEffectsLevel, useThemeRuntime } from '../theming/runtime';
import { isJsonRecord, parseArtRendering, resolvePerModeString } from './Backdrop';
import type { ArtRendering } from './Backdrop';
import { ensureFxStylesheet } from './effectsLevel';

export type SpriteAxis = 'x' | 'y';

export interface SpriteConfig {
  readonly image: Value;
  readonly frames: number;
  readonly axis: SpriteAxis;
  readonly fps: number;
  readonly rendering: ArtRendering;
}

export interface SpriteProps {
  readonly sprite: SpriteConfig;
  readonly mode?: ResolvedTheme | undefined;
  readonly alt?: string | undefined;
  readonly width?: number | undefined;
  readonly height?: number | undefined;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
}

/** Parses and bounds-checks a sprite definition (`assets.sprite`). */
export function parseSpriteConfig(raw: Value | undefined): SpriteConfig | null {
  if (!isJsonRecord(raw)) return null;
  const image = raw['image'];
  const frames = raw['frames'];
  const fps = raw['fps'];
  if (image === undefined || (typeof image !== 'string' && !isJsonRecord(image))) return null;
  if (typeof frames !== 'number' || !Number.isInteger(frames) || frames < 2 || frames > 32) return null;
  if (typeof fps !== 'number' || !Number.isInteger(fps) || fps < 1 || fps > 24) return null;
  return {
    image, frames, fps,
    axis: raw['axis'] === 'y' ? 'y' : 'x',
    rendering: parseArtRendering(raw['rendering']),
  };
}

/** Whole-number display scale for pixelated art inside `(boxWidth, boxHeight)`, or `null`. */
export function computePixelatedScale(
  frameWidth: number, frameHeight: number, boxWidth: number, boxHeight: number,
): number | null {
  if (
    !Number.isFinite(frameWidth) || !Number.isFinite(frameHeight) ||
    !Number.isFinite(boxWidth) || !Number.isFinite(boxHeight) ||
    frameWidth <= 0 || frameHeight <= 0 || boxWidth <= 0 || boxHeight <= 0
  ) return null;
  return Math.max(1, Math.floor(Math.min(boxWidth / frameWidth, boxHeight / frameHeight)));
}

interface NaturalSize { readonly url: string; readonly width: number; readonly height: number }
interface Size2D { readonly width: number; readonly height: number }

/** Steps a PNG/WebP sprite sheet via `steps()`, pauses off screen/hidden, freezes frame 1 when reduced. */
export function Sprite(props: SpriteProps): ReactElement | null {
  const { sprite, mode, alt = '', width, height, className, testId } = props;
  const runtime = useThemeRuntime();
  const effectsLevel = useEffectsLevel();
  const { resolvedTheme } = useTheme();
  const imageId = resolvePerModeString(sprite.image, mode ?? resolvedTheme);
  const url = imageId === null ? null : runtime.assetUrl(imageId);
  const hasUrl = url !== null;

  const containerRef = useRef<HTMLDivElement | null>(null);
  const [inView, setInView] = useState(true);
  const [pageVisible, setPageVisible] = useState(() => (typeof document === 'undefined' ? true : !document.hidden));
  const [naturalSize, setNaturalSize] = useState<NaturalSize | null>(null);
  const [measuredBox, setMeasuredBox] = useState<Size2D | null>(null);

  useEffect(() => { if (hasUrl) ensureFxStylesheet(); }, [hasUrl]);

  useEffect(() => {
    if (typeof document === 'undefined') return undefined;
    const onVisibility = (): void => setPageVisible(!document.hidden);
    document.addEventListener('visibilitychange', onVisibility);
    return (): void => document.removeEventListener('visibilitychange', onVisibility);
  }, []);

  useEffect(() => {
    if (!hasUrl || typeof IntersectionObserver !== 'function' || containerRef.current === null) return undefined;
    const observer = new IntersectionObserver((entries) => {
      if (entries[0] !== undefined) setInView(entries[0].isIntersecting);
    });
    observer.observe(containerRef.current);
    return (): void => observer.disconnect();
  }, [hasUrl]);

  useEffect(() => {
    if (!hasUrl || sprite.rendering !== 'pixelated' || (width !== undefined && height !== undefined)) return undefined;
    if (typeof ResizeObserver !== 'function' || containerRef.current === null) return undefined;
    const observer = new ResizeObserver((entries) => {
      if (entries[0] !== undefined) setMeasuredBox({ width: entries[0].contentRect.width, height: entries[0].contentRect.height });
    });
    observer.observe(containerRef.current);
    return (): void => observer.disconnect();
  }, [hasUrl, sprite.rendering, width, height]);

  const onLoad = (event: SyntheticEvent<HTMLImageElement>): void => {
    if (url === null) return;
    const { naturalWidth, naturalHeight } = event.currentTarget;
    if (naturalWidth > 0 && naturalHeight > 0) setNaturalSize({ url, width: naturalWidth, height: naturalHeight });
  };

  if (url === null) return null;

  const activeNatural = naturalSize !== null && naturalSize.url === url ? naturalSize : null;
  const frameW = activeNatural === null ? null : sprite.axis === 'x' ? activeNatural.width / sprite.frames : activeNatural.width;
  const frameH = activeNatural === null ? null : sprite.axis === 'y' ? activeNatural.height / sprite.frames : activeNatural.height;
  const boxW = width ?? measuredBox?.width ?? null;
  const boxH = height ?? measuredBox?.height ?? null;
  const pixelScale = sprite.rendering === 'pixelated' && frameW !== null && frameH !== null && boxW !== null && boxH !== null
    ? computePixelatedScale(frameW, frameH, boxW, boxH)
    : null;
  const playing = effectsLevel === 'full' && inView && pageVisible;
  const isDecorative = alt.length === 0;

  const viewportStyle: CSSProperties = pixelScale !== null && frameW !== null && frameH !== null
    ? { width: `${frameW * pixelScale}px`, height: `${frameH * pixelScale}px` }
    : { ...(width !== undefined ? { width: `${width}px` } : {}), ...(height !== undefined ? { height: `${height}px` } : {}) };

  const stripStyle: CSSProperties = {
    width: sprite.axis === 'x' ? `${sprite.frames * 100}%` : '100%',
    height: sprite.axis === 'y' ? `${sprite.frames * 100}%` : '100%',
    transform: 'translate3d(0, 0, 0)',
    ...(effectsLevel === 'full' ? {
      animationName: sprite.axis === 'y' ? 'prometheon-fx-sprite-y' : 'prometheon-fx-sprite-x',
      animationDuration: `${sprite.frames / sprite.fps}s`,
      animationTimingFunction: `steps(${sprite.frames}, end)`,
      animationIterationCount: 'infinite',
      animationPlayState: playing ? 'running' : 'paused',
      willChange: 'transform',
    } : {}),
  };

  return (
    <div
      ref={containerRef}
      data-testid={testId}
      data-fx-sprite=""
      data-playing={playing ? 'true' : 'false'}
      data-effects-active={effectsLevel}
      data-rendering={sprite.rendering}
      data-axis={sprite.axis}
      data-frames={String(sprite.frames)}
      data-pixel-scale={pixelScale !== null ? String(pixelScale) : undefined}
      role={isDecorative ? undefined : 'img'}
      aria-label={isDecorative ? undefined : alt}
      aria-hidden={isDecorative ? true : undefined}
      className={cn('relative overflow-hidden', className)}
      style={viewportStyle}
    >
      <div data-sprite-strip="" className="pointer-events-none" style={stripStyle}>
        <img
          src={url}
          alt=""
          aria-hidden="true"
          onLoad={onLoad}
          className={cn('block h-full w-full max-w-none select-none', sprite.rendering === 'pixelated' ? 'prometheon-fx-pixelated' : undefined)}
        />
      </div>
    </div>
  );
}
