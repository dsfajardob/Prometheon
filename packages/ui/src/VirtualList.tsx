import { useLayoutEffect, useMemo, useRef, useState } from 'react';
import type { ReactElement, ReactNode } from 'react';
import type { PageMonth } from '@prometheon/contracts';
import { Button } from './Button';
import { cn } from './classNames';
import { useI18n } from './i18n';
import type { Locale } from './i18n';
import { part } from './theming/part';

/** The months of a list that is newest first, from each row's time: runs of one month in order. */
export function groupByMonth(timesUtcMs: readonly number[]): PageMonth[] {
  const months: PageMonth[] = [];
  timesUtcMs.forEach((ms, index) => {
    const month = new Date(ms).toISOString().slice(0, 7);
    const last = months[months.length - 1];
    if (last !== undefined && last.month === month) months[months.length - 1] = { ...last, count: last.count + 1 };
    else months.push({ month, first_index: index, count: 1 });
  });
  return months;
}

/** "2026-12" as "December 2026", or "diciembre de 2026". */
function monthLabel(month: string, locale: Locale): string {
  const at = Date.parse(`${month}-01T00:00:00Z`);
  return Number.isNaN(at) ? month : new Date(at).toLocaleString(locale, { month: 'long', year: 'numeric', timeZone: 'UTC' });
}

export interface VirtualListProps<T> {
  readonly items: readonly T[];
  readonly rowKey: (item: T, index: number) => string;
  readonly renderRow: (item: T, index: number) => ReactNode;
  /** Every row is this tall, in pixels; a month divider too. */
  readonly rowHeight: number;
  /** A divider above the first row of each month. */
  readonly months?: readonly PageMonth[] | undefined;
  /** Shows "Load 50 more" under the list while the source has more. */
  readonly hasMore?: boolean | undefined;
  readonly loadingMore?: boolean | undefined;
  readonly onLoadMore?: (() => void) | undefined;
  readonly ariaLabel: string;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
}

type Slot = { readonly kind: 'month'; readonly month: string } | { readonly kind: 'row'; readonly index: number };

/** How many rows past each edge stay mounted, so a quick scroll shows no gap. */
const OVERSCAN = 6;
/** The visible height assumed before the box is measured (and where nothing measures it). */
const FALLBACK_VIEWPORT_PX = 600;

/** A long list that mounts only the rows on screen; the box scrolls, the page does not. */
export function VirtualList<T>(props: VirtualListProps<T>): ReactElement {
  const { items, rowHeight, months } = props;
  const { locale, t } = useI18n();
  const box = useRef<HTMLDivElement>(null);
  const [scrollTop, setScrollTop] = useState(0);
  const [viewport, setViewport] = useState(FALLBACK_VIEWPORT_PX);
  useLayoutEffect(() => {
    const el = box.current;
    if (el === null) return undefined;
    const measure = (): void => { if (el.clientHeight > 0) setViewport(el.clientHeight); };
    measure();
    if (typeof ResizeObserver === 'undefined') return undefined;
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    return (): void => { observer.disconnect(); };
  }, []);
  const slots = useMemo<readonly Slot[]>(() => {
    const starts = new Map((months ?? []).map((m) => [m.first_index, m.month]));
    const out: Slot[] = [];
    for (let index = 0; index < items.length; index += 1) {
      const month = starts.get(index);
      if (month !== undefined) out.push({ kind: 'month', month });
      out.push({ kind: 'row', index });
    }
    return out;
  }, [items.length, months]);
  const first = Math.max(0, Math.floor(scrollTop / rowHeight) - OVERSCAN);
  const last = Math.min(slots.length, Math.ceil((scrollTop + viewport) / rowHeight) + OVERSCAN);
  const shown = slots.slice(first, last);
  return (
    <div data-testid={props.testId} className={cn('flex min-h-0 flex-col gap-2', props.className)}>
      <div
        {...part('panel')}
        ref={box}
        role="list"
        aria-label={props.ariaLabel}
        aria-rowcount={items.length}
        onScroll={(event): void => { setScrollTop(event.currentTarget.scrollTop); }}
        className="prometheon-sidebar-scroll relative min-h-0 flex-1 overflow-y-auto rounded-lg border border-border bg-card"
      >
        <div style={{ height: slots.length * rowHeight }} className="relative">
          {shown.map((slot, i) => {
            const top = (first + i) * rowHeight;
            if (slot.kind === 'month') {
              return (
                <div {...part('section-heading')} key={`m-${slot.month}`} role="presentation" style={{ top, height: rowHeight }} className="absolute inset-x-0 flex items-end border-b border-border bg-muted/40 px-4 pb-1 text-2xs font-semibold text-muted-foreground">
                  {monthLabel(slot.month, locale)}
                </div>
              );
            }
            const item = items[slot.index];
            if (item === undefined) return null;
            return (
              <div key={props.rowKey(item, slot.index)} role="listitem" aria-rowindex={slot.index + 1} style={{ top, height: rowHeight }} className="absolute inset-x-0 border-b border-border">
                {props.renderRow(item, slot.index)}
              </div>
            );
          })}
        </div>
      </div>
      {props.hasMore === true && props.onLoadMore !== undefined ? (
        <Button variant="ghost" size="sm" testId={props.testId === undefined ? undefined : `${props.testId}-load-more`} disabled={props.loadingMore === true} onClick={props.onLoadMore}>
          {t(props.loadingMore === true ? 'ui.common.loading' : 'ui.list.loadMore')}
        </Button>
      ) : null}
    </div>
  );
}
