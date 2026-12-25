import { useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import type { AssetCatalogRecord, AssetDetailResponse, AssetHandle, SessionId } from '@prometheon/contracts';
import type { AssetCatalogApiClient } from '@prometheon/domain';
import { DrawerShell, ErrorBanner, SectionHeading } from '@prometheon/ui';
import {
  formatAssetInProject,
  formatAssetKindLabel,
  formatAssetMeasures,
  formatAssetSource,
  formatByteSize,
  formatDateTimeStamp,
} from './sessionFormatters';

/** The picture types the daemon serves for showing (its passive list); every other file is a download. */
const SHOWN_PICTURE_MIMES: ReadonlySet<string> = new Set(['image/png', 'image/jpeg', 'image/gif', 'image/webp']);

function isShownPicture(file: AssetHandle): boolean {
  const essence = (file.mime.split(';')[0] ?? '').trim().toLowerCase();
  return file.kind === 'Image' && SHOWN_PICTURE_MIMES.has(essence);
}

/** Kind, size, measures and, when there are earlier ones, the version: one line in `tabular-nums`. */
export function assetFacts(record: AssetCatalogRecord): string {
  const parts = [
    formatAssetKindLabel(record.file.kind),
    formatByteSize(record.file.size_bytes),
    formatAssetMeasures(record.measures),
    record.version > 1 ? `Version ${String(record.version)}` : null,
  ];
  return parts.filter((part): part is string => part !== null).join(' · ');
}

function DownloadLink(props: { readonly href: string; readonly filename: string; readonly testId: string }): ReactElement {
  return (
    <a
      href={props.href}
      download={props.filename}
      data-testid={props.testId}
      className="inline-flex h-7 items-center rounded-md bg-secondary px-2.5 text-xs font-medium text-secondary-foreground transition-colors hover:bg-accent hover:text-accent-foreground"
    >
      Download
    </a>
  );
}

type DetailState =
  | { readonly id: string; readonly kind: 'loaded'; readonly detail: AssetDetailResponse }
  | { readonly id: string; readonly kind: 'error'; readonly message: string };

export interface AssetDetailPanelProps {
  readonly sessionId: SessionId;
  readonly asset: AssetCatalogRecord;
  readonly client: AssetCatalogApiClient;
  readonly onClose: () => void;
}

function MadeLine(props: { readonly detail: AssetDetailResponse }): ReactElement {
  const made = props.detail.made;
  if (made === null || made === undefined) {
    return <p data-testid="asset-detail-made">Not reported</p>;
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
  const { sessionId, asset, client, onClose } = props;
  const [state, setState] = useState<DetailState | null>(null);

  useEffect(() => {
    let cancelled = false;
    client.getSessionAsset(sessionId, asset.id).then(
      (detail) => { if (!cancelled) setState({ id: asset.id, kind: 'loaded', detail }); },
      (err: unknown) => {
        if (!cancelled) setState({ id: asset.id, kind: 'error', message: err instanceof Error ? err.message : 'Could not read this file.' });
      },
    );
    return (): void => { cancelled = true; };
  }, [client, sessionId, asset.id]);

  const current = state !== null && state.id === asset.id ? state : null;
  const contentUrl = client.assetContentUrl(sessionId, asset.id);
  const shown = isShownPicture(asset.file);
  const description = asset.description ?? '';
  const folderLine = current?.kind === 'loaded' ? formatAssetInProject(current.detail.in_project) : null;
  const versions = current?.kind === 'loaded' ? [...current.detail.versions].sort((a, b) => b.version - a.version) : [];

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
          {shown ? <img src={contentUrl} alt={asset.relative_path} data-testid="asset-detail-picture" className="max-w-full rounded-md bg-muted" /> : null}
          <div className="space-y-1">
            <p className="tabular-nums text-muted-foreground">{assetFacts(asset)}</p>
            {description.length > 0 ? <p data-testid="asset-detail-line">{description}</p> : null}
            {folderLine !== null ? <p data-testid="asset-detail-folder" className="text-status-warning">{folderLine}</p> : null}
          </div>
          {current === null ? <p className="text-muted-foreground">Loading…</p> : null}
          {current?.kind === 'error' ? <ErrorBanner title="Could not read this file" messages={[current.message]} /> : null}
          {current?.kind === 'loaded' ? (
            <section className="space-y-1.5">
              <SectionHeading title="How it was made" />
              <MadeLine detail={current.detail} />
            </section>
          ) : null}
          {versions.length > 0 ? (
            <section className="space-y-1.5">
              <SectionHeading title="Earlier versions" count={versions.length} />
              <ul className="space-y-1">
                {versions.map((version) => (
                  <li
                    key={version.id}
                    data-testid={`asset-version-${version.id}`}
                    className="flex items-center justify-between gap-3 tabular-nums text-muted-foreground"
                  >
                    <span>
                      Version {String(version.version)} · {formatByteSize(version.file.size_bytes)} · {formatDateTimeStamp(version.collected_at_utc_ms)}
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
