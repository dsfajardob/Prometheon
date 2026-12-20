import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type { ReactElement, ReactNode } from 'react';
import { ChevronDown, ChevronRight, Copy } from 'lucide-react';
import type {
  Blake3Hash,
  CardDiffFile,
  CardDiffResponse,
  CodeLanguage,
  DiffFileStatus,
  DiffHunk,
  DiffLinesResponse,
  SpecDiffLine,
} from '@prometheon/contracts';
import { Button, Input, ToggleGroup, ToggleGroupItem, isEditableElementFocused } from '@prometheon/ui';
import { DIFF_LINE_CLASS, DiffLineRow } from '../outputs/UnifiedDiffViewer';

export type DiffSide = 'base' | 'head';
type ViewMode = 'unified' | 'split';
type Highlighter = typeof import('../codeHighlight');

export interface CardDiffViewerProps {
  readonly diff: CardDiffResponse;
  /** The unchanged lines `startLine..startLine+count` of a file at the head commit. */
  readonly onLoadLines: (path: string, startLine: number, count: number) => Promise<DiffLinesResponse>;
  /** The same file with its hunks, for a large or generated file. */
  readonly onLoadFileDiff: (path: string) => Promise<CardDiffFile>;
  readonly rawUrl: (path: string, side: DiffSide) => string;
  /** The parent owns the marks: `viewed` comes back in `diff.files`. */
  readonly onViewedChange: (path: string, patchHash: Blake3Hash, viewed: boolean) => void;
  readonly sinceLastReview: boolean;
  readonly onSinceLastReviewChange: (next: boolean) => void;
  /** The since-last-review switch shows only when an earlier review exists. */
  readonly hasEarlierReview: boolean;
  /** The review actions, at the end of the top bar. */
  readonly actions?: ReactNode | undefined;
  /** Where Unified or Split is remembered in localStorage. */
  readonly storageKey?: string | undefined;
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

function languageOf(path: string): CodeLanguage | null {
  if (/\.py$/i.test(path)) return 'Python';
  if (/\.(sh|bash|zsh)$/i.test(path)) return 'Shell';
  return null;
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
  const { diff, onLoadLines, onLoadFileDiff, rawUrl, onViewedChange, storageKey } = props;
  const files = useMemo(() => [...diff.files].sort((a, b) => a.path.localeCompare(b.path)), [diff.files]);
  const [mode, setMode] = useState<ViewMode>(() => readMode(storageKey));
  const [filter, setFilter] = useState('');
  const [state, setState] = useState<FileState>(EMPTY_STATE);
  const [near, setNear] = useState<ReadonlySet<string>>(() => new Set());
  const [highlighter, setHighlighter] = useState<Highlighter | null>(null);
  const [current, setCurrent] = useState(0);
  const currentRef = useRef(0);
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const observerRef = useRef<IntersectionObserver | null>(null);
  const chunks = useRef(new Map<string, Element>());
  const noObserver = typeof IntersectionObserver === 'undefined';

  useEffect(() => {
    let live = true;
    void import('../codeHighlight').then((mod) => { if (live) setHighlighter(mod); });
    return (): void => { live = false; };
  }, []);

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
    currentRef.current = index;
    setCurrent(index);
    const sectionEls = scrollRef.current?.querySelectorAll('section[data-path]') ?? [];
    [...sectionEls].find((el) => el.getAttribute('data-path') === file.path)?.scrollIntoView({ block: 'start' });
  }, [files]);

  useEffect(() => {
    const onKey = (event: KeyboardEvent): void => {
      if (event.metaKey || event.ctrlKey || event.altKey || isEditableElementFocused(event.target)) return;
      const step = event.key === 'j' ? 1 : event.key === 'k' ? -1 : 0;
      if (step === 0) return;
      event.preventDefault();
      goTo(Math.min(Math.max(currentRef.current + step, 0), files.length - 1));
    };
    window.addEventListener('keydown', onKey);
    return (): void => { window.removeEventListener('keydown', onKey); };
  }, [files.length, goTo]);

  const changeMode = (next: string): void => {
    const value: ViewMode = next === 'split' ? 'split' : 'unified';
    setMode(value);
    try {
      if (storageKey !== undefined) localStorage.setItem(storageKey, value);
    } catch {
      // Storage refused: the choice lasts until the viewer closes.
    }
  };

  const fail = (path: string): void => {
    setState((s) => ({ ...s, errors: { ...s.errors, [path]: 'Could not load these lines.' } }));
  };

  const loadLines = (path: string, start: number, count: number): void => {
    onLoadLines(path, start, count).then((res) => {
      setState((s) => {
        const extra = new Map(s.extra[path]);
        for (const line of res.lines) if (line.new_line != null) extra.set(line.new_line, line.text);
        const ended = res.lines.length < count ? new Set([...s.ended, path]) : s.ended;
        return { ...s, extra: { ...s.extra, [path]: extra }, ended };
      });
    }).catch(() => { fail(path); });
  };

  const loadFile = (path: string): void => {
    onLoadFileDiff(path).then((file) => {
      setState((s) => ({ ...s, loaded: { ...s.loaded, [path]: file } }));
    }).catch(() => { fail(path); });
  };

  const needle = filter.trim().toLowerCase();
  const shown = files.filter((f) => needle === '' || `${f.old_path ?? ''} ${f.path}`.toLowerCase().includes(needle));
  const viewedCount = files.filter((f) => f.viewed).length;

  const renderText = (line: SpecDiffLine, language: CodeLanguage | null): ReactNode => {
    if (line.text.length === 0) return ' ';
    if (highlighter === null || language === null) return line.text;
    return highlighter.tokenizeCodeLine(line.text, language).map((token, i) => (
      <span key={i} className={highlighter.getHighlightTokenClassName(token.kind)}>{token.text}</span>
    ));
  };

  const splitSide = (line: SpecDiffLine | null, side: 'old' | 'new', language: CodeLanguage | null): ReactElement =>
    line === null
      ? <DiffLineRow className="bg-muted/50" numbers={[null]}>{' '}</DiffLineRow>
      : (
        <DiffLineRow className={DIFF_LINE_CLASS[line.kind]} numbers={[side === 'old' ? line.old_line : line.new_line]} sign={SIGN[line.kind]}>
          {renderText(line, language)}
        </DiffLineRow>
      );

  const renderHunk = (file: CardDiffFile, shownHunk: ShownHunk, index: number): ReactElement => {
    const language = languageOf(file.path);
    const rows: readonly (SpecDiffLine | SplitRow)[] = mode === 'unified' ? shownHunk.lines : pairLines(shownHunk.lines);
    const groups: (readonly (SpecDiffLine | SplitRow)[])[] = [];
    for (let i = 0; i < rows.length; i += CHUNK_ROWS) groups.push(rows.slice(i, i + CHUNK_ROWS));
    return (
      <div key={index}>
        <div className="flex items-center gap-2 bg-status-running/12 px-2 text-status-running">
          {shownHunk.above > 0 ? (
            <Button variant="ghost" size="xs" ariaLabel="Show more lines above" onClick={(): void => { loadLines(file.path, shownHunk.aboveStart, shownHunk.above); }}>
              Show more lines
            </Button>
          ) : null}
          <span className="truncate">{shownHunk.hunk.header}</span>
        </div>
        {groups.map((group, g) => {
          const key = `${file.path}:${String(index)}:${String(g)}`;
          return (
            <Chunk key={key} chunkKey={key} register={registerChunk}>
              {noObserver || near.has(key)
                ? group.map((row, r) => ('kind' in row ? (
                  <DiffLineRow key={r} className={DIFF_LINE_CLASS[row.kind]} numbers={[row.old_line, row.new_line]} sign={SIGN[row.kind]}>
                    {renderText(row, language)}
                  </DiffLineRow>
                ) : (
                  <div key={r} className="grid grid-cols-2">
                    {splitSide(row.left, 'old', language)}
                    {splitSide(row.right, 'new', language)}
                  </div>
                )))
                : <div data-placeholder="" aria-hidden="true" style={{ height: group.length * ROW_PX }} />}
            </Chunk>
          );
        })}
      </div>
    );
  };

  const renderBody = (listed: CardDiffFile): ReactNode => {
    const file = state.loaded[listed.path] ?? listed;
    const error = state.errors[file.path];
    if (file.is_image) {
      const side = (which: DiffSide, label: string, path: string): ReactElement => (
        <figure className="space-y-1">
          <figcaption className="text-[11px] text-muted-foreground">{label}</figcaption>
          <img src={rawUrl(path, which)} alt={`${label}: ${path}`} loading="lazy" className="h-48 w-64 object-contain" />
        </figure>
      );
      return (
        <div className="flex flex-wrap gap-4 p-3">
          {file.status !== 'added' ? side('base', 'Before', file.old_path ?? file.path) : null}
          {file.status !== 'deleted' ? side('head', 'After', file.path) : null}
        </div>
      );
    }
    if (file.is_binary) return <p className="p-3 text-xs text-muted-foreground">Binary file</p>;
    const hunks = file.hunks;
    if (hunks === undefined || hunks === null) {
      return (
        <div className="flex items-center gap-3 p-3 text-xs text-muted-foreground">
          <Button variant="secondary" size="sm" onClick={(): void => { loadFile(file.path); }}>Load diff</Button>
          <span>{error ?? 'Large or generated file'}</span>
        </div>
      );
    }
    if (hunks.length === 0) return <p className="p-3 text-xs text-muted-foreground">No changes</p>;
    const merged = mergeHunks(hunks, state.extra[file.path] ?? new Map<number, string>());
    const last = merged[merged.length - 1]?.hunk;
    const canBelow = last !== undefined && file.status !== 'added' && file.status !== 'deleted' && !state.ended.has(file.path);
    return (
      <div className="overflow-x-auto whitespace-pre rounded-md bg-muted font-mono text-[11px] leading-5">
        {merged.map((m, i) => renderHunk(file, m, i))}
        {canBelow ? (
          <Button variant="ghost" size="xs" ariaLabel="Show more lines below" onClick={(): void => {
            const loadedBelow = [...(state.extra[file.path]?.keys() ?? [])].filter((n) => n > lastNew(last));
            loadLines(file.path, Math.max(lastNew(last), ...loadedBelow) + 1, MORE_LINES);
          }}>
            Show more lines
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
        <Input type="search" ariaLabel="Filter files" placeholder="Filter files" value={filter} onChange={(e): void => { setFilter(e.currentTarget.value); }} />
        <p className="tabular-nums text-muted-foreground">{`${String(viewedCount)} of ${String(files.length)} viewed`}</p>
        <ul aria-label="Changed files">
          {shown.map((file, i) => {
            const slash = file.path.lastIndexOf('/');
            const dir = dirOf(file.path);
            const before = shown[i - 1];
            const heading = dir !== '' && (before === undefined || dirOf(before.path) !== dir) ? dir : null;
            const [mark, tone] = STATUS_MARK[file.status];
            return [
              heading !== null ? <li key={`dir:${dir}`} className="truncate pt-2 font-mono text-[11px] text-muted-foreground">{`${dir}/`}</li> : null,
              <li key={file.path}>
                <Button variant="ghost" size="xs" className={files[current] === file ? 'w-full bg-accent text-accent-foreground' : 'w-full'} title={file.path} onClick={(): void => { goTo(files.indexOf(file)); }}>
                  <span className="flex w-full min-w-0 items-center gap-2">
                    <span className={`font-mono ${tone}`} title={file.status}>{mark}</span>
                    <span className={`truncate text-left ${file.viewed ? 'text-muted-foreground' : ''}`}>{file.path.slice(slash + 1)}</span>
                    <span className="ml-auto text-[11px]">{counts(file.insertions, file.deletions)}</span>
                  </span>
                </Button>
              </li>,
            ];
          })}
        </ul>
      </aside>
      <div className="flex min-w-0 flex-1 flex-col">
        <div className="flex flex-wrap items-center gap-3 px-3 py-2">
          <span className="tabular-nums text-muted-foreground">{`${String(diff.files.length)} ${diff.files.length === 1 ? 'file' : 'files'}`}</span>
          {counts(diff.summary.insertions, diff.summary.deletions)}
          <ToggleGroup value={mode} onValueChange={changeMode} ariaLabel="Diff layout">
            <ToggleGroupItem value="unified">Unified</ToggleGroupItem>
            <ToggleGroupItem value="split">Split</ToggleGroupItem>
          </ToggleGroup>
          {props.hasEarlierReview ? (
            <label className="flex cursor-pointer items-center gap-2">
              <input type="checkbox" className="h-3.5 w-3.5 accent-primary" checked={props.sinceLastReview} onChange={(e): void => { props.onSinceLastReviewChange(e.currentTarget.checked); }} />
              Changes since my last review
            </label>
          ) : null}
          <div className="ml-auto flex items-center gap-2">{props.actions}</div>
        </div>
        <div ref={scrollRef} className="min-h-0 flex-1 space-y-4 overflow-auto px-3 pb-6">
          {files.length === 0 ? <p className="text-muted-foreground">No changes</p> : null}
          {files.map((file) => {
            const open = state.open[file.path] ?? !file.viewed;
            return (
              <section key={file.path} aria-label={file.path} data-path={file.path}>
                <header className="sticky top-0 z-10 flex items-center gap-2 bg-background py-1.5">
                  <Button variant="ghost" size="icon-sm" ariaLabel={`${open ? 'Collapse' : 'Expand'} ${file.path}`} onClick={(): void => { setState((s) => ({ ...s, open: { ...s.open, [file.path]: !open } })); }}>
                    {open ? <ChevronDown /> : <ChevronRight />}
                  </Button>
                  <span className="min-w-0 truncate font-mono text-foreground">
                    {file.old_path != null && file.old_path !== file.path ? `${file.old_path} → ${file.path}` : file.path}
                  </span>
                  <Button variant="ghost" size="icon-sm" ariaLabel={`Copy path ${file.path}`} onClick={(): void => { navigator.clipboard.writeText(file.path).catch(() => undefined); }}>
                    <Copy />
                  </Button>
                  <span className="text-[11px]">{counts(file.insertions, file.deletions)}</span>
                  <label className="ml-auto flex cursor-pointer items-center gap-1.5 text-muted-foreground">
                    <input type="checkbox" className="h-3.5 w-3.5 accent-primary" checked={file.viewed} aria-label={`Viewed ${file.path}`} onChange={(e): void => {
                      const viewed = e.currentTarget.checked;
                      setState((s) => { const next = { ...s.open }; delete next[file.path]; return { ...s, open: next }; });
                      onViewedChange(file.path, file.patch_hash, viewed);
                    }} />
                    Viewed
                  </label>
                </header>
                {open ? renderBody(file) : null}
              </section>
            );
          })}
        </div>
      </div>
    </div>
  );
}

export default CardDiffViewer;
