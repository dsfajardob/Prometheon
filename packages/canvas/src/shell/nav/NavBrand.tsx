import type { ReactElement } from 'react';
import { useNavigationStore } from '@prometheon/domain';
import { SlotArt, part, useI18n, useThemeSlot } from '@prometheon/ui';
import type { NavSectionProps } from './navPageMeta';

/** Canonical asymmetric split-base Prometheon product flame path (`24x24` viewBox). */
const PROMETHEON_FLAME_PATH =
  'M9.5 22 C6.5 21.2 4.3 18.3 4.4 15.3 C4.3 12.8 5.9 10.7 7.6 9.1 C10.2 7.5 10.5 4.2 10.8 2 C15.2 3.6 15.2 8.8 15.9 12.1 C17.4 11.9 16.5 9.7 17.4 9.2 C18.9 10.7 19.6 13.1 19.6 15.2 C19.7 18.3 17.3 21.2 14.3 22 C13.8 20.8 15.8 18.6 14.5 17 C13 15.2 11.8 13 11.9 10.8 C9.3 12.1 10.5 15.6 10.2 17.4 C9.3 17.3 9.2 16.2 8.6 15.8 C6.5 17.7 9.3 20.9 9.5 22 Z';

export interface BrandMarkProps {
  /** Compact `24px` badge for navigation chrome or `28px` for About headers. */
  readonly size?: 'sm' | 'md' | undefined;
}

/** Prometheon's brand mark: active theme's `brand.mark` slot, falling back to the canonical flame badge. */
export function BrandMark(props: BrandMarkProps): ReactElement {
  const isMd = props.size === 'md';
  const px = isMd ? 28 : 24;
  const boxClass = isMd ? 'h-7 w-7' : 'h-6 w-6';
  const iconClass = isMd ? 'h-4 w-4' : 'h-3.5 w-3.5';

  const defaultMark = (
    <span
      aria-hidden="true"
      data-testid="brand-mark-default"
      className={`flex ${boxClass} shrink-0 items-center justify-center rounded-md bg-primary-solid text-primary-solid-foreground shadow-primary`}
    >
      <svg
        viewBox="0 0 24 24"
        fill="currentColor"
        aria-hidden="true"
        data-brand-flame="prometheon"
        className={iconClass}
      >
        <path d={PROMETHEON_FLAME_PATH} />
      </svg>
    </span>
  );

  return (
    <SlotArt
      slot="brand.mark"
      width={px}
      height={px}
      className={`${boxClass} shrink-0 rounded-md object-contain`}
      fallback={defaultMark}
    />
  );
}

export interface NavBrandProps extends NavSectionProps {
  /** Optional home handler; defaults to navigating to the Home page (closing any open session). */
  readonly onGoHome?: (() => void) | undefined;
}

/** The product's mark and name, clickable to return Home; the mark alone in compact form. */
export function NavBrand(props: NavBrandProps): ReactElement {
  const brandModel = useThemeSlot('brand.model');
  const { t } = useI18n();
  const goHomeLabel = t('shell.brand.goHome');
  const handleGoHome = (): void => {
    if (props.onGoHome !== undefined) {
      props.onGoHome();
      return;
    }
    useNavigationStore.getState().setActivePage('home');
  };

  if (brandModel === 'wordmark') {
    if (props.compact) {
      return (
        <button
          type="button"
          {...part('button', { variant: 'ghost', size: 'sm' })}
          data-testid="nav-brand-button"
          data-brand-model="wordmark"
          title={goHomeLabel}
          aria-label={goHomeLabel}
          onClick={handleGoHome}
          className="max-w-full cursor-pointer truncate rounded-md px-1 py-0.5 font-display text-mid font-semibold tracking-tight text-sidebar-foreground transition-colors hover:bg-sidebar-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40"
        >
          Prometheon
        </button>
      );
    }
    return (
      <button
        type="button"
        {...part('button', { variant: 'ghost', size: 'sm' })}
        data-testid="nav-brand-button"
        data-brand-model="wordmark"
        title={goHomeLabel}
        aria-label={goHomeLabel}
        onClick={handleGoHome}
        className="flex min-w-0 cursor-pointer items-center rounded-md px-1 py-0.5 text-left transition-colors hover:bg-sidebar-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40"
      >
        <span className="truncate font-display text-heading-2 font-semibold tracking-tight text-sidebar-foreground">
          Prometheon
        </span>
      </button>
    );
  }
  const mark = <BrandMark size="sm" />;
  if (props.compact) {
    return (
      <button
        type="button"
        {...part('button', { variant: 'ghost', size: 'icon-sm' })}
        data-testid="nav-brand-button"
        title={goHomeLabel}
        aria-label={goHomeLabel}
        onClick={handleGoHome}
        className="inline-flex shrink-0 cursor-pointer items-center justify-center rounded-md p-0.5 transition-colors hover:bg-sidebar-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40"
      >
        {mark}
      </button>
    );
  }
  return (
    <button
      type="button"
      {...part('button', { variant: 'ghost', size: 'sm' })}
      data-testid="nav-brand-button"
      title={goHomeLabel}
      aria-label={goHomeLabel}
      onClick={handleGoHome}
      className="flex min-w-0 cursor-pointer items-center gap-2 rounded-md px-1 py-0.5 text-left transition-colors hover:bg-sidebar-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40"
    >
      {mark}
      <span className="truncate text-mid font-semibold tracking-tight text-sidebar-foreground">
        Prometheon
      </span>
    </button>
  );
}
