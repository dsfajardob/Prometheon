import { useEffect, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  ArtDirectionResponse,
  AssetCatalogRecord,
  AssetDetailResponse,
  AssetHandle,
  Blake3Hash,
  ProjectId,
  SessionId,
} from '@prometheon/contracts';
import { isArtReferenceMime } from '@prometheon/contracts';
import type { ArtDirectionApiClient, AssetCatalogApiClient } from '@prometheon/domain';
import { Spec002ApiError } from '@prometheon/domain';
import { Button, DrawerShell, ErrorBanner, FieldErrorText, SectionHeading, getLocale, part, translate, useI18n } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import {
  formatAssetInProject,
  formatAssetKindLabel,
  formatAssetMeasures,
  formatAssetSource,
  formatByteSize,
  formatDateTimeStamp,
} from './sessionFormatters';

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

/** The picture types the daemon serves for showing (its passive list); every other file is a download. */
const SHOWN_PICTURE_MIMES: ReadonlySet<string> = new Set(['image/png', 'image/jpeg', 'image/gif', 'image/webp']);

function isShownPicture(file: AssetHandle): boolean {
  const essence = (file.mime.split(';')[0] ?? '').trim().toLowerCase();
  return file.kind === 'Image' && SHOWN_PICTURE_MIMES.has(essence);
}

function isReferenceablePicture(file: AssetHandle): boolean {
  return file.kind === 'Image' && isArtReferenceMime(file.mime);
}

function referenceErrorMessage(err: unknown): string {
  if (err instanceof Spec002ApiError) {
    const fieldMessage = err.fields[0]?.message;
    if (fieldMessage !== undefined && fieldMessage.length > 0) return fieldMessage;
    if (err.detail.length > 0) return err.detail;
  }
  return err instanceof Error && err.message.length > 0
    ? err.message
    : tr('assetDetail.refFailed');
}

/** Kind, size, measures and, when there are earlier ones, the version: one line in `tabular-nums`. */
export function assetFacts(record: AssetCatalogRecord): string {
  const parts = [
    formatAssetKindLabel(record.file.kind),
    formatByteSize(record.file.size_bytes),
    formatAssetMeasures(record.measures),
    record.version > 1 ? tr('assetDetail.version', { n: record.version }) : null,
  ];
  return parts.filter((piece): piece is string => piece !== null).join(' · ');
}

function DownloadLink(props: { readonly href: string; readonly filename: string; readonly testId: string }): ReactElement {
  return (
    <a
      {...part('link')}
      href={props.href}
      download={props.filename}
      data-testid={props.testId}
      className="inline-flex h-7 items-center rounded-md bg-secondary px-2.5 text-xs font-medium text-secondary-foreground transition-colors hover:bg-accent hover:text-accent-foreground"
    >
      {tr('handover.download')}
    </a>
  );
}

type DetailState =
  | { readonly id: string; readonly kind: 'loaded'; readonly detail: AssetDetailResponse }
  | { readonly id: string; readonly kind: 'error'; readonly message: string };

type ReferenceActionState =
  | { readonly id: string; readonly kind: 'adding' }
  | { readonly id: string; readonly kind: 'added' }
  | { readonly id: string; readonly kind: 'error'; readonly message: string };

export interface AssetDetailPanelProps {
  readonly sessionId: SessionId;
  readonly asset: AssetCatalogRecord;
  readonly client: AssetCatalogApiClient;
  readonly onClose: () => void;
  /** Project owning the session; paired with `artDirectionClient`, enables "Use as reference" on raster pictures. */
  readonly projectId?: ProjectId | null | undefined;
  readonly artDirectionClient?: ArtDirectionApiClient | null | undefined;
  readonly inReferences?: boolean | undefined;
  readonly onReferenceAdded?: ((projectId: ProjectId, response: ArtDirectionResponse, addedHash: Blake3Hash) => void) | undefined;
}

function MadeLine(props: { readonly detail: AssetDetailResponse }): ReactElement {
  const made = props.detail.made;
  if (made === null || made === undefined) {
    return <p data-testid="asset-detail-made">{tr('ui.agentCard.notReported')}</p>;
  }
  const { way, from } = formatAssetSource(made.source);
  return (
    <p data-testid="asset-detail-made">
      {way}
      {from !== null ? <span className="text-muted-foreground"> · {from}</span> : null}
    </p>
  );
}

/**
 * One collected file: the picture when the daemon serves its type for showing, else a download;
 * the agent's line, whether the folder still holds it, how it was made and its earlier versions.
 * No file's text is put into the page.
 */
