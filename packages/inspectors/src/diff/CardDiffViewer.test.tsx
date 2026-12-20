import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, onTestFinished, vi } from 'vitest';
import type { CardDiffFile, CardDiffResponse, DiffHunk, DiffLinesResponse, SpecDiffLine } from '@prometheon/contracts';
import { CardDiffViewer } from './CardDiffViewer';
import type { CardDiffViewerProps } from './CardDiffViewer';

/** Stands in for IntersectionObserver: nothing is near the viewport until a test says so. */
class FakeObserver {
  static last: FakeObserver | null = null;
  readonly targets = new Set<Element>();
  constructor(private readonly callback: (entries: { target: Element; isIntersecting: boolean }[]) => void) { FakeObserver.last = this; }
  observe(el: Element): void { this.targets.add(el); }
  unobserve(el: Element): void { this.targets.delete(el); }
  disconnect(): void { this.targets.clear(); }
  show(count = Number.MAX_SAFE_INTEGER): void {
    const entries = [...this.targets].slice(0, count).map((target) => ({ target, isIntersecting: true }));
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
});
