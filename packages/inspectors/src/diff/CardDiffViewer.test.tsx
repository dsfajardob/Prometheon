import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, onTestFinished, vi } from 'vitest';
import type { CardDiffFile, CardDiffResponse, DiffHunk, DiffLinesResponse, ReviewComment, SpecDiffLine } from '@prometheon/contracts';
import { CardDiffViewer } from './CardDiffViewer';
import type { CardDiffViewerProps } from './CardDiffViewer';

const FORBIDDEN = /#[0-9a-f]{3,8}\b|\b(bg|text|border)-(zinc|slate|gray|neutral)-\d|\bbg-(black|white)\b|\bdark:|transition-all/i;

/** Stands in for IntersectionObserver: nothing is near the viewport until a test says so. */
class FakeObserver {
  static last: FakeObserver | null = null;
  readonly targets = new Set<Element>();
  private readonly callback: (entries: { target: Element; isIntersecting: boolean; boundingClientRect?: { height: number } }[]) => void;
  constructor(callback: (entries: { target: Element; isIntersecting: boolean; boundingClientRect?: { height: number } }[]) => void) {
    this.callback = callback;
    FakeObserver.last = this;
  }
  observe(el: Element): void { this.targets.add(el); }
  unobserve(el: Element): void { this.targets.delete(el); }
  disconnect(): void { this.targets.clear(); }
  show(count = Number.MAX_SAFE_INTEGER): void {
    const entries = [...this.targets].slice(0, count).map((target) => ({ target, isIntersecting: true }));
    act(() => { this.callback(entries); });
  }
  /** Every run of rows leaves the viewport, each `height` px tall as drawn. */
  hide(height: number): void {
    const entries = [...this.targets].map((target) => ({ target, isIntersecting: false, boundingClientRect: { height } }));
    act(() => { this.callback(entries); });
  }
}

const ctx = (n: number, offset = 0): SpecDiffLine => ({ kind: 'context', text: `line ${String(n)}`, old_line: n + offset, new_line: n });
const hunk = (newStart: number, lines: SpecDiffLine[], oldStart = newStart): DiffHunk => ({
  old_start: oldStart, old_lines: lines.filter((l) => l.kind !== 'added').length,
  new_start: newStart, new_lines: lines.filter((l) => l.kind !== 'removed').length,
  header: `@@ -${String(newStart)} +${String(newStart)} @@`, lines,
});
const CHANGE = hunk(30, [ctx(30), { kind: 'removed', text: 'old 31', old_line: 31 }, { kind: 'added', text: 'new 31', new_line: 31 }, ctx(32)]);
const file = (path: string, over: Partial<CardDiffFile> = {}): CardDiffFile => ({
  path, status: 'modified', insertions: 1, deletions: 1, is_binary: false, is_image: false,
  is_large_or_generated: false, patch_hash: `hash-${path}`, viewed: false, hunks: [CHANGE], ...over,
});
const diffOf = (files: CardDiffFile[], head = 'b'): CardDiffResponse => ({
  base_sha: 'a', head_sha: head, since_last_review: false, from_saved_artifact: false,
  summary: { files: [], insertions: files.length, deletions: files.length }, files,
});

type Mounted = CardDiffViewerProps & { container: HTMLElement; next: (files: CardDiffFile[], head: string) => void };
function mount(files: CardDiffFile[], over: Partial<CardDiffViewerProps> = {}): Mounted {
  const props: CardDiffViewerProps = {
    diff: diffOf(files), onLoadLines: vi.fn(), onLoadFileDiff: vi.fn(), rawUrl: (path, side) => `/raw/${side}/${path}`,
    onViewedChange: vi.fn(), sinceLastReview: false, onSinceLastReviewChange: vi.fn(), hasEarlierReview: true, ...over,
  };
  const { container, rerender } = render(<CardDiffViewer {...props} />);
  const next = (nextFiles: CardDiffFile[], head: string): void => { rerender(<CardDiffViewer {...props} diff={diffOf(nextFiles, head)} />); };
  return { ...props, container, next };
}
const rows = (container: HTMLElement): number => container.querySelectorAll('[data-chunk] > :not([data-placeholder])').length;
const sideRows = (container: HTMLElement, side: string): Element[] => [...container.querySelectorAll(`[data-side="${side}"] > * > *`)];
const lines = (start: number, count: number): DiffLinesResponse => ({
  path: 'a.txt', start_line: start, lines: Array.from({ length: count + 1 }, (_, i) => ctx(start + i)),
});
const click = async (name: string): Promise<void> => { await act(async () => { fireEvent.click(screen.getByRole('button', { name })); }); };

beforeEach(() => { vi.stubGlobal('IntersectionObserver', FakeObserver); localStorage.clear(); });
afterEach(() => { cleanup(); vi.unstubAllGlobals(); });

