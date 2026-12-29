import { BUILTIN_THEME_ID } from '@prometheon/contracts';
import type { ThemeAssetResolver } from '@prometheon/ui';

const PACK_ID_RE = /^[a-z][a-z0-9_-]{1,39}$/u;
const PACK_ASSET_PATH_RE = /^\/api\/themes\/[a-z][a-z0-9_-]{1,39}\/assets\/[A-Za-z0-9_-]+\.[A-Za-z0-9]+$/u;
const DATA_PNG_URI_RE = /^data:image\/png;base64,[A-Za-z0-9+/]+={0,2}$/u;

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

/**
 * Keeps `<link rel="icon" data-theme-favicon="<packId>">` at the end of `document.head`
 * aligned with the active theme pack's app icon while leaving any built-in default
 * `<link rel="icon">` untouched so clearing restores the built-in favicon cleanly.
 */
export function syncThemeFavicon(
  iconPath: string | null | undefined,
  packId: string | null | undefined,
  resolveAsset?: ThemeAssetResolver | null,
): void {
  if (typeof document === 'undefined' || document.head === null) return;
  for (const existing of document.head.querySelectorAll('link[data-theme-favicon]')) {
    existing.remove();
  }
  if (
    iconPath == null ||
    packId == null ||
    packId === BUILTIN_THEME_ID ||
    !PACK_ID_RE.test(packId)
  ) {
    return;
  }

  let href: string | null = null;
  if (DATA_PNG_URI_RE.test(iconPath)) {
    href = iconPath;
  } else if (PACK_ASSET_PATH_RE.test(iconPath)) {
    href = resolveAsset != null ? resolveAsset(iconPath) : iconPath;
  }
  if (href === null || href.length === 0) return;

  const link = document.createElement('link');
  link.rel = 'icon';
  link.type = resolveFaviconMimeType(iconPath);
  link.dataset['themeFavicon'] = packId;
  link.href = href;
  document.head.append(link);
}
