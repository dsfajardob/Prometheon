import type { ReactElement } from 'react';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { GateKind, Session, SessionViewTab, YoloConfig } from '@prometheon/contracts';
import { createSpec003ApiClient, createStarterAgents, useSessionStore } from '@prometheon/domain';
import { makeCard, makeSession } from '@prometheon/domain/testing';
import { SessionWorkspace } from './index';

function Live(props: { readonly fallback: Session; readonly onChangeTab: (tab: SessionViewTab) => void }): ReactElement {
  const session = useSessionStore((s) => s.sessions[0]) ?? props.fallback;
  return <SessionWorkspace session={session} activeTab="summary" agents={createStarterAgents(1)} onChangeTab={props.onChangeTab} onBackToHome={() => {}} />;
}

function renderWorkspace(session: Session, onChangeTab: (tab: SessionViewTab) => void = () => {}): void {
  useSessionStore.getState().setSessions([session]);
  render(<Live fallback={session} onChangeTab={onChangeTab} />);
}

describe('session YOLO controls', () => {
  beforeEach(() => { useSessionStore.getState().reset(); });
  afterEach(() => { cleanup(); vi.unstubAllGlobals(); useSessionStore.getState().reset(); });

  it('patches each of the four switches live through PATCH /api/sessions/{id}/yolo', async () => {
    const session = makeSession({ id: 'ses_yolo', status: 'Running' });
    const bodies: YoloConfig[] = [];
    const fetchMock = vi.fn((url: string, init?: RequestInit): Promise<Response> => {
      expect(url).toBe('http://daemon.test/api/sessions/ses_yolo/yolo');
      expect(init?.method).toBe('PATCH');
      const body: unknown = JSON.parse(typeof init?.body === 'string' ? init.body : '{}');
      const yolo: YoloConfig = typeof body === 'object' && body !== null && 'yolo' in body ? (body.yolo ?? {}) : {};
      bodies.push(yolo);
      const on = (yolo.auto_resolve_gates ?? []).length > 0;
      return Promise.resolve(new Response(JSON.stringify({ ...session, yolo_enabled: on }), { status: 200 }));
    });
    vi.stubGlobal('fetch', fetchMock);
    useSessionStore.getState().setClient(createSpec003ApiClient('http://daemon.test'));
    renderWorkspace(session);
    fireEvent.click(screen.getByTestId('session-yolo-toggle'));
    expect(screen.getByTestId('session-yolo-toggle-popover').textContent).toContain('may decide it at once');

    const kinds: readonly GateKind[] = ['approve_output', 'select_items', 'approve_card', 'approve_fix'];
    for (const [i, kind] of kinds.entries()) {
      fireEvent.click(screen.getByTestId(`session-yolo-toggle-switch-${kind}`));
      await waitFor(() => { expect(bodies).toHaveLength(i + 1); });
      // Each switch adds only itself; the ones turned on before stay.
      expect(bodies[i]?.auto_resolve_gates).toEqual(kinds.slice(0, i + 1));
    }
    fireEvent.click(screen.getByTestId('session-yolo-toggle-switch-select_items'));
    await waitFor(() => { expect(bodies).toHaveLength(5); });
    expect(bodies[4]?.auto_resolve_gates).toEqual(['approve_output', 'approve_card', 'approve_fix']);
    expect(useSessionStore.getState().sessions[0]?.yolo_enabled).toBe(true);
  });

  it('lists the cards YOLO approved under Review later and opens their detail', () => {
    renderWorkspace(makeSession({
      cards: [
        makeCard({ code: 'C-1', title: 'Parser', auto_approved: true, column: 'Done' }),
        makeCard({ code: 'C-2', title: 'Plotter', auto_approved: false }),
      ],
    }));
    fireEvent.click(screen.getByTestId('session-review-later'));
    const drawer = screen.getByTestId('session-review-later-drawer');
    expect(within(drawer).getByTestId('session-review-later-card-C-1')).toBeTruthy();
    expect(within(drawer).queryByTestId('session-review-later-card-C-2')).toBeNull();
    fireEvent.click(within(drawer).getByTestId('session-review-later-card-C-1'));
    const detail = screen.getByTestId('session-card-detail-drawer');
    expect(detail.textContent).toContain('C-1 · Parser');
    expect(detail.textContent).toContain('Approved by YOLO');
  });

  it('shows Blocked: needs you with the held cards and their QA flags, each linking to the Board', () => {
    const onChangeTab = vi.fn<(tab: SessionViewTab) => void>();
    renderWorkspace(makeSession({
      status: 'BlockedNeedsYou',
      blocked_by: ['crd_C-3'],
      cards: [
        makeCard({ code: 'C-3', title: 'Axis labels', column: 'HumanReview', qa_not_passed_flag: true }),
        makeCard({ code: 'C-4', title: 'Zoom', column: 'Done' }),
      ],
    }), onChangeTab);
    const banner = screen.getByTestId('session-blocked-banner');
    expect(banner.textContent).toContain('Blocked: needs you');
    expect(within(banner).getByTestId('session-blocked-card-C-3').textContent).toContain('QA not passed');
    expect(within(banner).queryByTestId('session-blocked-card-C-4')).toBeNull();
    fireEvent.click(within(banner).getByTestId('session-blocked-card-C-3'));
    expect(onChangeTab).toHaveBeenCalledWith('board');
  });
});
