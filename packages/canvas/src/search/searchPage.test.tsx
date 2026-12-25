import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { DEFAULT_CORE_INSTRUCTION } from '@prometheon/contracts';
import type { Project, SearchHit, SearchQuery, SearchResponse } from '@prometheon/contracts';
import { makeSession } from '@prometheon/domain/testing';
import { VirtualList, groupByMonth } from '@prometheon/ui';
import { HomeOverviewPage } from '../home/HomeOverviewPage';
import { SearchPage } from './SearchPage';

afterEach(() => { cleanup(); });

const hit = (n: number): SearchHit => ({
  kind: 'card', title: `Card ${String(n)}`, snippet: 'fix the login form', matches: [{ start: 8, end: 13 }],
  location_label: 'Shop › Checkout › C-1', target: { session_id: 'ses_1', card_id: `crd_${String(n)}` }, updated_at_utc_ms: Date.now(),
});
const reply = (hits: SearchHit[], next: string | null, stale: boolean): SearchResponse => ({
  hits, next_cursor: next, index: { stale, behind_count: stale ? 3 : 0, rebuilding: false, last_rebuilt_utc_ms: 1 },
});
const projects: Project[] = [{
  id: 'prj_shop', name: 'Shop', description: '', root_path: '/w/shop', asset_output_subdir: 'outputs', linked_folders: [],
  core_instruction: DEFAULT_CORE_INSTRUCTION, created_at_utc_ms: 1, updated_at_utc_ms: 1,
}];

function setup(stale: boolean) {
  const asked: SearchQuery[] = [];
  let fresh = !stale;
  const client = {
    search: vi.fn((q: SearchQuery) => {
      asked.push(q);
      const page = q.cursor === undefined ? [hit(0), hit(1)] : [hit(2)];
      return Promise.resolve(reply(page, q.cursor === undefined ? '2' : null, !fresh));
    }),
    rebuild: vi.fn(() => { fresh = true; return Promise.resolve(reply([], null, false).index); }),
  };
  const onOpenHit = vi.fn();
  render(<SearchPage client={client} projects={projects} onOpenHit={onOpenHit} />);
  fireEvent.change(screen.getByTestId('search-page-input'), { target: { value: 'login' } });
  return { asked, client, onOpenHit };
}

describe('Search page and VirtualList (SEARCH-05)', () => {
  it('sends each filter, and a hit shows its marked words and opens where it is', async () => {
    const { asked, onOpenHit } = setup(false);
    await screen.findByTestId('search-hit-0');
    fireEvent.change(screen.getByTestId('search-filter-project'), { target: { value: 'prj_shop' } });
    fireEvent.change(screen.getByTestId('search-filter-kind'), { target: { value: 'card' } });
    fireEvent.change(screen.getByTestId('search-filter-range'), { target: { value: 'week' } });
    await waitFor(() => { expect(asked.at(-1)?.from_utc_ms).toBeDefined(); });
    const last = asked.at(-1);
    expect(last).toMatchObject({ q: 'login', project_id: 'prj_shop', kind: 'card' });
    expect(Date.now() - (last?.from_utc_ms ?? 0)).toBeGreaterThanOrEqual(7 * 86_400_000);
    const row = await screen.findByTestId('search-hit-1');
    expect(within(row).getByText('login').tagName).toBe('MARK');
    expect(row.textContent).toContain('Shop › Checkout › C-1');
    fireEvent.click(row);
    expect(onOpenHit).toHaveBeenCalledWith(expect.objectContaining({ title: 'Card 1' }));
    // The next 50 come after the first, under the same filters.
    fireEvent.click(screen.getByTestId('search-results-load-more'));
    await screen.findByTestId('search-hit-2');
    expect(asked.at(-1)).toMatchObject({ cursor: '2', kind: 'card' });
  });

  it('says when the index is behind, and Rebuild index rebuilds and searches again', async () => {
    const { client } = setup(true);
    const banner = await screen.findByTestId('search-stale-banner');
    expect(banner.textContent).toContain('behind by 3 changes');
    fireEvent.click(screen.getByTestId('search-rebuild'));
    await waitFor(() => { expect(screen.queryByTestId('search-stale-banner')).toBeNull(); });
    expect(client.rebuild).toHaveBeenCalledTimes(1);
    expect(client.search.mock.calls.length).toBeGreaterThanOrEqual(2);
  });

  it('mounts only the visible rows of 5,000, with month dividers, quickly', () => {
    const times = Array.from({ length: 5000 }, (_, i) => Date.UTC(2026, 11, 31) - i * 3_600_000);
    const months = groupByMonth(times);
    expect(months.slice(0, 2).map((m) => [m.month, m.first_index])).toEqual([['2026-12', 0], ['2026-11', 721]]);
    expect(months.reduce((n, m) => n + m.count, 0)).toBe(5000);
    const started = performance.now();
    render(
      <VirtualList items={times} months={months} rowHeight={40} ariaLabel="Rows" testId="rows"
        rowKey={(t): string => String(t)} renderRow={(t, i): string => `row ${String(i)} ${String(t)}`} />,
    );
    expect(performance.now() - started).toBeLessThan(500);
    const list = screen.getByRole('list', { name: 'Rows' });
    const rendered = within(list).getAllByRole('listitem');
    expect(rendered.length).toBeLessThan(40);
    expect(list.textContent).toContain('December 2026');
    fireEvent.scroll(list, { target: { scrollTop: 4000 * 40 } });
    expect(list.textContent).toContain('row 3998');
    expect(list.textContent).not.toContain('row 0 ');
  });

  it('lists every session on Home under its month, 50 at a time', () => {
    const sessions = Array.from({ length: 120 }, (_, i) => makeSession({
      id: `ses_${String(i)}`, title: `Session ${String(i)}`, updated_at_utc_ms: Date.UTC(2026, 11, 20) - i * 86_400_000,
    }));
    const onOpenSession = vi.fn();
    render(<HomeOverviewPage sessions={sessions} agents={[]} projects={[]} onOpenSession={onOpenSession} onOpenProject={vi.fn()}
      onCreateProject={vi.fn().mockResolvedValue(null)} onDeleteProject={vi.fn().mockResolvedValue(true)} />);
    fireEvent.click(screen.getByTestId('home-history-show'));
    const list = screen.getByRole('list', { name: 'All sessions' });
    expect(list.getAttribute('aria-rowcount')).toBe('50');
    expect(list.textContent).toContain('December 2026');
    fireEvent.click(screen.getByTestId('home-history-row-ses_0'));
    expect(onOpenSession).toHaveBeenCalledWith('ses_0');
    fireEvent.click(screen.getByTestId('home-history-load-more'));
    expect(screen.getByRole('list', { name: 'All sessions' }).getAttribute('aria-rowcount')).toBe('100');
  });
});