describe('CardDiffViewer', () => {
  it('filters the tree, counts viewed files and shows both paths of a rename', () => {
    mount([file('src/a.ts', { viewed: true }), file('src/b.ts'), file('docs/new.md', { status: 'renamed', old_path: 'docs/old.md' })]);
    const tree = screen.getByRole('list', { name: 'Changed files' });
    expect(screen.getByText('1 of 3 viewed')).toBeTruthy();
    expect(screen.getByRole('region', { name: 'docs/new.md' }).querySelector('header')?.textContent).toContain('docs/old.md → docs/new.md');
    fireEvent.change(screen.getByRole('searchbox', { name: 'Filter files' }), { target: { value: 'OLD' } });
    expect(within(tree).getAllByRole('button').map((b) => b.title)).toEqual(['docs/new.md']);
  });

  it('draws unified rows with both line numbers and split rows side by side, remembering the choice', () => {
    const { container } = mount([file('a.txt')], { storageKey: 'diff-layout' });
    FakeObserver.last?.show();
    expect(rows(container)).toBe(4);
    fireEvent.click(screen.getByRole('button', { name: 'Split' }));
    FakeObserver.last?.show();
    expect(sideRows(container, 'old').map((r) => r.textContent)).toEqual(['30 line 30', '31-old 31', '32 line 32']);
    expect(sideRows(container, 'new').map((r) => r.textContent)).toEqual(['30 line 30', '31+new 31', '32 line 32']);
    expect(localStorage.getItem('diff-layout')).toBe('split');
  });

  it('opens a file in the editor from its header, never a deleted one, and offers nothing without the callback', async () => {
    const onOpenFile = vi.fn();
    mount([file('src/a.ts'), file('gone.ts', { status: 'deleted' })], { onOpenFile });
    await click('Open src/a.ts in your editor');
    expect(onOpenFile).toHaveBeenCalledWith('src/a.ts');
    expect(screen.queryByRole('button', { name: 'Open gone.ts in your editor' })).toBeNull();
    cleanup();
    mount([file('src/a.ts')]);
    expect(screen.queryByRole('button', { name: 'Open src/a.ts in your editor' })).toBeNull();
  });

  it('calls back with the patch hash and collapses a viewed file', () => {
    const view = mount([file('a.txt'), file('b.txt', { viewed: true })]);
    fireEvent.click(screen.getByRole('checkbox', { name: 'Viewed a.txt' }));
    expect(view.onViewedChange).toHaveBeenCalledWith('a.txt', 'hash-a.txt', true);
    expect(screen.getByRole('button', { name: 'Expand b.txt' })).toBeTruthy();
    expect(within(screen.getByRole('region', { name: 'b.txt' })).queryByText(/@@/)).toBeNull();
  });

  it('merges more lines around a hunk without repeating a line, numbering the old side by the hunk offset', async () => {
    const moved = hunk(30, [ctx(30, 10), { kind: 'removed', text: 'old 41', old_line: 41 }, { kind: 'added', text: 'new 31', new_line: 31 }, ctx(32, 10)], 40);
    const onLoadLines = vi.fn((_: string, start: number, count: number) => Promise.resolve(lines(start, count)));
    const { container } = mount([file('a.txt', { hunks: [moved] })], { onLoadLines });
    await click('Show more lines 10 to 29 of a.txt');
    FakeObserver.last?.show();
    expect(screen.getAllByText('line 30')).toHaveLength(1);
    expect(rows(container)).toBe(24);
    expect(screen.getByText('line 29').querySelector('span')?.textContent).toBe('39');
    await click('Show more lines after line 32 of a.txt');
    expect(screen.getByText('line 33').querySelector('span')?.textContent).toBe('43');
    await click('Show more lines 1 to 9 of a.txt');
    expect(onLoadLines).toHaveBeenLastCalledWith('a.txt', 1, 9);
  });

  it('reads on above a hunk when the daemon cut a reply short, so no line is left out', async () => {
    const onLoadLines = vi.fn((_: string, start: number, count: number): Promise<DiffLinesResponse> => Promise.resolve(
      start === 10 ? { path: 'a.txt', start_line: 10, ended: false, lines: Array.from({ length: 5 }, (_l, i) => ctx(i + 10)) }
        : { path: 'a.txt', start_line: start, ended: false, lines: Array.from({ length: count }, (_l, i) => ctx(start + i)) },
    ));
    mount([file('a.txt')], { onLoadLines });
    await click('Show more lines 10 to 29 of a.txt');
    expect(onLoadLines.mock.calls.map((c) => [c[1], c[2]])).toEqual([[10, 20], [15, 15]]);
    FakeObserver.last?.show();
    for (const n of [10, 15, 29]) expect(screen.getByText(`line ${String(n)}`)).toBeTruthy();
    expect(screen.getByRole('button', { name: 'Show more lines 1 to 9 of a.txt' })).toBeTruthy();
  });

  it('drops what was loaded for an older diff, including a late reply', async () => {
    let resolveLate: (file: CardDiffFile) => void = () => undefined;
    const onLoadFileDiff = vi.fn()
      .mockResolvedValueOnce(file('big.lock'))
      .mockReturnValueOnce(new Promise<CardDiffFile>((resolve) => { resolveLate = resolve; }));
    const onLoadLines = vi.fn((_: string, start: number, count: number) => Promise.resolve(lines(start, count)));
    const big = file('big.lock', { is_large_or_generated: true, hunks: null });
    const view = mount([big, file('a.txt')], { onLoadFileDiff, onLoadLines });
    await click('Load diff');
    await click('Show more lines 10 to 29 of a.txt');
    FakeObserver.last?.show();
    expect(screen.getAllByText(CHANGE.header)).toHaveLength(2);
    expect(screen.getByText('line 10')).toBeTruthy();
    view.next([{ ...big, patch_hash: 'new' }, file('a.txt', { patch_hash: 'new' })], 'c');
    FakeObserver.last?.show();
    expect(screen.queryByText('line 10')).toBeNull();
    expect(screen.getAllByText(CHANGE.header)).toHaveLength(1);
    await click('Load diff');
    view.next([{ ...big, patch_hash: 'newer' }, file('a.txt')], 'd');
    await act(async () => { resolveLate(file('big.lock')); await Promise.resolve(); });
    expect(screen.getByRole('button', { name: 'Load diff' })).toBeTruthy();
  });

  it('clears the error when a retry succeeds', async () => {
    const onLoadLines = vi.fn()
      .mockRejectedValueOnce(new Error('daemon restarting'))
      .mockResolvedValueOnce(lines(10, 20));
    mount([file('a.txt')], { onLoadLines });
    await click('Show more lines 10 to 29 of a.txt');
    expect(screen.getByText('Could not load these lines.')).toBeTruthy();
    await click('Show more lines 10 to 29 of a.txt');
    FakeObserver.last?.show();
    expect(screen.getByText('line 10')).toBeTruthy();
    expect(screen.queryByText('Could not load these lines.')).toBeNull();
  });

  it('pairs a run of three removed lines and one added line in split view', () => {
    const run = hunk(1, [1, 2, 3].map((n): SpecDiffLine => ({ kind: 'removed', text: `gone ${String(n)}`, old_line: n })).concat({ kind: 'added', text: 'kept', new_line: 1 }));
    const { container } = mount([file('a.txt', { hunks: [run] })]);
    fireEvent.click(screen.getByRole('button', { name: 'Split' }));
    FakeObserver.last?.show();
    expect(sideRows(container, 'old').map((r) => r.textContent)).toEqual(['1-gone 1', '2-gone 2', '3-gone 3']);
    expect(sideRows(container, 'new').map((r) => r.textContent)).toEqual(['1+kept', ' ', ' ']);
  });

  it('shows Load diff for a large file, a note for a binary file and before and after for an image', async () => {
    const onLoadFileDiff = vi.fn(() => Promise.resolve(file('big.lock')));
    const { container } = mount([
      file('big.lock', { is_large_or_generated: true, hunks: null }),
      file('blob.bin', { is_binary: true, hunks: null }),
      file('logo.png', { is_binary: true, is_image: true, hunks: null }),
    ], { onLoadFileDiff });
    expect(screen.getByText('Binary file')).toBeTruthy();
    expect(screen.getAllByRole('img').map((img) => img.getAttribute('src'))).toEqual(['/raw/base/logo.png', '/raw/head/logo.png']);
    expect(container.querySelector('iframe, object, embed, svg:not([aria-hidden])')).toBeNull();
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Load diff' })); });
    expect(onLoadFileDiff).toHaveBeenCalledWith('big.lock');
    expect(screen.queryByRole('button', { name: 'Load diff' })).toBeNull();
    expect(screen.getByText(CHANGE.header)).toBeTruthy();
    cleanup();
    mount([file('big.lock', { is_large_or_generated: true, hunks: null })], { onLoadFileDiff: undefined });
    expect(screen.getByText('Large or generated file')).toBeTruthy();
    expect(screen.queryByRole('button', { name: 'Load diff' })).toBeNull();
  });

  it('shows the since-last-review switch only after an earlier review', () => {
    const view = mount([file('a.txt')]);
    fireEvent.click(screen.getByRole('checkbox', { name: 'Changes since my last review' }));
    expect(view.onSinceLastReviewChange).toHaveBeenCalledWith(true);
    cleanup();
    mount([file('a.txt')], { hasEarlierReview: false });
    expect(screen.queryByRole('checkbox', { name: 'Changes since my last review' })).toBeNull();
  });

  it('moves to the next file by keyboard, except while typing in the filter', () => {
    const scroll = vi.fn();
    const original = Object.getOwnPropertyDescriptor(Element.prototype, 'scrollIntoView');
    Element.prototype.scrollIntoView = scroll;
    onTestFinished(() => {
      if (original === undefined) Reflect.deleteProperty(Element.prototype, 'scrollIntoView');
      else Object.defineProperty(Element.prototype, 'scrollIntoView', original);
    });
    mount([file('a.txt'), file('b.txt')]);
    fireEvent.keyDown(screen.getByRole('searchbox', { name: 'Filter files' }), { key: 'j' });
    expect(scroll).not.toHaveBeenCalled();
    fireEvent.keyDown(document.body, { key: 'j' });
    const target: unknown = scroll.mock.contexts.at(-1);
    expect(target instanceof Element && target.getAttribute('data-path')).toBe('b.txt');
  });

  it('answers no single key while the Keyboard setting has them off', () => {
    const scroll = vi.fn();
    const original = Object.getOwnPropertyDescriptor(Element.prototype, 'scrollIntoView');
    Element.prototype.scrollIntoView = scroll;
    onTestFinished(() => {
      if (original === undefined) Reflect.deleteProperty(Element.prototype, 'scrollIntoView');
      else Object.defineProperty(Element.prototype, 'scrollIntoView', original);
    });
    mount([file('a.txt'), file('b.txt')], { singleKeysEnabled: () => false });
    fireEvent.keyDown(document.body, { key: 'j' });
    fireEvent.keyDown(document.body, { key: 'k' });
    expect(scroll).not.toHaveBeenCalled();
  });

  it('renders only the rows near the viewport for 300 files and for one 5,000-line file', () => {
    const tenLines = hunk(1, Array.from({ length: 10 }, (_, i) => ctx(i + 1)));
    const many = mount(Array.from({ length: 300 }, (_, i) => file(`f${String(i).padStart(3, '0')}.txt`, { hunks: [tenLines] })));
    FakeObserver.last?.show(2);
    expect(rows(many.container)).toBe(20);
    cleanup();
    const huge = mount([file('huge.txt', { hunks: [hunk(1, Array.from({ length: 5000 }, (_, i) => ctx(i + 1)))] })]);
    FakeObserver.last?.show(1);
    expect(rows(huge.container)).toBe(200);
  });

  it('a file picked in the list opens even when it was viewed, the arrow keys walk the list, and the file asked for opens first', () => {
    const scroll = vi.fn();
    const original = Object.getOwnPropertyDescriptor(Element.prototype, 'scrollIntoView');
    Element.prototype.scrollIntoView = scroll;
    onTestFinished(() => {
      if (original === undefined) Reflect.deleteProperty(Element.prototype, 'scrollIntoView');
      else Object.defineProperty(Element.prototype, 'scrollIntoView', original);
    });
    const onInitialPathShown = vi.fn();
    mount([file('a.txt'), file('b.txt', { viewed: true }), file('c.txt'), file('d.txt', { viewed: true })], { initialPath: 'c.txt', onInitialPathShown });
    expect(onInitialPathShown).toHaveBeenCalledTimes(1);
    const shown = (): string | null => screen.getByRole('list', { name: 'Changed files' }).querySelector('[aria-current="true"]')?.getAttribute('data-file-path') ?? null;
    expect(shown()).toBe('c.txt');
    const tree = screen.getByRole('list', { name: 'Changed files' });
    fireEvent.click(within(tree).getByTitle('b.txt'));
    expect(screen.getByRole('button', { name: 'Collapse b.txt' })).toBeTruthy();
    expect(within(screen.getByRole('region', { name: 'b.txt' })).getByText(/@@/)).toBeTruthy();
    fireEvent.keyDown(within(tree).getByTitle('b.txt'), { key: 'ArrowDown' });
    expect(shown()).toBe('c.txt');
    expect(document.activeElement).toBe(within(tree).getByTitle('c.txt'));
    // The arrow keys move past a viewed file; only a click unfolds it.
    fireEvent.keyDown(document.activeElement ?? tree, { key: 'ArrowDown' });
    expect(shown()).toBe('d.txt');
    expect(screen.getByRole('button', { name: 'Expand d.txt' })).toBeTruthy();
    fireEvent.keyDown(document.activeElement ?? tree, { key: 'ArrowUp' });
    fireEvent.keyDown(document.activeElement ?? tree, { key: 'ArrowUp' });
    fireEvent.keyDown(document.activeElement ?? tree, { key: 'ArrowUp' });
    expect(shown()).toBe('a.txt');
    const target: unknown = scroll.mock.contexts.at(-1);
    expect(target instanceof Element && target.getAttribute('data-path')).toBe('a.txt');
  });

  it('wraps long lines on request and remembers it with the layout', () => {
    const { container } = mount([file('a.txt')], { storageKey: 'diff-layout' });
    FakeObserver.last?.show();
    const code = (): Element | null => container.querySelector('[data-part="code"]');
    expect(code()?.className).toContain('whitespace-pre ');
    fireEvent.click(screen.getByRole('checkbox', { name: 'Wrap lines' }));
    expect(code()?.className).toContain('whitespace-pre-wrap');
    expect(localStorage.getItem('diff-layout.wrap')).toBe('on');
    cleanup();
    const again = mount([file('a.txt')], { storageKey: 'diff-layout' });
    FakeObserver.last?.show();
    expect(screen.getByRole<HTMLInputElement>('checkbox', { name: 'Wrap lines' }).checked).toBe(true);
    expect(again.container.querySelector('[data-part="code"]')?.className).toContain('whitespace-pre-wrap');
    // Split and wrapped, each pair is one grid row, so a long line moves both sides down together.
    fireEvent.click(screen.getByRole('button', { name: 'Split' }));
    const pairs = [...again.container.querySelectorAll('[data-chunk] .grid')];
    expect(pairs.length).toBe(3);
    expect(pairs.every((row) => row.querySelectorAll(':scope > [data-side]').length === 2)).toBe(true);
    // A run of rows that leaves the screen keeps the height it was drawn at.
    FakeObserver.last?.hide(333);
    const placeholder = (): HTMLElement | null => again.container.querySelector<HTMLElement>('[data-placeholder]');
    expect(placeholder()?.style.height).toBe('333px');
    // Drawn another way (unified), the kept height no longer applies: three pairs are four rows.
    fireEvent.click(screen.getByRole('button', { name: 'Unified' }));
    expect(placeholder()?.style.height).toBe('80px');
  });

  it('J and K move past a viewed file without unfolding it', () => {
    Element.prototype.scrollIntoView = vi.fn();
    onTestFinished(() => { Reflect.deleteProperty(Element.prototype, 'scrollIntoView'); });
    mount([file('a.txt'), file('b.txt', { viewed: true }), file('c.txt')]);
    fireEvent.keyDown(document.body, { key: 'j' });
    expect(screen.getByRole('list', { name: 'Changed files' }).querySelector('[aria-current="true"]')?.getAttribute('data-file-path')).toBe('b.txt');
    expect(screen.getByRole('button', { name: 'Expand b.txt' })).toBeTruthy();
  });

  it('shows the whole file a window at a time with its changed lines marked, a deleted one as it was, and never a binary one', async () => {
    const window = (start: number, count: number, ended: boolean): DiffLinesResponse => ({
      path: 'a.txt', start_line: start, ended, lines: Array.from({ length: count }, (_, i) => ({ kind: 'context', text: `text ${String(start + i)}`, new_line: start + i })),
    });
    let goneReads = 0;
    const onLoadFileLines = vi.fn((path: string, _side: string, start: number) => {
      if (path === 'empty.txt') return Promise.resolve(window(1, 0, true));
      if (path === 'gone.txt') {
        goneReads += 1;
        return goneReads === 1 ? Promise.reject(new Error('Git could not read this diff.')) : Promise.resolve(window(1, 3, true));
      }
      // The second window is exactly as long as the first: only `ended` says the file is over.
      return Promise.resolve(window(start, 500, start > 1));
    });
    const { container } = mount([
      file('a.txt'), file('gone.txt', { status: 'deleted' }), file('data.bin', { is_binary: true, hunks: null }), file('big.txt', { hunks: null, is_large_or_generated: true }),
      file('empty.txt', { status: 'added', hunks: [] }),
    ], { onLoadFileLines });
    expect(screen.queryByTestId('card-diff-view-data.bin')).toBeNull();
    expect(screen.getByTestId('card-diff-binary-data.bin').textContent).toBe('Binary file');
    expect(screen.getByTestId('card-diff-view-big.txt')).toBeTruthy();
    await act(async () => { fireEvent.click(within(screen.getByTestId('card-diff-view-a.txt')).getByText('Whole file')); });
    expect(onLoadFileLines).toHaveBeenLastCalledWith('a.txt', 'head', 1, 500);
    const whole = screen.getByTestId('card-diff-whole-a.txt');
    FakeObserver.last?.show();
    expect(within(whole).getByText('Lines 1 to 500')).toBeTruthy();
    // Only the rows near the viewport are drawn; line 31 is the one the change added.
    expect(whole.querySelectorAll('[data-chunk] > :not([data-placeholder])').length).toBe(500);
    const added = [...whole.querySelectorAll('[data-part="diff-line"][data-kind="added"]')].map((r) => r.textContent);
    expect(added).toEqual(['31+text 31']);
    await click('Show more of a.txt');
    expect(onLoadFileLines).toHaveBeenLastCalledWith('a.txt', 'head', 501, 500);
    expect(within(whole).getByText('All 1000 lines')).toBeTruthy();
    expect(within(whole).queryByRole('button', { name: /Show more/ })).toBeNull();
    await act(async () => { fireEvent.click(within(screen.getByTestId('card-diff-view-gone.txt')).getByText('Whole file')); });
    expect(onLoadFileLines).toHaveBeenLastCalledWith('gone.txt', 'base', 1, 500);
    const gone = screen.getByTestId('card-diff-whole-gone.txt');
    expect(within(gone).getByText('This file was deleted: it is shown as it was before.')).toBeTruthy();
    expect(within(gone).getByRole('alert').textContent).toBe('Git could not read this diff.');
    await act(async () => { fireEvent.click(within(gone).getByRole('button', { name: 'Try again' })); });
    expect(within(gone).queryByRole('alert')).toBeNull();
    expect(within(gone).getByText('All 3 lines')).toBeTruthy();
    await act(async () => { fireEvent.click(within(screen.getByTestId('card-diff-view-empty.txt')).getByText('Whole file')); });
    expect(within(screen.getByTestId('card-diff-whole-empty.txt')).getByText('This file is empty.')).toBeTruthy();
    fireEvent.click(within(screen.getByTestId('card-diff-view-a.txt')).getByText('Changes'));
    expect(screen.queryByTestId('card-diff-whole-a.txt')).toBeNull();
    const classes = Array.from(container.querySelectorAll('[class]')).flatMap((el) => (el.getAttribute('class') ?? '').split(/\s+/));
    expect(classes.filter((c) => FORBIDDEN.test(c))).toEqual([]);
  });

  const makeComment = (over: Partial<ReviewComment> = {}): ReviewComment => ({
    id: 'cmt_1', session_id: 'ses_1', card_id: 'crd_1', folder_id: 'fld_1', commit_sha: 'b',
    path: 'a.txt', side: 'New', start_line: 31, end_line: 31, line_text: 'new 31',
    body: 'Check null', state: 'Draft', anchor_status: 'Anchored', created_at_ms: 1, updated_at_ms: 1, ...over,
  });

  const lineEl = (container: HTMLElement, path: string, num: number): HTMLElement => {
    const el = container.querySelector<HTMLElement>(`[data-diff-path="${path}"][data-diff-new-line="${String(num)}"]`);
    if (el === null) throw new Error(`Missing line ${String(num)} in ${path}`);
    return el;
  };

  const gutterEl = (container: HTMLElement, path: string, num: number): HTMLElement => {
    const gutter = lineEl(container, path, num).querySelector<HTMLElement>('[data-diff-gutter]');
    if (gutter === null) throw new Error(`Missing gutter on line ${String(num)} in ${path}`);
    return gutter;
  };

  it('keeps a file\'s comment threads on their lines in the whole-file view', async () => {
    const onLoadFileLines = vi.fn(() => Promise.resolve({
      path: 'a.txt', start_line: 1, ended: true, lines: Array.from({ length: 40 }, (_, i) => ({ kind: 'context' as const, text: `text ${String(i + 1)}`, new_line: i + 1 })),
    }));
    mount([file('a.txt')], { onLoadFileLines, comments: [makeComment(), makeComment({ id: 'cmt_2', side: 'Old', start_line: 31, end_line: 31, body: 'Why removed?' })] });
    await act(async () => { fireEvent.click(within(screen.getByTestId('card-diff-view-a.txt')).getByText('Whole file')); });
    FakeObserver.last?.show();
    const whole = screen.getByTestId('card-diff-whole-a.txt');
    expect(within(whole).getByText('Check null')).toBeTruthy();
    // A comment on a removed line has no line in the file as it is now: it stays above the file.
    expect(within(screen.getByTestId('line-changed-comments-a.txt')).getByText('Why removed?')).toBeTruthy();
  });

  it('writes a comment with c on a focused line and Cmd-Enter, closes on Escape, and guards shortcuts', async () => {
    const onCreateComment = vi.fn(() => Promise.resolve());
    const { container } = mount([file('a.txt'), file('b.txt')], { onCreateComment });
    FakeObserver.last?.show();
    const line31 = lineEl(container, 'a.txt', 31);
    line31.focus();
    fireEvent.keyDown(line31, { key: 'c' });

    const box = screen.getByTestId('inline-comment-composer');
    const textarea = within(box).getByRole('textbox');
    expect(document.activeElement).toBe(textarea);
    const classes = Array.from(box.querySelectorAll('[class]')).flatMap((el) => (el.getAttribute('class') ?? '').split(/\s+/));
    expect(classes.filter((c) => FORBIDDEN.test(c))).toEqual([]);

    fireEvent.keyDown(textarea, { key: 'j' });
    fireEvent.keyDown(textarea, { key: 'Escape' });
    expect(screen.queryByTestId('inline-comment-composer')).toBeNull();

    line31.focus();
    fireEvent.keyDown(line31, { key: 'c' });
    const nextTextarea = within(screen.getByTestId('inline-comment-composer')).getByRole('textbox');
    fireEvent.change(nextTextarea, { target: { value: 'Handle empty input' } });
    await act(async () => { fireEvent.keyDown(nextTextarea, { key: 'Enter', metaKey: true }); });
    expect(onCreateComment).toHaveBeenCalledWith({
      commit_sha: 'b', path: 'a.txt', side: 'New', start_line: 31, end_line: 31, line_text: 'new 31', body: 'Handle empty input',
    });
    expect(screen.queryByTestId('inline-comment-composer')).toBeNull();
  });

  it('opens the composer on a gutter click or shift-click, not on a click on the code', () => {
    const onCreateComment = vi.fn(() => Promise.resolve());
    const { container } = mount([file('a.txt')], { onCreateComment });
    FakeObserver.last?.show();

    const line31 = lineEl(container, 'a.txt', 31);
    fireEvent.mouseDown(line31, { button: 0 });
    fireEvent.mouseUp(window);
    fireEvent.click(line31);
    expect(screen.queryByTestId('inline-comment-composer')).toBeNull();

    fireEvent.click(gutterEl(container, 'a.txt', 30));
    expect(screen.getByTestId('inline-comment-composer').textContent).toContain('Line 30');

    fireEvent.click(gutterEl(container, 'a.txt', 32), { shiftKey: true });
    expect(screen.getByTestId('inline-comment-composer').textContent).toContain('Lines 30–32');
  });

  it('comments on a gutter-dragged line range with Ctrl-Enter and quotes the selected new-side lines', async () => {
    const onCreateComment = vi.fn(() => Promise.resolve());
    const { container } = mount([file('a.txt')], { onCreateComment });
    FakeObserver.last?.show();
    fireEvent.mouseDown(gutterEl(container, 'a.txt', 30), { button: 0 });
    fireEvent.mouseEnter(lineEl(container, 'a.txt', 32));
    fireEvent.mouseUp(window);

    const box = screen.getByTestId('inline-comment-composer');
    expect(box.textContent).toContain('Lines 30–32');
    const textarea = within(box).getByRole('textbox');
    fireEvent.change(textarea, { target: { value: 'Extract helper' } });
    await act(async () => { fireEvent.keyDown(textarea, { key: 'Enter', ctrlKey: true }); });
    expect(onCreateComment).toHaveBeenCalledWith({
      commit_sha: 'b', path: 'a.txt', side: 'New', start_line: 30, end_line: 32, line_text: 'line 30\nnew 31\nline 32', body: 'Extract helper',
    });
  });

  it('shows Draft, Open, Resolved and LineChanged threads with resolve/reopen, inline delete confirm, developer answer, and semantic tokens', async () => {
    const onUpdateComment = vi.fn(() => Promise.resolve());
    const onDeleteComment = vi.fn(() => Promise.resolve());
    const comments: ReviewComment[] = [
      makeComment({ id: 'c_draft', start_line: 30, end_line: 30, state: 'Draft', body: 'Draft note' }),
      makeComment({ id: 'c_open', start_line: 31, end_line: 31, state: 'Open', body: 'Needs guard', developer_answer: 'Added guard' }),
      makeComment({ id: 'c_res', start_line: 32, end_line: 32, state: 'Resolved', body: 'Fixed typo' }),
      makeComment({ id: 'c_moved', start_line: 5, end_line: 6, line_text: 'old a\nold b', state: 'Open', anchor_status: 'LineChanged', body: 'Check old code' }),
    ];
    const { container } = mount([file('a.txt')], { comments, onUpdateComment, onDeleteComment });
    FakeObserver.last?.show();

    const draftThread = screen.getByTestId('comment-thread-c_draft');
    expect(within(draftThread).getByTestId('comment-state-c_draft').textContent).toBe('Draft');
    expect(within(draftThread).queryByRole('button', { name: 'Resolve' })).toBeNull();
    expect(within(draftThread).queryByRole('button', { name: 'Reopen' })).toBeNull();
    fireEvent.click(within(draftThread).getByRole('button', { name: 'Edit' }));
    const editBox = within(screen.getByTestId('comment-editor-c_draft')).getByRole('textbox');
    fireEvent.change(editBox, { target: { value: 'Edited draft' } });
    await act(async () => { fireEvent.keyDown(editBox, { key: 'Enter', metaKey: true }); });
    expect(onUpdateComment).toHaveBeenCalledWith('c_draft', { body: 'Edited draft' });

    const openThread = screen.getByTestId('comment-thread-c_open');
    expect(within(openThread).getByTestId('comment-answer-c_open').textContent).toContain('Added guard');
    await act(async () => { fireEvent.click(within(openThread).getByRole('button', { name: 'Resolve' })); });
    expect(onUpdateComment).toHaveBeenCalledWith('c_open', { state: 'Resolved' });

    fireEvent.click(within(openThread).getByRole('button', { name: 'Delete' }));
    expect(onDeleteComment).not.toHaveBeenCalled();
    expect(openThread.textContent).toContain('Delete this comment?');
    fireEvent.click(within(openThread).getByRole('button', { name: 'Cancel' }));
    expect(openThread.textContent).not.toContain('Delete this comment?');
    expect(onDeleteComment).not.toHaveBeenCalled();

    fireEvent.click(within(openThread).getByRole('button', { name: 'Delete' }));
    await act(async () => { fireEvent.click(within(openThread).getByRole('button', { name: 'Delete' })); });
    expect(onDeleteComment).toHaveBeenCalledWith('c_open');

    const resThread = screen.getByTestId('comment-thread-c_res');
    await act(async () => { fireEvent.click(within(resThread).getByRole('button', { name: 'Reopen' })); });
    expect(onUpdateComment).toHaveBeenCalledWith('c_res', { state: 'Open' });

    const movedBox = screen.getByTestId('line-changed-comments-a.txt');
    expect(movedBox.textContent).toContain('on a line that changed');
    expect(within(movedBox).getByTestId('comment-quote-c_moved').textContent).toBe('old a\nold b');

    const classes = Array.from(container.querySelectorAll('[class]')).flatMap((el) => (el.getAttribute('class') ?? '').split(/\s+/));
    expect(classes.filter((c) => FORBIDDEN.test(c))).toEqual([]);
  });

  it('shows off-hunk anchored comments, unmatched-path comments with their path, and collapsed file comment counts', () => {
    const comments: ReviewComment[] = [
      makeComment({ id: 'c_off_hunk', path: 'a.txt', start_line: 10, end_line: 11, line_text: 'line 10\nline 11', state: 'Open', anchor_status: 'Anchored', body: 'Outside hunk' }),
      makeComment({ id: 'c_missing_file', path: 'gone/old.ts', start_line: 4, end_line: 4, line_text: 'const x = 1;', state: 'Open', anchor_status: 'Anchored', body: 'File not in diff' }),
      makeComment({ id: 'c_collapsed_1', path: 'b.txt', start_line: 30, end_line: 30, state: 'Open', body: 'One' }),
      makeComment({ id: 'c_collapsed_2', path: 'b.txt', start_line: 31, end_line: 31, state: 'Draft', body: 'Two' }),
    ];
    mount([file('a.txt'), file('b.txt', { viewed: true })], { comments });
    FakeObserver.last?.show();

    const offHunkBox = screen.getByTestId('line-changed-comments-a.txt');
    expect(screen.getAllByTestId('comment-thread-c_off_hunk')).toHaveLength(1);
    expect(offHunkBox.textContent).toContain('Lines 10–11');
    expect(within(offHunkBox).getByTestId('comment-quote-c_off_hunk').textContent).toBe('line 10\nline 11');

    const unmatchedBox = screen.getByTestId('unmatched-file-comments');
    expect(screen.getAllByTestId('comment-thread-c_missing_file')).toHaveLength(1);
    const pathBdi = unmatchedBox.querySelector('bdi');
    expect(pathBdi?.textContent).toBe('gone/old.ts');
    expect(pathBdi?.parentElement?.className).toContain('font-mono');
    expect(within(unmatchedBox).getByTestId('comment-quote-c_missing_file').textContent).toBe('const x = 1;');

    const collapsedCount = screen.getByTestId('collapsed-comment-count-b.txt');
    expect(collapsedCount.textContent).toBe('2 comments');
    expect(collapsedCount.className).toContain('tabular-nums');
    expect(collapsedCount.className).toContain('text-muted-foreground');
  });

  it('clamps shift-click and gutter-drag across two hunks to consecutive on-screen lines and quotes every line', async () => {
    const firstHunk = hunk(10, [ctx(10), { kind: 'added', text: 'added 11', new_line: 11 }, ctx(12)]);
    const secondHunk = hunk(30, [ctx(30), { kind: 'added', text: 'added 31', new_line: 31 }, ctx(32)]);
    const onCreateComment = vi.fn(() => Promise.resolve());
    const { container } = mount([file('a.txt', { hunks: [firstHunk, secondHunk] })], { onCreateComment });
    FakeObserver.last?.show();

    const submitNote = async (note: string): Promise<void> => {
      const textarea = within(screen.getByTestId('inline-comment-composer')).getByRole('textbox');
      fireEvent.change(textarea, { target: { value: note } });
      await act(async () => { fireEvent.keyDown(textarea, { key: 'Enter', metaKey: true }); });
    };

    // Downward shift-click across hunk boundary stops at line 12.
    fireEvent.click(gutterEl(container, 'a.txt', 11));
    fireEvent.click(gutterEl(container, 'a.txt', 31), { shiftKey: true });
    expect(screen.getByTestId('inline-comment-composer').textContent).toContain('Lines 11–12');
    await submitNote('down shift');
    expect(onCreateComment).toHaveBeenLastCalledWith({
      commit_sha: 'b', path: 'a.txt', side: 'New', start_line: 11, end_line: 12, line_text: 'added 11\nline 12', body: 'down shift',
    });

    // Upward shift-click across hunk boundary stops at line 30.
    fireEvent.click(gutterEl(container, 'a.txt', 31));
    fireEvent.click(gutterEl(container, 'a.txt', 11), { shiftKey: true });
    expect(screen.getByTestId('inline-comment-composer').textContent).toContain('Lines 30–31');
    await submitNote('up shift');
    expect(onCreateComment).toHaveBeenLastCalledWith({
      commit_sha: 'b', path: 'a.txt', side: 'New', start_line: 30, end_line: 31, line_text: 'line 30\nadded 31', body: 'up shift',
    });

    // Downward gutter drag across hunk boundary stops at line 12.
    fireEvent.mouseDown(gutterEl(container, 'a.txt', 10), { button: 0 });
    fireEvent.mouseEnter(lineEl(container, 'a.txt', 32));
    fireEvent.mouseUp(window);
    expect(screen.getByTestId('inline-comment-composer').textContent).toContain('Lines 10–12');
    await submitNote('down drag');
    expect(onCreateComment).toHaveBeenLastCalledWith({
      commit_sha: 'b', path: 'a.txt', side: 'New', start_line: 10, end_line: 12, line_text: 'line 10\nadded 11\nline 12', body: 'down drag',
    });

    // Upward gutter drag across hunk boundary stops at line 30.
    fireEvent.mouseDown(gutterEl(container, 'a.txt', 32), { button: 0 });
    fireEvent.mouseEnter(lineEl(container, 'a.txt', 10));
    fireEvent.mouseUp(window);
    expect(screen.getByTestId('inline-comment-composer').textContent).toContain('Lines 30–32');
    await submitNote('up drag');
    expect(onCreateComment).toHaveBeenLastCalledWith({
      commit_sha: 'b', path: 'a.txt', side: 'New', start_line: 30, end_line: 32, line_text: 'line 30\nadded 31\nline 32', body: 'up drag',
    });
  });

  it('enforces the 4,000-character composer limit, shows tabular count from 3,600, and displays 422/409 daemon refusals', async () => {
    const onCreateComment = vi.fn()
      .mockRejectedValueOnce(Object.assign(new Error('Comment body must be 4,000 characters or fewer.'), { status: 422, detail: 'Comment body must be 4,000 characters or fewer.' }))
      .mockRejectedValueOnce(new Error(JSON.stringify({ detail: 'The session has ended.' })));
    const { container } = mount([file('a.txt')], { onCreateComment });
    FakeObserver.last?.show();

    fireEvent.click(gutterEl(container, 'a.txt', 31));
    const box = screen.getByTestId('inline-comment-composer');
    const textarea = within(box).getByRole('textbox');
    const submitBtn = within(box).getByRole<HTMLButtonElement>('button', { name: 'Comment' });

    fireEvent.change(textarea, { target: { value: 'a'.repeat(3_599) } });
    expect(within(box).queryByTestId('inline-comment-char-count')).toBeNull();
    expect(submitBtn.disabled).toBe(false);

    fireEvent.change(textarea, { target: { value: 'a'.repeat(3_600) } });
    const countEl = within(box).getByTestId('inline-comment-char-count');
    expect(countEl.textContent).toBe('3,600 / 4,000');
    expect(countEl.className).toContain('tabular-nums');
    expect(submitBtn.disabled).toBe(false);

    fireEvent.change(textarea, { target: { value: 'a'.repeat(4_001) } });
    expect(within(box).getByTestId('inline-comment-char-count').textContent).toBe('4,001 / 4,000');
    expect(submitBtn.disabled).toBe(true);
    await act(async () => { fireEvent.keyDown(textarea, { key: 'Enter', metaKey: true }); });
    expect(onCreateComment).not.toHaveBeenCalled();

    fireEvent.change(textarea, { target: { value: 'a'.repeat(4_000) } });
    expect(submitBtn.disabled).toBe(false);
    await act(async () => { fireEvent.click(submitBtn); });
    expect(onCreateComment).toHaveBeenCalledTimes(1);
    expect(within(box).getByRole('alert').textContent).toBe('Comment body must be 4,000 characters or fewer.');

    await act(async () => { fireEvent.click(submitBtn); });
    expect(onCreateComment).toHaveBeenCalledTimes(2);
    expect(within(box).getByRole('alert').textContent).toBe('The session has ended.');

    const classes = Array.from(box.querySelectorAll('[class]')).flatMap((el) => (el.getAttribute('class') ?? '').split(/\s+/));
    expect(classes.filter((c) => FORBIDDEN.test(c))).toEqual([]);
  });
});
