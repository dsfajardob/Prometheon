import { useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  BrowseDirectoryResponse, CheckDirectoryResponse, InstallLibrarySourceRequest,
  LibraryItemId, LibraryScanPreview, LibrarySourceId, LibraryWarningKind,
} from '@prometheon/contracts';
import {
  Badge, Button, Dialog, DialogContent, DialogDescription, DialogFooter,
  DialogHeader, DialogTitle, ErrorBanner, FolderPickerModal, Input,
} from '@prometheon/ui';

export interface LibraryInstallModalProps {
  readonly isOpen: boolean;
  readonly preview: LibraryScanPreview | null;
  readonly loading: boolean;
  readonly error: string | null;
  readonly onClose: () => void;
  readonly onPreview: (location: string) => Promise<LibraryScanPreview | null>;
  readonly onInstall: (sourceId: LibrarySourceId, req: InstallLibrarySourceRequest) => Promise<boolean>;
  readonly onBrowseDirectory?: ((path?: string, includeHidden?: boolean) => Promise<BrowseDirectoryResponse>) | undefined;
  readonly onCheckDirectory?: ((path: string) => Promise<CheckDirectoryResponse>) | undefined;
  readonly onCreateDirectory?: ((parentPath: string, name: string) => Promise<BrowseDirectoryResponse>) | undefined;
}

const WARNING_LABELS: Record<LibraryWarningKind, string> = {
  RunsLocalProcess: 'Runs local process',
  ContainsScripts: 'Contains scripts',
  UnsupportedHooks: 'Unsupported hooks',
  UnsupportedForeignAdapter: 'Unsupported foreign adapter',
};

function deriveSourceId(preview: LibraryScanPreview): LibrarySourceId {
  const fromItem = preview.items[0]?.source_id.trim();
  if (fromItem !== undefined && fromItem.length > 0) return fromItem;
  const slug = (preview.normalized_url ?? preview.source_location)
    .toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-+|-+$/g, '').slice(0, 48);
  return slug.length > 0 ? slug : 'library-source';
}

