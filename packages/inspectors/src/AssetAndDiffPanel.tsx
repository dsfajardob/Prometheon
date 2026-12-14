import { useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  AssetHandle,
  AssetKind,
  Blake3Hash,
  GitSnapshot,
  NodeRuntimeState,
} from '@prometheon/contracts';
import { Badge, Button, ErrorBanner, Panel } from '@prometheon/ui';
import type { BadgeTone } from '@prometheon/ui';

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

export interface DiffStatSummary {
  readonly filesChanged: number;
  readonly insertions: number;
  readonly deletions: number;
}

type AssetFetchState =
  | { readonly kind: 'idle' }
  | { readonly kind: 'loading' }
  | { readonly kind: 'loaded'; readonly content: string }
  | { readonly kind: 'error'; readonly message: string };

const MAX_INLINE_PREVIEW_CHARS = 65_536;
const MAX_DIFF_PREVIEW_LINES = 400;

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

export function summarizeUnifiedDiff(patchText: string): DiffStatSummary {
  const lines = patchText.split(/\r?\n/);
  let gitHeaders = 0;
  let fileHeaders = 0;
  let insertions = 0;
  let deletions = 0;

  for (const line of lines) {
    if (line.startsWith('diff --git ')) {
      gitHeaders += 1;
    } else if (line.startsWith('+++ ')) {
      fileHeaders += 1;
    } else if (line.startsWith('+') && !line.startsWith('+++')) {
      insertions += 1;
    } else if (line.startsWith('-') && !line.startsWith('---')) {
      deletions += 1;
    }
  }

  const filesChanged = gitHeaders > 0 ? gitHeaders : fileHeaders;
  if (filesChanged > 0 || insertions > 0 || deletions > 0) {
    return { filesChanged, insertions, deletions };
  }

  // Fallback for git --stat summary lines when raw unified hunks are omitted.
  const filesMatch = /(\d+)\s+files?\s+changed/.exec(patchText);
  const insertionsMatch = /(\d+)\s+insertions?\(\+\)/.exec(patchText);
  const deletionsMatch = /(\d+)\s+deletions?\(-\)/.exec(patchText);

  return {
    filesChanged:
      filesMatch !== null && filesMatch[1] !== undefined
        ? Number.parseInt(filesMatch[1], 10)
        : 0,
    insertions:
      insertionsMatch !== null && insertionsMatch[1] !== undefined
        ? Number.parseInt(insertionsMatch[1], 10)
        : 0,
    deletions:
      deletionsMatch !== null && deletionsMatch[1] !== undefined
        ? Number.parseInt(deletionsMatch[1], 10)
        : 0,
  };
}

function buildAssetUrl(apiBaseUrl: string, hash: Blake3Hash): string {
  const trimmedBase = apiBaseUrl.replace(/\/+$/, '');
  return `${trimmedBase}/api/assets/${encodeURIComponent(hash)}`;
}

function formatShortHash(hash: Blake3Hash): string {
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
    default:
      return kind satisfies never;
  }
}

function isTextPreviewableAsset(kind: AssetKind, mime: string): boolean {
  switch (kind) {
    case 'Text':
    case 'Code':
    case 'Log':
      return true;
    case 'Image':
    case 'Video':
    case 'Model3d':
    case 'Binary':
      return (
        mime.startsWith('text/') ||
        mime === 'application/json' ||
        mime.endsWith('+json')
      );
    default:
      return kind satisfies never;
  }
}

