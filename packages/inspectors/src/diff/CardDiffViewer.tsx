import { Fragment, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type { MouseEvent as ReactMouseEvent, ReactElement, ReactNode } from 'react';
import type {
  AssetCatalogRecord,
  Blake3Hash,
  CardDiffFile,
  CardDiffResponse,
  DiffFileStatus,
  DiffHunk,
  DiffLinesResponse,
  NewReviewComment,
  ReviewComment,
  ReviewCommentId,
  ReviewCommentPatch,
  SpecDiffLine,
} from '@prometheon/contracts';
import { Button, Icon, Input, ToggleGroup, ToggleGroupItem, isEditableElementFocused, part, useI18n } from '@prometheon/ui';
import { DIFF_LINE_CLASS, DiffLineRow } from '../outputs/UnifiedDiffViewer';
import { getHighlightTokenClassName, highlightLanguageOfPath, tokenizeHighlightLine } from '../codeHighlight';
import type { HighlightLanguage } from '../codeHighlight';
import { CardMediaDiffBlock, isMediaDiffFile, matchCatalogAsset } from './CardMediaDiffBlock';
import type { CardDiffMediaSupport } from './CardMediaDiffBlock';
import { InlineCommentComposer, InlineCommentThread, formatLineRange } from './InlineCommentThread';

export type DiffSide = 'base' | 'head';
type ViewMode = 'unified' | 'split';

/**
 * A stored diff (a step's change set) passes only `diff`: no more lines, no picture, no viewed
 * box and no since-last-review switch, since each of those reads Git again.
 */
export interface CardDiffViewerProps {
  readonly diff: CardDiffResponse;
  /** The unchanged lines `startLine..startLine+count` of a file at the head commit; without it no 'Show more lines'. */
  readonly onLoadLines?: ((path: string, startLine: number, count: number) => Promise<DiffLinesResponse>) | undefined;
  /** The same file with its hunks, for a large or generated file; without it no 'Load diff' is offered. */
  readonly onLoadFileDiff?: ((path: string) => Promise<CardDiffFile>) | undefined;
  /** Without it a picture is not shown: it reads 'Binary file, not shown'. */
  readonly rawUrl?: ((path: string, side: DiffSide) => string) | undefined;
  /** The parent owns the marks: `viewed` comes back in `diff.files`. Without it no viewed box. */
  readonly onViewedChange?: ((path: string, patchHash: Blake3Hash, viewed: boolean) => void) | undefined;
  readonly sinceLastReview?: boolean | undefined;
  readonly onSinceLastReviewChange?: ((next: boolean) => void) | undefined;
  /** The since-last-review switch shows only when an earlier review exists. */
  readonly hasEarlierReview?: boolean | undefined;
  /** The review actions, at the end of the top bar. */
  readonly actions?: ReactNode | undefined;
  /** Where Unified or Split is remembered in localStorage. */
  readonly storageKey?: string | undefined;
  /** Inline review comments on this card's diff (already re-anchored by the daemon). */
  readonly comments?: readonly ReviewComment[] | undefined;
  readonly onCreateComment?: ((comment: NewReviewComment) => Promise<void>) | undefined;
  readonly onUpdateComment?: ((commentId: ReviewCommentId, patch: ReviewCommentPatch) => Promise<void>) | undefined;
  readonly onDeleteComment?: ((commentId: ReviewCommentId) => Promise<void>) | undefined;
  /** Optional catalog/diff-pair lookups and candidate-swap callback for media files in this diff. */
  readonly media?: CardDiffMediaSupport | undefined;
  /** The Keyboard setting, read at each key press: off, `C`, `J` and `K` do nothing. Without it they answer. */
  readonly singleKeysEnabled?: (() => boolean) | undefined;
  /** Opens the file in the person's editor; without it no Open in editor button. */
  readonly onOpenFile?: ((path: string) => void) | undefined;
}

const CHUNK_ROWS = 200;
const ROW_PX = 20;
const MORE_LINES = 20;
const SIGN = { added: '+', removed: '-', context: ' ' } as const;
const STATUS_MARK: Readonly<Record<DiffFileStatus, readonly [string, string]>> = {
  added: ['A', 'text-status-success'],
  modified: ['M', 'text-status-warning'],
  deleted: ['D', 'text-status-error'],
  renamed: ['R', 'text-status-running'],
};

interface SplitRow { readonly left: SpecDiffLine | null; readonly right: SpecDiffLine | null }
interface ShownHunk { readonly hunk: DiffHunk; readonly lines: readonly SpecDiffLine[]; readonly above: number; readonly aboveStart: number }
interface LineSelection { readonly headSha: string; readonly path: string; readonly startLine: number; readonly endLine: number }
interface FileCommentBuckets {
  readonly aboveFile: readonly ReviewComment[];
  readonly inlineNew: ReadonlyMap<number, readonly ReviewComment[]>;
  readonly inlineOld: ReadonlyMap<number, readonly ReviewComment[]>;
}

const isGutterTarget = (target: EventTarget | null): boolean =>
  target instanceof Element && target.closest('[data-diff-gutter]') !== null;

function partitionFileComments(
  fileComments: readonly ReviewComment[],
  merged: readonly ShownHunk[] | null,
): FileCommentBuckets {
  const renderedNew = new Set<number>();
  const renderedOld = new Set<number>();
  if (merged !== null) {
    for (const m of merged) {
      for (const line of m.lines) {
        if (line.new_line != null) renderedNew.add(line.new_line);
        if (line.old_line != null) renderedOld.add(line.old_line);
      }
    }
  }
  const aboveFile: ReviewComment[] = [];
  const inlineNew = new Map<number, ReviewComment[]>();
  const inlineOld = new Map<number, ReviewComment[]>();
  for (const c of fileComments) {
    if (c.anchor_status === 'LineChanged') {
      aboveFile.push(c);
      continue;
    }
    const rendered = c.side === 'New' ? renderedNew : renderedOld;
    if (!rendered.has(c.end_line)) {
      aboveFile.push(c);
      continue;
    }
    const target = c.side === 'New' ? inlineNew : inlineOld;
    const bucket = target.get(c.end_line);
    if (bucket === undefined) target.set(c.end_line, [c]);
    else bucket.push(c);
  }
  return { aboveFile, inlineNew, inlineOld };
}

/** Clamps a range from `anchor` toward `target` to lines on screen in the same hunk and consecutive with `anchor`. */
function clampLineRange(
  merged: readonly ShownHunk[],
  anchor: number,
  target: number,
): { readonly startLine: number; readonly endLine: number } | null {
  const hunk = merged.find((h) => h.lines.some((line) => line.new_line === anchor));
  if (hunk === undefined) return null;
  const onScreen = new Set<number>();
  for (const line of hunk.lines) {
    if (line.new_line != null) onScreen.add(line.new_line);
  }
  const step = target >= anchor ? 1 : -1;
  let end = anchor;
  while (end !== target && onScreen.has(end + step)) {
    end += step;
  }
  return { startLine: Math.min(anchor, end), endLine: Math.max(anchor, end) };
}

function collectQuotedLines(file: CardDiffFile, extra: ReadonlyMap<number, string>, startLine: number, endLine: number): string {
  const byLine = new Map<number, string>();
  for (const h of file.hunks ?? []) {
    for (const line of h.lines) {
      if (line.new_line != null && line.new_line >= startLine && line.new_line <= endLine) byLine.set(line.new_line, line.text);
    }
  }
  for (const [n, text] of extra) {
    if (n >= startLine && n <= endLine && !byLine.has(n)) byLine.set(n, text);
  }
  return [...byLine.entries()].sort(([a], [b]) => a - b).map(([, text]) => text).join('\n');
}

const firstNew = (h: DiffHunk): number => (h.new_lines === 0 ? h.new_start + 1 : h.new_start);
const firstOld = (h: DiffHunk): number => (h.old_lines === 0 ? h.old_start + 1 : h.old_start);
const lastNew = (h: DiffHunk): number => firstNew(h) + h.new_lines - 1;
const dirOf = (path: string): string => path.slice(0, Math.max(path.lastIndexOf('/'), 0));

function contextLines(extra: ReadonlyMap<number, string>, from: number, to: number, offset: number): SpecDiffLine[] {
  const numbers = [...extra.keys()].filter((n) => n >= from && n <= to).sort((a, b) => a - b);
  return numbers.map((n) => ({ kind: 'context', text: extra.get(n) ?? '', old_line: n + offset, new_line: n }));
}

/** The hunks with the lines loaded around them merged in, each new line number once. */
function mergeHunks(hunks: readonly DiffHunk[], extra: ReadonlyMap<number, string>): ShownHunk[] {
  return hunks.map((hunk, i) => {
    const prev = hunks[i - 1];
    const gapStart = prev === undefined ? 1 : lastNew(prev) + 1;
    const above = contextLines(extra, gapStart, firstNew(hunk) - 1, firstOld(hunk) - firstNew(hunk));
    const top = above[0]?.new_line ?? firstNew(hunk);
    const aboveStart = Math.max(gapStart, top - MORE_LINES);
    const below = i === hunks.length - 1
      ? contextLines(extra, lastNew(hunk) + 1, Number.MAX_SAFE_INTEGER, firstOld(hunk) + hunk.old_lines - firstNew(hunk) - hunk.new_lines)
      : [];
    return { hunk, lines: [...above, ...hunk.lines, ...below], above: top - aboveStart, aboveStart };
  });
}

/** Removed and added lines of a run side by side; an unchanged line on both sides. */
function pairLines(lines: readonly SpecDiffLine[]): SplitRow[] {
  const rows: SplitRow[] = [];
  let removed: SpecDiffLine[] = [];
  let added: SpecDiffLine[] = [];
  const flush = (): void => {
    for (let i = 0; i < Math.max(removed.length, added.length); i += 1) {
      rows.push({ left: removed[i] ?? null, right: added[i] ?? null });
    }
    removed = [];
    added = [];
  };
  for (const line of lines) {
    if (line.kind === 'removed') {
      if (added.length > 0) flush();
      removed.push(line);
    } else if (line.kind === 'added') {
      added.push(line);
    } else {
      flush();
      rows.push({ left: line, right: line });
    }
  }
  flush();
  return rows;
}

function readMode(key: string | undefined): ViewMode {
  try {
    return key !== undefined && localStorage.getItem(key) === 'split' ? 'split' : 'unified';
  } catch {
    return 'unified';
  }
}

interface FileState {
  readonly extra: Readonly<Record<string, ReadonlyMap<number, string>>>;
  readonly ended: ReadonlySet<string>;
  readonly loaded: Readonly<Record<string, CardDiffFile>>;
  readonly open: Readonly<Record<string, boolean>>;
  readonly errors: Readonly<Record<string, string>>;
}

function withError(errors: Readonly<Record<string, string>>, key: string, message: string | null): Readonly<Record<string, string>> {
  const next = { ...errors };
  if (message === null) delete next[key];
  else next[key] = message;
  return next;
}

const EMPTY_STATE: FileState = { extra: {}, ended: new Set(), loaded: {}, open: {}, errors: {} };

interface ChunkProps {
  readonly chunkKey: string;
  readonly register: (key: string, el: Element | null) => void;
  readonly children: ReactNode;
}

/** A run of rows watched for nearing the viewport; its ref is stable, so a render does not observe it again. */
function Chunk({ chunkKey, register, children }: ChunkProps): ReactElement {
  const ref = useCallback((el: HTMLDivElement | null): void => { register(chunkKey, el); }, [chunkKey, register]);
  return <div data-chunk={chunkKey} ref={ref}>{children}</div>;
}

/** The card review screen's diff: a file tree, unified or split hunks, viewed marks, more lines. */
export function CardDiffViewer(props: CardDiffViewerProps): ReactElement {
  const { diff, onLoadLines, onLoadFileDiff, rawUrl, onViewedChange, storageKey, comments, onCreateComment, onUpdateComment, onDeleteComment, media, singleKeysEnabled, onOpenFile } = props;
  const files = useMemo(
    () => [...diff.files].sort((a, b) => dirOf(a.path).localeCompare(dirOf(b.path)) || a.path.localeCompare(b.path)),
    [diff.files],
  );
  const { t } = useI18n();
  const [mode, setMode] = useState<ViewMode>(() => readMode(storageKey));
  const [filter, setFilter] = useState('');
  const [state, setState] = useState<FileState>(EMPTY_STATE);
  const [near, setNear] = useState<ReadonlySet<string>>(() => new Set());
  const [current, setCurrent] = useState<string | null>(null);
  const [composer, setComposer] = useState<LineSelection | null>(null);
  const [dragRange, setDragRange] = useState<LineSelection | null>(null);
  const currentRef = useRef<string | null>(null);
  const anchorRef = useRef<{ readonly headSha: string; readonly path: string; readonly line: number } | null>(null);
  const dragRef = useRef<{ readonly path: string; readonly anchor: number; startLine: number; endLine: number; moved: boolean } | null>(null);
  const suppressClickRef = useRef(false);
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const observerRef = useRef<IntersectionObserver | null>(null);
  const chunks = useRef(new Map<string, Element>());
  const noObserver = typeof IntersectionObserver === 'undefined';

  const activeComposer = composer !== null && composer.headSha === diff.head_sha ? composer : null;
  const highlight = dragRange !== null && dragRange.headSha === diff.head_sha ? dragRange : activeComposer;

  const { byPath: commentsByPath, unmatched: unmatchedComments } = useMemo(() => {
    const paths = new Set(files.map((f) => f.path));
    const byPath = new Map<string, ReviewComment[]>();
    const unmatched: ReviewComment[] = [];
    for (const c of comments ?? []) {
      if (!paths.has(c.path)) {
        unmatched.push(c);
        continue;
      }
      const bucket = byPath.get(c.path);
      if (bucket === undefined) byPath.set(c.path, [c]);
      else bucket.push(c);
    }
    return { byPath, unmatched };
  }, [comments, files]);

  useEffect(() => {
    if (noObserver) return undefined;
    const observer = new IntersectionObserver((entries) => {
      setNear((prev) => {
        const next = new Set(prev);
        for (const entry of entries) {
          const key = entry.target.getAttribute('data-chunk');
          if (key === null) continue;
          if (entry.isIntersecting) next.add(key);
          else next.delete(key);
        }
        return next.size === prev.size && [...next].every((k) => prev.has(k)) ? prev : next;
      });
    }, { root: scrollRef.current, rootMargin: '800px 0px' });
    observerRef.current = observer;
    for (const el of chunks.current.values()) observer.observe(el);
    return (): void => { observer.disconnect(); observerRef.current = null; };
  }, [noObserver]);

  const registerChunk = useCallback((key: string, el: Element | null): void => {
    const previous = chunks.current.get(key);
    if (previous !== undefined) observerRef.current?.unobserve(previous);
    if (el === null) { chunks.current.delete(key); return; }
    chunks.current.set(key, el);
    observerRef.current?.observe(el);
  }, []);

  const goTo = useCallback((index: number): void => {
    const file = files[index];
    if (file === undefined) return;
    currentRef.current = file.path;
    setCurrent(file.path);
    const sectionEls = scrollRef.current?.querySelectorAll('section[data-path]') ?? [];
    [...sectionEls].find((el) => el.getAttribute('data-path') === file.path)?.scrollIntoView({ block: 'start' });
  }, [files]);

  useEffect(() => {
    const onMouseUp = (): void => {
      const drag = dragRef.current;
      if (drag === null) return;
      dragRef.current = null;
      setDragRange(null);
      const { startLine, endLine } = drag;
      anchorRef.current = { headSha: diff.head_sha, path: drag.path, line: drag.anchor };
      if (drag.moved) suppressClickRef.current = true;
      setComposer({ headSha: diff.head_sha, path: drag.path, startLine, endLine });
    };
    window.addEventListener('mouseup', onMouseUp);
    return (): void => { window.removeEventListener('mouseup', onMouseUp); };
  }, [diff.head_sha]);

  useEffect(() => {
    const onKey = (event: KeyboardEvent): void => {
      if (event.metaKey || event.ctrlKey || event.altKey || isEditableElementFocused(event.target)) return;
      if (singleKeysEnabled?.() === false) return;
      if (event.key === 'c' && onCreateComment !== undefined) {
        const source = event.target instanceof Element ? event.target : document.activeElement;
        const lineEl = source instanceof Element ? source.closest<HTMLElement>('[data-diff-new-line]') : null;
        if (lineEl === null || scrollRef.current === null || !scrollRef.current.contains(lineEl)) return;
        const path = lineEl.getAttribute('data-diff-path');
        const num = Number(lineEl.getAttribute('data-diff-new-line'));
        if (path === null || !Number.isInteger(num) || num <= 0) return;
        event.preventDefault();
        anchorRef.current = { headSha: diff.head_sha, path, line: num };
        setComposer({ headSha: diff.head_sha, path, startLine: num, endLine: num });
        return;
      }
      const step = event.key === 'j' ? 1 : event.key === 'k' ? -1 : 0;
      if (step === 0) return;
      event.preventDefault();
      const at = Math.max(files.findIndex((f) => f.path === currentRef.current), 0);
      goTo(Math.min(Math.max(at + step, 0), files.length - 1));
    };
    window.addEventListener('keydown', onKey);
    return (): void => { window.removeEventListener('keydown', onKey); };
  }, [diff.head_sha, files, goTo, onCreateComment, singleKeysEnabled]);

  const changeMode = (next: string): void => {
    const value: ViewMode = next === 'split' ? 'split' : 'unified';
    setMode(value);
    try {
      if (storageKey !== undefined) localStorage.setItem(storageKey, value);
    } catch {
      // Storage refused: the choice lasts until the viewer closes.
    }
  };

  /** What was loaded for a file belongs to this patch between these two commits; a late reply lands on a key nobody reads. */
  const keyOf = (file: CardDiffFile): string => [diff.base_sha, diff.head_sha, file.patch_hash, file.path].join('\u0000');
  const setError = (key: string, message: string | null): void => {
    setState((s) => ({ ...s, errors: withError(s.errors, key, message) }));
  };

  const loadLines = (file: CardDiffFile, start: number, count: number, below: boolean): void => {
    if (onLoadLines === undefined) return;
    const key = keyOf(file);
    setError(key, null);
    onLoadLines(file.path, start, count).then((res) => {
      setState((s) => {
        const extra = new Map(s.extra[key]);
        for (const line of res.lines) if (line.new_line != null) extra.set(line.new_line, line.text);
        const ended = below && res.lines.length < count ? new Set([...s.ended, key]) : s.ended;
        return { ...s, extra: { ...s.extra, [key]: extra }, ended, errors: withError(s.errors, key, null) };
      });
    }).catch(() => { setError(key, t('cardDiff.linesFailed')); });
  };

  const loadFile = (file: CardDiffFile): void => {
    const key = keyOf(file);
    setError(key, null);
    onLoadFileDiff?.(file.path).then((loaded) => {
      setState((s) => ({ ...s, loaded: { ...s.loaded, [key]: loaded }, errors: withError(s.errors, key, null) }));
    }).catch(() => { setError(key, t('cardDiff.diffFailed')); });
  };

  const needle = filter.trim().toLowerCase();
  const shown = files.filter((f) => needle === '' || `${f.old_path ?? ''} ${f.path}`.toLowerCase().includes(needle));
  const viewedCount = files.filter((f) => f.viewed).length;

  const renderText = (line: SpecDiffLine, language: HighlightLanguage | null): ReactNode => {
    if (line.text.length === 0) return ' ';
    if (language === null) return line.text;
    return tokenizeHighlightLine(line.text, language).map((token, i) => (
      <span key={i} className={getHighlightTokenClassName(token.kind)}>{token.text}</span>
    ));
  };

  const onLineMouseDown = (event: ReactMouseEvent<HTMLDivElement>, path: string, lineNum: number): void => {
    if (!isGutterTarget(event.target) || onCreateComment === undefined || event.button !== 0) return;
    event.preventDefault();
    suppressClickRef.current = false;
    if (event.shiftKey) return;
    dragRef.current = { path, anchor: lineNum, startLine: lineNum, endLine: lineNum, moved: false };
  };

  const onLineMouseEnter = (path: string, lineNum: number, merged: readonly ShownHunk[]): void => {
    const drag = dragRef.current;
    if (drag === null || drag.path !== path) return;
    const clamped = clampLineRange(merged, drag.anchor, lineNum);
    if (clamped === null) return;
    if (lineNum !== drag.anchor) drag.moved = true;
    if (drag.startLine === clamped.startLine && drag.endLine === clamped.endLine) return;
    drag.startLine = clamped.startLine;
    drag.endLine = clamped.endLine;
    drag.moved = true;
    setDragRange({
      headSha: diff.head_sha,
      path,
      startLine: clamped.startLine,
      endLine: clamped.endLine,
    });
  };

  const onLineClick = (event: ReactMouseEvent<HTMLDivElement>, path: string, lineNum: number, merged: readonly ShownHunk[]): void => {
    if (!isGutterTarget(event.target) || onCreateComment === undefined) return;
    if (suppressClickRef.current) {
      suppressClickRef.current = false;
      return;
    }
    if (event.shiftKey && anchorRef.current?.headSha === diff.head_sha && anchorRef.current.path === path) {
      const clamped = clampLineRange(merged, anchorRef.current.line, lineNum);
      if (clamped !== null) {
        setComposer({ headSha: diff.head_sha, path, startLine: clamped.startLine, endLine: clamped.endLine });
        return;
      }
    }
    anchorRef.current = { headSha: diff.head_sha, path, line: lineNum };
    setComposer({ headSha: diff.head_sha, path, startLine: lineNum, endLine: lineNum });
  };

  const renderLineSlot = (
    file: CardDiffFile,
    extra: ReadonlyMap<number, string>,
    merged: readonly ShownHunk[],
    buckets: FileCommentBuckets,
    line: SpecDiffLine,
    numbers: readonly (number | null | undefined)[],
    side: 'unified' | 'old' | 'new',
    language: HighlightLanguage | null,
  ): ReactElement => {
    const newLine = side !== 'old' && line.new_line != null ? line.new_line : null;
    const oldLine = side !== 'new' && line.old_line != null ? line.old_line : null;
    const newComments = newLine !== null ? buckets.inlineNew.get(newLine) ?? [] : [];
    const oldComments = oldLine !== null ? buckets.inlineOld.get(oldLine) ?? [] : [];
    const rowComments = newComments.length > 0 && oldComments.length > 0
      ? [...oldComments, ...newComments]
      : newComments.length > 0 ? newComments : oldComments;
    const showComposer = newLine !== null && activeComposer !== null && activeComposer.path === file.path && activeComposer.endLine === newLine;
    const canComment = newLine !== null && onCreateComment !== undefined;
    const selected = newLine !== null && highlight !== null && highlight.path === file.path && newLine >= highlight.startLine && newLine <= highlight.endLine;
    const row = (
      <DiffLineRow kind={line.kind} className={`${DIFF_LINE_CLASS[line.kind]}${selected ? ' bg-accent/50' : ''}`} numbers={numbers} sign={SIGN[line.kind]}>
        {renderText(line, language)}
      </DiffLineRow>
    );
    if (!canComment && rowComments.length === 0 && !showComposer) return row;
    return (
      <div>
        {canComment ? (
          <div
            tabIndex={0}
            data-diff-path={file.path}
            data-diff-new-line={String(newLine)}
            className="[&_[data-diff-gutter]]:cursor-pointer outline-none focus-visible:ring-1 focus-visible:ring-inset focus-visible:ring-ring"
            onMouseDown={(e): void => { onLineMouseDown(e, file.path, newLine); }}
            onMouseEnter={(): void => { onLineMouseEnter(file.path, newLine, merged); }}
            onClick={(e): void => { onLineClick(e, file.path, newLine, merged); }}
          >
            {row}
          </div>
        ) : row}
        {rowComments.length > 0 || showComposer ? (
          <div className="px-2 py-0.5">
            {rowComments.map((c) => (
              <InlineCommentThread key={c.id} comment={c} onUpdate={onUpdateComment} onDelete={onDeleteComment} />
            ))}
            {showComposer && activeComposer !== null && onCreateComment !== undefined ? (
              <InlineCommentComposer
                label={formatLineRange(activeComposer.startLine, activeComposer.endLine)}
                submitLabel={t('cardDiff.comment')}
                ariaLabel={t('cardDiff.commentOn', { path: file.path, lines: formatLineRange(activeComposer.startLine, activeComposer.endLine) })}
                onSubmit={async (body): Promise<void> => {
                  const lineText = collectQuotedLines(file, extra, activeComposer.startLine, activeComposer.endLine);
                  await onCreateComment({
                    commit_sha: diff.head_sha,
                    path: file.path,
                    side: 'New',
                    start_line: activeComposer.startLine,
                    end_line: activeComposer.endLine,
                    line_text: lineText,
                    body,
                  });
                  setComposer(null);
                }}
                onCancel={(): void => { setComposer(null); }}
              />
            ) : null}
          </div>
        ) : null}
      </div>
    );
  };

  const splitSide = (file: CardDiffFile, extra: ReadonlyMap<number, string>, merged: readonly ShownHunk[], buckets: FileCommentBuckets, line: SpecDiffLine | null, side: 'old' | 'new', language: HighlightLanguage | null): ReactElement =>
    line === null
      ? <DiffLineRow className="bg-muted/50" numbers={[null]}>{' '}</DiffLineRow>
      : renderLineSlot(file, extra, merged, buckets, line, [side === 'old' ? line.old_line : line.new_line], side, language);

  const renderHunk = (file: CardDiffFile, extra: ReadonlyMap<number, string>, merged: readonly ShownHunk[], buckets: FileCommentBuckets, shownHunk: ShownHunk, index: number): ReactElement => {
    const language = highlightLanguageOfPath(file.path);
    const aboveEnd = shownHunk.aboveStart + shownHunk.above - 1;
    const rows: readonly (SpecDiffLine | SplitRow)[] = mode === 'unified' ? shownHunk.lines : pairLines(shownHunk.lines);
    const groups: (readonly (SpecDiffLine | SplitRow)[])[] = [];
    for (let i = 0; i < rows.length; i += CHUNK_ROWS) groups.push(rows.slice(i, i + CHUNK_ROWS));
    return (
      <div key={index}>
        <div className="flex items-center gap-2 bg-status-running/12 px-2 text-status-running">
          {shownHunk.above > 0 && onLoadLines !== undefined ? (
            <Button variant="ghost" size="xs" ariaLabel={t('cardDiff.moreAbove', { start: shownHunk.aboveStart, end: aboveEnd, path: file.path })} onClick={(): void => { loadLines(file, shownHunk.aboveStart, shownHunk.above, false); }}>
              {t('cardDiff.more')}
            </Button>
          ) : null}
          <span>{shownHunk.hunk.header}</span>
        </div>
        {groups.map((group, g) => {
          const key = `${file.path}:${String(index)}:${String(g)}`;
          return (
            <Chunk key={key} chunkKey={key} register={registerChunk}>
              {noObserver || near.has(key)
                ? mode === 'unified'
                  ? group.map((row, r) => ('kind' in row ? (
                    <Fragment key={r}>{renderLineSlot(file, extra, merged, buckets, row, [row.old_line, row.new_line], 'unified', language)}</Fragment>
                  ) : null))
                  : (
                    <div className="grid grid-cols-2">
                      {(['old', 'new'] as const).map((side) => (
                        <div key={side} data-side={side} className="min-w-0 overflow-x-auto">
                          <div className="w-max min-w-full">
                            {group.map((row, r) => ('kind' in row ? null : (
                              <Fragment key={r}>{splitSide(file, extra, merged, buckets, side === 'old' ? row.left : row.right, side, language)}</Fragment>
                            )))}
                          </div>
                        </div>
                      ))}
                    </div>
                  )
                : <div data-placeholder="" aria-hidden="true" style={{ height: group.length * ROW_PX }} />}
            </Chunk>
          );
        })}
      </div>
    );
  };

  const renderBody = (
    listed: CardDiffFile,
    key: string,
    file: CardDiffFile,
    extra: ReadonlyMap<number, string>,
    merged: readonly ShownHunk[] | null,
    buckets: FileCommentBuckets | null,
    matchedAsset: AssetCatalogRecord | undefined,
    isMedia: boolean,
    fileComments: readonly ReviewComment[],
  ): ReactNode => {
    const error = state.errors[key];
    if (isMedia && rawUrl !== undefined) {
      return (
        <CardMediaDiffBlock
          file={file}
          headSha={diff.head_sha}
          rawUrl={rawUrl}
          asset={matchedAsset}
          media={media}
          comments={fileComments}
          onCreateComment={onCreateComment}
          onUpdateComment={onUpdateComment}
          onDeleteComment={onDeleteComment}
        />
      );
    }
    if (file.is_binary || file.is_image) {
      return <p className="p-3 text-xs text-muted-foreground">{t(rawUrl === undefined ? 'cardDiff.binaryHidden' : 'cardDiff.binary')}</p>;
    }
    const hunks = file.hunks;
    if (hunks === undefined || hunks === null) {
      return (
        <div className="flex items-center gap-3 p-3 text-xs text-muted-foreground">
          {onLoadFileDiff !== undefined ? <Button variant="secondary" size="sm" onClick={(): void => { loadFile(listed); }}>{t('cardDiff.loadDiff')}</Button> : null}
          <span>{error ?? t('cardDiff.large')}</span>
        </div>
      );
    }
    if (merged === null || merged.length === 0 || buckets === null) return <p className="p-3 text-xs text-muted-foreground">{t('cardDiff.noChanges')}</p>;
    const last = merged[merged.length - 1]?.hunk;
    const canBelow = onLoadLines !== undefined && last !== undefined && file.status !== 'added' && file.status !== 'deleted' && !state.ended.has(key);
    const bottom = last === undefined ? 0 : Math.max(lastNew(last), ...[...extra.keys()].filter((n) => n > lastNew(last)));
    return (
      <div {...part('code')} className="overflow-x-auto whitespace-pre rounded-md bg-muted font-mono text-2xs leading-5">
        <div className={mode === 'unified' ? 'w-max min-w-full' : undefined}>
          {merged.map((m, i) => renderHunk(file, extra, merged, buckets, m, i))}
        </div>
        {canBelow ? (
          <Button variant="ghost" size="xs" ariaLabel={t('cardDiff.moreBelow', { line: bottom, path: file.path })} onClick={(): void => { loadLines(listed, bottom + 1, MORE_LINES, true); }}>
            {t('cardDiff.more')}
          </Button>
        ) : null}
        {error !== undefined ? <p className="px-2 font-sans text-destructive">{error}</p> : null}
      </div>
    );
  };

  const counts = (insertions: number, deletions: number): ReactElement => (
    <span className="tabular-nums">
      <span className="text-status-success">{`+${String(insertions)}`}</span>{' '}
      <span className="text-status-error">{`-${String(deletions)}`}</span>
    </span>
  );

  return (
    <div className="flex h-full min-h-0 text-xs">
      <aside className="flex w-64 shrink-0 flex-col gap-2 overflow-y-auto p-3">
        <Input type="search" ariaLabel={t('cardDiff.filter')} placeholder={t('cardDiff.filter')} value={filter} onChange={(e): void => { setFilter(e.currentTarget.value); }} />
        {onViewedChange !== undefined ? <p className="tabular-nums text-muted-foreground">{`${String(viewedCount)} of ${String(files.length)} viewed`}</p> : null}
        {shown.length === 0 ? <p className="text-muted-foreground">{t(files.length === 0 ? 'cardDiff.noFiles' : 'cardDiff.noMatch')}</p> : null}
        <ul aria-label={t('cardDiff.changedFiles')}>
          {shown.map((file, i) => {
            const slash = file.path.lastIndexOf('/');
            const dir = dirOf(file.path);
            const before = shown[i - 1];
            const heading = dir !== '' && (before === undefined || dirOf(before.path) !== dir) ? dir : null;
            const [mark, tone] = STATUS_MARK[file.status];
            return [
              heading !== null ? <li key={`dir:${dir}`} className="truncate pt-2 font-mono text-2xs text-muted-foreground"><bdi>{dir}</bdi>/</li> : null,
              <li key={file.path}>
                <Button variant="ghost" size="xs" className={current === file.path ? 'w-full bg-accent text-accent-foreground' : 'w-full'} title={file.path} onClick={(): void => { goTo(files.indexOf(file)); }}>
                  <span className="flex w-full min-w-0 items-center gap-2">
                    <span className={`font-mono ${tone}`} title={file.status}>{mark}</span>
                    <span className={`truncate text-left ${file.viewed ? 'text-muted-foreground' : ''}`}><bdi>{file.path.slice(slash + 1)}</bdi></span>
                    <span className="ml-auto text-2xs">{counts(file.insertions, file.deletions)}</span>
                  </span>
                </Button>
              </li>,
            ];
          })}
        </ul>
      </aside>
      <div className="flex min-w-0 flex-1 flex-col">
        <div className="flex flex-wrap items-center gap-3 px-3 py-2">
          <span className="tabular-nums text-muted-foreground">{t(diff.files.length === 1 ? 'cardDiff.files.one' : 'cardDiff.files.other', { count: diff.files.length })}</span>
          {counts(diff.summary.insertions, diff.summary.deletions)}
          <ToggleGroup value={mode} onValueChange={changeMode} ariaLabel={t('cardDiff.layout')}>
            <ToggleGroupItem value="unified">{t('cardDiff.unified')}</ToggleGroupItem>
            <ToggleGroupItem value="split">{t('cardDiff.split')}</ToggleGroupItem>
          </ToggleGroup>
          {props.hasEarlierReview === true && props.onSinceLastReviewChange !== undefined ? (
            <label className="flex cursor-pointer items-center gap-2">
              <input {...part('checkbox')} type="checkbox" className="h-3.5 w-3.5 accent-primary" checked={props.sinceLastReview ?? false} onChange={(e): void => { props.onSinceLastReviewChange?.(e.currentTarget.checked); }} />
              {t('cardDiffViewer.sinceReview')}
            </label>
          ) : null}
          <div className="ml-auto flex items-center gap-2">{props.actions}</div>
        </div>
        <div ref={scrollRef} className="min-h-0 flex-1 space-y-4 overflow-auto px-3 pb-6">
          {unmatchedComments.length > 0 ? (
            <div data-testid="unmatched-file-comments" className="space-y-1.5">
              {unmatchedComments.map((c) => (
                <InlineCommentThread key={c.id} comment={c} showPath showQuote onUpdate={onUpdateComment} onDelete={onDeleteComment} />
              ))}
            </div>
          ) : null}
          {files.length === 0 ? <p className="text-muted-foreground">{t('cardDiff.noChanges')}</p> : null}
          {files.map((listed) => {
            const open = state.open[listed.path] ?? !listed.viewed;
            const fileComments = commentsByPath.get(listed.path) ?? [];
            const key = keyOf(listed);
            const loadedFile = state.loaded[key] ?? listed;
            const matchedAsset = matchCatalogAsset(loadedFile, media?.assets);
            // A stored diff without `rawUrl` shows no media: its files read as binary or as text.
            const isMedia = rawUrl !== undefined && isMediaDiffFile(loadedFile, matchedAsset);
            const extra = state.extra[key] ?? new Map<number, string>();
            const merged = open && !isMedia && !loadedFile.is_binary && loadedFile.hunks != null && loadedFile.hunks.length > 0
              ? mergeHunks(loadedFile.hunks, extra)
              : null;
            const buckets = open && !isMedia ? partitionFileComments(fileComments, merged) : null;
            return (
              <section key={listed.path} aria-label={listed.path} data-path={listed.path}>
                <header className="sticky top-0 z-10 flex items-center gap-2 bg-background py-1.5">
                  <Button variant="ghost" size="icon-sm" ariaLabel={t(open ? 'cardDiffViewer.collapse' : 'cardDiffViewer.expand', { path: listed.path })} onClick={(): void => { setState((s) => ({ ...s, open: { ...s.open, [listed.path]: !open } })); }}>
                    {open ? <Icon name="chevron-down" /> : <Icon name="chevron-right" />}
                  </Button>
                  <span className="min-w-0 truncate font-mono text-foreground">
                    {listed.old_path != null && listed.old_path !== listed.path ? <><bdi>{listed.old_path}</bdi>{' → '}</> : null}
                    <bdi>{listed.path}</bdi>
                  </span>
                  <Button variant="ghost" size="icon-sm" ariaLabel={t('cardDiff.copyPath', { path: listed.path })} onClick={(): void => { navigator.clipboard?.writeText(listed.path).catch(() => undefined); }}>
                    <Icon name="copy" />
                  </Button>
                  {onOpenFile !== undefined && listed.status !== 'deleted' ? (
                    <Button variant="ghost" size="icon-sm" testId={`card-diff-open-editor-${listed.path}`} ariaLabel={t('cardDiff.openInEditor', { path: listed.path })} title={t('cardDiff.openInEditor', { path: listed.path })} onClick={(): void => { onOpenFile(listed.path); }}>
                      <Icon name="external-link" />
                    </Button>
                  ) : null}
                  <span className="text-2xs">{counts(listed.insertions, listed.deletions)}</span>
                  {!open && fileComments.length > 0 ? (
                    <span data-testid={`collapsed-comment-count-${listed.path}`} className="tabular-nums text-muted-foreground">
                      {t(fileComments.length === 1 ? 'cardDiff.comments.one' : 'cardDiff.comments.other', { count: fileComments.length })}
                    </span>
                  ) : null}
                  {onViewedChange !== undefined ? (
                    <label className="ml-auto flex cursor-pointer items-center gap-1.5 text-muted-foreground">
                      <input {...part('checkbox')} type="checkbox" className="h-3.5 w-3.5 accent-primary" checked={listed.viewed} aria-label={t('cardDiff.viewedPath', { path: listed.path })} onChange={(e): void => {
                        const viewed = e.currentTarget.checked;
                        setState((s) => { const next = { ...s.open }; delete next[listed.path]; return { ...s, open: next }; });
                        onViewedChange(listed.path, listed.patch_hash, viewed);
                      }} />
                      {t('cardDiff.viewed')}
                    </label>
                  ) : null}
                </header>
                {open && buckets !== null && buckets.aboveFile.length > 0 ? (
                  <div data-testid={`line-changed-comments-${listed.path}`} className="mb-2 space-y-1.5">
                    {buckets.aboveFile.map((c) => (
                      <InlineCommentThread key={c.id} comment={c} showQuote onUpdate={onUpdateComment} onDelete={onDeleteComment} />
                    ))}
                  </div>
                ) : null}
                {open ? renderBody(listed, key, loadedFile, extra, merged, buckets, matchedAsset, isMedia, fileComments) : null}
              </section>
            );
          })}
        </div>
      </div>
    </div>
  );
}

export default CardDiffViewer;
