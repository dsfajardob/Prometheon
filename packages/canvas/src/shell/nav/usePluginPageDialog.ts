import { useMemo, useState } from 'react';
import type { PluginHostApi, PluginSurfaceScope, ProjectId, SelectedPluginSurface } from '@prometheon/contracts';
import { selectPluginSurfaces } from '@prometheon/contracts';
import { usePluginsStore, useProjectStore } from '@prometheon/domain';
import type { PluginsApiClient } from '@prometheon/domain';
import { resolveApiBaseUrl } from '../../origin';
import { defaultPluginsClient, pluginRows, usePluginScopes } from '../../plugins/AgentPluginsSection';
import { createPluginHostApi } from '../../plugins/PluginSlotHost';

/** Plugin pages are surfaces of the whole app. */
export const PLUGIN_PAGE_SCOPE: PluginSurfaceScope = { kind: 'app' };

/** The plugin pages a navigation lists and the one open over the screen. */
export interface PluginPageDialog {
  /** One entry per page a plugin that is on declares; none with nothing installed. */
  readonly pages: readonly SelectedPluginSurface[];
  /** The page open now, if any. */
  readonly shown: SelectedPluginSurface | undefined;
  /** What the open page reads and runs through; null while none is open. */
  readonly host: PluginHostApi | null;
  /** The open project; with none the page says it needs one. */
  readonly projectId: ProjectId | null;
  readonly open: (pluginId: string, surfaceId: string) => void;
  readonly close: () => void;
}

/**
 * The plugin page dialog's state, kept here so any navigation can list the pages and open one.
 * `pluginsClient` reads which plugins are on in the open project.
 */
export function usePluginPageDialog(pluginsClient: PluginsApiClient | undefined): PluginPageDialog {
  const activeProjectId = useProjectStore((state) => state.activeProjectId);
  // One entry per page a plugin that is on declares; none with nothing installed. A page reads
  // the open project's data, so with a project open it is listed by that project's choice.
  const installedPlugins = usePluginsStore((state) => state.installed);
  const resolvedPluginsClient = useMemo<PluginsApiClient>(() => pluginsClient ?? defaultPluginsClient(), [pluginsClient]);
  const anyPluginPage = installedPlugins.some((e) => (e.manifest.contributes?.surfaces ?? []).some((s) => s.slot === 'app_page'));
  const pageProjectId = anyPluginPage ? activeProjectId : null;
  const { entries: projectPluginScopes } = usePluginScopes(resolvedPluginsClient, pageProjectId);
  const pluginPages = useMemo(
    () => selectPluginSurfaces(
      pageProjectId === null ? installedPlugins.map((entry) => ({ entry }))
        : pluginRows(installedPlugins, projectPluginScopes).map(({ entry, scope }) => ({ entry, effective: scope.effective })),
      'app_page', PLUGIN_PAGE_SCOPE,
    ),
    [installedPlugins, pageProjectId, projectPluginScopes],
  );
  const pluginPagesLoading = pageProjectId !== null && projectPluginScopes === null;
  const [openPluginPage, setOpenPluginPage] = useState<{ readonly pluginId: string; readonly surfaceId: string } | null>(null);
  // A page belongs to the project it was opened in: switching project closes it, so it never
  // closes while the new project's answer loads and then reopens by itself.
  const [pageOpenedIn, setPageOpenedIn] = useState(activeProjectId);
  if (pageOpenedIn !== activeProjectId) {
    setPageOpenedIn(activeProjectId);
    setOpenPluginPage(null);
  }
  const shownPluginPage = pluginPages.find(
    (p) => p.entry.manifest.plugin_id === openPluginPage?.pluginId && p.surface.id === openPluginPage.surfaceId,
  );
  // A page whose plugin went off is closed, so turning the plugin on again does not reopen it.
  if (openPluginPage !== null && shownPluginPage === undefined && !pluginPagesLoading) setOpenPluginPage(null);
  const shownPluginId = shownPluginPage?.entry.manifest.plugin_id ?? null;
  const pluginPageHost = useMemo(
    () => (shownPluginId === null ? null : createPluginHostApi(resolveApiBaseUrl(), shownPluginId, activeProjectId, (surfaceId) => {
      setOpenPluginPage({ pluginId: shownPluginId, surfaceId });
    })),
    [shownPluginId, activeProjectId],
  );
  return {
    pages: pluginPages,
    shown: shownPluginPage,
    host: pluginPageHost,
    projectId: activeProjectId,
    open: (pluginId, surfaceId): void => { setOpenPluginPage({ pluginId, surfaceId }); },
    close: (): void => { setOpenPluginPage(null); },
  };
}
