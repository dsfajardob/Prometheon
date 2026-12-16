import { useEffect, useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  BrowseDirectoryResponse, CheckDirectoryResponse, LibraryItemKind,
  LibraryScannedItem, LibrarySourceRecord, LocalMcpServerConfig, ProjectId,
} from '@prometheon/contracts';
import { createLibraryApiClient, selectFilteredLibraryItems, useLibraryStore } from '@prometheon/domain';
import type { LibraryApiClient, LibraryKindFilter } from '@prometheon/domain';
import {
  AlertDialog, AlertDialogContent, AlertDialogDescription, AlertDialogFooter,
  AlertDialogHeader, AlertDialogTitle, Badge, Button, Empty, EmptyContent,
  EmptyDescription, EmptyHeader, EmptyTitle, ErrorBanner, Input, PageContainer,
  PageHeader, SectionHeading,
} from '@prometheon/ui';
import { LibraryInstallModal } from './LibraryInstallModal';
import { LibraryItemDetailDrawer } from './LibraryItemDetailDrawer';

export interface LibraryPageProps {
  readonly libraryClient?: LibraryApiClient | undefined;
  readonly activeProjectId?: ProjectId | undefined;
  readonly onBrowseDirectory?: ((path?: string, includeHidden?: boolean) => Promise<BrowseDirectoryResponse>) | undefined;
  readonly onCheckDirectory?: ((path: string) => Promise<CheckDirectoryResponse>) | undefined;
  readonly onCreateDirectory?: ((parentPath: string, name: string) => Promise<BrowseDirectoryResponse>) | undefined;
}

const KIND_FILTERS: readonly { readonly value: LibraryKindFilter; readonly label: string }[] = [
  { value: 'all', label: 'All' }, { value: 'Skill', label: 'Skills' }, { value: 'McpServer', label: 'MCP' }, { value: 'Plugin', label: 'Plugins' },
  { value: 'Command', label: 'Commands' }, { value: 'Rule', label: 'Rules' }, { value: 'AgentTemplate', label: 'Agent Templates' }, { value: 'CustomAgent', label: 'Custom Agents' },
];

const parseEnvNames = (raw: string): string[] =>
  raw.split(/[\s,]+/).map((s) => s.trim().toUpperCase()).filter((s) => /^[A-Z_][A-Z0-9_]*$/.test(s));

function LibraryItemRow(props: { readonly item: LibraryScannedItem; readonly onSelect: (item: LibraryScannedItem) => void }): ReactElement {
  const { item, onSelect } = props;
  return (
    <button
      type="button" data-testid={`library-item-${item.id}`} onClick={(): void => { onSelect(item); }}
      className="flex w-full items-center justify-between gap-3 rounded-lg border border-border bg-card px-3.5 py-2.5 text-left transition-colors hover:border-border-strong hover:bg-accent/40"
    >
      <div className="min-w-0 flex-1 space-y-0.5">
        <div className="flex flex-wrap items-center gap-1.5">
          <span className="truncate text-xs font-medium text-card-foreground">{item.name}</span>
          <Badge tone={item.kind === 'Plugin' ? 'accent' : 'neutral'}>{item.kind}</Badge>
          {item.kind === 'Plugin' && item.enabled ? <Badge tone="success">Enabled</Badge> : null}
          {item.warnings.length > 0 ? <Badge tone="warning">{`${String(item.warnings.length)} warn`}</Badge> : null}
        </div>
        <p className="truncate font-mono text-[11px] text-muted-foreground">{item.rel_path}</p>
      </div>
      <span className="shrink-0 text-[11px] text-muted-foreground tabular-nums">{`${String(item.usage_count)} uses`}</span>
    </button>
  );
}