export function AssetDetailPanel(props: AssetDetailPanelProps): ReactElement {
  const {
    sessionId,
    asset,
    client,
    onClose,
    projectId = null,
    artDirectionClient = null,
    inReferences = false,
    onReferenceAdded,
  } = props;
  useI18n();
  const [state, setState] = useState<DetailState | null>(null);
  const [refAction, setRefAction] = useState<ReferenceActionState | null>(null);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return (): void => { mountedRef.current = false; };
  }, []);

  useEffect(() => {
    let cancelled = false;
    client.getSessionAsset(sessionId, asset.id).then(
      (detail) => { if (!cancelled) setState({ id: asset.id, kind: 'loaded', detail }); },
      (err: unknown) => {
        if (!cancelled) setState({ id: asset.id, kind: 'error', message: err instanceof Error ? err.message : tr('assetDetail.unreadFile') });
      },
    );
    return (): void => { cancelled = true; };
  }, [client, sessionId, asset.id]);

  const current = state !== null && state.id === asset.id ? state : null;
  const currentRefAction = refAction !== null && refAction.id === asset.id ? refAction : null;
  const contentUrl = client.assetContentUrl(sessionId, asset.id);
  const shown = isShownPicture(asset.file);
  const targetProjectId = projectId !== null && projectId.length > 0 ? projectId : null;
  const canUseAsReference =
    targetProjectId !== null && artDirectionClient !== null && isReferenceablePicture(asset.file);
  const isAdding = currentRefAction?.kind === 'adding';
  const justAdded = currentRefAction?.kind === 'added';
  const referenceError = currentRefAction?.kind === 'error' ? currentRefAction.message : null;
  const description = asset.description ?? '';
  const folderLine = current?.kind === 'loaded' ? formatAssetInProject(current.detail.in_project) : null;
  const versions = current?.kind === 'loaded' ? [...current.detail.versions].sort((a, b) => b.version - a.version) : [];

  const handleUseAsReference = (): void => {
    if (targetProjectId === null || artDirectionClient === null || inReferences || isAdding) return;
    const targetId = asset.id;
    const targetHash = asset.file.hash;
    const promoteAsset = artDirectionClient.useAssetAsReference.bind(artDirectionClient);
    setRefAction({ id: targetId, kind: 'adding' });
    void promoteAsset(targetProjectId, { hash: targetHash, name: asset.file.filename }).then(
      (response) => {
        onReferenceAdded?.(targetProjectId, response, targetHash);
        if (mountedRef.current) {
          setRefAction((prev) => (prev?.id === targetId ? { id: targetId, kind: 'added' } : prev));
        }
      },
      (err: unknown) => {
        if (mountedRef.current) {
          setRefAction((prev) =>
            prev?.id === targetId ? { id: targetId, kind: 'error', message: referenceErrorMessage(err) } : prev,
          );
        }
      },
    );
  };

  return (
    <div className="fixed inset-y-0 right-0 z-40 flex">
      <DrawerShell
        title={asset.file.filename}
        subtitle={asset.relative_path}
        onClose={onClose}
        testId="asset-detail-panel"
        defaultWidth={560}
        maxWidth={880}
        headerActions={shown ? undefined : <DownloadLink href={contentUrl} filename={asset.file.filename} testId="asset-detail-download" />}
      >
        <div className="space-y-5 text-xs text-foreground">
          {shown ? <img {...part('well')} src={contentUrl} alt={asset.relative_path} data-testid="asset-detail-picture" className="max-w-full rounded-md bg-muted" /> : null}
          <div className="space-y-1">
            <p className="tabular-nums text-muted-foreground">{assetFacts(asset)}</p>
            {description.length > 0 ? <p data-testid="asset-detail-line">{description}</p> : null}
            {folderLine !== null ? <p data-testid="asset-detail-folder" className="text-status-warning">{folderLine}</p> : null}
          </div>
          {canUseAsReference ? (
            <div className="space-y-1">
              <div className="flex flex-wrap items-center gap-2">
                <Button
                  variant="secondary"
                  size="sm"
                  disabled={inReferences || isAdding}
                  ariaBusy={isAdding}
                  testId="asset-detail-use-as-reference"
                  onClick={handleUseAsReference}
                >
                  {inReferences ? tr('assetDetail.inRefs') : isAdding ? tr('assetDetail.adding') : tr('assetDetail.useAsRef')}
                </Button>
                {justAdded ? (
                  <p role="status" data-testid="asset-detail-reference-added" className="text-xs text-status-success">
                    {tr('assetDetail.refAdded')}
                  </p>
                ) : null}
              </div>
              <FieldErrorText message={referenceError} testId="asset-detail-reference-error" />
            </div>
          ) : null}
          {current === null ? <p className="text-muted-foreground">{tr('assetDetail.loading')}</p> : null}
          {current?.kind === 'error' ? <ErrorBanner title={tr('assetDetail.unreadTitle')} messages={[current.message]} /> : null}
          {current?.kind === 'loaded' ? (
            <section className="space-y-1.5">
              <SectionHeading title={tr('assetDetail.howMade')} />
              <MadeLine detail={current.detail} />
            </section>
          ) : null}
          {versions.length > 0 ? (
            <section className="space-y-1.5">
              <SectionHeading title={tr('assetPanel.earlier')} count={versions.length} />
              <ul className="space-y-1">
                {versions.map((version) => (
                  <li
                    key={version.id}
                    data-testid={`asset-version-${version.id}`}
                    className="flex items-center justify-between gap-3 tabular-nums text-muted-foreground"
                  >
                    <span>
                      {tr('assetDetail.version', { n: version.version })} · {formatByteSize(version.file.size_bytes)} · {formatDateTimeStamp(version.collected_at_utc_ms)}
                    </span>
                    <DownloadLink href={client.assetContentUrl(sessionId, version.id)} filename={version.file.filename} testId={`asset-version-download-${version.id}`} />
                  </li>
                ))}
              </ul>
            </section>
          ) : null}
        </div>
      </DrawerShell>
    </div>
  );
}
