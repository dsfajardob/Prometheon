import { useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  BrowseDirectoryResponse, CheckDirectoryResponse, InstallLibrarySourceRequest,
  LibraryItemId, LibraryItemKind, LibraryScanPreview, LibrarySourceId, LibrarySourceKind, LibraryWarningKind,
} from '@prometheon/contracts';
import {
  Badge, Button, Dialog, DialogContent, DialogDescription, DialogFooter,
  DialogHeader, DialogTitle, ErrorBanner, FolderPickerModal, Input, formatNumber, part, useI18n,
} from '@prometheon/ui';
import type { MessageKey } from '@prometheon/ui';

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

const warningKey = (kind: LibraryWarningKind): MessageKey => `library.warning.${kind}`;
const kindKey = (kind: LibraryItemKind): MessageKey => `library.kind.${kind}`;
const sourceKindKey = (kind: LibrarySourceKind): MessageKey => `library.sourceKind.${kind}`;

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
  const { locale, t } = useI18n();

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
            <DialogTitle>{t('library.installModal.title')}</DialogTitle>
            <DialogDescription>{t('library.installModal.description')}</DialogDescription>
          </DialogHeader>
          <div className="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto px-5 py-4">
            <div className="flex items-center gap-2">
              <Input
                testId="library-install-location" ariaLabel={t('library.installModal.locationLabel')}
                placeholder={t('library.installModal.locationPlaceholder')} value={location}
                onChange={(e): void => { setLocation(e.currentTarget.value); }}
              />
              {onBrowseDirectory !== undefined ? (
                <Button variant="secondary" size="md" testId="library-install-browse" onClick={(): void => { setPickerOpen(true); }}>{t('library.installModal.browse')}</Button>
              ) : null}
              <Button
                variant="secondary" size="md" testId="library-scan-preview"
                disabled={loading || location.trim().length === 0}
                onClick={(): void => { void handlePreview(); }}
              >
                {loading && preview === null ? t('library.installModal.scanning') : t('library.installModal.scan')}
              </Button>
            </div>
            {error !== null ? <ErrorBanner messages={[error]} /> : null}
            {preview !== null ? (
              <div className="space-y-3">
                <div {...part('well')} className="flex flex-wrap items-center justify-between gap-2 rounded-md border border-border bg-muted/40 px-3 py-2 text-xs">
                  <div className="flex items-center gap-2">
                    <Badge tone="info">{t(sourceKindKey(preview.kind))}</Badge>
                    <span className="font-mono text-muted-foreground">{preview.normalized_url ?? preview.source_location}</span>
                  </div>
                  <div className="flex items-center gap-2 tabular-nums text-muted-foreground">
                    {preview.pinned_commit ? <span className="font-mono">{preview.pinned_commit.slice(0, 7)}</span> : null}
                    <span>{t('library.installModal.selected', { n: formatNumber(selectedIds.length, locale), total: formatNumber(preview.items.length, locale) })}</span>
                  </div>
                </div>
                {preview.warnings.length > 0 ? (
                  <div data-testid="library-preview-warnings" className="flex flex-wrap gap-1.5">
                    {preview.warnings.map((w) => <Badge key={w} tone="warning">{t(warningKey(w))}</Badge>)}
                  </div>
                ) : null}
                <ul className="max-h-72 space-y-1.5 overflow-y-auto">
                  {preview.items.map((item) => (
                    <li {...part('row')} key={item.id} className="flex items-start gap-2.5 rounded-md border border-border bg-card p-2.5">
                      <input
                        {...part('checkbox', { state: { checked: !deselectedSet.has(item.id) } })}
                        type="checkbox" data-testid={`library-preview-item-${item.id}`} aria-label={t('library.installModal.selectItem', { name: item.name })}
                        checked={!deselectedSet.has(item.id)} onChange={(): void => { toggleItem(item.id); }}
                        className="mt-0.5 size-3.5 rounded-xs border-input bg-card accent-primary"
                      />
                      <div className="min-w-0 flex-1 space-y-1">
                        <div className="flex flex-wrap items-center gap-1.5">
                          <span className="text-xs font-medium text-card-foreground">{item.name}</span>
                          <Badge tone="neutral">{t(kindKey(item.kind))}</Badge>
                          {item.warnings.map((w) => <Badge key={w} tone="warning">{t(warningKey(w))}</Badge>)}
                        </div>
                        <p className="truncate font-mono text-2xs text-muted-foreground">{item.rel_path}</p>
                      </div>
                    </li>
                  ))}
                </ul>
              </div>
            ) : null}
          </div>
          <DialogFooter>
            <Button variant="secondary" size="md" onClick={onClose}>{t('ui.common.cancel')}</Button>
            <Button
              variant="primary" size="md" testId="library-install-confirm"
              disabled={loading || preview === null || selectedIds.length === 0}
              onClick={(): void => { void handleInstall(); }}
            >
              {t('library.installModal.install')}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
      {onBrowseDirectory !== undefined ? (
        <FolderPickerModal
          isOpen={pickerOpen} title={t('library.installModal.pickFolder')}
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
