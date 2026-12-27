import type { ReactElement } from 'react';
import { Workflow } from 'lucide-react';
import type { NavSectionProps } from './navPageMeta';

/** The product's mark and name, the same in both orientations; the mark alone in compact form. */
export function NavBrand(props: NavSectionProps): ReactElement {
  const mark = (
    <span
      aria-hidden="true"
      className="flex h-6 w-6 shrink-0 items-center justify-center rounded-md bg-primary-solid text-primary-solid-foreground shadow-primary"
    >
      <Workflow className="h-3.5 w-3.5" />
    </span>
  );
  if (props.compact) {
    return mark;
  }
  return (
    <div className="flex min-w-0 items-center gap-2">
      {mark}
      <span className="truncate text-[13px] font-semibold tracking-tight text-sidebar-foreground">
        Prometheon
      </span>
    </div>
  );
}
