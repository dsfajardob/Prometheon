import type { ReactElement, ReactNode } from 'react';
import type { SpecDiffLineKind } from '@prometheon/contracts';
import { Badge, part, useI18n } from '@prometheon/ui';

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

/** The colour of an added, removed or unchanged line, shared by every diff viewer. */
export const DIFF_LINE_CLASS: Readonly<Record<SpecDiffLineKind, string>> = {
  added: 'bg-status-success/12 text-status-success',
  removed: 'bg-status-error/12 text-status-error',
  context: 'text-card-foreground',
};

export interface DiffLineRowProps {
  readonly className: string;
  /** Semantic diff line kind for theming (`added`, `removed`, or `context`). */
  readonly kind?: SpecDiffLineKind | undefined;
  /** Line number gutters (old and new, or one side); none for a raw patch line. */
  readonly numbers?: readonly (number | null | undefined)[] | undefined;
  readonly sign?: string | undefined;
  /** A long line wraps under its own text, never under the number gutters. */
  readonly wrap?: boolean | undefined;
  readonly children: ReactNode;
}

/** One line of a diff: its number gutters, its sign and its text. */
export function DiffLineRow(props: DiffLineRowProps): ReactElement {
  const { className, kind, numbers, sign, wrap = false, children } = props;
  const gutters = numbers?.map((n, i) => (
    <span key={i} data-diff-gutter="" className="inline-block w-10 shrink-0 select-none pr-2 text-right tabular-nums text-muted-foreground">
      {n ?? ''}
    </span>
  ));
  const mark = sign !== undefined ? <span className="shrink-0 select-none pr-1">{sign}</span> : null;
  return (
    <div {...(kind !== undefined ? part('diff-line', { kind }) : {})} className={wrap ? `flex ${className}` : className}>
      {gutters}
      {mark}
      {wrap ? <span className="min-w-0 flex-1 whitespace-pre-wrap [overflow-wrap:anywhere]">{children}</span> : children}
    </div>
  );
}

function getDiffLineKind(line: string): SpecDiffLineKind | undefined {
  if (line.startsWith('diff --git ') || line.startsWith('index ') || line.startsWith('@@') || line.startsWith('+++') || line.startsWith('---')) {
    return undefined;
  }
  if (line.startsWith('+')) return 'added';
  if (line.startsWith('-')) return 'removed';
  return 'context';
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
    return DIFF_LINE_CLASS.added;
  }
  if (line.startsWith('-')) {
    return DIFF_LINE_CLASS.removed;
  }
  return DIFF_LINE_CLASS.context;
}

/** A unified diff with its file and line counts, shared by snapshots and `code_diff` artifacts. */
export function UnifiedDiffViewer(props: UnifiedDiffViewerProps): ReactElement {
  const { patch, testIdSuffix, openUrl } = props;
  const { t } = useI18n();
  if (patch.trim().length === 0) {
    return <p className="text-xs text-muted-foreground">{t('unifiedDiff.none')}</p>;
  }
  const summary = summarizeUnifiedDiff(patch);
  const allLines = patch.split(/\r?\n/);
  const truncated = allLines.length > MAX_DIFF_PREVIEW_LINES;
  const previewLines = truncated ? allLines.slice(0, MAX_DIFF_PREVIEW_LINES) : allLines;

  return (
    <div className="space-y-2">
      <div
        data-testid={`diff-stat-${testIdSuffix}`}
        className="flex flex-wrap items-center gap-2 font-mono text-2xs tabular-nums"
      >
        <Badge tone="neutral" className="tabular-nums">
          {t(summary.filesChanged === 1 ? 'cardDiff.files.one' : 'cardDiff.files.other', { count: summary.filesChanged })}
        </Badge>
        <Badge tone="success" className="tabular-nums">{`+${String(summary.insertions)}`}</Badge>
        <Badge tone="danger" className="tabular-nums">{`-${String(summary.deletions)}`}</Badge>
        {openUrl !== null && openUrl !== undefined ? (
          <a
            {...part('link')}
            href={openUrl}
            target="_blank"
            rel="noopener noreferrer"
            className="ml-auto text-primary underline decoration-primary/40 underline-offset-2 hover:opacity-85"
          >
            {t('unifiedDiff.open')}
          </a>
        ) : null}
      </div>
      <pre
        {...part('code')}
        data-testid={`diff-preview-${testIdSuffix}`}
        className="max-h-96 overflow-auto rounded-md bg-muted p-2 font-mono text-2xs leading-5"
      >
        {previewLines.map((line, index) => (
          <DiffLineRow key={`${testIdSuffix}-line-${String(index)}`} kind={getDiffLineKind(line)} className={getDiffLineClass(line)}>
            {line.length > 0 ? line : ' '}
          </DiffLineRow>
        ))}
      </pre>
      {truncated ? (
        <p className="text-2xs tabular-nums text-muted-foreground">
          Showing first {String(MAX_DIFF_PREVIEW_LINES)} of {String(allLines.length)} lines.
        </p>
      ) : null}
    </div>
  );
}
