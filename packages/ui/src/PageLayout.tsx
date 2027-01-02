import type { ReactElement, ReactNode } from 'react';
import type { ThemeSlotValues } from '@prometheon/contracts';
import { cn } from './classNames';
import { part } from './theming/part';
import type { PartStateFacet } from './theming/part';
import { useThemeSlot } from './theming/runtime';

export type PageContainerWidth = 'default' | 'wide' | 'full';

export interface PageContainerProps {
  readonly width?: PageContainerWidth | undefined;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
  readonly children: ReactNode;
}

function getWidthClass(width: PageContainerWidth): string {
  switch (width) {
    case 'default':
      return 'max-w-5xl';
    case 'wide':
      return 'max-w-7xl';
    case 'full':
      return 'max-w-none';
    default:
      return width satisfies never;
  }
}

function mapThemePageWidth(slot: ThemeSlotValues['page.width']): PageContainerWidth {
  switch (slot) {
    case 'column':
      return 'default';
    case 'wide':
      return 'wide';
    case 'full':
      return 'full';
    default:
      return slot satisfies never;
  }
}

/**
 * Centered page column with one shared gutter so every top-level page lines up
 * on the same left edge and rhythm. `prometheon-page` is what compact density targets.
 * When `width` is omitted, follows the theme's `page.width` slot (`column`, `wide`, `full`).
 */
export function PageContainer(props: PageContainerProps): ReactElement {
  const themeWidth = useThemeSlot('page.width');
  const { width, className, testId, children } = props;
  const resolvedWidth = width ?? mapThemePageWidth(themeWidth);
  return (
    <div
      {...part('page')}
      {...(testId !== undefined ? { 'data-testid': testId } : {})}
      className={cn(
        'prometheon-page mx-auto flex w-full flex-col gap-8 px-8 pt-8 pb-12',
        getWidthClass(resolvedWidth),
        className,
      )}
    >
      {children}
    </div>
  );
}

export interface PageHeaderProps {
  readonly title: string;
  readonly description?: ReactNode | undefined;
  /** Inline next to the title: a count, status dot or scope badge. */
  readonly meta?: ReactNode | undefined;
  /** Right-aligned actions: at most one primary button plus quiet secondaries. */
  readonly actions?: ReactNode | undefined;
  /** Optional row above the title (back link, breadcrumb). */
  readonly eyebrow?: ReactNode | undefined;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
  readonly titleTestId?: string | undefined;
  /** 2 for a section of a screen that already has its h1 (a project tab); 1 by default. */
  readonly level?: 1 | 2 | undefined;
}

/** Single page-title block. No icon tile, no divider rule underneath. */
export function PageHeader(props: PageHeaderProps): ReactElement {
  const {
    title,
    description,
    meta,
    actions,
    eyebrow,
    className,
    testId,
    titleTestId,
    level = 1,
  } = props;
  const Heading = level === 1 ? 'h1' : 'h2';
  return (
    <header
      {...part('page-header')}
      {...(testId !== undefined ? { 'data-testid': testId } : {})}
      className={cn(
        'flex flex-wrap items-start justify-between gap-x-6 gap-y-3',
        className,
      )}
    >
      <div className="min-w-[min(10rem,100%)] flex-1">
        {eyebrow !== undefined ? <div className="mb-2">{eyebrow}</div> : null}
        <div className="flex min-w-0 items-center gap-2.5">
          <Heading
            {...part('page-title')}
            {...(titleTestId !== undefined
              ? { 'data-testid': titleTestId }
              : {})}
            className="truncate text-xl font-semibold tracking-tight text-foreground"
          >
            {title}
          </Heading>
          {meta}
        </div>
        {description !== undefined ? (
          <p className="mt-1 max-w-2xl text-mid leading-relaxed text-muted-foreground">
            {description}
          </p>
        ) : null}
      </div>
      {actions !== undefined ? (
        <div className="flex max-w-full shrink-0 flex-wrap items-center gap-2">
          {actions}
        </div>
      ) : null}
    </header>
  );
}

