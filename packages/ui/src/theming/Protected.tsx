import { createContext, useCallback, useContext, useEffect, useRef, useState } from 'react';
import type { ReactElement, ReactNode } from 'react';
import { THEME_GUARDED_ANCHORS, THEME_GUARDED_SLOTS } from '@prometheon/contracts';
import type {
  ThemeAnnotationAnchor,
  ThemeProtectedLevel,
  ThemeSlotName,
} from '@prometheon/contracts';

const ProtectedLevelContext = createContext<ThemeProtectedLevel | null>(null);

/** A protected surface inside another keeps the stricter of the two levels. */
function stricter(
  outer: ThemeProtectedLevel | null,
  inner: ThemeProtectedLevel,
): ThemeProtectedLevel {
  return outer === 'locked' || inner === 'locked' ? 'locked' : 'guarded';
}

export interface ProtectedProps {
  /**
   * `locked`: always the built-in theme in the current mode (the third-party notices, the run
   * disclaimer, the theme's own keep-or-revert bar). `guarded`: the theme's colors and radius,
   * the host's fonts, and only what the contract's `guarded` block lists (destructive
   * confirmations, errors, human decisions, state strips).
   */
  readonly level: ThemeProtectedLevel;
  /**
   * The element that carries `data-protected`. It draws no box of its own (`display: contents`),
   * so wrapping a surface changes no layout. Use `span` inside phrasing content.
   */
  readonly as?: 'div' | 'span' | undefined;
  readonly children: ReactNode;
}

/**
 * Marks a trust or decision surface (C10, D-099). The compiled rules of every theme leave the
 * subtree out; the built-in stylesheet sets the tokens again on a locked one and the fonts again
 * on a guarded one. Nested inside another protected surface it takes the stricter level.
 */
export function Protected(props: ProtectedProps): ReactElement {
  const outer = useContext(ProtectedLevelContext);
  const level = stricter(outer, props.level);
  const Element = props.as ?? 'div';
  return (
    <ProtectedLevelContext.Provider value={level}>
      <Element data-protected={level} className="contents">
        {props.children}
      </Element>
    </ProtectedLevelContext.Provider>
  );
}

/** The level of the nearest protected surface around the caller, or `null` outside one. */
export function useProtectedLevel(): ThemeProtectedLevel | null {
  return useContext(ProtectedLevelContext);
}

/**
 * Whether a theme's value for a slot takes effect at this level: always outside a protected
 * surface, never in a locked one, and in a guarded one only when the contract's `guarded` block
 * lists the slot. Elsewhere the slot keeps its built-in value.
 */
export function slotFollowsTheme(
  level: ThemeProtectedLevel | null,
  slot: ThemeSlotName,
): boolean {
  switch (level) {
    case null:
      return true;
    case 'locked':
      return false;
    case 'guarded':
      return THEME_GUARDED_SLOTS.includes(slot);
    default:
      return level satisfies never;
  }
}

/** The same rule for a margin note: a guarded surface shows only the anchors `guarded` lists. */
export function anchorFollowsTheme(
  level: ThemeProtectedLevel | null,
  anchor: ThemeAnnotationAnchor,
): boolean {
  switch (level) {
    case null:
      return true;
    case 'locked':
      return false;
    case 'guarded':
      return THEME_GUARDED_ANCHORS.includes(anchor);
    default:
      return level satisfies never;
  }
}

/** How long a locked surface's confirming button ignores clicks and keys after it opens. */
export const ARMED_CONFIRM_DELAY_MS: number = 800;

export interface ArmedConfirm {
  /** False for the first `ARMED_CONFIRM_DELAY_MS` after the surface opened. */
  readonly armed: boolean;
  /**
   * Wraps the confirming action (a click, a key or a submit handler). Until the button is armed a
   * call does nothing and its event's default action is prevented, so a click that was already on
   * its way when the dialog appeared confirms nothing.
   */
  readonly guard: <A extends readonly unknown[]>(
    action: (...args: A) => void,
  ) => (...args: A) => void;
}

interface Cancelable {
  preventDefault(): void;
}

function isCancelable(value: unknown): value is Cancelable {
  return (
    typeof value === 'object' &&
    value !== null &&
    'preventDefault' in value &&
    typeof value.preventDefault === 'function'
  );
}

/**
 * Arms a locked surface's confirming button late (§4.3): it ignores clicks and key presses for
 * its first 800 ms, under every theme. Pass `open` when the caller stays mounted while the
 * surface closes, so each opening waits again. The button never takes the first focus: the
 * surface starts on Cancel (`autoFocus`).
 *
 * ```tsx
 * const { guard } = useArmedConfirm(open);
 * <Button autoFocus onClick={cancel}>Cancel</Button>
 * <Button variant="primary" onClick={guard(install)}>Install</Button>
 * ```
 */
export function useArmedConfirm(open: boolean = true): ArmedConfirm {
  const armedRef = useRef(false);
  const [armed, setArmed] = useState(false);

  useEffect(() => {
    if (!open) {
      return undefined;
    }
    const timer = window.setTimeout(() => {
      armedRef.current = true;
      setArmed(true);
    }, ARMED_CONFIRM_DELAY_MS);
    // Closing disarms, so the next opening waits again.
    return (): void => {
      window.clearTimeout(timer);
      armedRef.current = false;
      setArmed(false);
    };
  }, [open]);

  const guard = useCallback(
    <A extends readonly unknown[]>(action: (...args: A) => void) =>
      (...args: A): void => {
        if (armedRef.current) {
          action(...args);
          return;
        }
        const event = args[0];
        if (isCancelable(event)) {
          event.preventDefault();
        }
      },
    [],
  );

  return { armed: open && armed, guard };
}
