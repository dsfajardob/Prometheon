import { useLayoutEffect, useRef } from 'react';
import type { ReactElement, ReactNode } from 'react';
import { THEME_PART_FLAGS, THEME_PART_NAMES } from '@prometheon/contracts';
import type { ThemePartName } from '@prometheon/contracts';
import { cn } from '../classNames';
import { useThemeSlot } from '../theming/runtime';

const NEVER_GLASS_PARTS: ReadonlySet<ThemePartName> = new Set<ThemePartName>(['node-card', 'terminal']);

/** Contract parts allowed to wear glass, derived from `THEME_PART_FLAGS`. */
export const GLASS_PART_NAMES: readonly ThemePartName[] = THEME_PART_NAMES.filter(
  (name) => THEME_PART_FLAGS[name].includes('glass') && !NEVER_GLASS_PARTS.has(name),
);

export const GLASS_PART_SELECTOR: string = GLASS_PART_NAMES.map((name) => `[data-part="${name}"]`).join(', ');

export interface GlassBudgetReport {
  readonly total: number;
  readonly blurred: number;
  readonly capped: number;
  readonly max: number;
}

export interface GlassBudgetProps {
  readonly max?: number | undefined;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
  readonly children: ReactNode;
}

function clampMax(value: number): number {
  return Number.isFinite(value) ? Math.min(Math.max(Math.floor(value), 0), 8) : 6;
}

function clearManaged(managed: Set<Element>, keep?: ReadonlySet<Element>): void {
  for (const el of [...managed]) {
    if (keep?.has(el) === true) continue;
    if (el.getAttribute('data-glass') === 'off') el.removeAttribute('data-glass');
    managed.delete(el);
  }
}

function hasGlassAncestor(el: Element, root: ParentNode): boolean {
  for (let p = el.parentElement; p !== null && p !== root; p = p.parentElement) {
    if (p.matches(GLASS_PART_SELECTOR)) return true;
  }
  return false;
}

/** Marks non-nested, unprotected glass panels past `max` in document order with `data-glass="off"`. */
export function applyGlassBudget(
  root: ParentNode, max: number, managed: Set<Element> = new Set<Element>(),
): GlassBudgetReport {
  const limit = clampMax(max);
  if (GLASS_PART_SELECTOR.length === 0) return { total: 0, blurred: 0, capped: 0, max: limit };

  const keepOff = new Set<Element>();
  let total = 0;
  let blurred = 0;
  let capped = 0;

  for (const el of root.querySelectorAll(GLASS_PART_SELECTOR)) {
    if (el.closest('[data-protected]') !== null || hasGlassAncestor(el, root)) continue;
    total += 1;
    if (blurred < limit) {
      blurred += 1;
    } else {
      capped += 1;
      keepOff.add(el);
      if (el.getAttribute('data-glass') !== 'off') el.setAttribute('data-glass', 'off');
      managed.add(el);
    }
  }
  clearManaged(managed, keepOff);
  return { total, blurred, capped, max: limit };
}

/** Observes its subtree and caps blurred glass panels at the active theme's `glass.max` slot. */
export function GlassBudget(props: GlassBudgetProps): ReactElement {
  const { max, className, testId, children } = props;
  const slotMax = useThemeSlot('glass.max');
  const limit = clampMax(max ?? slotMax);
  const containerRef = useRef<HTMLDivElement | null>(null);
  const managedRef = useRef<Set<Element>>(new Set<Element>());

  useLayoutEffect(() => {
    const container = containerRef.current;
    if (container === null) return undefined;
    const managed = managedRef.current;
    applyGlassBudget(container, limit, managed);
    if (typeof MutationObserver !== 'function') return (): void => clearManaged(managed);
    const observer = new MutationObserver(() => { applyGlassBudget(container, limit, managed); });
    observer.observe(container, { childList: true, subtree: true, attributes: true, attributeFilter: ['data-part', 'data-protected'] });
    return (): void => { observer.disconnect(); clearManaged(managed); };
  }, [limit]);

  return (
    <div ref={containerRef} data-testid={testId} data-fx-glass-budget={String(limit)} className={cn('contents', className)}>
      {children}
    </div>
  );
}
