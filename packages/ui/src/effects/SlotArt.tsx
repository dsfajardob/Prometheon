import { useEffect, useState } from 'react';
import type { CSSProperties, ReactElement, ReactNode, SyntheticEvent } from 'react';
import type { ThemeArtSlot } from '@prometheon/contracts';
import { cn } from '../classNames';
import { useTheme } from '../theme';
import type { ResolvedTheme } from '../theme';
import { useThemeRuntime } from '../theming/runtime';
import { cssBackgroundPosition, isJsonRecord, isSafeCssUrl, parsePictureArtConfig } from './Backdrop';
import type { ArtFit, PictureArtConfig } from './Backdrop';
import { ensureFxStylesheet } from './effectsLevel';
import { Sprite, computePixelatedScale, parseSpriteConfig } from './Sprite';

export interface SlotArtProps {
  readonly slot: ThemeArtSlot;
  readonly mode?: ResolvedTheme | undefined;
  readonly alt?: string | undefined;
  readonly width?: number | undefined;
  readonly height?: number | undefined;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
  readonly fallback?: ReactNode | undefined;
}

const OBJECT_FIT_MAP: Readonly<Record<Exclude<ArtFit, 'tile'>, CSSProperties['objectFit']>> = {
  cover: 'cover', contain: 'contain', stretch: 'fill',
};

function sizeStyle(w: number | undefined, h: number | undefined): CSSProperties {
  return { ...(w !== undefined ? { width: `${w}px` } : {}), ...(h !== undefined ? { height: `${h}px` } : {}) };
}

function PictureSlot(props: {
  readonly slot: ThemeArtSlot; readonly config: PictureArtConfig; readonly url: string; readonly alt: string;
  readonly width: number | undefined; readonly height: number | undefined;
  readonly className: string | undefined; readonly testId: string | undefined;
}): ReactElement {
  const { slot, config, url, alt, width, height, className, testId } = props;
  const [naturalSize, setNaturalSize] = useState<{ readonly url: string; readonly width: number; readonly height: number } | null>(null);
  useEffect(() => { if (config.rendering === 'pixelated') ensureFxStylesheet(); }, [config.rendering]);

  const isDecorative = alt.length === 0;
  const pixelated = config.rendering === 'pixelated' ? 'prometheon-fx-pixelated' : undefined;

  if (config.fit === 'tile') {
    return (
      <div
        data-testid={testId} data-fx-art={slot} data-fx-art-kind="picture" data-rendering={config.rendering}
        role={isDecorative ? undefined : 'img'} aria-label={isDecorative ? undefined : alt} aria-hidden={isDecorative ? true : undefined}
        className={cn(pixelated, className)}
        style={{
          ...(isSafeCssUrl(url) ? { backgroundImage: `url("${url}")` } : {}),
          backgroundRepeat: 'repeat', backgroundPosition: cssBackgroundPosition(config.position), ...sizeStyle(width, height),
        }}
      />
    );
  }

  const active = naturalSize !== null && naturalSize.url === url ? naturalSize : null;
  const pixelScale = config.rendering === 'pixelated' && active !== null && width !== undefined && height !== undefined
    ? computePixelatedScale(active.width, active.height, width, height)
    : null;
  const onLoad = (event: SyntheticEvent<HTMLImageElement>): void => {
    const { naturalWidth, naturalHeight } = event.currentTarget;
    if (naturalWidth > 0 && naturalHeight > 0) setNaturalSize({ url, width: naturalWidth, height: naturalHeight });
  };
  const style: CSSProperties = {
    objectFit: OBJECT_FIT_MAP[config.fit], objectPosition: cssBackgroundPosition(config.position),
    ...(pixelScale !== null && active !== null ? { width: `${active.width * pixelScale}px`, height: `${active.height * pixelScale}px` } : sizeStyle(width, height)),
  };

  return (
    <img
      src={url} alt={alt} aria-hidden={isDecorative ? true : undefined} onLoad={onLoad}
      data-testid={testId} data-fx-art={slot} data-fx-art-kind="picture" data-rendering={config.rendering}
      data-pixel-scale={pixelScale !== null ? String(pixelScale) : undefined}
      className={cn(pixelated, className)} style={style}
    />
  );
}

/** Renders a theme art slot's picture, vector drawing, or sprite sheet (or `fallback` / `null`). */
export function SlotArt(props: SlotArtProps): ReactElement | null {
  const { slot, mode, alt = '', width, height, className, testId, fallback = null } = props;
  const runtime = useThemeRuntime();
  const { resolvedTheme } = useTheme();
  const activeMode: ResolvedTheme = mode ?? resolvedTheme;
  const renderFallback = (): ReactElement | null => (fallback === null ? null : <>{fallback}</>);

  const entry = runtime.art[slot];
  if (!isJsonRecord(entry)) return renderFallback();

  if ('image' in entry) {
    const config = parsePictureArtConfig(entry, activeMode);
    const url = config === null ? null : runtime.assetUrl(config.imageId);
    if (config === null || url === null) return renderFallback();
    return <PictureSlot slot={slot} config={config} url={url} alt={alt} width={width} height={height} className={className} testId={testId} />;
  }

  if ('vector' in entry) {
    const vectorId = typeof entry['vector'] === 'string' && entry['vector'].length > 0 ? entry['vector'] : null;
    // theme_compile/runtime.rs emits `{ vector: <id> }` without yet adding the SVG to `pack.assets`.
    const url = vectorId === null ? null : (
      runtime.assetUrl(vectorId) ?? runtime.assetUrl(`${vectorId}_${activeMode}`) ?? runtime.assetUrl(`${vectorId}-${activeMode}`)
    );
    if (vectorId === null || url === null) return renderFallback();
    return (
      <img
        src={url} alt={alt} aria-hidden={alt.length === 0 ? true : undefined}
        data-testid={testId} data-fx-art={slot} data-fx-art-kind="vector" data-fx-vector={vectorId}
        className={className} style={sizeStyle(width, height)}
      />
    );
  }

  if ('sprite' in entry) {
    const sprite = parseSpriteConfig(entry['sprite']);
    if (sprite === null) return renderFallback();
    return (
      <div data-fx-art={slot} data-fx-art-kind="sprite" className={className}>
        <Sprite sprite={sprite} mode={activeMode} alt={alt} width={width} height={height} testId={testId} />
      </div>
    );
  }

  return renderFallback();
}
