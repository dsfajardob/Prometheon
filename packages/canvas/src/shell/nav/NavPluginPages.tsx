import type { ReactElement } from 'react';
import { Dialog, DialogContent, useI18n } from '@prometheon/ui';
import { Puzzle } from 'lucide-react';
import { PluginSurfaceView } from '../../plugins/PluginSlotHost';
import { navItemClassName } from './navPageMeta';
import type { NavSectionProps } from './navPageMeta';
import { PLUGIN_PAGE_SCOPE } from './usePluginPageDialog';
import type { PluginPageDialog } from './usePluginPageDialog';

export interface NavPluginPagesProps extends NavSectionProps {
  readonly dialog: PluginPageDialog;
}

/** One place per page a plugin that is on declares; nothing with none installed. */
export function NavPluginPages(props: NavPluginPagesProps): ReactElement {
  const { compact, dialog } = props;
  return (
    <>
      {dialog.pages.map(({ entry, surface }) => (
        <button
          key={`${entry.manifest.plugin_id}/${surface.id}`}
          type="button"
          data-testid={`nav-item-plugin-${entry.manifest.plugin_id}-${surface.id}`}
          title={surface.title}
          onClick={(): void => { dialog.open(entry.manifest.plugin_id, surface.id); }}
          className={navItemClassName(props, false)}
        >
          <Puzzle className="h-4 w-4 shrink-0" aria-hidden="true" />
          {!compact ? <span className="truncate">{surface.title}</span> : null}
        </button>
      ))}
    </>
  );
}

/** The open plugin page, over the screen. A navigation that lists plugin pages draws it once. */
export function NavPluginPageDialog(props: { readonly dialog: PluginPageDialog }): ReactElement {
  const { dialog } = props;
  const { t } = useI18n();
  return (
    <Dialog open={dialog.shown !== undefined} onOpenChange={(open): void => { if (!open) dialog.close(); }}>
      <DialogContent ariaLabel={dialog.shown?.surface.title ?? t('shell.sidebar.pluginPage')} className="max-w-4xl overflow-y-auto p-6" testId="plugin-page">
        {dialog.shown !== undefined && dialog.host !== null ? (
          <PluginSurfaceView selected={dialog.shown} scope={PLUGIN_PAGE_SCOPE} host={dialog.host} unavailable={dialog.projectId === null ? t('shell.sidebar.pluginNeedsProject') : null} />
        ) : null}
      </DialogContent>
    </Dialog>
  );
}
