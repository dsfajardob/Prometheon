import { Suspense, createContext, lazy, useEffect, useMemo, useRef, useState } from 'react';
import type { ComponentType, Context, LazyExoticComponent, ReactElement } from 'react';
import type {
  BrowseDirectoryResponse, CheckDirectoryResponse, HarnessOverview, PluginRegistry,
  SettingsSectionPlugin, SettingsSectionProps,
} from '@prometheon/contracts';
import { createEnvironmentApiClient, useNavigationStore, useProjectStore } from '@prometheon/domain';
import type {
  CatalogApiClient, EnvironmentApiClient, HarnessConfigApiClient, PlansApiClient, RetentionApiClient, SettingsApiClient, Spec002ApiClient, Spec003ApiClient, StorageApiClient, WorkerApiClient,
} from '@prometheon/domain';
import {
  AlertDialog, AlertDialogContent, AlertDialogDescription, AlertDialogFooter,
  AlertDialogHeader, AlertDialogTitle, Button, Input, PageContainer, PageHeader, Skeleton, cn, formatNumber, part, useI18n,
} from '@prometheon/ui';
import { resolveApiBaseUrl } from '../origin';
import { searchSettings } from './settingsSearch';

/** The clients and folder callbacks the host holds; sections read them from `SettingsClientsContext`. */
export interface SettingsClients {
  readonly harnesses?: readonly HarnessOverview[] | undefined;
  /** The daemon's worker client. Without one only sections that need none are listed and nothing is fetched. */
  readonly workerClient?: WorkerApiClient | null | undefined;
  readonly storageClient?: StorageApiClient | null | undefined;
  readonly catalogClient?: CatalogApiClient | null | undefined;
  /** Re-detects the installed CLIs; without one nothing offers to check again. */
  readonly harnessClient?: HarnessConfigApiClient | undefined;
  /** What each CLI declares about the run environment; with a worker client and none given, the daemon's. */
  readonly environmentClient?: Pick<EnvironmentApiClient, 'getHarnessFacts'> | undefined;
  readonly spec003Client?: Pick<Spec003ApiClient, 'getGeneralSettings' | 'updateGeneralSettings'> | undefined;
  /** Opens a project from the Projects section; without one its rows only list the projects. */
  readonly spec002Client?: Spec002ApiClient | undefined;
  /** Reads and saves who answers a session's chat (Orchestrator); without one that section only shows. */
  readonly settingsApiClient?: SettingsApiClient | undefined;
  /** Plan prices, plan worth, model prices; with a worker client and none given, the daemon's. */
  readonly plansClient?: PlansApiClient | undefined;
  /** Recently Deleted and the blob cleanup; with a storage client and none given, the daemon's. */
  readonly retentionClient?: RetentionApiClient | undefined;
  readonly onBrowseDirectory?: ((path?: string, includeHidden?: boolean) => Promise<BrowseDirectoryResponse>) | undefined;
  readonly onCheckDirectory?: ((path: string) => Promise<CheckDirectoryResponse>) | undefined;
  readonly onCreateDirectory?: ((parentPath: string, name: string) => Promise<BrowseDirectoryResponse>) | undefined;
}

export const SettingsClientsContext: Context<SettingsClients> = createContext<SettingsClients>({});

export interface SettingsPageProps extends SettingsClients {
  readonly registry: PluginRegistry;
}

const lazySectionCache = new WeakMap<SettingsSectionPlugin, LazyExoticComponent<ComponentType<SettingsSectionProps>>>();

function getLazySection(plugin: SettingsSectionPlugin): LazyExoticComponent<ComponentType<SettingsSectionProps>> {
  const cached = lazySectionCache.get(plugin);
  if (cached !== undefined) return cached;
  const created = lazy(() => plugin.loadComponent());
  lazySectionCache.set(plugin, created);
  return created;
}

function SectionSlot(props: { readonly Component: ComponentType<SettingsSectionProps>; readonly sectionProps: SettingsSectionProps }): ReactElement {
  const { Component, sectionProps } = props;
  return <Component {...sectionProps} />;
}

