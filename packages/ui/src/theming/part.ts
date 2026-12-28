import type {
  ThemePartKind,
  ThemePartName,
  ThemePartSize,
  ThemePartState,
  ThemePartStatus,
  ThemePartTone,
  ThemePartVariant,
} from '@prometheon/contracts';

/** The names each facet of the part `P` may take. */
interface PartFacetNames<P extends ThemePartName> {
  readonly variant: ThemePartVariant<P>;
  readonly size: ThemePartSize<P>;
  readonly tone: ThemePartTone<P>;
  readonly kind: ThemePartKind<P>;
  readonly state: ThemePartState<P>;
  readonly status: ThemePartStatus<P>;
}

/**
 * The names of one facet that every member of `P` takes: for a single part its own names, for a
 * name typed as a union only the names all its members share (`never` if one has none).
 */
type SharedNames<P extends ThemePartName, F extends keyof PartFacetNames<ThemePartName>> = [
  P extends ThemePartName ? (names: PartFacetNames<P>[F]) => void : never,
] extends [(names: infer N extends string) => void]
  ? N
  : never;

/**
 * The states `part()` writes into `data-state`: one name, a list of names, or a map from a name
 * to whether it holds now. A part the contract gives no states takes none.
 */
export type PartStateFacet<P extends ThemePartName> = [SharedNames<P, 'state'>] extends [never]
  ? never
  :
      | SharedNames<P, 'state'>
      | readonly SharedNames<P, 'state'>[]
      | { readonly [S in SharedNames<P, 'state'>]?: boolean | undefined };

/**
 * What a part is and how it stands, each facet limited to what the contract lists for the part
 * `P`. A facet the part does not have only takes `undefined`. For a name typed as a union, only
 * what every member takes, so a helper that picks between two parts cannot write a facet one of
 * them lacks.
 */
export interface PartFacets<P extends ThemePartName> {
  readonly variant?: SharedNames<P, 'variant'> | undefined;
  readonly size?: SharedNames<P, 'size'> | undefined;
  readonly tone?: SharedNames<P, 'tone'> | undefined;
  readonly kind?: SharedNames<P, 'kind'> | undefined;
  /**
   * States the browser cannot see (`attention`, `dragging`, `drop-target`, `ran`, …). A state the
   * browser knows is better left to its own form (`:hover`, `:disabled`, `aria-selected`, …),
   * which a theme's state rule matches as well.
   */
  readonly state?: PartStateFacet<P> | undefined;
  /** The run status, written to `data-status`. */
  readonly status?: SharedNames<P, 'status'> | undefined;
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

/** Any facet of any part: what the implementation reads, once the signature has checked it. */
interface AnyPartFacets {
  readonly variant?: ThemePartVariant<ThemePartName> | undefined;
  readonly size?: ThemePartSize<ThemePartName> | undefined;
  readonly tone?: ThemePartTone<ThemePartName> | undefined;
  readonly kind?: ThemePartKind<ThemePartName> | undefined;
  readonly state?: string | readonly string[] | StateMap | undefined;
  readonly status?: ThemePartStatus<ThemePartName> | undefined;
}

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
): PartAttributes<P>;
export function part(name: ThemePartName, facets?: AnyPartFacets): PartAttributes {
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
