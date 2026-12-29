import { useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import { isPassiveAudioMime, isPassiveRasterImageMime, isPassiveVideoMime } from '@prometheon/contracts';
import type {
  AssetHandle,
  AssetKind,
  Blake3Hash,
  GitSnapshot,
  NodeRuntimeState,
} from '@prometheon/contracts';
import { Badge, Button, ErrorBanner, Panel, getLocale, part, translate, useI18n } from '@prometheon/ui';
import type { BadgeTone } from '@prometheon/ui';
import { UnifiedDiffViewer } from './outputs/UnifiedDiffViewer';

export { summarizeUnifiedDiff } from './outputs/UnifiedDiffViewer';
export type { DiffStatSummary } from './outputs/UnifiedDiffViewer';

export interface AssetAndDiffPanelProps {
  readonly runtime: NodeRuntimeState | undefined;
  readonly apiBaseUrl: string;
}

export interface WorkspaceSnapshotEntry {
  readonly portId: string;
  readonly snapshot: GitSnapshot;
}

export interface AssetHandleEntry {
  readonly source: string;
  readonly handle: AssetHandle;
}

type AssetFetchState =
  | { readonly kind: 'idle' }
  | { readonly kind: 'loading' }
  | { readonly kind: 'loaded'; readonly content: string }
  | { readonly kind: 'error'; readonly message: string };

export const INLINE_TRUNCATION_THRESHOLD_BYTES: number = 65_536;
const MAX_INLINE_PREVIEW_CHARS = INLINE_TRUNCATION_THRESHOLD_BYTES;

export function extractWorkspaceSnapshots(
  runtime: NodeRuntimeState | undefined,
): readonly WorkspaceSnapshotEntry[] {
  if (runtime === undefined) {
    return [];
  }
  const snapshots: WorkspaceSnapshotEntry[] = [];
  for (const [portId, value] of Object.entries(runtime.outputs)) {
    if (value !== 'Skip' && 'Workspace' in value) {
      snapshots.push({ portId, snapshot: value.Workspace });
    }
  }
  return snapshots;
}

export function extractAssetHandles(
  runtime: NodeRuntimeState | undefined,
): readonly AssetHandleEntry[] {
  if (runtime === undefined) {
    return [];
  }
  const entries: AssetHandleEntry[] = [];
  const seen = new Set<string>();

  const addEntry = (source: string, handle: AssetHandle): void => {
    const dedupKey = `${handle.hash}::${source}`;
    if (seen.has(dedupKey)) {
      return;
    }
    seen.add(dedupKey);
    entries.push({ source, handle });
  };

  for (const [portId, value] of Object.entries(runtime.outputs)) {
    if (value === 'Skip') {
      continue;
    }
    if ('Asset' in value) {
      addEntry(`output:${portId}`, value.Asset);
    } else if ('Workspace' in value) {
      const diffAsset = value.Workspace.diff_asset;
      if (diffAsset !== undefined && diffAsset !== null) {
        addEntry(`workspace:${portId}:diff`, diffAsset);
      }
    }
  }

  if (runtime.logAsset !== null) {
    addEntry('runtime:log', runtime.logAsset);
  }

  return entries;
}

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) {
    return '0 B';
  }
  if (bytes < 1024) {
    return `${String(Math.round(bytes))} B`;
  }
  const units: readonly string[] = ['KB', 'MB', 'GB', 'TB'];
  let value = bytes / 1024;
  let unitIndex = 0;
  while (value >= 1024 && unitIndex < units.length - 1) {
    value /= 1024;
    unitIndex += 1;
  }
  const unit = units[unitIndex] ?? 'TB';
  const formatted = value >= 100 ? value.toFixed(0) : value.toFixed(1);
  return `${formatted} ${unit}`;
}

export function buildAssetUrl(apiBaseUrl: string, hash: Blake3Hash): string {
  const trimmedBase = apiBaseUrl.replace(/\/+$/, '');
  return `${trimmedBase}/api/assets/${encodeURIComponent(hash)}`;
}

export function resolveBlobDownloadUrl(apiBaseUrl: string, downloadUrlOrHash: string): string {
  const trimmed = downloadUrlOrHash.trim();
  const base = apiBaseUrl.replace(/\/+$/, '');
  if (trimmed.startsWith('/api/') && !trimmed.startsWith('//') && !trimmed.includes('://')) {
    return base.length > 0 ? `${base}${trimmed}` : trimmed;
  }
  if (/^[a-zA-Z0-9._-]+$/.test(trimmed)) {
    return buildAssetUrl(apiBaseUrl, trimmed);
  }
  return buildAssetUrl(apiBaseUrl, '');
}

export function formatShortHash(hash: Blake3Hash): string {
  return hash.length > 12 ? hash.slice(0, 12) : hash;
}

