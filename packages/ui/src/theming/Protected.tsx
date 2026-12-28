import {
  cloneElement,
  createContext,
  isValidElement,
  useCallback,
  useContext,
  useEffect,
  useRef,
  useState,
} from 'react';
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

interface ProtectedLevelProps {
  /**
   * `locked`: always the built-in theme in the current mode (the third-party notices, the run
   * disclaimer, the theme's own keep-or-revert bar). `guarded`: the theme's colors and radius,
   * the host's fonts, and only what the contract's `guarded` block lists (destructive
   * confirmations, errors, human decisions, state strips).
   */
  readonly level: ThemeProtectedLevel;
}

/** The default: no element of its own. `data-protected` goes on the one child. */
export interface ProtectedOnChildProps extends ProtectedLevelProps {
  readonly as?: undefined;
  readonly className?: undefined;
  /**
   * The surface's own root, a DOM element (`<div role="alert" …>`, `<section …>`). It stays where
   * it is in the page, so its margins, its place in a `space-y-*` or `divide-y` parent and its
   * ref are untouched. Another `<Protected>` is accepted too. A component or a fragment is
   * refused, because nothing makes it pass `data-protected` on to the page.
   */
  readonly children: ReactElement<{ readonly 'data-protected'?: ThemeProtectedLevel }>;
}

/**
 * The opt-in: an element of its own around the surface, for a surface that is a component or a
 * fragment. With a `className` it is a real box the caller lays out. Without one it draws no box
 * (`display: contents`), which is free of layout only where its parent places children by `gap`
 * (flex or grid), as a fixed overlay, or as the only child. It is not free in a `space-y-*` or
 * `divide-y` parent: the parent's margin or line lands on the box-less wrapper and is lost. Put it
 * inside a dialog's open gate, never around a component that renders nothing while closed, which
 * would leave an empty element behind as the parent's last child.
 */
export interface ProtectedWrapperProps extends ProtectedLevelProps {
  readonly as: 'div' | 'span' | 'section';
  readonly className?: string | undefined;
  readonly children?: ReactNode;
}

export type ProtectedProps = ProtectedOnChildProps | ProtectedWrapperProps;

function marked(props: ProtectedProps, level: ThemeProtectedLevel): ReactElement {
  if (props.as !== undefined) {
    const Element = props.as;
    return (
      <Element data-protected={level} className={props.className ?? 'contents'}>
        {props.children}
      </Element>
    );
  }
  const child: unknown = props.children;
  if (!isValidElement<{ readonly 'data-protected'?: ThemeProtectedLevel }>(child)) {
    throw new Error('<Protected> takes one element as its child, or `as` for a wrapper.');
  }
  if (child.type === Protected) {
    return child; // it marks its own child, at the stricter level it reads from this one
  }
  if (typeof child.type !== 'string') {
    throw new Error(
      '<Protected> marks its child, which must be a DOM element: a component or a fragment may drop data-protected. Put <Protected> on the element inside it, or pass `as` for a wrapper.',
    );
  }
  return cloneElement(child, { 'data-protected': level });
}

/**
 * Marks a trust or decision surface (C10, D-099). The compiled rules of every theme leave the
 * subtree out; the built-in stylesheet sets the tokens again on a locked one and the fonts again
 * on a guarded one. Nested inside another protected surface it takes the stricter level.
 *
 * ```tsx
 * <Protected level="guarded">
 *   <div role="alert" className="rounded-lg border …">…</div>
 * </Protected>
 * ```
 */
export function Protected(props: ProtectedProps): ReactElement {
  const outer = useContext(ProtectedLevelContext);
  const level = stricter(outer, props.level);
  return (
    <ProtectedLevelContext.Provider value={level}>{marked(props, level)}</ProtectedLevelContext.Provider>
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

/** How long a locked surface's confirming control ignores activation once it is on screen. */
export const ARMED_CONFIRM_DELAY_MS: number = 800;

/**
 * Whether the confirming control is on screen: `false` or `null` while it is not, any other value
 * while it is. A change of value starts the count again, so a key (the id or hash of what the
 * control confirms) also makes a new subject wait.
 */
export type ConfirmOnScreen = boolean | string | number | null;

export interface ArmedConfirm {
  /** False until the control has been on screen for `ARMED_CONFIRM_DELAY_MS`. */
  readonly armed: boolean;
  /**
   * Wraps the confirming action (a click, submit or key handler). Until the control is armed an
   * activation does nothing and its default action is prevented: a click, a submit, and the keys
   * Enter and Space. Any other key (Tab, Escape, typing) reaches the action as usual.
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

/** The keys that press a focused button. */
const ACTIVATION_KEYS: ReadonlySet<string> = new Set(['Enter', ' ']);

/** A key event of a key that does not activate: it passes an unarmed guard untouched. */
function isOtherKey(value: unknown): boolean {
  return (
    typeof value === 'object' &&
    value !== null &&
    'key' in value &&
    typeof value.key === 'string' &&
    !ACTIVATION_KEYS.has(value.key)
  );
}

/**
 * Arms a locked surface's confirming control late (§4.3): it ignores clicks, Enter and Space for
 * its first 800 ms on screen, under every theme. The count starts when `onScreen` turns on (or
 * changes), not when the caller mounts: a dialog that shows Preview first and puts Install in its
 * place passes whether Install is shown, so a double click on Preview cannot install. Never pass
 * the dialog's own open state when the control comes later; a caller that stays mounted while the
 * dialog closes folds it in (`open ? preview : null`), so each opening waits again. The control
 * never takes the first focus: the surface starts on Cancel (`autoFocus`).
 *
 * ```tsx
 * const { guard } = useArmedConfirm(preview !== null && ok);
 * <Button autoFocus onClick={cancel}>Cancel</Button>
 * {preview === null
 *   ? <Button onClick={look}>Preview</Button>
 *   : <Button variant="primary" onClick={guard(install)}>Install</Button>}
 * ```
 */
export function useArmedConfirm(onScreen: ConfirmOnScreen): ArmedConfirm {
  const armedRef = useRef(false);
  const [armedFor, setArmedFor] = useState<ConfirmOnScreen>(null);
  const shown = onScreen !== false && onScreen !== null;

  useEffect(() => {
    if (onScreen === false || onScreen === null) {
      return undefined;
    }
    const timer = window.setTimeout(() => {
      armedRef.current = true;
      setArmedFor(onScreen);
    }, ARMED_CONFIRM_DELAY_MS);
    // Leaving the screen, or a new subject, disarms, so the next showing waits again.
    return (): void => {
      window.clearTimeout(timer);
      armedRef.current = false;
      setArmedFor(null);
    };
  }, [onScreen]);

  const guard = useCallback(
    <A extends readonly unknown[]>(action: (...args: A) => void) =>
      (...args: A): void => {
        const event = args[0];
        if (armedRef.current || isOtherKey(event)) {
          action(...args);
          return;
        }
        if (isCancelable(event)) {
          event.preventDefault();
        }
      },
    [],
  );

  return { armed: shown && Object.is(armedFor, onScreen), guard };
}