function SourceActionsBar(props: {
  readonly source: LibrarySourceRecord; readonly busy: boolean;
  readonly onCheckUpdates: (sourceId: string) => void; readonly onRemove: (sourceId: string) => void;
}): ReactElement {
  const { source, busy, onCheckUpdates, onRemove } = props;
  return (
    <div className="flex flex-wrap items-center justify-between gap-2">
      <div className="flex min-w-0 items-center gap-2">
        <Badge tone="info">{source.kind}</Badge>
        <span className="truncate font-mono text-xs font-medium text-foreground">{source.location}</span>
        {source.pinned_commit ? <span className="font-mono text-[11px] text-muted-foreground tabular-nums">{source.pinned_commit.slice(0, 7)}</span> : null}
      </div>
      <div className="flex shrink-0 items-center gap-1.5">
        <Button variant="secondary" size="xs" disabled={busy} testId={`library-check-updates-${source.id}`} onClick={(): void => { onCheckUpdates(source.id); }}>Check for updates</Button>
        <Button variant="danger" size="xs" disabled={busy} testId={`library-remove-source-${source.id}`} onClick={(): void => { onRemove(source.id); }}>Remove</Button>
      </div>
    </div>
  );
}

export function LibraryPage(props: LibraryPageProps): ReactElement {
  const { activeProjectId, onBrowseDirectory, onCheckDirectory, onCreateDirectory } = props;
  const client = useMemo(() => props.libraryClient ?? createLibraryApiClient({ baseUrl: '' }), [props.libraryClient]);
  const store = useLibraryStore();
  const { sources, localMcpServers, items, activePreview, activeUpdateDiff, selectedItemDetail, searchQuery, kindFilter, groupBy, loading, error, deleteConflictAgents } = store;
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
    if ((await store.checkSourceUpdates(client, sourceId)) !== null) setDiffOpen(true);
  }
  async function handleApplyUpdate(): Promise<void> {
    if (activeUpdateDiff !== null && (await store.applySourceUpdates(client, activeUpdateDiff.source_id, activeProjectId)) !== null) setDiffOpen(false);
  }
  async function handleAddMcp(): Promise<void> {
    const name = mcpName.trim(), command = mcpCommand.trim();
    if (name.length === 0 || command.length === 0) return;
    const next: LocalMcpServerConfig = {
      id: `local-mcp-${name.toLowerCase().replace(/[^a-z0-9]+/g, '-')}`, name, command,
      args: mcpArgs.split(/[\s,]+/).map((s) => s.trim()).filter((s) => s.length > 0),
      env_names: parseEnvNames(mcpEnvNames), enabled: true,
    };
    if ((await store.saveLocalMcpServers(client, [...localMcpServers, next], activeProjectId)) !== null) {
      setMcpName(''); setMcpCommand(''); setMcpArgs(''); setMcpEnvNames('');
    }
  }
  const openInstall = (): void => { store.clearPreview(); setInstallOpen(true); };
  const openItem = (it: LibraryScannedItem): void => { void store.loadItemDetail(client, it.id, activeProjectId); };

  return (
    <div className="flex min-h-0 flex-1 overflow-hidden">
      <main data-testid="page-library" className="prometheon-sidebar-scroll flex-1 overflow-y-auto text-foreground">
        <PageContainer>
          <PageHeader
            title="Library" description="Install skills, MCP servers, commands, rules, and plugins."
            actions={!isEmpty ? <Button variant="primary" size="md" testId="library-install-open" onClick={openInstall}>Install</Button> : undefined}
          />
          {error !== null ? (
            <div className="space-y-2">
              <ErrorBanner messages={[error]} onDismiss={(): void => { store.clearError(); }} />
              {deleteConflictAgents.length > 0 ? (
                <div data-testid="library-delete-conflict" className="rounded-lg border border-status-warning/40 bg-status-warning/10 p-3 text-xs text-foreground">
                  <p className="font-medium">Still referenced by agents:</p>
                  <ul className="mt-1 list-disc pl-4">{deleteConflictAgents.map((a) => <li key={a}>{a}</li>)}</ul>
                </div>
              ) : null}
            </div>
          ) : null}
          {isEmpty ? (
            <Empty testId="library-empty-state" className="rounded-lg border border-border bg-card">
              <EmptyHeader>
                <EmptyTitle>Your library is empty</EmptyTitle>
                <EmptyDescription>Install skills, MCP servers, or plugins from a GitHub repository or local folder.</EmptyDescription>
              </EmptyHeader>
              <EmptyContent><Button variant="primary" size="md" testId="library-install-open" onClick={openInstall}>Install</Button></EmptyContent>
            </Empty>
          ) : (
            <div className="space-y-4">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="w-full max-w-xs">
                  <Input testId="library-search" type="search" ariaLabel="Search library items" placeholder="Search library..." value={searchQuery} onChange={(e): void => { store.setSearchQuery(e.currentTarget.value); }} />
                </div>
                <div className="flex items-center gap-1 rounded-md border border-border bg-muted p-0.5">
                  <Button variant={groupBy === 'source' ? 'secondary' : 'ghost'} size="xs" testId="library-group-source" onClick={(): void => { store.setGroupBy('source'); }}>By source</Button>
                  <Button variant={groupBy === 'kind' ? 'secondary' : 'ghost'} size="xs" testId="library-group-kind" onClick={(): void => { store.setGroupBy('kind'); }}>By type</Button>
                </div>
              </div>
              <div className="flex flex-wrap gap-1.5">
                {KIND_FILTERS.map((f) => (
                  <Button key={f.value} variant={kindFilter === f.value ? 'primary' : 'outline'} size="xs" testId={`library-filter-${f.value}`} onClick={(): void => { store.setKindFilter(f.value); }}>{f.label}</Button>
                ))}
              </div>
              {groupBy === 'source' ? (
                <div className="space-y-4">
                  {sources.map((src) => (
                    <section key={src.id} data-testid={`library-source-${src.id}`} className="space-y-2 rounded-lg border border-border bg-card/60 p-3.5">
                      <SourceActionsBar source={src} busy={loading} onCheckUpdates={(id): void => { void handleCheckUpdates(id); }} onRemove={(id): void => { void store.removeSource(client, id, activeProjectId); }} />
                      <div className="space-y-1.5">{filteredItems.filter((i) => i.source_id === src.id).map((item) => <LibraryItemRow key={item.id} item={item} onSelect={openItem} />)}</div>
                    </section>
                  ))}
                  {otherItems.length > 0 ? (
                    <section className="space-y-2 rounded-lg border border-border bg-card/60 p-3.5">
                      <SectionHeading title="Built-in & local items" />
                      <div className="space-y-1.5">{otherItems.map((item) => <LibraryItemRow key={item.id} item={item} onSelect={openItem} />)}</div>
                    </section>
                  ) : null}
                </div>
              ) : (
                <div className="space-y-4">
                  {sources.length > 0 ? (
                    <div className="space-y-2 rounded-lg border border-border bg-card/60 p-3">
                      {sources.map((src) => <SourceActionsBar key={src.id} source={src} busy={loading} onCheckUpdates={(id): void => { void handleCheckUpdates(id); }} onRemove={(id): void => { void store.removeSource(client, id, activeProjectId); }} />)}
                    </div>
                  ) : null}
                  {groupedByKind.map(([kind, list]) => (
                    <section key={kind} className="space-y-2">
                      <SectionHeading title={`${kind} (${String(list.length)})`} />
                      <div className="space-y-1.5">{list.map((item) => <LibraryItemRow key={item.id} item={item} onSelect={openItem} />)}</div>
                    </section>
                  ))}
                </div>
              )}
            </div>
          )}
          <section data-testid="library-local-mcp-section" className="space-y-3 rounded-lg border border-border bg-card p-4">
            <SectionHeading title="Local MCP servers" />
            {localMcpServers.length > 0 ? (
              <ul className="space-y-1.5">
                {localMcpServers.map((srv) => (
                  <li key={srv.id} className="flex flex-wrap items-center justify-between gap-2 rounded-md border border-border bg-background px-3 py-2 text-xs">
                    <div className="flex min-w-0 flex-wrap items-center gap-2">
                      <input type="checkbox" aria-label={`Toggle ${srv.name}`} checked={srv.enabled} className="size-3.5 rounded-xs border-input bg-card accent-primary"
                        onChange={(e): void => { const next = localMcpServers.map((s) => (s.id === srv.id ? { ...s, enabled: e.currentTarget.checked } : s)); void store.saveLocalMcpServers(client, next, activeProjectId); }} />
                      <span className="font-medium text-foreground">{srv.name}</span>
                      <span className="font-mono text-[11px] text-muted-foreground">{[srv.command, ...srv.args].join(' ')}</span>
                      {srv.env_names.map((env) => <Badge key={env} variant="outline" className="font-mono">{env}</Badge>)}
                    </div>
                    <Button variant="ghost" size="xs" onClick={(): void => { void store.saveLocalMcpServers(client, localMcpServers.filter((s) => s.id !== srv.id), activeProjectId); }}>Remove</Button>
                  </li>
                ))}
              </ul>
            ) : null}
            <div className="grid grid-cols-1 gap-2 sm:grid-cols-5">
              <Input testId="local-mcp-name" ariaLabel="MCP server name" placeholder="Name" value={mcpName} onChange={(e): void => { setMcpName(e.currentTarget.value); }} />
              <Input testId="local-mcp-command" ariaLabel="MCP command" placeholder="Command (e.g. npx)" value={mcpCommand} onChange={(e): void => { setMcpCommand(e.currentTarget.value); }} />
              <Input testId="local-mcp-args" ariaLabel="MCP arguments" placeholder="Args (space/comma)" value={mcpArgs} onChange={(e): void => { setMcpArgs(e.currentTarget.value); }} />
              <Input testId="local-mcp-env-names" ariaLabel="Environment variable names" placeholder="Env names (GITHUB_TOKEN)" value={mcpEnvNames} onChange={(e): void => { setMcpEnvNames(e.currentTarget.value); }} />
              <Button variant="secondary" size="md" testId="local-mcp-add" disabled={loading || mcpName.trim().length === 0 || mcpCommand.trim().length === 0} onClick={(): void => { void handleAddMcp(); }}>Add MCP</Button>
            </div>
          </section>
        </PageContainer>
      </main>
      <LibraryItemDetailDrawer
        item={selectedItemDetail} sources={sources} activeProjectId={activeProjectId} saving={loading}
        onClose={(): void => { useLibraryStore.setState({ selectedItemDetail: null }); }}
        onSavePluginSettings={(pluginId, payload): Promise<boolean> => store.savePluginSettings(client, pluginId, payload)}
      />
      <LibraryInstallModal
        isOpen={installOpen} preview={activePreview} loading={loading} error={error}
        onClose={(): void => { setInstallOpen(false); }}
        onPreview={(loc) => store.previewSource(client, { location: loc })}
        onInstall={async (sourceId, req): Promise<boolean> => (await store.installSource(client, sourceId, req, activeProjectId)) !== null}
        onBrowseDirectory={onBrowseDirectory} onCheckDirectory={onCheckDirectory} onCreateDirectory={onCreateDirectory}
      />
      <AlertDialog open={diffOpen && activeUpdateDiff !== null} onOpenChange={(open): void => { if (!open) setDiffOpen(false); }}>
        <AlertDialogContent testId="library-update-diff-dialog">
          <AlertDialogHeader><AlertDialogTitle>Source update available</AlertDialogTitle><AlertDialogDescription>Review changes before updating the pinned commit.</AlertDialogDescription></AlertDialogHeader>
          {activeUpdateDiff !== null ? (
            <div className="space-y-2 px-5 py-3 text-xs tabular-nums">
              <div className="flex flex-wrap gap-3 font-mono text-muted-foreground">
                <span>{`old: ${activeUpdateDiff.old_commit?.slice(0, 7) ?? 'none'}`}</span><span>{`new: ${activeUpdateDiff.new_commit?.slice(0, 7) ?? 'none'}`}</span>
              </div>
              <p>{`Added: ${String(activeUpdateDiff.added.length)} · Removed: ${String(activeUpdateDiff.removed_ids.length)} · Unchanged: ${String(activeUpdateDiff.unchanged_count)}`}</p>
            </div>
          ) : null}
          <AlertDialogFooter>
            <Button variant="secondary" size="md" onClick={(): void => { setDiffOpen(false); }}>Cancel</Button>
            <Button variant="primary" size="md" testId="library-apply-update" disabled={loading} onClick={(): void => { void handleApplyUpdate(); }}>Apply update</Button>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  );
}
