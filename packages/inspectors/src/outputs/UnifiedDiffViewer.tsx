import type { ReactElement } from 'react';
import { Badge } from '@prometheon/ui';

export interface DiffStatSummary {
  readonly filesChanged: number;
  readonly insertions: number;
  readonly deletions: number;
}

export interface UnifiedDiffViewerProps {
  readonly patch: string;
  /** Suffix of the `diff-stat-*` and `diff-preview-*` test ids. */
  readonly testIdSuffix: string;
  readonly openUrl?: string | null | undefined;
}

const MAX_DIFF_PREVIEW_LINES = 400;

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
  const count = (pattern: RegExp): number => {
    const match = pattern.exec(patchText);
    return match !== null && match[1] !== undefined ? Number.parseInt(match[1], 10) : 0;
  };
  return {
    filesChanged: count(/(\d+)\s+files?\s+changed/),
    insertions: count(/(\d+)\s+insertions?\(\+\)/),
    deletions: count(/(\d+)\s+deletions?\(-\)/),
  };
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

/** A unified diff with its file and line counts, shared by snapshots and `code_diff` artifacts. */
export function UnifiedDiffViewer(props: UnifiedDiffViewerProps): ReactElement {
  const { patch, testIdSuffix, openUrl } = props;
  if (patch.trim().length === 0) {
    return <p className="text-xs text-muted-foreground">No diff changes recorded.</p>;
  }
  const summary = summarizeUnifiedDiff(patch);
  const allLines = patch.split(/\r?\n/);
  const truncated = allLines.length > MAX_DIFF_PREVIEW_LINES;
  const previewLines = truncated ? allLines.slice(0, MAX_DIFF_PREVIEW_LINES) : allLines;

  return (
    <div className="space-y-2">
      <div
        data-testid={`diff-stat-${testIdSuffix}`}
        className="flex flex-wrap items-center gap-2 font-mono text-[11px] tabular-nums"
      >
        <Badge tone="neutral" className="tabular-nums">
          {`${String(summary.filesChanged)} ${summary.filesChanged === 1 ? 'file' : 'files'}`}
        </Badge>
        <Badge tone="success" className="tabular-nums">{`+${String(summary.insertions)}`}</Badge>
        <Badge tone="danger" className="tabular-nums">{`-${String(summary.deletions)}`}</Badge>
        {openUrl !== null && openUrl !== undefined ? (
          <a
            href={openUrl}
            target="_blank"
            rel="noopener noreferrer"
            className="ml-auto text-primary underline decoration-primary/40 underline-offset-2 hover:opacity-85"
          >
            Open patch
          </a>
        ) : null}
      </div>
      <pre
        data-testid={`diff-preview-${testIdSuffix}`}
        className="max-h-96 overflow-auto rounded-md bg-muted p-2 font-mono text-[11px] leading-5"
      >
        {previewLines.map((line, index) => (
          <div key={`${testIdSuffix}-line-${String(index)}`} className={getDiffLineClass(line)}>
            {line.length > 0 ? line : ' '}
          </div>
        ))}
      </pre>
      {truncated ? (
        <p className="text-[11px] tabular-nums text-muted-foreground">
          Showing first {String(MAX_DIFF_PREVIEW_LINES)} of {String(allLines.length)} lines.
        </p>
      ) : null}
    </div>
  );
}
