import { Suspense, lazy, useEffect, useMemo, useRef, useState } from 'react';
import type { ComponentType, LazyExoticComponent, ReactElement } from 'react';
import type { PluginRegistry, SettingsSectionPlugin, SettingsSectionProps } from '@prometheon/contracts';
import { createEnvironmentApiClient, useNavigationStore, useProjectStore } from '@prometheon/domain';
import {
  AlertDialog, AlertDialogContent, AlertDialogDescription, AlertDialogFooter,
  AlertDialogHeader, AlertDialogTitle, Button, Input, PageContainer, PageHeader, Skeleton, cn, formatNumber, part, useI18n,
} from '@prometheon/ui';
import { resolveApiBaseUrl } from '../origin';
import { SettingsClientsContext } from './settingsClientsContext';
import type { SettingsClients } from './settingsClientsContext';
import { searchSettings } from './settingsSearch';

export { SettingsClientsContext } from './settingsClientsContext';
export type { SettingsClients } from './settingsClientsContext';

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
        <div data-testid="settings-layout-grid" className="grid grid-cols-1 items-start gap-6 md:grid-cols-[13rem_minmax(0,1fr)] md:gap-10">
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
