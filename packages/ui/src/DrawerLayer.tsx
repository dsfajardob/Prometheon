import { createContext, useContext } from 'react';
import type { Context, ReactElement, ReactNode } from 'react';
import { createPortal } from 'react-dom';
import { cn } from './classNames';
import { useThemeSlot } from './theming/runtime';

/**
 * The element side drawers of the current screen are drawn into: the shell gives one inside its
 * main region (below the top bar, above the dock), and a screen with a header of its own (a
 * session) gives one below that header, beside its content. `null`: no host, the drawer is fixed
 * to the window's edge.
 */
export const DrawerHostContext: Context<HTMLElement | null> = createContext<HTMLElement | null>(null);

/**
 * The classes of a drawer host: it docks its newest drawer and hides the older ones until the
 * newer closes (Escape closes the newest first, DESIGN §5.5), and takes no room while empty.
 */
export const DRAWER_HOST_CLASS = 'flex min-h-0 empty:hidden [&>*:not(:last-child)]:hidden';

export interface DrawerLayerProps {
  readonly children: ReactNode;
  readonly testId?: string | undefined;
}

/**
 * Where a side drawer (`DrawerShell`) is placed: in the screen's drawer host, so it never hides the
 * app's top bar, the screen's own header or the dock; with no host, fixed to the window's edge on
 * the `inspector.side`.
 */
export function DrawerLayer(props: DrawerLayerProps): ReactElement {
  const host = useContext(DrawerHostContext);
  const side = useThemeSlot('inspector.side');
  const layer = (
    <div
      data-drawer-layer={host === null ? 'fixed' : 'hosted'}
      {...(props.testId !== undefined ? { 'data-testid': props.testId } : {})}
      className={cn(
        'flex h-full min-h-0 shrink-0',
        host === null && cn('fixed inset-y-0 z-40', side === 'left' ? 'left-0' : 'right-0'),
      )}
    >
      {props.children}
    </div>
  );
  return host === null ? layer : createPortal(layer, host);
}
