import type { ReactElement, ReactNode } from 'react';
import { useThemeSlot } from '@prometheon/ui';
import { AppSidebar, SIDEBAR_TOGGLE_ID, toggleSidebarFromKeyboard } from '../../AppSidebar';
import type { AppSidebarProps } from '../../AppSidebar';
import { AppContextBar } from './AppContextBar';
import { APP_DOCK_IMPLEMENTED, AppDock } from './AppDock';
import { APP_RAIL_IMPLEMENTED, AppRail } from './AppRail';
import { AppTopbar } from './AppTopbar';

export type AppNavProps = AppSidebarProps;

export interface AppNavRegions {
  readonly top?: ReactNode | undefined;
  readonly nav?: ReactNode | undefined;
  readonly floatBottom?: ReactNode | undefined;
}

/** Picks the active navigation component by `useThemeSlot('nav.model')`. */
export function AppNav(props: AppNavProps): ReactElement {
  const navModel = useThemeSlot('nav.model');
  switch (navModel) {
    case 'sidebar': return <AppSidebar {...props} />;
    case 'topbar': return <AppTopbar {...props} />;
    case 'rail': return <AppRail {...props} />;
    case 'dock': return <AppDock {...props} />;
    default: return navModel satisfies never;
  }
}

/** Maps `nav.model` to `ShellLayout` regions (`top`, `nav`, `floatBottom`). */
export function useAppNavRegions(chromeless: boolean, props: AppNavProps): AppNavRegions {
  const navModel = useThemeSlot('nav.model');
  if (chromeless) return {};
  switch (navModel) {
    case 'sidebar': return { nav: <AppSidebar {...props} /> };
    case 'topbar': return { top: <AppTopbar {...props} /> };
    case 'rail':
      return APP_RAIL_IMPLEMENTED
        ? { top: <AppContextBar {...props} hideStop />, nav: <AppRail {...props} /> }
        : { top: <AppRail {...props} /> };
    case 'dock':
      return APP_DOCK_IMPLEMENTED
        ? { top: <AppContextBar {...props} />, floatBottom: <AppDock {...props} /> }
        : { top: <AppDock {...props} /> };
    default: return navModel satisfies never;
  }
}

/** `[` shortcut: folds the sidebar when mounted, else moves focus to the active nav place. */
export function triggerNavFromKeyboard(): void {
  if (document.getElementById(SIDEBAR_TOGGLE_ID) !== null) {
    toggleSidebarFromKeyboard();
    return;
  }
  const target =
    document.querySelector<HTMLElement>('[data-nav-focus-target="true"][aria-current="page"]') ??
    document.querySelector<HTMLElement>('[data-nav-focus-target="true"][data-has-current="true"]') ??
    document.querySelector<HTMLElement>('[data-nav-focus-target="true"]');
  if (target !== null) { target.focus(); return; }
  toggleSidebarFromKeyboard();
}
