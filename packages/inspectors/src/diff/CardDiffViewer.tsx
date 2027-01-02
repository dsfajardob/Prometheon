import { Fragment, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type { KeyboardEvent as ReactKeyboardEvent, MouseEvent as ReactMouseEvent, ReactElement, ReactNode } from 'react';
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
  /**
   * A window of a file's lines at the diff's base or head commit, for the read-only whole-file view;
   * the daemon may answer fewer than asked (it also cuts by bytes) and says when the file ended.
   * Without it no Whole file switch.
   */
  readonly onLoadFileLines?: ((path: string, side: DiffSide, startLine: number, count: number) => Promise<DiffLinesResponse>) | undefined;
  /** The file shown first: it opens and scrolls into view once the diff is on screen. */
  readonly initialPath?: string | undefined;
  /** Told once `initialPath` was shown, so a later viewer of the same review does not jump to it again. */
  readonly onInitialPathShown?: (() => void) | undefined;
}

const CHUNK_ROWS = 200;
const ROW_PX = 20;
const MORE_LINES = 20;
/** The lines one whole-file read asks for; the reply's `ended` says whether more follow. */
export const FILE_WINDOW = 500;
const SIGN = { added: '+', removed: '-', context: ' ' } as const;
const STATUS_MARK: Readonly<Record<DiffFileStatus, readonly [string, string]>> = {
  added: ['A', 'text-status-success'],
  modified: ['M', 'text-status-warning'],
  deleted: ['D', 'text-status-error'],
  renamed: ['R', 'text-status-running'],
};

type FileView = 'changes' | 'file';

