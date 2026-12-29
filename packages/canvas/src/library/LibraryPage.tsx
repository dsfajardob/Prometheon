import { useEffect, useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import { useShallow } from 'zustand/react/shallow';
import type {
  BrowseDirectoryResponse, CheckDirectoryResponse, LibraryItemKind,
  LibraryScannedItem, LibrarySourceKind, LibrarySourceRecord, LocalMcpServerConfig, ProjectId,
} from '@prometheon/contracts';
import { createLibraryApiClient, selectFilteredLibraryItems, useLibraryStore } from '@prometheon/domain';
import type { LibraryApiClient, LibraryKindFilter } from '@prometheon/domain';
import {
  AlertDialog, AlertDialogContent, AlertDialogDescription, AlertDialogFooter,
  AlertDialogHeader, AlertDialogTitle, Badge, Button, Empty, EmptyContent,
  EmptyDescription, EmptyHeader, EmptyTitle, ErrorBanner, Input, PageContainer,
  PageHeader, SectionHeading, formatNumber, part, useI18n,
} from '@prometheon/ui';
import type { MessageKey } from '@prometheon/ui';
import { LibraryInstallModal } from './LibraryInstallModal';
import { LibraryItemDetailDrawer } from './LibraryItemDetailDrawer';

export interface LibraryPageProps {
  readonly libraryClient?: LibraryApiClient | undefined;
  readonly activeProjectId?: ProjectId | undefined;
  readonly onBrowseDirectory?: ((path?: string, includeHidden?: boolean) => Promise<BrowseDirectoryResponse>) | undefined;
  readonly onCheckDirectory?: ((path: string) => Promise<CheckDirectoryResponse>) | undefined;
  readonly onCreateDirectory?: ((parentPath: string, name: string) => Promise<BrowseDirectoryResponse>) | undefined;
}

const KIND_FILTERS: readonly LibraryKindFilter[] = ['all', 'Skill', 'McpServer', 'Plugin', 'Command', 'Rule', 'AgentTemplate', 'CustomAgent'];
const kindFilterKey = (value: LibraryKindFilter): MessageKey => `library.filter.${value}`;
const kindKey = (kind: LibraryItemKind): MessageKey => `library.kind.${kind}`;
const sourceKindKey = (kind: LibrarySourceKind): MessageKey => `library.sourceKind.${kind}`;

const parseEnvNames = (raw: string): string[] =>
  raw.split(/[\s,]+/).map((s) => s.trim().toUpperCase()).filter((s) => /^[A-Z_][A-Z0-9_]*$/.test(s));

function LibraryItemRow(props: { readonly item: LibraryScannedItem; readonly onSelect: (item: LibraryScannedItem) => void }): ReactElement {
  const { item, onSelect } = props;
  const { t } = useI18n();
  return (
    <button
      {...part('row')}
      type="button" data-testid={`library-item-${item.id}`} onClick={(): void => { onSelect(item); }}
      className="flex w-full items-center justify-between gap-3 rounded-lg border border-border bg-card px-3.5 py-2.5 text-left transition-colors hover:border-border-strong hover:bg-accent/40"
    >
      <div className="min-w-0 flex-1 space-y-0.5">
        <div className="flex flex-wrap items-center gap-1.5">
          <span className="truncate text-xs font-medium text-card-foreground">{item.name}</span>
          <Badge tone={item.kind === 'Plugin' ? 'accent' : 'neutral'}>{t(kindKey(item.kind))}</Badge>
          {item.kind === 'Plugin' && item.enabled ? <Badge tone="success">{t('library.enabled')}</Badge> : null}
          {item.warnings.length > 0 ? <Badge tone="warning">{t('library.warnings', { n: item.warnings.length })}</Badge> : null}
        </div>
        <p className="truncate font-mono text-2xs text-muted-foreground">{item.rel_path}</p>
      </div>
      <span className="shrink-0 text-2xs text-muted-foreground tabular-nums">{t(item.usage_count === 1 ? 'library.uses.one' : 'library.uses.other', { n: item.usage_count })}</span>
    </button>
  );
}

function SourceActionsBar(props: {
  readonly source: LibrarySourceRecord; readonly busy: boolean;
  readonly onCheckUpdates: (sourceId: string) => void; readonly onRemove: (sourceId: string) => void;
}): ReactElement {
  const { source, busy, onCheckUpdates, onRemove } = props;
  const { t } = useI18n();
  return (
    <div className="flex flex-wrap items-center justify-between gap-2">
      <div className="flex min-w-0 items-center gap-2">
        <Badge tone="info">{t(sourceKindKey(source.kind))}</Badge>
        <span className="truncate font-mono text-xs font-medium text-foreground">{source.location}</span>
        {source.pinned_commit ? <span className="font-mono text-2xs text-muted-foreground tabular-nums">{source.pinned_commit.slice(0, 7)}</span> : null}
      </div>
      <div className="flex shrink-0 items-center gap-1.5">
        <Button variant="secondary" size="xs" disabled={busy} testId={`library-check-updates-${source.id}`} onClick={(): void => { onCheckUpdates(source.id); }}>{t('library.checkUpdates')}</Button>
        <Button variant="danger" size="xs" disabled={busy} testId={`library-remove-source-${source.id}`} onClick={(): void => { onRemove(source.id); }}>{t('library.remove')}</Button>
      </div>
    </div>
  );
}

export function LibraryPage(props: LibraryPageProps): ReactElement {
  const { activeProjectId, onBrowseDirectory, onCheckDirectory, onCreateDirectory } = props;
  const client = useMemo(() => props.libraryClient ?? createLibraryApiClient({ baseUrl: '' }), [props.libraryClient]);
  const {
    sources,
    localMcpServers,
    items,
    activePreview,
    activeUpdateDiff,
    selectedItemDetail,
    searchQuery,
    kindFilter,
    groupBy,
    loading,
    error,
    deleteConflictAgents,
  } = useLibraryStore(
    useShallow((s) => ({
      sources: s.sources,
      localMcpServers: s.localMcpServers,
      items: s.items,
      activePreview: s.activePreview,
      activeUpdateDiff: s.activeUpdateDiff,
      selectedItemDetail: s.selectedItemDetail,
      searchQuery: s.searchQuery,
      kindFilter: s.kindFilter,
      groupBy: s.groupBy,
      loading: s.loading,
      error: s.error,
      deleteConflictAgents: s.deleteConflictAgents,
    })),
  );
  const { locale, t } = useI18n();
  const [installOpen, setInstallOpen] = useState<boolean>(false);
  const [diffOpen, setDiffOpen] = useState<boolean>(false);
  const [mcpName, setMcpName] = useState<string>('');
  const [mcpCommand, setMcpCommand] = useState<string>('');
  const [mcpArgs, setMcpArgs] = useState<string>('');
  const [mcpEnvNames, setMcpEnvNames] = useState<string>('');
  useEffect(() => { void useLibraryStore.getState().refreshLibrary(client, activeProjectId); }, [client, activeProjectId]);
  const filteredItems = useMemo(() => selectFilteredLibraryItems({ items, searchQuery, kindFilter }), [items, searchQuery, kindFilter]);
  const isEmpty = items.length === 0 && localMcpServers.length === 0;
  const sourceIds = useMemo(() => new Set(sources.map((s) => s.id)), [sources]);
  const otherItems = useMemo(() => filteredItems.filter((i) => !sourceIds.has(i.source_id)), [filteredItems, sourceIds]);
  const groupedByKind = useMemo(() => {
    const map = new Map<LibraryItemKind, LibraryScannedItem[]>();
    for (const item of filteredItems) { const list = map.get(item.kind) ?? []; list.push(item); map.set(item.kind, list); }
    return Array.from(map.entries());
  }, [filteredItems]);

  async function handleCheckUpdates(sourceId: string): Promise<void> {
    if ((await useLibraryStore.getState().checkSourceUpdates(client, sourceId)) !== null) setDiffOpen(true);
  }
  async function handleApplyUpdate(): Promise<void> {
    if (activeUpdateDiff !== null && (await useLibraryStore.getState().applySourceUpdates(client, activeUpdateDiff.source_id, activeProjectId)) !== null) setDiffOpen(false);
  }
  async function handleAddMcp(): Promise<void> {
    const name = mcpName.trim(), command = mcpCommand.trim();
    if (name.length === 0 || command.length === 0) return;
    const next: LocalMcpServerConfig = {
      id: `local-mcp-${name.toLowerCase().replace(/[^a-z0-9]+/g, '-')}`, name, command,
      args: mcpArgs.split(/[\s,]+/).map((s) => s.trim()).filter((s) => s.length > 0),
      env_names: parseEnvNames(mcpEnvNames), enabled: true,
    };
    if ((await useLibraryStore.getState().saveLocalMcpServers(client, [...localMcpServers, next], activeProjectId)) !== null) {
      setMcpName(''); setMcpCommand(''); setMcpArgs(''); setMcpEnvNames('');
    }
  }
  const openInstall = (): void => { useLibraryStore.getState().clearPreview(); setInstallOpen(true); };
  const openItem = (it: LibraryScannedItem): void => { void useLibraryStore.getState().loadItemDetail(client, it.id, activeProjectId); };

  return (
    <div className="flex min-h-0 flex-1 overflow-hidden">
      <div data-testid="page-library" className="prometheon-sidebar-scroll min-h-0 flex-1 overflow-y-auto text-foreground">
        <PageContainer>
          <PageHeader
            title={t('shell.page.library')} description={t('library.description')}
            actions={!isEmpty ? <Button variant="primary" size="md" testId="library-install-open" onClick={openInstall}>{t('library.install')}</Button> : undefined}
          />
          {error !== null ? (
            <div className="space-y-2">
              <ErrorBanner messages={[error]} onDismiss={(): void => { useLibraryStore.getState().clearError(); }} />
              {deleteConflictAgents.length > 0 ? (
                <div data-testid="library-delete-conflict" className="rounded-lg border border-status-warning/40 bg-status-warning/10 p-3 text-xs text-foreground">
                  <p className="font-medium">{t('library.stillUsed')}</p>
                  <ul className="mt-1 list-disc pl-4">{deleteConflictAgents.map((a) => <li key={a}>{a}</li>)}</ul>
                </div>
              ) : null}
            </div>
          ) : null}
          {isEmpty ? (
            <Empty testId="library-empty-state" className="rounded-lg border border-border bg-card">
              <EmptyHeader>
                <EmptyTitle>{t('library.emptyTitle')}</EmptyTitle>
                <EmptyDescription>{t('library.emptyDescription')}</EmptyDescription>
              </EmptyHeader>
              <EmptyContent><Button variant="primary" size="md" testId="library-install-open" onClick={openInstall}>{t('library.install')}</Button></EmptyContent>
            </Empty>
          ) : (
            <div className="space-y-4">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="w-full max-w-xs">
                  <Input testId="library-search" type="search" ariaLabel={t('library.searchLabel')} placeholder={t('library.searchPlaceholder')} value={searchQuery} onChange={(e): void => { useLibraryStore.getState().setSearchQuery(e.currentTarget.value); }} />
                </div>
                <div {...part('toggle-group')} className="flex items-center gap-1 rounded-md border border-border bg-muted p-0.5">
                  <Button variant={groupBy === 'source' ? 'secondary' : 'ghost'} size="xs" testId="library-group-source" onClick={(): void => { useLibraryStore.getState().setGroupBy('source'); }}>{t('library.bySource')}</Button>
                  <Button variant={groupBy === 'kind' ? 'secondary' : 'ghost'} size="xs" testId="library-group-kind" onClick={(): void => { useLibraryStore.getState().setGroupBy('kind'); }}>{t('library.byType')}</Button>
                </div>
              </div>
              <div className="flex flex-wrap gap-1.5">
                {KIND_FILTERS.map((f) => (
                  <Button key={f} variant={kindFilter === f ? 'primary' : 'outline'} size="xs" testId={`library-filter-${f}`} onClick={(): void => { useLibraryStore.getState().setKindFilter(f); }}>{t(kindFilterKey(f))}</Button>
                ))}
              </div>
              {groupBy === 'source' ? (
                <div className="space-y-4">
                  {sources.map((src) => (
                    <section key={src.id} {...part('card')} data-testid={`library-source-${src.id}`} className="space-y-2 rounded-lg border border-border bg-card/60 p-3.5">
                      <SourceActionsBar source={src} busy={loading} onCheckUpdates={(id): void => { void handleCheckUpdates(id); }} onRemove={(id): void => { void useLibraryStore.getState().removeSource(client, id, activeProjectId); }} />
                      <div className="space-y-1.5">{filteredItems.filter((i) => i.source_id === src.id).map((item) => <LibraryItemRow key={item.id} item={item} onSelect={openItem} />)}</div>
                    </section>
                  ))}
                  {otherItems.length > 0 ? (
                    <section {...part('card')} className="space-y-2 rounded-lg border border-border bg-card/60 p-3.5">
                      <SectionHeading title={t('library.builtIn')} />
                      <div className="space-y-1.5">{otherItems.map((item) => <LibraryItemRow key={item.id} item={item} onSelect={openItem} />)}</div>
                    </section>
                  ) : null}
                </div>
              ) : (
                <div className="space-y-4">
                  {sources.length > 0 ? (
                    <div {...part('card')} className="space-y-2 rounded-lg border border-border bg-card/60 p-3">
                      {sources.map((src) => <SourceActionsBar key={src.id} source={src} busy={loading} onCheckUpdates={(id): void => { void handleCheckUpdates(id); }} onRemove={(id): void => { void useLibraryStore.getState().removeSource(client, id, activeProjectId); }} />)}
                    </div>
                  ) : null}
                  {groupedByKind.map(([kind, list]) => (
                    <section key={kind} className="space-y-2">
                      <SectionHeading title={`${t(kindKey(kind))} (${formatNumber(list.length, locale)})`} />
                      <div className="space-y-1.5">{list.map((item) => <LibraryItemRow key={item.id} item={item} onSelect={openItem} />)}</div>
                    </section>
                  ))}
                </div>
              )}
            </div>
          )}
          <section {...part('card')} data-testid="library-local-mcp-section" className="space-y-3 rounded-lg border border-border bg-card p-4">
            <SectionHeading title={t('library.localMcp')} />
            {localMcpServers.length > 0 ? (
              <ul className="space-y-1.5">
                {localMcpServers.map((srv) => (
                  <li {...part('row')} key={srv.id} className="flex flex-wrap items-center justify-between gap-2 rounded-md border border-border bg-background px-3 py-2 text-xs">
                    <div className="flex min-w-0 flex-wrap items-center gap-2">
                      <input {...part('checkbox', { state: { checked: srv.enabled } })} type="checkbox" aria-label={t('library.toggle', { name: srv.name })} checked={srv.enabled} className="size-3.5 rounded-xs border-input bg-card accent-primary"
                        onChange={(e): void => { const next = localMcpServers.map((s) => (s.id === srv.id ? { ...s, enabled: e.currentTarget.checked } : s)); void useLibraryStore.getState().saveLocalMcpServers(client, next, activeProjectId); }} />
                      <span className="font-medium text-foreground">{srv.name}</span>
                      <span className="font-mono text-2xs text-muted-foreground">{[srv.command, ...srv.args].join(' ')}</span>
                      {srv.env_names.map((env) => <Badge key={env} variant="outline" className="font-mono">{env}</Badge>)}
                    </div>
                    <Button variant="ghost" size="xs" onClick={(): void => { void useLibraryStore.getState().saveLocalMcpServers(client, localMcpServers.filter((s) => s.id !== srv.id), activeProjectId); }}>{t('library.remove')}</Button>
                  </li>
                ))}
              </ul>
            ) : null}
            <div className="grid grid-cols-1 gap-2 sm:grid-cols-5">
              <Input testId="local-mcp-name" ariaLabel={t('library.mcp.nameLabel')} placeholder={t('library.mcp.name')} value={mcpName} onChange={(e): void => { setMcpName(e.currentTarget.value); }} />
              <Input testId="local-mcp-command" ariaLabel={t('library.mcp.commandLabel')} placeholder={t('library.mcp.command')} value={mcpCommand} onChange={(e): void => { setMcpCommand(e.currentTarget.value); }} />
              <Input testId="local-mcp-args" ariaLabel={t('library.mcp.argsLabel')} placeholder={t('library.mcp.args')} value={mcpArgs} onChange={(e): void => { setMcpArgs(e.currentTarget.value); }} />
              <Input testId="local-mcp-env-names" ariaLabel={t('library.mcp.envLabel')} placeholder={t('library.mcp.env')} value={mcpEnvNames} onChange={(e): void => { setMcpEnvNames(e.currentTarget.value); }} />
              <Button variant="secondary" size="md" testId="local-mcp-add" disabled={loading || mcpName.trim().length === 0 || mcpCommand.trim().length === 0} onClick={(): void => { void handleAddMcp(); }}>{t('library.mcp.add')}</Button>
            </div>
          </section>
        </PageContainer>
      </div>
      <LibraryItemDetailDrawer
        item={selectedItemDetail} sources={sources}
        onClose={(): void => { useLibraryStore.setState({ selectedItemDetail: null }); }}
      />
      <LibraryInstallModal
        isOpen={installOpen} preview={activePreview} loading={loading} error={error}
        onClose={(): void => { setInstallOpen(false); }}
        onPreview={(loc) => useLibraryStore.getState().previewSource(client, { location: loc })}
        onInstall={async (sourceId, req): Promise<boolean> => (await useLibraryStore.getState().installSource(client, sourceId, req, activeProjectId)) !== null}
        onBrowseDirectory={onBrowseDirectory} onCheckDirectory={onCheckDirectory} onCreateDirectory={onCreateDirectory}
      />
      <AlertDialog open={diffOpen && activeUpdateDiff !== null} onOpenChange={(open): void => { if (!open) setDiffOpen(false); }}>
        <AlertDialogContent testId="library-update-diff-dialog">
          <AlertDialogHeader><AlertDialogTitle>{t('library.update.title')}</AlertDialogTitle><AlertDialogDescription>{t('library.update.description')}</AlertDialogDescription></AlertDialogHeader>
          {activeUpdateDiff !== null ? (
            <div className="space-y-2 px-5 py-3 text-xs tabular-nums">
              <div className="flex flex-wrap gap-3 font-mono text-muted-foreground">
                <span>{t('library.update.old', { commit: activeUpdateDiff.old_commit?.slice(0, 7) ?? t('library.update.none') })}</span><span>{t('library.update.new', { commit: activeUpdateDiff.new_commit?.slice(0, 7) ?? t('library.update.none') })}</span>
              </div>
              <p>{t('library.update.counts', { added: activeUpdateDiff.added.length, removed: activeUpdateDiff.removed_ids.length, unchanged: activeUpdateDiff.unchanged_count })}</p>
            </div>
          ) : null}
          <AlertDialogFooter>
            <Button variant="secondary" size="md" onClick={(): void => { setDiffOpen(false); }}>{t('ui.common.cancel')}</Button>
            <Button variant="primary" size="md" testId="library-apply-update" disabled={loading} onClick={(): void => { void handleApplyUpdate(); }}>{t('library.update.apply')}</Button>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  );
}
