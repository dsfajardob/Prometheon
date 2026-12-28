import type { ReactElement } from 'react';
import { createPortal } from 'react-dom';
import type { ThemePartVariant } from '@prometheon/contracts';
import { Dialog, DialogContent, Icon, part, useI18n } from '@prometheon/ui';
import { PluginSurfaceView } from '../../plugins/PluginSlotHost';
import { navItemClassName, resolveNavLabelPlacement } from './navPageMeta';
import type { NavSectionProps } from './navPageMeta';
import { PLUGIN_PAGE_SCOPE } from './usePluginPageDialog';
import type { PluginPageDialog } from './usePluginPageDialog';

export interface NavPluginPagesProps extends NavSectionProps {
  readonly dialog: PluginPageDialog;
  /** Contract `nav-item` variant (`'sidebar'` by default; `'rail'` / `'dock'` / `'topbar'` for other nav models). */
  readonly itemVariant?: ThemePartVariant<'nav-item'> | undefined;
  /** Marks each rendered item as a `[` shortcut focus target (`data-nav-focus-target="true"`). */
  readonly focusTarget?: boolean | undefined;
}

/** One place per page a plugin that is on declares; nothing with none installed. */
export function NavPluginPages(props: NavPluginPagesProps): ReactElement {
  const { dialog, itemVariant = 'sidebar', focusTarget = false } = props;
  const placement = resolveNavLabelPlacement(props);
  const showLabel = placement !== 'none';
  return (
    <>
      {dialog.pages.map(({ entry, surface }) => {
        const isActive =
          dialog.shown?.entry.manifest.plugin_id === entry.manifest.plugin_id &&
          dialog.shown.surface.id === surface.id;
        return (
          <button
            key={`${entry.manifest.plugin_id}/${surface.id}`}
            type="button"
            {...part('nav-item', { variant: itemVariant, state: { current: isActive } })}
            {...(focusTarget ? { 'data-nav-focus-target': 'true' } : {})}
            data-testid={`nav-item-plugin-${entry.manifest.plugin_id}-${surface.id}`}
            title={surface.title}
            {...(!showLabel ? { 'aria-label': surface.title } : {})}
            {...(isActive ? { 'aria-current': 'page' as const } : {})}
            onClick={(): void => { dialog.open(entry.manifest.plugin_id, surface.id); }}
            className={navItemClassName(props, isActive)}
          >
            <Icon name="puzzle" className="h-4 w-4 shrink-0" aria-hidden="true" />
            {showLabel ? (
              <span className={placement === 'under' ? 'max-w-full truncate' : 'truncate'}>{surface.title}</span>
            ) : null}
          </button>
        );
      })}
    </>
  );
}

/** The open plugin page, over the screen. Portals to `document.body` so low-z nav shells never trap its modal layer. */
export function NavPluginPageDialog(props: { readonly dialog: PluginPageDialog }): ReactElement {
  const { dialog } = props;
  const { t } = useI18n();
  const content = (
    <Dialog open={dialog.shown !== undefined} onOpenChange={(open): void => { if (!open) dialog.close(); }}>
      <DialogContent ariaLabel={dialog.shown?.surface.title ?? t('shell.sidebar.pluginPage')} className="max-w-4xl overflow-y-auto px-6 pb-6 pt-12" testId="plugin-page">
        {dialog.shown !== undefined && dialog.host !== null ? (
          <PluginSurfaceView selected={dialog.shown} scope={PLUGIN_PAGE_SCOPE} host={dialog.host} unavailable={dialog.projectId === null ? t('shell.sidebar.pluginNeedsProject') : null} />
        ) : null}
      </DialogContent>
    </Dialog>
  );
  if (typeof document === 'undefined' || dialog.shown === undefined) return content;
  return createPortal(content, document.body);
}
