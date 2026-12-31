import { useState } from 'react';
import type { ReactElement } from 'react';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { SearchHit, SearchResponse, SessionViewId, SettingsSectionPlugin } from '@prometheon/contracts';
import { parseSearchResponse, searchQueryString } from '@prometheon/domain';
import type { AttentionRow } from '@prometheon/domain';
import { GlobalCommandPalette } from './GlobalCommandPalette';
import type { PaletteEntry } from './GlobalCommandPalette';
import { KeyboardShortcutsModal, useAppShortcuts } from './KeyboardShortcutsModal';
import type { SessionViewCommand, ThisSessionCommands } from './sessionCommands';

afterEach(() => { cleanup(); vi.useRealTimers(); });

const cardHit: SearchHit = {
  kind: 'card', title: 'Luhn check', snippet: 'Validate the luhn digit', matches: [{ start: 13, end: 17 }],
  location_label: 'Shop › Checkout › C-1', target: { project_id: 'prj_1', session_id: 'ses_1', card_id: 'crd_1' }, updated_at_utc_ms: 1,
};
const answer = (hits: SearchHit[], stale = false): SearchResponse => ({
  hits, next_cursor: null, index: { stale, behind_count: stale ? 2 : 0, rebuilding: false, last_rebuilt_utc_ms: 1 },
});
const waiting: AttentionRow = {
  id: 'att_1', kind: 'HumanReviewGate', session_id: 'ses_1', session_title: 'Checkout', project_name: 'Shop',
  turn_id: 'trn_1', sentence: 'Turn “Review” waits for you', action_label: 'Review', waiting_since_utc_ms: 1,
};
const appearance: SettingsSectionPlugin = {
  id: 'appearance', label: 'Appearance', order: 1,
  loadComponent: () => Promise.resolve({ default: (): ReactElement => <div /> }),
  searchEntries: () => [{ id: 'theme', label: 'Theme', keywords: ['dark', 'light'] }],
};
const view = (viewId: SessionViewId, label: string, current = false): SessionViewCommand => ({ id: `session-view-${viewId}`, viewId, label, keywords: [label, viewId], current });
/** A session on Summary, with a Board. */
const sessionOnSummary = (opened: string[]): ThisSessionCommands => ({
  views: [view('summary', 'Summary', true), view('turn', 'Turn'), view('board', 'Board')],
  onOpenView: (viewId): void => { opened.push(viewId); },
});

function Harness(props: { readonly search?: (q: string) => Promise<SearchResponse>; readonly calls: string[]; readonly entries?: readonly PaletteEntry[]; readonly thisSession?: ThisSessionCommands }): ReactElement {
  const [open, setOpen] = useState(false);
  const [keys, setKeys] = useState(false);
  useAppShortcuts({ onPalette: () => { setOpen((was) => !was); }, onShortcuts: () => { setKeys(true); }, onSidebar: () => undefined, onGo: () => undefined });
  const log = (what: string) => (): void => { props.calls.push(what); };
  return (
    <>
      <input aria-label="Notes" />
      <GlobalCommandPalette
        open={open} onOpenChange={setOpen} search={props.search} settingsSections={[appearance]} needsYou={[waiting]}
        onGoTo={(page): void => { props.calls.push(`page:${page}`); }} onStartSession={log('new-session')}
        onOpenSettings={(id): void => { props.calls.push(`settings:${id}`); }}
        onOpenNeedsYou={(item): void => { props.calls.push(`needs:${item.id}`); }}
        onOpenHit={(hit): void => { props.calls.push(`hit:${hit.kind}:${hit.target.card_id ?? ''}`); }}
        entries={props.entries}
        thisSession={props.thisSession}
      />
      <KeyboardShortcutsModal open={keys} onOpenChange={setKeys} />
    </>
  );
}

