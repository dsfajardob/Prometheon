import { act, renderHook } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import type { FlowGraph, SessionViewContext } from '@prometheon/contracts';
import { useNavigationStore, useSessionStore } from '@prometheon/domain';
import { makeCard, makeSession } from '@prometheon/domain/testing';
import { translate } from '@prometheon/ui';
import { STARTER_SESSION_VIEW_PLUGINS } from '../session/sessionViews';
import { createShellPluginRegistry } from '../shellRegistry';
import { openSessionView, sessionViewCommands, useThisSessionCommands } from './sessionCommands';

const t = (key: Parameters<typeof translate>[1]): string => translate('en', key);
const views = createShellPluginRegistry().listSessionViews();
const context = (overrides: Parameters<typeof makeSession>[0] = {}): SessionViewContext => ({ session: makeSession(overrides), agents: [], flows: [] });
const merge = (templates: readonly FlowGraph[], created: readonly FlowGraph[], active: FlowGraph): readonly FlowGraph[] => [...templates, ...created, active];

afterEach(() => {
  useNavigationStore.setState({ activePage: 'home', activeSessionId: null, activeSessionTab: 'summary' });
  useSessionStore.setState({ sessions: [], cardDiff: null });
});

describe('the palette lists the open session views as its tab bar does (R17 reduced)', () => {
  it('lists the views that apply, in the tab bar order, with the one on screen marked', () => {
    const noBoard = sessionViewCommands(views, context(), 'turn', t);
    expect(noBoard.map((row) => row.viewId)).toEqual(['summary', 'turn', 'plan', 'graph', 'usage', 'assets', 'timeline', 'replay']);
    expect(noBoard.filter((row) => row.current).map((row) => row.viewId)).toEqual(['turn']);
    expect(noBoard[0]).toMatchObject({ id: 'session-view-summary', label: 'Summary', keywords: ['Summary', 'summary'] });

    // Cards make the Board apply; it takes its tab's place, between Turn and Plan.
    const withBoard = sessionViewCommands(views, context({ cards: [makeCard()] }), 'board', t);
    expect(withBoard.map((row) => row.viewId).slice(0, 4)).toEqual(['summary', 'turn', 'board', 'plan']);
    expect(withBoard.find((row) => row.current)?.viewId).toBe('board');
  });

  it('marks the first view when the active tab does not apply, as the workspace shows it', () => {
    const rows = sessionViewCommands(views, context(), 'board', t);
    expect(rows.find((row) => row.current)?.viewId).toBe('summary');
    expect(rows.some((row) => row.viewId === 'board')).toBe(false);
  });

  it('keeps a plugin view its own label and never offers a state change', () => {
    const custom = STARTER_SESSION_VIEW_PLUGINS.map((view) => (view.id === 'usage' ? { ...view, label: 'Spend' } : view));
    const rows = sessionViewCommands(custom, context({ cards: [makeCard()] }), 'summary', t);
    expect(rows.find((row) => row.viewId === 'usage')?.label).toBe('Spend');
    for (const row of rows) {
      expect(row.id).toMatch(/^session-view-(summary|turn|board|plan|graph|usage|assets|timeline|replay)$/);
      expect(row.id).not.toMatch(/pause|resume|deliver|archive|answer/);
    }
  });

  it('shows a view as its tab does: the expanded card diff closes and the tab changes', () => {
    useSessionStore.setState({ cardDiff: { sessionId: 'ses_fixture_1', cardId: 'crd_1', expanded: true } });
    openSessionView('board');
    expect(useNavigationStore.getState().activeSessionTab).toBe('board');
    expect(useSessionStore.getState().cardDiff).toBeNull();
  });

  it('reads nothing while the palette is closed or no session is on screen', () => {
    const session = makeSession({ id: 'ses_open' });
    useSessionStore.setState({ sessions: [session] });
    useNavigationStore.setState({ activePage: 'home', activeSessionId: 'ses_open', activeSessionTab: 'plan' });
    const registry = createShellPluginRegistry();
    const { result, rerender } = renderHook((props: { readonly open: boolean }) => useThisSessionCommands({
      open: props.open, registry, flowTemplates: [], createdFlows: [], mergeFlows: merge,
    }), { initialProps: { open: false } });
    expect(result.current).toBeUndefined();

    rerender({ open: true });
    expect(result.current?.views.find((row) => row.current)?.viewId).toBe('plan');
    act(() => { result.current?.onOpenView('graph'); });
    expect(result.current?.views.find((row) => row.current)?.viewId).toBe('graph');

    // Another page is on screen: the session stays remembered but its views are not listed.
    act(() => { useNavigationStore.setState({ activePage: 'flows' }); });
    expect(result.current).toBeUndefined();
  });
});