export interface SectionHeadingProps {
  readonly title: string;
  /** Quiet inline count; omit (or pass undefined) to hide it. */
  readonly count?: number | undefined;
  readonly hint?: ReactNode | undefined;
  readonly actions?: ReactNode | undefined;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
  readonly countTestId?: string | undefined;
}

/** Sentence-case section title with an optional quiet count and trailing actions. */
export function SectionHeading(props: SectionHeadingProps): ReactElement {
  const { title, count, hint, actions, className, testId, countTestId } = props;
  return (
    <div
      {...(testId !== undefined ? { 'data-testid': testId } : {})}
      className={cn('flex min-h-7 items-center justify-between gap-3', className)}
    >
      <div className="flex min-w-0 items-baseline gap-2">
        <h2
          {...part('section-heading')}
          className="shrink-0 text-sm font-semibold tracking-tight text-foreground"
        >
          {title}
        </h2>
        {count !== undefined ? (
          <span
            {...(countTestId !== undefined
              ? { 'data-testid': countTestId }
              : {})}
            className="shrink-0 text-xs tabular-nums text-muted-foreground"
          >
            {String(count)}
          </span>
        ) : null}
        {hint !== undefined ? (
          <span className="truncate text-xs text-muted-foreground">{hint}</span>
        ) : null}
      </div>
      {actions !== undefined ? (
        <div className="flex shrink-0 items-center gap-1.5">{actions}</div>
      ) : null}
    </div>
  );
}

export type StatTileTone =
  | 'neutral'
  | 'info'
  | 'success'
  | 'warning'
  | 'danger'
  | 'accent';

export interface StatTileProps {
  readonly label: string;
  readonly value: ReactNode;
  readonly hint?: ReactNode | undefined;
  /** Colors only the value; reserve for states that need attention. */
  readonly tone?: StatTileTone | undefined;
  /** Written by the host: `first` and `last` of a row of tiles laid out side by side. */
  readonly state?: PartStateFacet<'stat'> | undefined;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
  readonly valueTestId?: string | undefined;
}

function getStatToneClass(tone: StatTileTone): string {
  switch (tone) {
    case 'neutral':
      return 'text-foreground';
    case 'info':
      return 'text-status-running';
    case 'success':
      return 'text-status-success';
    case 'warning':
      return 'text-status-warning';
    case 'danger':
      return 'text-status-error';
    case 'accent':
      return 'text-status-accent';
    default:
      return tone satisfies never;
  }
}

/** Metric tile: quiet label, large sans tabular numeral, optional one-line hint. */
export function StatTile(props: StatTileProps): ReactElement {
  const {
    label,
    value,
    hint,
    tone = 'neutral',
    state,
    className,
    testId,
    valueTestId,
  } = props;
  return (
    <div
      {...part('stat', { tone, state })}
      {...(testId !== undefined ? { 'data-testid': testId } : {})}
      className={cn(
        'flex min-w-0 flex-col gap-1 rounded-lg border border-border bg-card px-4 py-3.5 shadow-card',
        className,
      )}
    >
      <span className="truncate text-xs text-muted-foreground">{label}</span>
      <span
        {...part('stat-value', { tone })}
        {...(valueTestId !== undefined ? { 'data-testid': valueTestId } : {})}
        // The font's own line height (and a little room for overshoot), so a theme's display size
        // for `stat-value` (up to the contract's 96px) is never cut by the truncation box.
        className={cn(
          'truncate py-0.5 text-2xl leading-[normal] font-semibold tracking-tight tabular-nums',
          getStatToneClass(tone),
        )}
      >
        {value}
      </span>
      {hint !== undefined ? (
        <span className="truncate text-2xs leading-4 tabular-nums text-muted-foreground">
          {hint}
        </span>
      ) : null}
    </div>
  );
}
