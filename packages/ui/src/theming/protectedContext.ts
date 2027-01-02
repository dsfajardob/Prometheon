import { createContext, createElement, useContext } from 'react';
import type { Context, ReactElement, ReactNode } from 'react';
import { THEME_GUARDED_ANCHORS, THEME_GUARDED_SLOTS } from '@prometheon/contracts';
import type {
  ThemeAnnotationAnchor,
  ThemeProtectedLevel,
  ThemeSlotName,
} from '@prometheon/contracts';

export const ProtectedLevelContext: Context<ThemeProtectedLevel | null> =
  createContext<ThemeProtectedLevel | null>(null);

/**
 * Resets the React protection context to `null` for a scoped `ThemePreviewProvider` subtree
 * (APPEARANCE-02 follow-up). Active-pack `CompileScope::Root` CSS rules remain blocked by any
 * enclosing `[data-protected="locked"]` DOM attribute while previewed specimen controls receive
 * the previewed pack's runtime slots, icons, graph and terminal values.
 */
export function ResetProtectedLevel(props: { readonly children: ReactNode }): ReactElement {
  return createElement(ProtectedLevelContext.Provider, { value: null }, props.children);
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
