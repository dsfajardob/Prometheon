import { useId, useLayoutEffect, useState } from 'react';
import type { ReactElement, RefObject } from 'react';
import type { CardDependencyEdge, SessionCard } from '@prometheon/contracts';

/** The dependencies the cards declare themselves: what the Board walks, as it reads no plan. */
export function cardEdges(cards: readonly SessionCard[]): CardDependencyEdge[] {
  return cards.flatMap((c) => c.depends_on_codes.map((p) => ({ prerequisite_code: p, card_code: c.code })));
}

/** Every card `code` waits for, or every card that waits for it, directly or through other cards. */
export function walkEdges(edges: readonly CardDependencyEdge[], code: string, way: 'prerequisites' | 'dependents'): Set<string> {
  const seen = new Set<string>();
  const todo = [code];
  for (let at = todo.pop(); at !== undefined; at = todo.pop()) {
    for (const e of edges) {
      const [from, to] = way === 'prerequisites' ? [e.card_code, e.prerequisite_code] : [e.prerequisite_code, e.card_code];
      if (from === at && !seen.has(to)) { seen.add(to); todo.push(to); }
    }
  }
  return seen;
}

export type HoverMark = 'related' | 'dimmed';
export const HOVER_CLASS: Record<HoverMark | 'none', string> = { related: 'ring-1 ring-edge-active', dimmed: 'opacity-50', none: '' };

/**
 * The hover highlight Plan and Board share: the hovered card, what it waits for and what waits
 * for it are related, every other card is dimmed; nothing is marked while no card is hovered.
 */
export function hoverMarks(edges: readonly CardDependencyEdge[], hovered: string | null): (code: string) => HoverMark | undefined {
  if (hovered === null) return () => undefined;
  const related = new Set([hovered, ...walkEdges(edges, hovered, 'prerequisites'), ...walkEdges(edges, hovered, 'dependents')]);
  return (code) => (related.has(code) ? 'related' : 'dimmed');
}

export interface PlanDependencyOverlayProps {
  /** The box the cards (marked `data-plan-code`) are laid out in; the arrows are drawn over it. */
  readonly containerRef: RefObject<HTMLDivElement | null>;
  readonly edges: readonly CardDependencyEdge[];
  /** Changes whenever the cards are laid out another way without the box changing size. */
  readonly layoutKey: string;
  readonly isHighlighted: (edge: CardDependencyEdge) => boolean;
  /** Only a dependency of a Backlog card may be removed. */
  readonly isRemovable: (edge: CardDependencyEdge) => boolean;
  readonly onRemove: (edge: CardDependencyEdge) => void;
}

interface DrawnArrow { readonly edge: CardDependencyEdge; readonly d: string }

/** One arrow per dependency, from the card that goes first to the card that waits for it. */
export function PlanDependencyOverlay(props: PlanDependencyOverlayProps): ReactElement {
  const { containerRef, edges, layoutKey, isHighlighted, isRemovable, onRemove } = props;
  const markerId = useId();
  const [measured, setMeasured] = useState<{ readonly layoutKey: string; readonly arrows: readonly DrawnArrow[] }>({
    layoutKey,
    arrows: [],
  });
  const arrows = measured.arrows;

  useLayoutEffect(() => {
    const box = containerRef.current;
    if (box === null) return undefined;
    const measure = (): void => {
      const origin = box.getBoundingClientRect();
      const rects = new Map<string, DOMRect>();
      box.querySelectorAll<HTMLElement>('[data-plan-code]').forEach((el) => {
        if (el.dataset['planCode'] !== undefined) rects.set(el.dataset['planCode'], el.getBoundingClientRect());
      });
      const next: DrawnArrow[] = edges.flatMap((edge) => {
        const from = rects.get(edge.prerequisite_code);
        const to = rects.get(edge.card_code);
        if (from === undefined || to === undefined) return [];
        const x1 = from.right - origin.left;
        const y1 = from.top + from.height / 2 - origin.top;
        const x2 = to.left - origin.left;
        const y2 = to.top + to.height / 2 - origin.top;
        const bend = Math.max(24, Math.abs(x2 - x1) / 2);
        return [{ edge, d: `M ${String(x1)} ${String(y1)} C ${String(x1 + bend)} ${String(y1)}, ${String(x2 - bend)} ${String(y2)}, ${String(x2)} ${String(y2)}` }];
      });
      setMeasured({ layoutKey, arrows: next });
    };
    measure();
    // The cards move when the box changes size (a lane grows, cards are grouped another way).
    if (typeof ResizeObserver === 'undefined') return undefined;
    const observer = new ResizeObserver(measure);
    observer.observe(box);
    return (): void => { observer.disconnect(); };
  }, [containerRef, edges, layoutKey]);

  return (
    <svg data-testid="plan-arrows" className="pointer-events-none absolute inset-0 size-full overflow-visible">
      <defs>
        {(['default', 'active'] as const).map((tone) => (
          <marker key={tone} id={`${markerId}-${tone}`} viewBox="0 0 8 8" refX="7" refY="4" markerWidth="6" markerHeight="6" orient="auto">
            <path d="M0 0 L8 4 L0 8 z" className={tone === 'active' ? 'fill-edge-active' : 'fill-edge-default'} />
          </marker>
        ))}
      </defs>
      {arrows.map(({ edge, d }) => {
        const key = `${edge.prerequisite_code}-${edge.card_code}`;
        const on = isHighlighted(edge);
        return (
          <g key={key} className="group">
            <path d={d} data-testid={`plan-arrow-${key}`} data-highlighted={on ? 'true' : undefined} markerEnd={`url(#${markerId}-${on ? 'active' : 'default'})`}
              className={`fill-none stroke-[1.5px] transition-colors ${on ? 'stroke-edge-active' : 'stroke-edge-default group-hover:stroke-edge-hover'}`} />
            {isRemovable(edge) ? (
              <path d={d} role="button" aria-label={`Remove: ${edge.card_code} waits for ${edge.prerequisite_code}`} data-testid={`plan-arrow-remove-${key}`}
                className="pointer-events-auto cursor-pointer fill-none stroke-transparent stroke-[10px]" onClick={() => { onRemove(edge); }}>
                <title>{`${edge.card_code} waits for ${edge.prerequisite_code}. Click to remove.`}</title>
              </path>
            ) : null}
          </g>
        );
      })}
    </svg>
  );
}