function LibraryInstallBody(props: Omit<LibraryInstallModalProps, 'isOpen'>): ReactElement {
  const { preview, loading, error, onClose, onPreview, onInstall, onBrowseDirectory, onCheckDirectory, onCreateDirectory } = props;
  const [location, setLocation] = useState<string>('');
  const [deselectedIds, setDeselectedIds] = useState<readonly LibraryItemId[]>([]);
  const [pickerOpen, setPickerOpen] = useState<boolean>(false);

  const deselectedSet = useMemo(() => new Set(deselectedIds), [deselectedIds]);
  const selectedIds = useMemo(
    () => (preview !== null ? preview.items.map((item) => item.id).filter((id) => !deselectedSet.has(id)) : []),
    [preview, deselectedSet],
  );

  const toggleItem = (id: LibraryItemId): void => {
    setDeselectedIds((prev) => (prev.includes(id) ? prev.filter((v) => v !== id) : [...prev, id]));
  };

  async function handlePreview(): Promise<void> {
    setDeselectedIds([]);
    await onPreview(location.trim());
  }

  async function handleInstall(): Promise<void> {
    if (preview === null || selectedIds.length === 0) return;
    const ok = await onInstall(deriveSourceId(preview), {
      location: preview.source_location,
      pinned_commit: preview.pinned_commit ?? null,
      selected_item_ids: selectedIds,
    });
    if (ok) onClose();
  }

  return (
    <>
      <Dialog open onOpenChange={(open): void => { if (!open) onClose(); }}>
        <DialogContent testId="library-install-modal" className="max-w-2xl">
          <DialogHeader>
            <DialogTitle>Install library source</DialogTitle>
            <DialogDescription>Scan a GitHub repository URL or local folder to preview and select items to install.</DialogDescription>
          </DialogHeader>
          <div className="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto px-5 py-4">
            <div className="flex items-center gap-2">
              <Input
                testId="library-install-location" ariaLabel="GitHub URL or local folder path"
                placeholder="https://github.com/org/repo or /path/to/folder" value={location}
                onChange={(e): void => { setLocation(e.currentTarget.value); }}
              />
              {onBrowseDirectory !== undefined ? (
                <Button variant="secondary" size="md" testId="library-install-browse" onClick={(): void => { setPickerOpen(true); }}>Browse</Button>
              ) : null}
              <Button
                variant="secondary" size="md" testId="library-scan-preview"
                disabled={loading || location.trim().length === 0}
                onClick={(): void => { void handlePreview(); }}
              >
                {loading && preview === null ? 'Scanning...' : 'Scan / Preview'}
              </Button>
            </div>
            {error !== null ? <ErrorBanner messages={[error]} /> : null}
            {preview !== null ? (
              <div className="space-y-3">
                <div className="flex flex-wrap items-center justify-between gap-2 rounded-md border border-border bg-muted/40 px-3 py-2 text-xs">
                  <div className="flex items-center gap-2">
                    <Badge tone="info">{preview.kind}</Badge>
                    <span className="font-mono text-muted-foreground">{preview.normalized_url ?? preview.source_location}</span>
                  </div>
                  <div className="flex items-center gap-2 tabular-nums text-muted-foreground">
                    {preview.pinned_commit ? <span className="font-mono">{preview.pinned_commit.slice(0, 7)}</span> : null}
                    <span>{`${String(selectedIds.length)}/${String(preview.items.length)} selected`}</span>
                  </div>
                </div>
                {preview.warnings.length > 0 ? (
                  <div data-testid="library-preview-warnings" className="flex flex-wrap gap-1.5">
                    {preview.warnings.map((w) => <Badge key={w} tone="warning">{WARNING_LABELS[w]}</Badge>)}
                  </div>
                ) : null}
                <ul className="max-h-72 space-y-1.5 overflow-y-auto">
                  {preview.items.map((item) => (
                    <li key={item.id} className="flex items-start gap-2.5 rounded-md border border-border bg-card p-2.5">
                      <input
                        type="checkbox" data-testid={`library-preview-item-${item.id}`} aria-label={`Select ${item.name}`}
                        checked={!deselectedSet.has(item.id)} onChange={(): void => { toggleItem(item.id); }}
                        className="mt-0.5 size-3.5 rounded-xs border-input bg-card accent-primary"
                      />
                      <div className="min-w-0 flex-1 space-y-1">
                        <div className="flex flex-wrap items-center gap-1.5">
                          <span className="text-xs font-medium text-card-foreground">{item.name}</span>
                          <Badge tone="neutral">{item.kind}</Badge>
                          {item.warnings.map((w) => <Badge key={w} tone="warning">{WARNING_LABELS[w]}</Badge>)}
                        </div>
                        <p className="truncate font-mono text-[11px] text-muted-foreground">{item.rel_path}</p>
                      </div>
                    </li>
                  ))}
                </ul>
              </div>
            ) : null}
          </div>
          <DialogFooter>
            <Button variant="secondary" size="md" onClick={onClose}>Cancel</Button>
            <Button
              variant="primary" size="md" testId="library-install-confirm"
              disabled={loading || preview === null || selectedIds.length === 0}
              onClick={(): void => { void handleInstall(); }}
            >
              Install selected
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
      {onBrowseDirectory !== undefined ? (
        <FolderPickerModal
          isOpen={pickerOpen} title="Select library folder"
          onBrowse={onBrowseDirectory} onCheckFolder={onCheckDirectory} onCreateFolder={onCreateDirectory}
          onSelect={(selectedPath): void => { setLocation(selectedPath); setPickerOpen(false); }}
          onClose={(): void => { setPickerOpen(false); }}
        />
      ) : null}
    </>
  );
}

export function LibraryInstallModal(props: LibraryInstallModalProps): ReactElement | null {
  const { isOpen, ...rest } = props;
  if (!isOpen) return null;
  return <LibraryInstallBody {...rest} />;
}
