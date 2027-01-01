import { BUILTIN_THEME_ID } from '@prometheon/contracts';
import type { ThemeAssetResolver } from '@prometheon/ui';

const PACK_ID_RE = /^[a-z][a-z0-9_-]{1,39}$/u;
const PACK_ASSET_PATH_RE = /^\/api\/themes\/[a-z][a-z0-9_-]{1,39}\/assets\/[A-Za-z0-9_-]+\.[A-Za-z0-9]+$/u;
const DATA_PNG_URI_RE = /^data:image\/png;base64,[A-Za-z0-9+/]+={0,2}$/u;

interface DefaultFaviconSpec {
  readonly href: string;
  readonly type?: string;
  readonly sizes?: string;
}

const DEFAULT_FAVICONS: readonly DefaultFaviconSpec[] = [
  { href: '/favicon.svg?v=3', type: 'image/svg+xml' },
  { href: '/favicon-32x32.png?v=3', type: 'image/png', sizes: '32x32' },
  { href: '/favicon-16x16.png?v=3', type: 'image/png', sizes: '16x16' },
  { href: '/favicon.ico?v=3', sizes: 'any' },
];

/** Returns `true` when `iconPath` is a safe served theme asset path or PNG base64 data URI. */
export function isValidThemeFaviconPath(iconPath: string): boolean {
  return PACK_ASSET_PATH_RE.test(iconPath) || DATA_PNG_URI_RE.test(iconPath);
}

function resolveFaviconMimeType(iconPath: string): string {
  if (DATA_PNG_URI_RE.test(iconPath)) return 'image/png';
  const match = /\.([A-Za-z0-9]+)$/u.exec(iconPath);
  const ext = match?.[1]?.toLowerCase() ?? '';
  switch (ext) {
    case 'webp':
      return 'image/webp';
    case 'jpg':
    case 'jpeg':
      return 'image/jpeg';
    case 'avif':
      return 'image/avif';
    case 'ico':
      return 'image/x-icon';
    default:
      return 'image/png';
  }
}

function restoreDefaultFavicons(): void {
  const existingTheme = document.head.querySelectorAll('link[data-theme-favicon]');
  const hadTheme = existingTheme.length > 0;
  for (const el of existingTheme) el.remove();
  const existingDefaults = document.head.querySelectorAll('link[data-default-favicon]');
  if (!hadTheme && existingDefaults.length > 0) return;
  for (const el of existingDefaults) el.remove();
  for (const spec of DEFAULT_FAVICONS) {
    const link = document.createElement('link');
    link.rel = 'icon';
    if (spec.type !== undefined) link.type = spec.type;
    if (spec.sizes !== undefined) link.setAttribute('sizes', spec.sizes);
    link.href = spec.href;
    link.dataset['defaultFavicon'] = 'true';
    document.head.append(link);
  }
}

/**
 * Keeps the browser tab `<link rel="icon">` cleanly aligned with the active theme pack's app icon.
 * Removes `data-default-favicon` nodes while a theme icon is active so Safari and Chromium never
 * prefer static default links over the active theme, and re-inserts fresh default links on clear.
 */
export function syncThemeFavicon(
  iconPath: string | null | undefined,
  packId: string | null | undefined,
  resolveAsset?: ThemeAssetResolver | null,
): void {
  if (typeof document === 'undefined' || document.head === null) return;
  if (
    iconPath == null ||
    packId == null ||
    packId === BUILTIN_THEME_ID ||
    !PACK_ID_RE.test(packId)
  ) {
    restoreDefaultFavicons();
    return;
  }

  let href: string | null = null;
  if (DATA_PNG_URI_RE.test(iconPath)) {
    href = iconPath;
  } else if (PACK_ASSET_PATH_RE.test(iconPath)) {
    href = resolveAsset != null ? resolveAsset(iconPath) : iconPath;
  }
  if (href === null || href.length === 0) {
    restoreDefaultFavicons();
    return;
  }

  const activeThemeLinks = document.head.querySelectorAll('link[data-theme-favicon]');
  const activeDefaults = document.head.querySelectorAll('link[data-default-favicon]');
  if (
    activeThemeLinks.length === 1 &&
    activeDefaults.length === 0 &&
    activeThemeLinks[0]?.getAttribute('data-theme-favicon') === packId &&
    activeThemeLinks[0]?.getAttribute('href') === href
  ) {
    return;
  }

  for (const el of activeThemeLinks) el.remove();
  for (const el of activeDefaults) el.remove();

  const link = document.createElement('link');
  link.rel = 'icon';
  link.setAttribute('sizes', 'any');
  link.type = resolveFaviconMimeType(iconPath);
  link.dataset['themeFavicon'] = packId;
  link.href = href;
  document.head.append(link);
}
