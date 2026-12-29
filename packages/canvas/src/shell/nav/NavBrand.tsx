import type { ReactElement } from 'react';
import { Icon, SlotArt, useThemeSlot } from '@prometheon/ui';
import type { NavSectionProps } from './navPageMeta';

/** The product's mark and name, the same in both orientations; the mark alone in compact form. */
export function NavBrand(props: NavSectionProps): ReactElement {
  const brandModel = useThemeSlot('brand.model');
  if (brandModel === 'wordmark') {
    if (props.compact) {
      return (
        <span
          data-brand-model="wordmark"
          title="Prometheon"
          aria-label="Prometheon"
          className="max-w-full truncate font-display text-mid font-semibold tracking-tight text-sidebar-foreground"
        >
          Prometheon
        </span>
      );
    }
    return (
      <div data-brand-model="wordmark" className="flex min-w-0 items-center">
        <span className="truncate font-display text-heading-2 font-semibold tracking-tight text-sidebar-foreground">
          Prometheon
        </span>
      </div>
    );
  }
  const defaultMark = (
    <span
      aria-hidden="true"
      className="flex h-6 w-6 shrink-0 items-center justify-center rounded-md bg-primary-solid text-primary-solid-foreground shadow-primary"
    >
      <Icon name="workflow" className="h-3.5 w-3.5" />
    </span>
  );
  const mark = (
    <SlotArt
      slot="brand.mark"
      width={24}
      height={24}
      className="h-6 w-6 shrink-0 rounded-md object-contain"
      fallback={defaultMark}
    />
  );
  if (props.compact) {
    return mark;
  }
  return (
    <div className="flex min-w-0 items-center gap-2">
      {mark}
      <span className="truncate text-mid font-semibold tracking-tight text-sidebar-foreground">
        Prometheon
      </span>
    </div>
  );
}