const LIST_ITEM = 'rounded-md px-2 py-1.5 text-left text-sm transition-colors outline-none focus-visible:ring-2 focus-visible:ring-ring';

export function SettingsPage(props: SettingsPageProps): ReactElement {
  const { registry, harnesses, workerClient, storageClient, catalogClient, harnessClient, spec003Client, spec002Client, settingsApiClient, onBrowseDirectory, onCheckDirectory, onCreateDirectory } = props;
  const environmentClient = useMemo(
    () => props.environmentClient ?? (workerClient != null ? createEnvironmentApiClient(resolveApiBaseUrl()) : undefined),
    [props.environmentClient, workerClient],
  );
  const clients = useMemo<SettingsClients>(
    () => ({ harnesses, workerClient, storageClient, catalogClient, harnessClient, environmentClient, spec003Client, spec002Client, settingsApiClient, onBrowseDirectory, onCheckDirectory, onCreateDirectory }),
    [harnesses, workerClient, storageClient, catalogClient, harnessClient, environmentClient, spec003Client, spec002Client, settingsApiClient, onBrowseDirectory, onCheckDirectory, onCreateDirectory],
  );
  const activeProjectId = useProjectStore((s) => s.activeProjectId);
  const requestedId = useNavigationStore((s) => s.settingsSectionId);
  const hasDaemon = workerClient != null;
  const sections = useMemo(
    () =>
      registry
        .listSettingsSections()
        .filter((section) => section.isAvailable?.({ hasDaemon, activeProjectId }) ?? true),
    [registry, hasDaemon, activeProjectId],
  );
  const open = sections.find((section) => section.id === requestedId) ?? sections[0];

  const [query, setQuery] = useState<string>('');
  const [focusedEntryId, setFocusedEntryId] = useState<string | null>(null);
  const [dirty, setDirty] = useState<boolean>(false);
  const [pendingLeave, setPendingLeave] = useState<(() => void) | null>(null);
  /** A section-level hit was chosen: its nav button takes focus once the list is back. */
  const focusNavId = useRef<string | null>(null);
  const navRef = useRef<HTMLElement>(null);
  // Section and row labels read the catalog when shown; the hook re-renders them on a language change.
  const { t, locale } = useI18n();
  const hits = useMemo(() => searchSettings(sections, query), [sections, query]);
  const searching = query.trim() !== '';

  useEffect((): void => {
    const target = focusNavId.current;
    if (target === null || searching) return;
    focusNavId.current = null;
    const buttons = navRef.current?.querySelectorAll<HTMLButtonElement>('[data-section-nav]') ?? [];
    Array.from(buttons).find((button) => button.dataset['sectionNav'] === target)?.focus();
  }, [searching]);

  useEffect((): (() => void) => {
    const nav = useNavigationStore.getState();
    if (!dirty) { nav.setBeforeLeaveGuard(null); return (): void => {}; }
    nav.setBeforeLeaveGuard((proceed: () => void): boolean => { setPendingLeave(() => proceed); return false; });
    const onBeforeUnload = (e: BeforeUnloadEvent): void => { e.preventDefault(); e.returnValue = ''; };
    window.addEventListener('beforeunload', onBeforeUnload);
    return (): void => { useNavigationStore.getState().setBeforeLeaveGuard(null); window.removeEventListener('beforeunload', onBeforeUnload); };
  }, [dirty]);

  const openSection = (sectionId: string, entryId: string | null): void => {
    setQuery('');
    const go = (): void => {
      setFocusedEntryId(entryId);
      if (entryId === null) focusNavId.current = sectionId;
      if (sectionId === open?.id) return;
      setDirty(false);
      useNavigationStore.getState().openSettings(sectionId);
    };
    if (dirty && sectionId !== open?.id) setPendingLeave(() => go); else go();
  };

  const Section = open === undefined ? null : getLazySection(open);

  return (
    <div data-testid="page-settings" className="min-h-0 flex-1 overflow-y-auto text-foreground">
      <PageContainer width="default">
        <PageHeader title={t('shell.page.settings')} titleTestId="settings-page-title" />
        <div className="grid grid-cols-[13rem_minmax(0,1fr)] items-start gap-10">
          <nav ref={navRef} aria-label={t('settings.sections')} className="flex flex-col gap-3">
            <Input
              type="search" value={query} placeholder={t('settings.search')} ariaLabel={t('settings.search')} testId="settings-search"
              onChange={(e): void => { setQuery(e.currentTarget.value); }}
              onKeyDown={(e): void => { if (e.key === 'Escape') { e.stopPropagation(); setQuery(''); } }}
            />
            <p
              role="status" aria-live="polite" data-testid="settings-search-status"
              className={searching && hits.length === 0 ? 'px-2 text-xs text-muted-foreground' : 'sr-only'}
            >
              {!searching ? '' : hits.length === 0 ? t('settings.noMatch') : t(hits.length === 1 ? 'settings.found.one' : 'settings.found.other', { n: formatNumber(hits.length, locale) })}
            </p>
            {searching ? (
              <ul className="flex flex-col gap-0.5" data-testid="settings-search-results">
                {hits.map((hit) => (
                  <li key={`${hit.sectionId}:${hit.entryId ?? ''}`}>
                    <button
                      {...part('nav-item', { variant: 'sidebar' })}
                      type="button" className={cn(LIST_ITEM, 'flex w-full flex-col text-foreground hover:text-primary')}
                      data-testid={`settings-search-hit-${hit.sectionId}-${hit.entryId ?? 'section'}`}
                      onClick={(): void => { openSection(hit.sectionId, hit.entryId); }}
                    >
                      <span>{hit.label}</span>
                      {hit.entryId !== null ? <span className="text-xs text-muted-foreground">{hit.sectionLabel}</span> : null}
                    </button>
                  </li>
                ))}
              </ul>
            ) : (
              <ul className="flex flex-col gap-0.5" data-testid="settings-section-list">
                {sections.map((section) => (
                  <li key={section.id}>
                    <button
                      {...part('nav-item', { variant: 'sidebar', state: { current: section.id === open?.id } })}
                      type="button" aria-current={section.id === open?.id ? 'page' : undefined}
                      data-testid={`settings-nav-${section.id}`} data-section-nav={section.id}
                      className={cn(LIST_ITEM, 'w-full', section.id === open?.id ? 'font-medium text-foreground' : 'text-muted-foreground hover:text-foreground')}
                      onClick={(): void => { openSection(section.id, null); }}
                    >
                      {section.label}
                    </button>
                  </li>
                ))}
              </ul>
            )}
          </nav>
          {open !== undefined && Section !== null ? (
            <section data-testid="settings-open-section" data-section-id={open.id} aria-label={open.label} className="min-w-0">
              <SettingsClientsContext.Provider value={clients}>
                <Suspense fallback={<Skeleton className="h-40 w-full" />}>
                  <SectionSlot key={open.id} Component={Section} sectionProps={{ onDirtyChange: setDirty, focusedEntryId }} />
                </Suspense>
              </SettingsClientsContext.Provider>
            </section>
          ) : null}
        </div>
      </PageContainer>
      <AlertDialog open={pendingLeave !== null} onOpenChange={(isOpen): void => { if (!isOpen) setPendingLeave(null); }}>
        <AlertDialogContent testId="settings-leave-dialog">
          <AlertDialogHeader>
            <AlertDialogTitle>{t('settings.leave.title')}</AlertDialogTitle>
            <AlertDialogDescription>{t('settings.leave.body')}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <Button type="button" variant="secondary" size="sm" testId="settings-leave-stay" onClick={(): void => { setPendingLeave(null); }}>{t('settings.leave.stay')}</Button>
            <Button type="button" variant="primary" size="sm" testId="settings-leave-confirm" onClick={(): void => { const go = pendingLeave; setPendingLeave(null); go?.(); }}>{t('settings.leave.confirm')}</Button>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  );
}