/** What the whole-file view read of one file: its lines so far, whether it ended, and its refusal. */
interface WholeFile {
  readonly lines: readonly SpecDiffLine[];
  readonly ended: boolean;
  readonly loading: boolean;
  readonly error: string | null;
}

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
  shown: readonly (readonly SpecDiffLine[])[] | null,
): FileCommentBuckets {
  const renderedNew = new Set<number>();
  const renderedOld = new Set<number>();
  if (shown !== null) {
    for (const lines of shown) {
      for (const line of lines) {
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

/** Long lines wrap when the person last chose so here; they scroll sideways by default. */
function readWrap(key: string | undefined): boolean {
  try {
    return key !== undefined && localStorage.getItem(`${key}.wrap`) === 'on';
  } catch {
    return false;
  }
}

function remember(key: string | undefined, value: string): void {
  try {
    if (key !== undefined) localStorage.setItem(key, value);
  } catch {
    // Storage refused: the choice lasts until the viewer closes.
  }
}

/** The side and path whose whole file a listed file shows: a deleted file as it was, any other as it is now. */
const wholeFileOf = (file: CardDiffFile): { readonly side: DiffSide; readonly path: string } =>
  file.status === 'deleted' ? { side: 'base', path: file.old_path ?? file.path } : { side: 'head', path: file.path };

interface FileState {
  readonly extra: Readonly<Record<string, ReadonlyMap<number, string>>>;
  readonly ended: ReadonlySet<string>;
  readonly loaded: Readonly<Record<string, CardDiffFile>>;
  readonly open: Readonly<Record<string, boolean>>;
  readonly errors: Readonly<Record<string, string>>;
  /** By file key: the files shown whole rather than as their changes. */
  readonly views: Readonly<Record<string, FileView>>;
  readonly whole: Readonly<Record<string, WholeFile>>;
}

function withError(errors: Readonly<Record<string, string>>, key: string, message: string | null): Readonly<Record<string, string>> {
  const next = { ...errors };
  if (message === null) delete next[key];
  else next[key] = message;
  return next;
}

const EMPTY_STATE: FileState = { extra: {}, ended: new Set(), loaded: {}, open: {}, errors: {}, views: {}, whole: {} };

interface ChunkProps {
  readonly chunkKey: string;
  /** What its drawn height depends on (rows, commits, layout, width when wrapped): a height kept under another stamp is not used. */
  readonly stamp: string;
  readonly register: (key: string, el: Element | null) => void;
  readonly children: ReactNode;
}

/** A run of rows watched for nearing the viewport; its ref is stable, so a render does not observe it again. */
function Chunk({ chunkKey, stamp, register, children }: ChunkProps): ReactElement {
  const ref = useCallback((el: HTMLDivElement | null): void => { register(chunkKey, el); }, [chunkKey, register]);
  return <div data-chunk={chunkKey} data-stamp={stamp} ref={ref}>{children}</div>;
}

/** The card review screen's diff: a file tree, unified or split hunks, viewed marks, more lines. */
export function CardDiffViewer(props: CardDiffViewerProps): ReactElement {
  const {
    diff, onLoadLines, onLoadFileDiff, rawUrl, onViewedChange, storageKey, comments, onCreateComment, onUpdateComment, onDeleteComment, media,
    singleKeysEnabled, onOpenFile, onLoadFileLines, initialPath, onInitialPathShown,
  } = props;
  const files = useMemo(
    () => [...diff.files].sort((a, b) => dirOf(a.path).localeCompare(dirOf(b.path)) || a.path.localeCompare(b.path)),
    [diff.files],
  );
  const { t } = useI18n();
  const [mode, setMode] = useState<ViewMode>(() => readMode(storageKey));
  const [wrap, setWrap] = useState<boolean>(() => readWrap(storageKey));
  const [filter, setFilter] = useState('');
  /** The file asked for first: open and marked from the first render, scrolled to once it is on screen. */
  const [firstPath] = useState<string | null>(() => (initialPath === undefined ? null : files.find((f) => f.path === initialPath || f.old_path === initialPath)?.path ?? null));
  const [state, setState] = useState<FileState>(() => (firstPath === null ? EMPTY_STATE : { ...EMPTY_STATE, open: { [firstPath]: true } }));
  const [near, setNear] = useState<ReadonlySet<string>>(() => new Set());
  /** The height each run of rows had when it left the screen: its placeholder keeps it, so wrapped rows do not jump. */
  const [heights, setHeights] = useState<ReadonlyMap<string, { readonly stamp: string; readonly height: number }>>(() => new Map());
  /** The width of the code pane, which wrapped rows' heights depend on. */
  const [width, setWidth] = useState(0);
  const [current, setCurrent] = useState<string | null>(firstPath);
  const [composer, setComposer] = useState<LineSelection | null>(null);
  const [dragRange, setDragRange] = useState<LineSelection | null>(null);
  const currentRef = useRef<string | null>(firstPath);
  const onInitialPathShownRef = useRef(onInitialPathShown);
  const anchorRef = useRef<{ readonly headSha: string; readonly path: string; readonly line: number } | null>(null);
  const dragRef = useRef<{ readonly path: string; readonly anchor: number; startLine: number; endLine: number; moved: boolean } | null>(null);
  const suppressClickRef = useRef(false);
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const listRef = useRef<HTMLUListElement | null>(null);
  /** Until then a scroll is the jump to a chosen file: the list keeps that file marked. */
  const jumpUntilRef = useRef(0);
  const spyFrameRef = useRef<number | null>(null);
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
      const left = entries.filter((e) => !e.isIntersecting && e.target.querySelector(':scope > [data-placeholder]') === null && e.boundingClientRect.height > 0);
      if (left.length > 0) {
        setHeights((prev) => {
          const next = new Map(prev);
          for (const e of left) {
            const key = e.target.getAttribute('data-chunk');
            if (key !== null) next.set(key, { stamp: e.target.getAttribute('data-stamp') ?? '', height: e.boundingClientRect.height });
          }
          return next;
        });
      }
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

  useEffect(() => {
    const box = scrollRef.current;
    if (box === null || typeof ResizeObserver === 'undefined') return undefined;
    const observer = new ResizeObserver((entries) => {
      const next = Math.round(entries[0]?.contentRect.width ?? 0);
      setWidth((was) => (was === next ? was : next));
    });
    observer.observe(box);
    return (): void => { observer.disconnect(); };
  }, []);

  const registerChunk = useCallback((key: string, el: Element | null): void => {
    const previous = chunks.current.get(key);
    if (previous !== undefined) observerRef.current?.unobserve(previous);
    if (el === null) { chunks.current.delete(key); return; }
    chunks.current.set(key, el);
    observerRef.current?.observe(el);
  }, []);

  /**
   * Marks the file and scrolls its header to the top; a file clicked in the list (`open`) also
   * unfolds when it was folded (a viewed file), while the arrow keys, J and K only move past it.
   */
  const goTo = useCallback((index: number, open: boolean): void => {
    const file = files[index];
    if (file === undefined) return;
    currentRef.current = file.path;
    setCurrent(file.path);
    if (open) setState((s) => (s.open[file.path] === true || (s.open[file.path] === undefined && !file.viewed) ? s : { ...s, open: { ...s.open, [file.path]: true } }));
    jumpUntilRef.current = Date.now() + 400;
    const sectionEls = scrollRef.current?.querySelectorAll('section[data-path]') ?? [];
    [...sectionEls].find((el) => el.getAttribute('data-path') === file.path)?.scrollIntoView?.({ block: 'start' });
  }, [files]);

  // The file asked for first is scrolled to once, when its section is on screen.
  useEffect(() => {
    if (firstPath === null) return;
    jumpUntilRef.current = Date.now() + 400;
    const sectionEls = scrollRef.current?.querySelectorAll('section[data-path]') ?? [];
    [...sectionEls].find((el) => el.getAttribute('data-path') === firstPath)?.scrollIntoView?.({ block: 'start' });
    onInitialPathShownRef.current?.();
  }, [firstPath]);

  // While the person scrolls, the list marks the file whose header is at the top.
  const onScroll = (): void => {
    if (spyFrameRef.current !== null || Date.now() < jumpUntilRef.current) return;
    spyFrameRef.current = requestAnimationFrame(() => {
      spyFrameRef.current = null;
      const box = scrollRef.current;
      if (box === null) return;
      const top = box.getBoundingClientRect().top + 24;
      let seen: string | null = null;
      for (const el of box.querySelectorAll('section[data-path]')) {
        if (el.getBoundingClientRect().top > top) break;
        seen = el.getAttribute('data-path');
      }
      if (seen !== null && seen !== currentRef.current) {
        currentRef.current = seen;
        setCurrent(seen);
      }
    });
  };
  useEffect(() => (): void => { if (spyFrameRef.current !== null) cancelAnimationFrame(spyFrameRef.current); }, []);

  /** Up and Down walk the file list: the focus moves with the file shown. */
  const onListKey = (event: ReactKeyboardEvent<HTMLUListElement>): void => {
    if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return;
    const rows = [...(listRef.current?.querySelectorAll<HTMLLIElement>('li[data-file-path]') ?? [])];
    if (rows.length === 0) return;
    event.preventDefault();
    const source = event.target instanceof Node ? event.target : document.activeElement;
    const from = rows.findIndex((row) => row.contains(source));
    const next = rows[Math.min(Math.max(from + (event.key === 'ArrowDown' ? 1 : -1), 0), rows.length - 1)];
    if (next === undefined) return;
    next.querySelector('button')?.focus();
    const at = files.findIndex((f) => f.path === next.getAttribute('data-file-path'));
    if (at >= 0) goTo(at, false);
  };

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
      goTo(Math.min(Math.max(at + step, 0), files.length - 1), false);
    };
    window.addEventListener('keydown', onKey);
    return (): void => { window.removeEventListener('keydown', onKey); };
  }, [diff.head_sha, files, goTo, onCreateComment, singleKeysEnabled]);

  const changeMode = (next: string): void => {
    const value: ViewMode = next === 'split' ? 'split' : 'unified';
    setMode(value);
    remember(storageKey, value);
  };
  const changeWrap = (next: boolean): void => {
    setWrap(next);
    if (storageKey !== undefined) remember(`${storageKey}.wrap`, next ? 'on' : 'off');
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
        const ended = below && (res.ended ?? res.lines.length < count) ? new Set([...s.ended, key]) : s.ended;
        return { ...s, extra: { ...s.extra, [key]: extra }, ended, errors: withError(s.errors, key, null) };
      });
      // Lines above a hunk end where it starts: a reply the daemon cut short (by bytes) is read on, so no hole is left.
      const lastRead = res.lines.at(-1)?.new_line;
      const top = start + count;
      if (!below && res.ended !== true && res.lines.length < count && lastRead != null && lastRead >= start && lastRead + 1 < top) {
        loadLines(file, lastRead + 1, top - lastRead - 1, false);
      }
    }).catch(() => { setError(key, t('cardDiff.linesFailed')); });
  };

  /** Reads the next window of the file's whole text; the first read when it has none yet. */
  const loadWhole = (file: CardDiffFile): void => {
    if (onLoadFileLines === undefined) return;
    const key = keyOf(file);
    const had = state.whole[key];
    if (had?.loading === true || had?.ended === true) return;
    const start = (had?.lines.length ?? 0) + 1;
    const { side, path } = wholeFileOf(file);
    const put = (next: (was: WholeFile) => WholeFile): void => {
      setState((s) => ({ ...s, whole: { ...s.whole, [key]: next(s.whole[key] ?? { lines: [], ended: false, loading: false, error: null }) } }));
    };
    put((was) => ({ ...was, loading: true, error: null }));
    onLoadFileLines(path, side, start, FILE_WINDOW).then((res) => {
      put((was) => ({
        lines: [...was.lines, ...res.lines.map((line, i): SpecDiffLine => ({ kind: 'context', text: line.text, old_line: null, new_line: line.new_line ?? start + i }))],
        ended: res.ended ?? res.lines.length < FILE_WINDOW,
        loading: false,
        error: null,
      }));
    }).catch((err: unknown) => {
      put((was) => ({ ...was, loading: false, error: err instanceof Error && err.message.trim().length > 0 ? err.message : t('cardDiff.fileFailed') }));
    });
  };

  const showAs = (file: CardDiffFile, view: FileView): void => {
    const key = keyOf(file);
    setState((s) => ({ ...s, open: { ...s.open, [file.path]: true }, views: { ...s.views, [key]: view } }));
    const had = state.whole[key];
    // A first read that failed is read again when the file is shown again.
    if (view === 'file' && (had === undefined || (had.error !== null && had.lines.length === 0))) loadWhole(file);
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

  const stampOf = (rows: number): string => `${String(rows)}|${diff.base_sha}:${diff.head_sha}|${mode}|${wrap ? String(width) : 'nowrap'}`;
  /** A placeholder keeps the height its rows were drawn at under the same stamp, else the rows' plain height. */
  const heightOf = (key: string, rows: number): number => {
    const kept = heights.get(key);
    return kept !== undefined && kept.stamp === stampOf(rows) ? kept.height : rows * ROW_PX;
  };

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
    fill = false,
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
    // Split and wrapped, a row fills its half of the pair's grid row, so both sides' tints meet.
    const rowFill = !fill ? '' : canComment || (rowComments.length === 0 && !showComposer) ? ' h-full' : ' flex-1';
    const selected = newLine !== null && highlight !== null && highlight.path === file.path && newLine >= highlight.startLine && newLine <= highlight.endLine;
    const row = (
      <DiffLineRow kind={line.kind} className={`${DIFF_LINE_CLASS[line.kind]}${selected ? ' bg-accent/50' : ''}${rowFill}`} numbers={numbers} sign={SIGN[line.kind]} wrap={wrap}>
        {renderText(line, language)}
      </DiffLineRow>
    );
    if (!canComment && rowComments.length === 0 && !showComposer) return row;
    return (
      <div className={fill ? 'flex h-full flex-col' : undefined}>
        {canComment ? (
          <div
            tabIndex={0}
            data-diff-path={file.path}
            data-diff-new-line={String(newLine)}
            className={`[&_[data-diff-gutter]]:cursor-pointer outline-none focus-visible:ring-1 focus-visible:ring-inset focus-visible:ring-ring${fill ? ' flex-1' : ''}`}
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

  const splitSide = (file: CardDiffFile, extra: ReadonlyMap<number, string>, merged: readonly ShownHunk[], buckets: FileCommentBuckets, line: SpecDiffLine | null, side: 'old' | 'new', language: HighlightLanguage | null, fill = false): ReactElement =>
    line === null
      ? <DiffLineRow className={fill ? 'h-full bg-muted/50' : 'bg-muted/50'} numbers={[null]} wrap={wrap}>{' '}</DiffLineRow>
      : renderLineSlot(file, extra, merged, buckets, line, [side === 'old' ? line.old_line : line.new_line], side, language, fill);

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
            <Chunk key={key} chunkKey={key} stamp={stampOf(group.length)} register={registerChunk}>
              {noObserver || near.has(key)
                ? mode === 'unified'
                  ? group.map((row, r) => ('kind' in row ? (
                    <Fragment key={r}>{renderLineSlot(file, extra, merged, buckets, row, [row.old_line, row.new_line], 'unified', language)}</Fragment>
                  ) : null))
                  : wrap
                    ? (
                      // Wrapped, each pair is one row of the grid: a long line on one side pushes both down together.
                      <div>
                        {group.map((row, r) => ('kind' in row ? null : (
                          <div key={r} className="grid grid-cols-2">
                            {(['old', 'new'] as const).map((side) => (
                              <div key={side} data-side={side} className="min-w-0">
                                {splitSide(file, extra, merged, buckets, side === 'old' ? row.left : row.right, side, language, true)}
                              </div>
                            ))}
                          </div>
                        )))}
                      </div>
                    )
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
                : <div data-placeholder="" aria-hidden="true" style={{ height: heightOf(key, group.length) }} />}
            </Chunk>
          );
        })}
      </div>
    );
  };

  const codeClass = `${wrap ? 'whitespace-pre-wrap' : 'overflow-x-auto whitespace-pre'} rounded-md bg-muted font-mono text-xs leading-5`;

  /** The file as it is at the head (a deleted one as it was), read a window at a time; its changed lines tinted. */
  const renderWhole = (file: CardDiffFile, key: string, buckets: FileCommentBuckets | null): ReactNode => {
    const whole = state.whole[key];
    const language = highlightLanguageOfPath(file.path);
    const added = new Set<number>();
    if (file.status !== 'deleted') {
      for (const h of file.hunks ?? []) for (const line of h.lines) if (line.kind === 'added' && line.new_line != null) added.add(line.new_line);
    }
    const lines = whole?.lines ?? [];
    const groups: (readonly SpecDiffLine[])[] = [];
    for (let i = 0; i < lines.length; i += CHUNK_ROWS) groups.push(lines.slice(i, i + CHUNK_ROWS));
    const last = lines[lines.length - 1]?.new_line ?? 0;
    return (
      <div data-testid={`card-diff-whole-${file.path}`}>
        {file.status === 'deleted' ? <p className="pb-1.5 text-xs text-muted-foreground">{t('cardDiff.fileDeleted')}</p> : null}
        {lines.length > 0 ? (
          <div {...part('code')} className={codeClass}>
            <div className={wrap ? undefined : 'w-max min-w-full'}>
              {groups.map((group, g) => {
                const chunkKey = `${file.path}:file:${String(g)}`;
                return (
                  <Chunk key={chunkKey} chunkKey={chunkKey} stamp={stampOf(group.length)} register={registerChunk}>
                    {noObserver || near.has(chunkKey)
                      ? group.map((line) => {
                        const n = line.new_line ?? 0;
                        const kind = added.has(n) ? 'added' : 'context';
                        // A deleted file is shown as it was: its comments sit on the old lines.
                        const threads = (file.status === 'deleted' ? buckets?.inlineOld : buckets?.inlineNew)?.get(n) ?? [];
                        return (
                          <Fragment key={n}>
                            <DiffLineRow kind={kind} className={DIFF_LINE_CLASS[kind]} numbers={[line.new_line]} sign={SIGN[kind]} wrap={wrap}>
                              {renderText(line, language)}
                            </DiffLineRow>
                            {threads.length > 0 ? (
                              <div className="px-2 py-0.5 font-sans">
                                {threads.map((c) => <InlineCommentThread key={c.id} comment={c} onUpdate={onUpdateComment} onDelete={onDeleteComment} />)}
                              </div>
                            ) : null}
                          </Fragment>
                        );
                      })
                      : <div data-placeholder="" aria-hidden="true" style={{ height: heightOf(chunkKey, group.length) }} />}
                  </Chunk>
                );
              })}
            </div>
          </div>
        ) : null}
        <div className="flex items-center gap-3 pt-1.5 text-xs text-muted-foreground">
          {whole === undefined || (whole.loading && lines.length === 0) ? <span>{t('cardDiff.fileLoading')}</span> : null}
          {lines.length > 0 ? <span className="tabular-nums">{t(whole?.ended === true ? 'cardDiff.fileAll' : 'cardDiff.fileLines', { end: last })}</span> : null}
          {whole !== undefined && whole.ended && lines.length === 0 && whole.error === null ? <span>{t('cardDiff.fileEmpty')}</span> : null}
          {whole !== undefined && !whole.ended && lines.length > 0 && whole.error === null ? (
            <Button variant="ghost" size="xs" disabled={whole.loading} ariaLabel={t('cardDiff.fileMorePath', { path: file.path })} onClick={(): void => { loadWhole(file); }}>
              {t('cardDiff.fileMore')}
            </Button>
          ) : null}
          {whole?.error != null ? (
            <>
              <span role="alert" className="text-status-error">{whole.error}</span>
              <Button variant="ghost" size="xs" disabled={whole.loading} onClick={(): void => { loadWhole(file); }}>{t('ui.error.tryAgain')}</Button>
            </>
          ) : null}
        </div>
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
    if (state.views[key] === 'file' && !isMedia && !file.is_binary) return renderWhole(file, key, buckets);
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
      return <p data-testid={`card-diff-binary-${file.path}`} className="p-3 text-xs text-muted-foreground">{t(rawUrl === undefined ? 'cardDiff.binaryHidden' : 'cardDiff.binary')}</p>;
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
      <div {...part('code')} className={codeClass}>
        <div className={mode === 'unified' && !wrap ? 'w-max min-w-full' : undefined}>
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
      <aside className="flex w-72 shrink-0 flex-col gap-2 overflow-y-auto p-3">
        <Input type="search" ariaLabel={t('cardDiff.filter')} placeholder={t('cardDiff.filter')} value={filter} onChange={(e): void => { setFilter(e.currentTarget.value); }} />
        {onViewedChange !== undefined ? <p className="tabular-nums text-muted-foreground">{`${String(viewedCount)} of ${String(files.length)} viewed`}</p> : null}
        {shown.length === 0 ? <p className="text-muted-foreground">{t(files.length === 0 ? 'cardDiff.noFiles' : 'cardDiff.noMatch')}</p> : null}
        <ul ref={listRef} aria-label={t('cardDiff.changedFiles')} onKeyDown={onListKey}>
          {shown.map((file, i) => {
            const slash = file.path.lastIndexOf('/');
            const dir = dirOf(file.path);
            const before = shown[i - 1];
            const heading = dir !== '' && (before === undefined || dirOf(before.path) !== dir) ? dir : null;
            const [mark, tone] = STATUS_MARK[file.status];
            return [
              heading !== null ? <li key={`dir:${dir}`} className="truncate pt-2 font-mono text-2xs text-muted-foreground"><bdi>{dir}</bdi>/</li> : null,
              <li key={file.path} data-file-path={file.path} aria-current={current === file.path ? 'true' : undefined}>
                <Button variant="ghost" size="xs" className={current === file.path ? 'w-full bg-accent text-accent-foreground' : 'w-full'} title={file.path} onClick={(): void => { goTo(files.indexOf(file), true); }}>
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
        {files.length > 1 && singleKeysEnabled?.() !== false ? <p className="mt-auto pt-2 text-2xs text-muted-foreground">{t('cardDiff.keys')}</p> : null}
      </aside>
      <div className="flex min-w-0 flex-1 flex-col">
        <div className="flex flex-wrap items-center gap-3 px-3 py-2">
          <span className="tabular-nums text-muted-foreground">{t(diff.files.length === 1 ? 'cardDiff.files.one' : 'cardDiff.files.other', { count: diff.files.length })}</span>
          {counts(diff.summary.insertions, diff.summary.deletions)}
          <ToggleGroup value={mode} onValueChange={changeMode} ariaLabel={t('cardDiff.layout')}>
            <ToggleGroupItem value="unified">{t('cardDiff.unified')}</ToggleGroupItem>
            <ToggleGroupItem value="split">{t('cardDiff.split')}</ToggleGroupItem>
          </ToggleGroup>
          <label className="flex cursor-pointer items-center gap-2">
            <input {...part('checkbox')} type="checkbox" className="h-3.5 w-3.5 accent-primary" checked={wrap} onChange={(e): void => { changeWrap(e.currentTarget.checked); }} />
            {t('cardDiff.wrap')}
          </label>
          {props.hasEarlierReview === true && props.onSinceLastReviewChange !== undefined ? (
            <label className="flex cursor-pointer items-center gap-2">
              <input {...part('checkbox')} type="checkbox" className="h-3.5 w-3.5 accent-primary" checked={props.sinceLastReview ?? false} onChange={(e): void => { props.onSinceLastReviewChange?.(e.currentTarget.checked); }} />
              {t('cardDiffViewer.sinceReview')}
            </label>
          ) : null}
          <div className="ml-auto flex items-center gap-2">{props.actions}</div>
        </div>
        <div ref={scrollRef} onScroll={onScroll} className="min-h-0 flex-1 space-y-4 overflow-auto px-3 pb-6">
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
            // In the whole-file view the comments sit on the lines read so far (a deleted file's on its old lines).
            const wholeLines = state.views[key] === 'file' && !isMedia && !loadedFile.is_binary ? state.whole[key]?.lines ?? [] : null;
            const shownLines = wholeLines === null
              ? merged?.map((m) => m.lines) ?? null
              : [loadedFile.status === 'deleted' ? wholeLines.map((l): SpecDiffLine => ({ ...l, old_line: l.new_line ?? null, new_line: null })) : wholeLines];
            const buckets = open && !isMedia ? partitionFileComments(fileComments, shownLines) : null;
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
                  {onLoadFileLines !== undefined && !isMedia && !loadedFile.is_binary && !loadedFile.is_image ? (
                    <ToggleGroup size="xs" value={state.views[key] ?? 'changes'} onValueChange={(next): void => { showAs(listed, next === 'file' ? 'file' : 'changes'); }} ariaLabel={t('cardDiff.fileView', { path: listed.path })} testId={`card-diff-view-${listed.path}`}>
                      <ToggleGroupItem value="changes">{t('cardDiff.view.changes')}</ToggleGroupItem>
                      <ToggleGroupItem value="file">{t('cardDiff.view.file')}</ToggleGroupItem>
                    </ToggleGroup>
                  ) : null}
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
