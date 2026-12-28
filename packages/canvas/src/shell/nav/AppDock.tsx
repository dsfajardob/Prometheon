import type { ReactElement } from 'react';
import type { AppSidebarProps } from '../../AppSidebar';
import { AppTopbar } from './AppTopbar';

/** Flipped to `true` by NAV-04 when `AppDock` replaces this placeholder with the bottom dock. */
export const APP_DOCK_IMPLEMENTED: boolean = false;

/** Placeholder `dock` navigation: renders `AppTopbar` until NAV-04 fills this file. */
export function AppDock(props: AppSidebarProps): ReactElement {
  return <AppTopbar {...props} />;
}