function getDiffLineClass(line: string): string {
  if (line.startsWith('diff --git ') || line.startsWith('index ')) {
    return 'font-semibold text-foreground';
  }
  if (line.startsWith('@@')) {
    return 'bg-status-running/12 text-status-running';
  }
  if (line.startsWith('+++') || line.startsWith('---')) {
    return 'text-muted-foreground';
  }
  if (line.startsWith('+')) {
    return 'bg-status-success/12 text-status-success';
  }
  if (line.startsWith('-')) {
    return 'bg-status-error/12 text-status-error';
  }
  return 'text-card-foreground';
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
              `Failed to load diff asset (HTTP ${String(response.status)})`,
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
          err instanceof Error ? err.message : 'Failed to load diff patch';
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
            No diff patch attached for this snapshot.
          </p>
        );
      case 'loading':
        return (
          <p
            data-testid={`diff-loading-${portId}`}
            className="font-mono text-xs text-muted-foreground"
          >
            Loading diff patch...
          </p>
        );
      case 'error':
        return (
          <ErrorBanner
            title="Diff Preview Unavailable"
            messages={[fetchState.message]}
          />
        );
      case 'loaded': {
        const trimmed = fetchState.content.trim();
        if (trimmed.length === 0) {
          return (
            <p className="text-xs text-muted-foreground">
              No diff changes recorded in this snapshot.
            </p>
          );
        }
        const summary = summarizeUnifiedDiff(fetchState.content);
        const allLines = fetchState.content.split(/\r?\n/);
        const truncated = allLines.length > MAX_DIFF_PREVIEW_LINES;
        const previewLines = truncated
          ? allLines.slice(0, MAX_DIFF_PREVIEW_LINES)
          : allLines;

        return (
          <div className="space-y-2">
            <div
              data-testid={`diff-stat-${portId}`}
              className="flex flex-wrap items-center gap-2 font-mono text-[11px] tabular-nums"
            >
              <Badge tone="neutral" className="tabular-nums">
                {`${String(summary.filesChanged)} ${summary.filesChanged === 1 ? 'file' : 'files'}`}
              </Badge>
              <Badge tone="success" className="tabular-nums">
                {`+${String(summary.insertions)}`}
              </Badge>
              <Badge tone="danger" className="tabular-nums">
                {`-${String(summary.deletions)}`}
              </Badge>
              {diffUrl !== null ? (
                <a
                  href={diffUrl}
                  target="_blank"
                  rel="noopener noreferrer"
                  className="ml-auto text-primary underline decoration-primary/40 underline-offset-2 hover:opacity-85"
                >
                  Open patch
                </a>
              ) : null}
            </div>
            <pre
              data-testid={`diff-preview-${portId}`}
              className="max-h-64 overflow-auto rounded-md border border-border bg-muted p-2 font-mono text-[11px] leading-5"
            >
              {previewLines.map((line, index) => (
                <div
                  key={`${portId}-line-${String(index)}`}
                  className={getDiffLineClass(line)}
                >
                  {line.length > 0 ? line : ' '}
                </div>
              ))}
            </pre>
            {truncated ? (
              <p className="text-[11px] tabular-nums text-muted-foreground">
                Showing first {String(MAX_DIFF_PREVIEW_LINES)} of{' '}
                {String(allLines.length)} lines.
              </p>
            ) : null}
          </div>
        );
      }
      default:
        return fetchState satisfies never;
    }
  };

  return (
    <div
      data-testid={`workspace-snapshot-${portId}`}
      className="space-y-2.5 rounded-lg border border-border bg-muted/40 p-3"
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-1.5">
          <Badge tone="warning">Workspace</Badge>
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
        <dt className="text-muted-foreground">Hidden Ref</dt>
        <dd
          className="truncate font-mono text-status-running"
          title={snapshot.hidden_ref}
        >
          {snapshot.hidden_ref}
        </dd>
        <dt className="text-muted-foreground">Commit SHA</dt>
        <dd
          className="truncate font-mono text-card-foreground"
          title={snapshot.commit_sha}
        >
          {snapshot.commit_sha}
        </dd>
        <dt className="text-muted-foreground">Repo Root</dt>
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
              `Failed to load asset preview (HTTP ${String(response.status)})`,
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
          err instanceof Error ? err.message : 'Failed to load asset preview';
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
            Loading asset preview...
          </p>
        );
      case 'error':
        return (
          <div className="mt-2">
            <ErrorBanner
              title="Asset Preview Failed"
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
              data-testid={`asset-preview-${handle.hash}`}
              className="max-h-56 overflow-auto rounded-md border border-border bg-muted p-2.5 font-mono text-[11px] leading-5 text-foreground whitespace-pre-wrap break-words"
            >
              {shownText.length > 0 ? shownText : '(empty asset)'}
            </pre>
            {isTruncated ? (
              <p className="text-[11px] tabular-nums text-muted-foreground">
                Preview truncated to 64 KB. Download the asset to inspect the
                full content.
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
      data-testid={`asset-card-${handle.hash}`}
      className="rounded-lg border border-border bg-muted/40 p-3"
    >
      <div className="flex items-start justify-between gap-2">
        <div className="min-w-0 flex-1">
          <a
            href={assetUrl}
            target="_blank"
            rel="noopener noreferrer"
            className="block truncate font-mono text-xs font-semibold text-primary hover:opacity-85 hover:underline"
            title={handle.filename}
          >
            {handle.filename}
          </a>
          <p className="mt-0.5 truncate font-mono text-[11px] text-muted-foreground">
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
          {canPreviewText ? (
            <Button
              variant="secondary"
              size="sm"
              onClick={handleTogglePreview}
              testId={`asset-preview-btn-${handle.hash}`}
            >
              {previewOpen ? 'Hide Preview' : 'Preview'}
            </Button>
          ) : null}
          <a
            href={assetUrl}
            download={handle.filename}
            data-testid={`asset-download-${handle.hash}`}
            className="inline-flex h-7 items-center justify-center rounded-md border border-border bg-secondary px-2.5 text-xs font-medium text-secondary-foreground transition-colors hover:border-border-strong hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/45"
          >
            Download
          </a>
        </div>
      </div>

      {renderInlinePreview()}
    </div>
  );
}

export function AssetAndDiffPanel(props: AssetAndDiffPanelProps): ReactElement {
  const { runtime, apiBaseUrl } = props;
  const snapshots = extractWorkspaceSnapshots(runtime);
  const assets = extractAssetHandles(runtime);

  if (snapshots.length === 0 && assets.length === 0) {
    return (
      <Panel title="Diffs & Assets" testId="asset-diff-empty">
        <p className="text-xs leading-relaxed text-muted-foreground">
          No workspace snapshots or CAS assets have been produced by this node
          yet.
        </p>
      </Panel>
    );
  }

  return (
    <div data-testid="asset-and-diff-panel" className="space-y-4">
      {snapshots.length > 0 ? (
        <Panel
          title={`Git Snapshots (${String(snapshots.length)})`}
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
          title={`CAS Assets (${String(assets.length)})`}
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
