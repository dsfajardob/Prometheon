import type { ReactElement } from 'react';
import type { AppSidebarProps } from '../../AppSidebar';
import { AppTopbar } from './AppTopbar';

/** Flipped to `true` by NAV-05 when `AppRail` replaces this placeholder with the side rail. */
export const APP_RAIL_IMPLEMENTED: boolean = false;

/** Placeholder `rail` navigation: renders `AppTopbar` until NAV-05 fills this file. */
export function AppRail(props: AppSidebarProps): ReactElement {
  return <AppTopbar {...props} />;
}
