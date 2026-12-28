import type {
  ThemePartKind,
  ThemePartName,
  ThemePartSize,
  ThemePartState,
  ThemePartStatus,
  ThemePartTone,
  ThemePartVariant,
} from '@prometheon/contracts';

/**
 * The states `part()` writes into `data-state`: one name, a list of names, or a map from a name
 * to whether it holds now. A part the contract gives no states takes none.
 */
export type PartStateFacet<P extends ThemePartName> = [ThemePartState<P>] extends [never]
  ? never
  :
      | ThemePartState<P>
      | readonly ThemePartState<P>[]
      | { readonly [S in ThemePartState<P>]?: boolean | undefined };

/**
 * What a part is and how it stands, each facet limited to what the contract lists for the part
 * `P`. A facet the part does not have only takes `undefined`.
 */
export interface PartFacets<P extends ThemePartName> {
  readonly variant?: ThemePartVariant<P> | undefined;
  readonly size?: ThemePartSize<P> | undefined;
  readonly tone?: ThemePartTone<P> | undefined;
  readonly kind?: ThemePartKind<P> | undefined;
  /**
   * States the browser cannot see (`attention`, `dragging`, `drop-target`, `ran`, …). A state the
   * browser knows is better left to its own form (`:hover`, `:disabled`, `aria-selected`, …),
   * which a theme's state rule matches as well.
   */
  readonly state?: PartStateFacet<P> | undefined;
  /** The run status, written to `data-status`. */
  readonly status?: ThemePartStatus<P> | undefined;
}

/** The data attributes `part()` returns, to spread on the element that is the part. */
export interface PartAttributes<P extends ThemePartName = ThemePartName> {
  readonly 'data-part': P;
  readonly 'data-variant'?: ThemePartVariant<P>;
  readonly 'data-size'?: ThemePartSize<P>;
  readonly 'data-tone'?: ThemePartTone<P>;
  readonly 'data-kind'?: ThemePartKind<P>;
  /** The states that hold, separated by spaces. */
  readonly 'data-state'?: string;
  readonly 'data-status'?: ThemePartStatus<P>;
}

type StateMap = { readonly [state: string]: boolean | undefined };

function isStateList(states: readonly string[] | StateMap): states is readonly string[] {
  return Array.isArray(states);
}

function stateText(states: string | readonly string[] | StateMap): string {
  if (typeof states === 'string') {
    return states;
  }
  const held = isStateList(states)
    ? states
    : Object.entries(states)
        .filter(([, holds]) => holds === true)
        .map(([state]) => state);
  return held.join(' ');
}

/**
 * Names the element as a part of the theme contract (C3, C4), so a theme can style it by name:
 *
 * ```tsx
 * <button {...part('button', { variant: 'primary', size: 'md' })} className={…}>
 * ```
 *
 * The part and every facet are typed by the generated contract: an unknown part, or a variant,
 * size, tone, kind, state or status the part does not have, does not compile. Nothing is written
 * for a facet left out, and no class changes.
 */
export function part<P extends ThemePartName>(
  name: P,
  facets?: NoInfer<PartFacets<P>>,
): PartAttributes<P> {
  if (facets === undefined) {
    return { 'data-part': name };
  }
  const { variant, size, tone, kind, state, status } = facets;
  const states = state === undefined ? '' : stateText(state);
  return {
    'data-part': name,
    ...(variant !== undefined ? { 'data-variant': variant } : {}),
    ...(size !== undefined ? { 'data-size': size } : {}),
    ...(tone !== undefined ? { 'data-tone': tone } : {}),
    ...(kind !== undefined ? { 'data-kind': kind } : {}),
    ...(states !== '' ? { 'data-state': states } : {}),
    ...(status !== undefined ? { 'data-status': status } : {}),
  };
}