function getAssetKindTone(kind: AssetKind): BadgeTone {
  switch (kind) {
    case 'Text':
      return 'info';
    case 'Code':
      return 'accent';
    case 'Image':
      return 'success';
    case 'Video':
      return 'warning';
    case 'Model3d':
      return 'accent';
    case 'Log':
      return 'neutral';
    case 'Binary':
      return 'neutral';
    case 'Audio':
      return 'warning';
    case 'Font':
      return 'accent';
    case 'Scene':
      return 'accent';
    case 'Data':
      return 'info';
    default:
      return kind satisfies never;
  }
}

function isTextPreviewableAsset(kind: AssetKind, mime: string): boolean {
  switch (kind) {
    case 'Text':
    case 'Code':
    case 'Log':
    case 'Data':
      return true;
    case 'Image':
    case 'Video':
    case 'Model3d':
    case 'Binary':
    case 'Audio':
    case 'Font':
    case 'Scene':
      return (
        mime.startsWith('text/') ||
        mime === 'application/json' ||
        mime.endsWith('+json')
      );
    default:
      return kind satisfies never;
  }
}

interface WorkspaceSnapshotCardProps {
  readonly entry: WorkspaceSnapshotEntry;
  readonly apiBaseUrl: string;
}

function WorkspaceSnapshotCard(
  props: WorkspaceSnapshotCardProps,
): ReactElement {
  const { entry, apiBaseUrl } = props;
  const { portId, snapshot } = entry;
  const { t } = useI18n();
  const diffAsset =
    snapshot.diff_asset !== undefined && snapshot.diff_asset !== null
      ? snapshot.diff_asset
      : null;
  const diffUrl =
    diffAsset !== null ? buildAssetUrl(apiBaseUrl, diffAsset.hash) : null;

  const [resolvedFetch, setResolvedFetch] = useState<{
    readonly url: string;
    readonly state: AssetFetchState;
  } | null>(null);

  useEffect(() => {
    if (diffUrl === null) {
      return undefined;
    }

    const controller = new AbortController();

    fetch(diffUrl, { signal: controller.signal })
      .then((response: Response): Promise<string> => {
        if (!response.ok) {
          return Promise.reject(
            new Error(
              translate(getLocale(), 'assetPanel.diffHttp', { status: response.status }),
            ),
          );
        }
        return response.text();
      })
      .then((content: string): void => {
        if (!controller.signal.aborted) {
          setResolvedFetch({
            url: diffUrl,
            state: { kind: 'loaded', content },
          });
        }
      })
      .catch((err: unknown): void => {
        if (controller.signal.aborted) {
          return;
        }
        const message =
          err instanceof Error ? err.message : translate(getLocale(), 'assetPanel.diffFailed');
        setResolvedFetch({
          url: diffUrl,
          state: { kind: 'error', message },
        });
      });

    return (): void => {
      controller.abort();
    };
  }, [diffUrl]);

  const fetchState: AssetFetchState =
    diffUrl === null
      ? { kind: 'idle' }
      : resolvedFetch !== null && resolvedFetch.url === diffUrl
        ? resolvedFetch.state
        : { kind: 'loading' };

  const renderDiffBody = (): ReactElement => {
    switch (fetchState.kind) {
      case 'idle':
        return (
          <p className="text-xs text-muted-foreground">
            {t('assetPanel.noDiff')}
          </p>
        );
      case 'loading':
        return (
          <p
            data-testid={`diff-loading-${portId}`}
            className="font-mono text-xs text-muted-foreground"
          >
            {t('assetPanel.diffLoading')}
          </p>
        );
      case 'error':
        return (
          <ErrorBanner
            title={t('assetPanel.diffUnavailable')}
            messages={[fetchState.message]}
          />
        );
      case 'loaded':
        return (
          <UnifiedDiffViewer
            patch={fetchState.content}
            testIdSuffix={portId}
            openUrl={diffUrl}
          />
        );
      default:
        return fetchState satisfies never;
    }
  };

  return (
    <div
      {...part('card')}
      data-testid={`workspace-snapshot-${portId}`}
      className="space-y-2.5 rounded-lg bg-muted/50 p-3"
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-1.5">
          <Badge tone="warning">{t('assetPanel.workspace')}</Badge>
          <span className="font-mono text-xs font-medium text-card-foreground">
            {portId}
          </span>
        </div>
        <Badge tone="neutral" className="font-mono tabular-nums">
          <span title={snapshot.commit_sha}>
            {formatShortHash(snapshot.commit_sha)}
          </span>
        </Badge>
      </div>

      <dl className="grid grid-cols-[auto_1fr] gap-x-3 gap-y-1 text-xs">
        <dt className="text-muted-foreground">{t('assetPanel.hiddenRef')}</dt>
        <dd
          className="truncate font-mono text-status-running"
          title={snapshot.hidden_ref}
        >
          {snapshot.hidden_ref}
        </dd>
        <dt className="text-muted-foreground">{t('assetPanel.commit')}</dt>
        <dd
          className="truncate font-mono text-card-foreground"
          title={snapshot.commit_sha}
        >
          {snapshot.commit_sha}
        </dd>
        <dt className="text-muted-foreground">{t('assetPanel.repoRoot')}</dt>
        <dd
          className="truncate font-mono text-card-foreground"
          title={snapshot.repo_root}
        >
          {snapshot.repo_root}
        </dd>
      </dl>

      <div className="border-t border-border pt-2.5">{renderDiffBody()}</div>
    </div>
  );
}

