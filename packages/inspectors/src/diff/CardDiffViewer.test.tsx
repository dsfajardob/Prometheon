import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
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
const hunk = (newStart: number, lines: SpecDiffLine[]): DiffHunk => ({
  old_start: newStart, old_lines: lines.filter((l) => l.kind !== 'added').length,
  new_start: newStart, new_lines: lines.filter((l) => l.kind !== 'removed').length,
  header: `@@ -${String(newStart)} +${String(newStart)} @@`, lines,
});
const CHANGE = hunk(30, [ctx(30), { kind: 'removed', text: 'old 31', old_line: 31 }, { kind: 'added', text: 'new 31', new_line: 31 }, ctx(32)]);
const file = (path: string, over: Partial<CardDiffFile> = {}): CardDiffFile => ({
  path, status: 'modified', insertions: 1, deletions: 1, is_binary: false, is_image: false,
  is_large_or_generated: false, patch_hash: `hash-${path}`, viewed: false, hunks: [CHANGE], ...over,
});
const diffOf = (files: CardDiffFile[]): CardDiffResponse => ({
  base_sha: 'a', head_sha: 'b', since_last_review: false, from_saved_artifact: false,
  summary: { files: [], insertions: files.length, deletions: files.length }, files,
});

function mount(files: CardDiffFile[], over: Partial<CardDiffViewerProps> = {}): CardDiffViewerProps & { container: HTMLElement } {
  const props: CardDiffViewerProps = {
    diff: diffOf(files), onLoadLines: vi.fn(), onLoadFileDiff: vi.fn(), rawUrl: (path, side) => `/raw/${side}/${path}`,
    onViewedChange: vi.fn(), sinceLastReview: false, onSinceLastReviewChange: vi.fn(), hasEarlierReview: true, ...over,
  };
  const { container } = render(<CardDiffViewer {...props} />);
  return { ...props, container };
}
const rows = (container: HTMLElement): number => container.querySelectorAll('[data-chunk] > :not([data-placeholder])').length;

beforeEach(() => { vi.stubGlobal('IntersectionObserver', FakeObserver); localStorage.clear(); });
afterEach(() => { cleanup(); vi.unstubAllGlobals(); });

describe('CardDiffViewer', () => {
  it('filters the tree, counts viewed files and shows both paths of a rename', () => {
    mount([file('src/a.ts', { viewed: true }), file('src/b.ts'), file('docs/new.md', { status: 'renamed', old_path: 'docs/old.md' })]);
    const tree = screen.getByRole('list', { name: 'Changed files' });
    expect(screen.getByText('1 of 3 viewed')).toBeTruthy();
    expect(screen.getByText('docs/old.md → docs/new.md')).toBeTruthy();
    fireEvent.change(screen.getByRole('searchbox', { name: 'Filter files' }), { target: { value: 'OLD' } });
    expect(within(tree).getAllByRole('button').map((b) => b.title)).toEqual(['docs/new.md']);
  });

  it('draws unified rows with both line numbers and split rows side by side, remembering the choice', () => {
    const { container } = mount([file('a.txt')], { storageKey: 'diff-layout' });
    FakeObserver.last?.show();
    expect(rows(container)).toBe(4);
    fireEvent.click(screen.getByRole('button', { name: 'Split' }));
    FakeObserver.last?.show();
    expect(rows(container)).toBe(3);
    const paired = container.querySelectorAll('.grid-cols-2')[1]?.textContent ?? '';
    expect(paired).toContain('old 31');
    expect(paired).toContain('new 31');
    expect(localStorage.getItem('diff-layout')).toBe('split');
  });

  it('calls back with the patch hash and collapses a viewed file', () => {
    const view = mount([file('a.txt'), file('b.txt', { viewed: true })]);
    fireEvent.click(screen.getByRole('checkbox', { name: 'Viewed a.txt' }));
    expect(view.onViewedChange).toHaveBeenCalledWith('a.txt', 'hash-a.txt', true);
    expect(screen.getByRole('button', { name: 'Expand b.txt' })).toBeTruthy();
    expect(within(screen.getByRole('region', { name: 'b.txt' })).queryByText(/@@/)).toBeNull();
  });

  it('merges more lines above a hunk without repeating a line', async () => {
    const window = (start: number, count: number): DiffLinesResponse => ({
      path: 'a.txt', start_line: start, lines: Array.from({ length: count + 1 }, (_, i) => ctx(start + i)),
    });
    const onLoadLines = vi.fn((_: string, start: number, count: number) => Promise.resolve(window(start, count)));
    const { container } = mount([file('a.txt')], { onLoadLines });
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Show more lines above' })); });
    expect(onLoadLines).toHaveBeenCalledWith('a.txt', 10, 20);
    FakeObserver.last?.show();
    expect(screen.getAllByText('line 30')).toHaveLength(1);
    expect(rows(container)).toBe(24);
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Show more lines above' })); });
    expect(onLoadLines).toHaveBeenLastCalledWith('a.txt', 1, 9);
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
    Element.prototype.scrollIntoView = scroll;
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
