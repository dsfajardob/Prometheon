import { useState } from 'react';
import type { ReactElement } from 'react';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import type { AttentionRow } from '@prometheon/domain';
import { useAttentionStore, useNavigationStore, useSessionStore } from '@prometheon/domain';
import { makeSession } from '@prometheon/domain/testing';
import { LiveAnnouncer } from '@prometheon/ui';
import { KeyboardShortcutsModal } from './KeyboardShortcutsModal';
import { openNextNeedsYou, useAppShortcuts } from './appShortcuts';

function Shell(props: { readonly gone: string[] }): ReactElement {
  const [open, setOpen] = useState(false);
  useAppShortcuts({
    onPalette: () => undefined,
    onShortcuts: () => { setOpen(true); },
    onSidebar: () => undefined,
    onGo: (page) => { props.gone.push(page); },
    onNextNeedsYou: openNextNeedsYou,
  });
  return <><LiveAnnouncer /><KeyboardShortcutsModal open={open} onOpenChange={setOpen} /></>;
}

const row = (id: string, since: number, extra: Partial<AttentionRow> = {}): AttentionRow => ({
  id, kind: 'AgentQuestion', session_id: `ses_${id}`, session_title: id, project_name: 'P',
  sentence: 'A question waits', action_label: 'Answer', waiting_since_utc_ms: since, ...extra,
});
const chord = (second: string): void => {
  fireEvent.keyDown(window, { key: 'g' });
  fireEvent.keyDown(window, { key: second });
};
const place = (): readonly [string | null, string, string | null] => {
  const nav = useNavigationStore.getState();
  return [nav.activeSessionId, nav.activeSessionTab, nav.activeTurnId];
};

beforeEach(() => {
  window.localStorage.clear();
  window.history.replaceState(null, '', '/');
  useNavigationStore.getState().resetNavigation();
  useSessionStore.setState({ sessions: ['a', 'b', 'c'].map((id) => makeSession({ id: `ses_${id}` })) });
});
afterEach(() => {
  cleanup();
  useAttentionStore.setState({ items: [] });
});

describe('the shell chords (R8, 1440x900)', () => {
  it('g n says so and stays when nothing waits; then opens the oldest item at its place, and goes round', () => {
    render(<Shell gone={[]} />);
    useNavigationStore.getState().setActivePage('dashboard');
    act(() => { chord('n'); });
    expect(useNavigationStore.getState().activePage).toBe('dashboard');
    expect(screen.getByTestId('live-announcer').textContent).toContain('Nothing is waiting on you.');

    useAttentionStore.setState({
      items: [row('c', 30), row('a', 10, { turn_id: 'trn_a2' }), row('quota', 1, { session_id: '' }), row('b', 20, { kind: 'BlockedCard', card_code: 'K-4' })],
    });
    act(() => { chord('n'); });
    expect([useNavigationStore.getState().activePage, ...place()]).toEqual(['home', 'ses_a', 'turn', 'trn_a2']);
    act(() => { chord('n'); });
    expect(place().slice(0, 2)).toEqual(['ses_b', 'board']);
    act(() => { chord('n'); });
    expect(place().slice(0, 2)).toEqual(['ses_c', 'summary']);
    act(() => { chord('n'); });
    expect(place()[0]).toBe('ses_a');
  });

  it('g n does nothing while a leave guard keeps the page', () => {
    render(<Shell gone={[]} />);
    useNavigationStore.getState().setActivePage('settings');
    useNavigationStore.getState().setBeforeLeaveGuard(() => false);
    useAttentionStore.setState({ items: [row('a', 10, { turn_id: 'trn_a2' })] });
    act(() => { chord('n'); });
    expect([useNavigationStore.getState().activePage, ...place()]).toEqual(['settings', null, 'summary', null]);
  });

  it('g d, g s and g b go to their pages, and the list shows the four chords', () => {
    const gone: string[] = [];
    render(<Shell gone={gone} />);
    for (const key of ['d', 's', 'b']) chord(key);
    expect(gone).toEqual(['dashboard', 'search', 'builder']);
    act(() => { fireEvent.keyDown(window, { key: '?' }); });
    const list = screen.getByTestId('shortcuts-scope-go-to');
    for (const [id, words] of [['go-needs-you', 'The next thing that needs you'], ['go-dashboard', 'Dashboard'], ['go-search', 'Search'], ['go-builder', 'Builder']] as const) {
      const shown = screen.getByTestId(`shortcut-${id}`);
      expect(list.contains(shown)).toBe(true);
      expect(shown.textContent).toContain(words);
    }
  });
});