interface AssetHandleCardProps {
  readonly entry: AssetHandleEntry;
  readonly apiBaseUrl: string;
}

function AssetHandleCard(props: AssetHandleCardProps): ReactElement {
  const { entry, apiBaseUrl } = props;
  const { source, handle } = entry;
  const assetUrl = buildAssetUrl(apiBaseUrl, handle.hash);
  const canPreviewText = isTextPreviewableAsset(handle.kind, handle.mime);
  const { t } = useI18n();

  const [previewOpen, setPreviewOpen] = useState<boolean>(false);
  const [resolvedPreview, setResolvedPreview] = useState<{
    readonly url: string;
    readonly state: AssetFetchState;
  } | null>(null);

  useEffect(() => {
    if (!previewOpen) {
      return undefined;
    }

    const controller = new AbortController();

    fetch(assetUrl, { signal: controller.signal })
      .then((response: Response): Promise<string> => {
        if (!response.ok) {
          return Promise.reject(
            new Error(
              translate(getLocale(), 'assetPanel.previewHttp', { status: response.status }),
            ),
          );
        }
        return response.text();
      })
      .then((content: string): void => {
        if (!controller.signal.aborted) {
          setResolvedPreview({
            url: assetUrl,
            state: { kind: 'loaded', content },
          });
        }
      })
      .catch((err: unknown): void => {
        if (controller.signal.aborted) {
          return;
        }
        const message =
          err instanceof Error ? err.message : translate(getLocale(), 'assetPanel.previewFailed');
        setResolvedPreview({
          url: assetUrl,
          state: { kind: 'error', message },
        });
      });

    return (): void => {
      controller.abort();
    };
  }, [previewOpen, assetUrl]);

  const previewState: AssetFetchState = !previewOpen
    ? { kind: 'idle' }
    : resolvedPreview !== null && resolvedPreview.url === assetUrl
      ? resolvedPreview.state
      : { kind: 'loading' };

  const handleTogglePreview = (): void => {
    setPreviewOpen((prev) => {
      const next = !prev;
      if (next) {
        setResolvedPreview(null);
      }
      return next;
    });
  };

  const renderInlinePreview = (): ReactElement | null => {
    if (!previewOpen) {
      return null;
    }

    switch (previewState.kind) {
      case 'idle':
      case 'loading':
        return (
          <p className="mt-2 font-mono text-xs text-muted-foreground">
            {t('assetPanel.previewLoading')}
          </p>
        );
      case 'error':
        return (
          <div className="mt-2">
            <ErrorBanner
              title={t('assetPanel.previewError')}
              messages={[previewState.message]}
            />
          </div>
        );
      case 'loaded': {
        const isTruncated =
          previewState.content.length > MAX_INLINE_PREVIEW_CHARS;
        const shownText = isTruncated
          ? previewState.content.slice(0, MAX_INLINE_PREVIEW_CHARS)
          : previewState.content;
        return (
          <div className="mt-2 space-y-1">
            <pre
              {...part('code')}
              data-testid={`asset-preview-${handle.hash}`}
              className="max-h-56 overflow-auto rounded-md bg-muted p-2.5 font-mono text-2xs leading-5 text-foreground whitespace-pre-wrap break-words"
            >
              {shownText.length > 0 ? shownText : t('assetPanel.emptyAsset')}
            </pre>
            {isTruncated ? (
              <p className="text-2xs tabular-nums text-muted-foreground">
                {t('assetPanel.truncated')}
              </p>
            ) : null}
          </div>
        );
      }
      default:
        return previewState satisfies never;
    }
  };

  return (
    <div
      {...part('card')}
      data-testid={`asset-card-${handle.hash}`}
      className="rounded-lg bg-muted/50 p-3"
    >
      <div className="flex items-start justify-between gap-2">
        <div className="min-w-0 flex-1">
          <a
            {...part('link')}
            href={assetUrl}
            target="_blank"
            rel="noopener noreferrer"
            className="block truncate font-mono text-xs font-semibold text-primary hover:opacity-85 hover:underline"
            title={handle.filename}
          >
            {handle.filename}
          </a>
          <p className="mt-0.5 truncate font-mono text-2xs text-muted-foreground">
            {source} · {handle.mime}
          </p>
        </div>
        <Badge tone={getAssetKindTone(handle.kind)}>{handle.kind}</Badge>
      </div>

      <div className="mt-2 flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap items-center gap-1.5">
          <Badge tone="neutral" className="font-mono tabular-nums">
            {formatBytes(handle.size_bytes)}
          </Badge>
          <Badge tone="neutral" className="font-mono">
            <span title={handle.hash}>
              {`blake3:${formatShortHash(handle.hash)}`}
            </span>
          </Badge>
        </div>

        <div className="flex items-center gap-1.5">
          {handle.kind === 'Scene' ? (
            <a {...part('button', { variant: 'primary', size: 'sm' })} href={assetUrl} target="_blank" rel="noopener noreferrer" data-testid={`asset-scene-open-${handle.hash}`} className="inline-flex h-7 items-center justify-center rounded-md bg-primary-solid px-2.5 text-xs font-medium text-primary-solid-foreground transition-opacity hover:brightness-110 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/45">
              {t('assetPanel.openTab')}
            </a>
          ) : null}
          {canPreviewText ? (
            <Button
              variant="secondary"
              size="sm"
              onClick={handleTogglePreview}
              testId={`asset-preview-btn-${handle.hash}`}
            >
              {t(previewOpen ? 'assetPanel.hidePreview' : 'assetPanel.preview')}
            </Button>
          ) : null}
          <a
            {...part('button', { variant: 'secondary', size: 'sm' })}
            href={assetUrl}
            download={handle.filename}
            data-testid={`asset-download-${handle.hash}`}
            className="inline-flex h-7 items-center justify-center rounded-md bg-secondary px-2.5 text-xs font-medium text-secondary-foreground transition-colors hover:border-border-strong hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/45"
          >
            {t('invocation.download')}
          </a>
        </div>
      </div>

      {isPassiveRasterImageMime(handle.mime) ? (
        <img {...part('well')} src={assetUrl} alt={handle.filename} loading="lazy" data-testid={`asset-image-${handle.hash}`} className="mt-2 max-h-48 max-w-full rounded-md bg-muted object-contain" />
      ) : isPassiveAudioMime(handle.mime) ? (
        <audio controls preload="metadata" src={assetUrl} aria-label={handle.filename} data-testid={`asset-audio-${handle.hash}`} className="mt-2 w-full" />
      ) : isPassiveVideoMime(handle.mime) ? (
        <video {...part('well')} controls preload="metadata" src={assetUrl} aria-label={handle.filename} data-testid={`asset-video-${handle.hash}`} className="mt-2 max-h-56 w-full rounded-md bg-muted" />
      ) : null}

      {renderInlinePreview()}
    </div>
  );
}