describe('global search palette (SEARCH-04)', () => {
  it('opens on Cmd-K and Ctrl-K from anywhere, and each row does what its screen control does', () => {
    const calls: string[] = [];
    render(<Harness calls={calls} />);
    fireEvent.keyDown(window, { key: 'k', metaKey: true });
    expect(screen.getByTestId('global-command-palette')).toBeTruthy();
    // What waits is listed before any word is typed.
    fireEvent.click(screen.getByTestId('palette-needs-you-att_1'));
    expect(calls).toEqual(['needs:att_1']);
    expect(screen.queryByTestId('global-command-palette')).toBeNull();

    // Ctrl-K opens it even while a text field has focus.
    screen.getByLabelText('Notes').focus();
    fireEvent.keyDown(screen.getByLabelText('Notes'), { key: 'K', ctrlKey: true });
    fireEvent.click(screen.getByTestId('palette-page-flows'));
    fireEvent.keyDown(window, { key: 'k', metaKey: true });
    fireEvent.click(screen.getByTestId('palette-new-session'));
    expect(calls).toEqual(['needs:att_1', 'page:flows', 'new-session']);
  });

  it('asks the daemon once typing rests, groups hits by kind with their marks, and finds settings', async () => {
    vi.useFakeTimers();
    const calls: string[] = [];
    const search = vi.fn((q: string) => Promise.resolve(answer(q === 'luhn' ? [cardHit] : [], true)));
    render(<Harness calls={calls} search={search} />);
    fireEvent.keyDown(window, { key: 'k', metaKey: true });
    const input = screen.getByTestId('global-command-input');
    fireEvent.change(input, { target: { value: 'l' } });
    fireEvent.change(input, { target: { value: 'lu' } });
    fireEvent.change(input, { target: { value: 'luhn' } });
    await act(async () => { await vi.advanceTimersByTimeAsync(200); });
    expect(search.mock.calls.map(([q]) => q)).toEqual(['luhn']);
    vi.useRealTimers();
    const hit = await screen.findByTestId('palette-hit-card-0');
    expect(hit.textContent).toContain('Shop › Checkout › C-1');
    expect(hit.querySelector('mark')?.textContent).toBe('luhn');
    expect(screen.getByText('Cards')).toBeTruthy();
    expect(screen.getByTestId('palette-index-stale')).toBeTruthy();
    // A page that does not match the words is hidden.
    expect(screen.queryByTestId('palette-page-flows')).toBeNull();
    fireEvent.click(hit);
    expect(calls).toEqual(['hit:card:crd_1']);

    fireEvent.keyDown(window, { key: 'k', metaKey: true });
    fireEvent.change(screen.getByTestId('global-command-input'), { target: { value: 'dark' } });
    fireEvent.click(await screen.findByTestId('palette-setting-appearance-theme'));
    expect(calls).toEqual(['hit:card:crd_1', 'settings:appearance']);
  });

  it('reaches templates, harness screens, the glossary and the theme toggle (HOME-03)', () => {
    const calls: string[] = [];
    const entries: PaletteEntry[] = [
      { id: 'template-tpl_fix', group: 'Templates', label: 'Small fix', keywords: ['Small fix', 'template'], hint: 'Use template', onSelect: (): void => { calls.push('template'); } },
      { id: 'harness-codex', group: 'Harness screens', label: 'Codex', keywords: ['Codex', 'codex', 'harness'], onSelect: (): void => { calls.push('harness'); } },
    ];
    render(<Harness calls={calls} entries={entries} />);
    fireEvent.keyDown(window, { key: 'k', metaKey: true });
    // Nothing of these is listed before a word is typed; the theme toggle always is.
    expect(screen.queryByTestId('palette-entry-template-tpl_fix')).toBeNull();
    const before = document.documentElement.classList.contains('dark');
    fireEvent.click(screen.getByTestId('palette-toggle-theme'));
    expect(document.documentElement.classList.contains('dark')).toBe(!before);
    for (const [word, row] of [['small', 'palette-entry-template-tpl_fix'], ['codex', 'palette-entry-harness-codex'], ['gloss', 'palette-page-glossary']] as const) {
      fireEvent.keyDown(window, { key: 'k', metaKey: true });
      fireEvent.change(screen.getByTestId('global-command-input'), { target: { value: word } });
      fireEvent.click(screen.getByTestId(row));
    }
    expect(calls).toEqual(['template', 'harness', 'page:glossary']);
  });

  it('lists the open session views first, marks the one shown, filters them and runs the first row on Enter (R17)', () => {
    const opened: string[] = [];
    const { unmount } = render(<Harness calls={[]} />);
    fireEvent.keyDown(window, { key: 'k', metaKey: true });
    expect(screen.queryByText('This session')).toBeNull();
    unmount();

    render(<Harness calls={[]} thisSession={sessionOnSummary(opened)} />);
    fireEvent.keyDown(window, { key: 'k', metaKey: true });
    const first = screen.getByTestId('global-command-palette').querySelector('[role="group"]');
    expect(first?.firstElementChild?.textContent).toBe('This session');
    expect([...(first?.querySelectorAll('[role="option"]') ?? [])].map((row) => row.getAttribute('data-testid')))
      .toEqual(['palette-session-view-summary', 'palette-session-view-turn', 'palette-session-view-board']);
    // The view on screen is marked and goes nowhere; another view is shown and the palette closes.
    expect(screen.getByTestId('palette-session-view-summary').textContent).toContain('Shown now');
    fireEvent.click(screen.getByTestId('palette-session-view-summary'));
    expect(opened).toEqual([]);
    expect(screen.queryByTestId('global-command-palette')).toBeNull();
    fireEvent.keyDown(window, { key: 'k', metaKey: true });
    fireEvent.click(screen.getByTestId('palette-session-view-turn'));
    expect(opened).toEqual(['turn']);
    expect(screen.queryByTestId('global-command-palette')).toBeNull();

    // Typing filters the group like any other; Enter runs the first row listed.
    fireEvent.keyDown(window, { key: 'k', metaKey: true });
    const input = screen.getByTestId('global-command-input');
    fireEvent.change(input, { target: { value: 'boa' } });
    expect(screen.queryByTestId('palette-session-view-turn')).toBeNull();
    // A group with no matching row is not listed at all; the empty line shows only when nothing is.
    expect(screen.queryByText('Needs you')).toBeNull();
    expect(screen.queryByText('Nothing found yet.')).toBeNull();
    fireEvent.change(input, { target: { value: 'zqx' } });
    expect(screen.queryByText('This session')).toBeNull();
    expect(screen.queryByText('Go to')).toBeNull();
    expect(screen.getByText('Nothing found yet.')).toBeTruthy();
    fireEvent.change(input, { target: { value: 'boa' } });
    fireEvent.keyDown(input, { key: 'Enter' });
    expect(opened).toEqual(['turn', 'board']);
    expect(screen.queryByTestId('global-command-palette')).toBeNull();
  });

  it('opens the shortcuts on ? only while no text field is focused', async () => {
    render(<Harness calls={[]} />);
    const notes = screen.getByLabelText('Notes');
    notes.focus();
    fireEvent.keyDown(notes, { key: '?' });
    expect(screen.queryByTestId('keyboard-shortcuts-modal')).toBeNull();
    notes.blur();
    fireEvent.keyDown(window, { key: '?' });
    const modal = await screen.findByTestId('keyboard-shortcuts-modal');
    for (const heading of ['Everywhere', 'Go to', 'In a session', 'On a flow canvas']) {
      expect(modal.textContent).toContain(heading);
    }
    expect(modal.textContent).toContain('Add a node');
    await waitFor(() => { expect(modal.textContent).toContain('Search and jump to anything'); });
  });

  it('reads a search answer, dropping a kind this build does not know, and sends only the set fields', () => {
    const raw = { hits: [cardHit, { ...cardHit, kind: 'future_kind' }], next_cursor: '50', index: answer([]).index };
    const parsed = parseSearchResponse(JSON.parse(JSON.stringify(raw)));
    expect(parsed.hits.map((h) => h.kind)).toEqual(['card']);
    expect(parsed.next_cursor).toBe('50');
    expect(searchQueryString({ q: 'a b', kind: 'card', project_id: null })).toBe('q=a+b&kind=card');
  });
});
