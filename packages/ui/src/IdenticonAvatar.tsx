import { useState } from 'react';
import type { ReactElement } from 'react';
import { cn } from './classNames';
import { useI18n } from './i18n';
import { part } from './theming/part';
import { useThemeSlot } from './theming/runtime';

export interface IdenticonCellsResult {
  readonly color: string;
  readonly cells: readonly boolean[];
}

export interface IdenticonAvatarProps {
  readonly seed: string;
  readonly name?: string | undefined;
  readonly avatarUrl?: string | null | undefined;
  readonly size?: number | undefined;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
}

const FNV1A_32_OFFSET = 0x811c9dc5;
const FNV1A_32_PRIME = 0x01000193;
const GRID_SIZE = 5;
const CENTER_CELL_INDEX = 12;
const DEFAULT_SIZE = 36;
const DEFAULT_COLOR = 'var(--avatar-0)';

/** The avatar colors of the theme (`avatars.colors` of the contract), picked by a hash of the seed. */
const IDENTICON_PALETTE: readonly string[] = [
  'var(--avatar-0)',
  'var(--avatar-1)',
  'var(--avatar-2)',
  'var(--avatar-3)',
  'var(--avatar-4)',
  'var(--avatar-5)',
  'var(--avatar-6)',
  'var(--avatar-7)',
  'var(--avatar-8)',
  'var(--avatar-9)',
];

const WORD_TOKEN_RE = /[\p{L}\p{N}]+/gu;

function fnv1a32(input: string): number {
  let hash = FNV1A_32_OFFSET;
  for (let i = 0; i < input.length; i += 1) {
    hash ^= input.charCodeAt(i);
    hash = Math.imul(hash, FNV1A_32_PRIME) >>> 0;
  }
  return hash >>> 0;
}

function sanitizeSize(size: number | undefined): number {
  if (size === undefined || !Number.isFinite(size) || size <= 0) {
    return DEFAULT_SIZE;
  }
  return Math.max(16, Math.round(size));
}

function monogramTextClass(size: number): string {
  if (size <= 20) return 'text-4xs';
  if (size <= 24) return 'text-3xs';
  if (size <= 32) return 'text-2xs';
  if (size <= 40) return 'text-xs';
  if (size <= 52) return 'text-sm';
  return 'text-base';
}

/** Extracts one or two uppercase letters/digits for `avatar.model: monogram`. */
export function computeMonogram(name: string | undefined, seed: string): string {
  const source = name !== undefined && name.trim().length > 0 ? name.trim() : seed.trim();
  const words = source.match(WORD_TOKEN_RE) ?? [];
  if (words.length >= 2) {
    const first = Array.from(words[0] ?? '')[0] ?? '';
    const second = Array.from(words[1] ?? '')[0] ?? '';
    return `${first}${second}`.toUpperCase() || '?';
  }
  if (words.length === 1) {
    const chars = Array.from(words[0] ?? '');
    return chars.slice(0, 2).join('').toUpperCase() || '?';
  }
  return '?';
}

export function computeIdenticonCells(seed: string): IdenticonCellsResult {
  const colorHash = fnv1a32(`${seed}:color`);
  const patternHash = fnv1a32(`${seed}:pattern`);

  const paletteIndex = colorHash % IDENTICON_PALETTE.length;
  const color = IDENTICON_PALETTE[paletteIndex] ?? DEFAULT_COLOR;

  const cells: boolean[] = [];
  let activeCount = 0;

  for (let row = 0; row < GRID_SIZE; row += 1) {
    const bitBase = row * 3;
    const col0 = ((patternHash >>> bitBase) & 1) === 1;
    const col1 = ((patternHash >>> (bitBase + 1)) & 1) === 1;
    const col2 = ((patternHash >>> (bitBase + 2)) & 1) === 1;

    const rowCells: readonly boolean[] = [col0, col1, col2, col1, col0];
    for (const active of rowCells) {
      cells.push(active);
      if (active) {
        activeCount += 1;
      }
    }
  }

  if (activeCount === 0) {
    cells[CENTER_CELL_INDEX] = true;
  }

  return { color, cells };
}

export function IdenticonAvatar(props: IdenticonAvatarProps): ReactElement {
  const { seed, name, avatarUrl, size, className, testId } = props;
  const { t } = useI18n();
  const avatarModel = useThemeSlot('avatar.model');

  const safeSize = sanitizeSize(size);
  const altText =
    name !== undefined && name.trim().length > 0 ? name.trim() : t('ui.avatar.unnamed');
  const trimmedAvatarUrl = avatarUrl?.trim() ?? '';
  // A picture that fails to load falls back to the identicon or monogram of the same seed.
  const [failedUrl, setFailedUrl] = useState<string | null>(null);

  if (trimmedAvatarUrl.length > 0 && failedUrl !== trimmedAvatarUrl) {
    return (
      <img
        src={trimmedAvatarUrl}
        alt={altText}
        width={safeSize}
        height={safeSize}
        data-seed={seed}
        {...part('avatar')}
        {...(testId !== undefined ? { 'data-testid': testId } : {})}
        onError={(): void => {
          setFailedUrl(trimmedAvatarUrl);
        }}
        className={cn(
          'shrink-0 rounded-md border border-border bg-muted object-cover',
          className,
        )}
      />
    );
  }

  const { color, cells } = computeIdenticonCells(seed);

  if (avatarModel === 'monogram') {
    const monogram = computeMonogram(name, seed);
    return (
      <span
        role="img"
        aria-label={altText}
        {...part('avatar', { variant: 'monogram' })}
        data-testid={testId ?? 'identicon-avatar'}
        data-seed={seed}
        style={{
          width: `${String(safeSize)}px`,
          height: `${String(safeSize)}px`,
          backgroundColor: color,
        }}
        className={cn(
          'inline-flex shrink-0 items-center justify-center rounded-md border border-border font-mono font-semibold leading-none tracking-tight text-avatar-foreground select-none',
          monogramTextClass(safeSize),
          className,
        )}
      >
        {monogram}
      </span>
    );
  }

  return (
    <svg
      role="img"
      aria-label={altText}
      {...part('avatar', { variant: 'identicon' })}
      data-testid={testId ?? 'identicon-avatar'}
      data-seed={seed}
      width={safeSize}
      height={safeSize}
      viewBox="0 0 60 60"
      className={cn(
        'shrink-0 rounded-md border border-border bg-muted',
        className,
      )}
    >
      <rect x={0} y={0} width={60} height={60} fill="var(--muted)" />
      {cells.map((active, index) => {
        if (!active) {
          return null;
        }
        const row = Math.floor(index / GRID_SIZE);
        const col = index % GRID_SIZE;
        return (
          <rect
            key={`${String(row)}-${String(col)}`}
            x={5 + col * 10}
            y={5 + row * 10}
            width={10}
            height={10}
            rx={1.5}
            fill={color}
          />
        );
      })}
    </svg>
  );
}