export function AssetAndDiffPanel(props: AssetAndDiffPanelProps): ReactElement {
  const { runtime, apiBaseUrl } = props;
  const snapshots = extractWorkspaceSnapshots(runtime);
  const assets = extractAssetHandles(runtime);
  const { t } = useI18n();

  if (snapshots.length === 0 && assets.length === 0) {
    return (
      <Panel title={t('inspector.tab.assets')} testId="asset-diff-empty">
        <p className="text-xs leading-relaxed text-muted-foreground">
          {t('assetPanel.empty')}
        </p>
      </Panel>
    );
  }

  return (
    <div data-testid="asset-and-diff-panel" className="space-y-4">
      {snapshots.length > 0 ? (
        <Panel
          title={t('assetPanel.snapshots', { count: snapshots.length })}
          className="tabular-nums"
          testId="git-snapshots-panel"
        >
          <div className="space-y-3">
            {snapshots.map((entry) => (
              <WorkspaceSnapshotCard
                key={`${entry.portId}:${entry.snapshot.commit_sha}:${entry.snapshot.hidden_ref}`}
                entry={entry}
                apiBaseUrl={apiBaseUrl}
              />
            ))}
          </div>
        </Panel>
      ) : null}

      {assets.length > 0 ? (
        <Panel
          title={t('assetPanel.assets', { count: assets.length })}
          className="tabular-nums"
          testId="cas-assets-panel"
        >
          <div className="space-y-2.5">
            {assets.map((entry) => (
              <AssetHandleCard
                key={`${entry.source}:${entry.handle.hash}`}
                entry={entry}
                apiBaseUrl={apiBaseUrl}
              />
            ))}
          </div>
        </Panel>
      ) : null}
    </div>
  );
}
