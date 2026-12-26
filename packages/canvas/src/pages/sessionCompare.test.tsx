import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { AssetCatalogRecord, SessionCompareResponse } from '@prometheon/contracts';
import type { AssetCatalogApiClient } from '@prometheon/domain';
import { makeSession } from '@prometheon/domain/testing';
import { SessionComparePage } from './SessionComparePage';

const SESSIONS = [
  makeSession({ id: 'ses_a', title: 'First', flow_id: 'flw_1', created_at_utc_ms: 3 }),
  makeSession({ id: 'ses_b', title: 'Second', flow_id: 'flw_1', created_at_utc_ms: 2 }),
  makeSession({ id: 'ses_c', title: 'Other flow', flow_id: 'flw_2', created_at_utc_ms: 1 }),
  makeSession({ id: 'ses_d', title: 'No flow', flow_id: null }),
];

const side = (id: string, title: string) => ({ session_id: id, title, status: 'Completed' as const, created_at_utc_ms: 0, duration_ms: 90_000, tokens: 1_500, turns: 2, cards_done: 1 });
const turnSide = (id: string, status: 'Done' | 'Failed', verdict: string) => ({ turn_id: id, title: 'QA', status, duration_ms: 4_000, tokens: 200, verdicts: [verdict], outputs: [] });
const ANSWER: SessionCompareResponse = {
  flow_id: 'flw_1',
  left: side('ses_a', 'First'),
  right: { ...side('ses_b', 'Second'), turns: 1 },
  setting_differences: [{ key: 'agent.qa.model', label: 'qa · Model', left: 'sonnet', right: 'haiku' }],
  turns: [
    { key: 'build', round: 1, left: { ...turnSide('t1', 'Done', 'ok'), title: 'Build', verdicts: [] }, right: { ...turnSide('u1', 'Done', 'ok'), title: 'Build', verdicts: [] }, differs: false },
    { key: 'qa', round: 1, left: turnSide('t2', 'Failed', 'fail'), right: turnSide('u2', 'Done', 'pass'), differs: true },
    { key: 'build', round: 2, left: { ...turnSide('t3', 'Done', 'ok'), title: 'Build', verdicts: [] }, differs: true },
  ],
};

const FORBIDDEN_CLASSES = /#[0-9a-f]{3,8}\b|\b(bg|text|border)-(zinc|slate|gray|neutral)-\d|\bbg-(black|white)\b|\bdark:|transition-all/i;

afterEach(cleanup);

describe('SessionComparePage (COMPARE-03, 1440x900)', () => {
  it('lists only flow sessions, keeps other flows out of reach, and shows settings first', async () => {
    const compareSessions = vi.fn(() => Promise.resolve(ANSWER));
    render(<SessionComparePage client={{ compareSessions }} sessions={SESSIONS} />);
    const left = screen.getByTestId('compare-left');
    const leftValues = within(left).getAllByRole('option').map((o) => o.getAttribute('value'));
    expect(leftValues).not.toContain('ses_d');
    fireEvent.change(left, { target: { value: 'ses_a' } });

    const right = screen.getByTestId('compare-right');
    const options = within(right).getAllByRole('option').filter((o) => o.getAttribute('value') !== '');
    expect(options.map((o) => [o.getAttribute('value'), o.hasAttribute('disabled')])).toEqual([['ses_b', false], ['ses_c', true]]);
    fireEvent.change(right, { target: { value: 'ses_b' } });
    await waitFor(() => { expect(compareSessions).toHaveBeenCalledWith('ses_a', 'ses_b'); });

    const settings = await screen.findByTestId('compare-settings');
    const row = within(settings).getByTestId('compare-setting-agent.qa.model');
    expect(within(row).getAllByRole('cell').map((c) => c.textContent)).toEqual(['sonnet', 'haiku']);
    const page = screen.getByTestId('page-compare');
    const order = [...page.querySelectorAll('section')].map((s) => s.getAttribute('data-testid'));
    expect(order).toEqual(['compare-settings', 'compare-turns']);

    expect(screen.getByTestId('compare-turn-1').getAttribute('data-differs')).toBe('true');
    expect(screen.getByTestId('compare-turn-1-left').textContent).toContain('Verdict: fail');
    expect(screen.getByTestId('compare-turn-1-right').textContent).toContain('Verdict: pass');
    expect(screen.getByTestId('compare-turn-2-right').textContent).toBe('Not run');
    expect(screen.getByTestId('compare-totals').textContent).toContain('1 min 30 s · 1.5k tokens');
    const totals = within(screen.getByTestId('compare-totals')).getAllByRole('cell').map((c) => c.textContent);
    expect(totals[0]).toContain('· 2 turns ·');
    expect(totals[1]).toContain('· 1 turn ·');
  });

  it('moves between turn rows with the arrow keys', async () => {
    render(<SessionComparePage client={{ compareSessions: () => Promise.resolve(ANSWER) }} sessions={SESSIONS} />);
    fireEvent.change(screen.getByTestId('compare-left'), { target: { value: 'ses_a' } });
    fireEvent.change(screen.getByTestId('compare-right'), { target: { value: 'ses_b' } });
    const first = await screen.findByTestId('compare-turn-0');
    first.focus();
    fireEvent.keyDown(first, { key: 'ArrowDown' });
    expect(document.activeElement).toBe(screen.getByTestId('compare-turn-1'));
    fireEvent.keyDown(screen.getByTestId('compare-turn-1'), { key: 'ArrowUp' });
    expect(document.activeElement).toBe(first);
  });

  it('compares the assets both sessions kept below the turns when a catalog client is given', async () => {
    const asset = (id: string, sessionId: string, path: string): AssetCatalogRecord => ({
      id, session_id: sessionId, run_id: 'run_1', node_id: 'maker', iteration: 1, relative_path: path,
      file: { hash: `h_${id}`, kind: 'Image', mime: 'image/png', size_bytes: 2_048, filename: path.split('/').pop() ?? id, producer_node: 'maker' },
      made_by: { by: 'not_reported' }, version: 1, collected_at_utc_ms: 1,
    });
    const kept: Readonly<Record<string, readonly AssetCatalogRecord[]>> = {
      ses_a: [asset('asc_l', 'ses_a', 'art/hero.png')],
      ses_b: [asset('asc_r', 'ses_b', 'art/hero.png'), asset('asc_m', 'ses_b', 'art/mark.png')],
    };
    const listSessionAssets = vi.fn<AssetCatalogApiClient['listSessionAssets']>((sid) => Promise.resolve({ assets: [...(kept[sid] ?? [])] }));
    const catalog: AssetCatalogApiClient = {
      listSessionAssets,
      getSessionAsset: () => Promise.reject(new Error('not read here')),
      assetContentUrl: (sid, aid) => `http://daemon/api/sessions/${sid}/assets/${aid}/content`,
    };
    render(<SessionComparePage client={{ compareSessions: () => Promise.resolve(ANSWER) }} sessions={SESSIONS} assetCatalogClient={catalog} blobUrl={(h) => `http://daemon/api/assets/${h}`} />);
    fireEvent.change(screen.getByTestId('compare-left'), { target: { value: 'ses_a' } });
    fireEvent.change(screen.getByTestId('compare-right'), { target: { value: 'ses_b' } });
    const assets = await screen.findByTestId('compare-assets');
    expect([...screen.getByTestId('page-compare').querySelectorAll('section[data-testid^="compare-"]')].map((s) => s.getAttribute('data-testid'))).toEqual(['compare-settings', 'compare-turns', 'compare-assets']);
    expect((await within(assets).findByTestId('asset-comparison-counts')).textContent).toBe('1 in both · 0 only in First · 1 only in Second');
    expect(listSessionAssets.mock.calls.map(([sid, page]) => [sid, page?.tree])).toEqual([['ses_a', true], ['ses_b', true]]);
  });

  it('uses only theme tokens', async () => {
    render(<SessionComparePage client={{ compareSessions: () => Promise.resolve(ANSWER) }} sessions={SESSIONS} />);
    fireEvent.change(screen.getByTestId('compare-left'), { target: { value: 'ses_a' } });
    fireEvent.change(screen.getByTestId('compare-right'), { target: { value: 'ses_b' } });
    await screen.findByTestId('compare-turns');
    expect(screen.getByTestId('page-compare').innerHTML).not.toMatch(FORBIDDEN_CLASSES);
  });
});
