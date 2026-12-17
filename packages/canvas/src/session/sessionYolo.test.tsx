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

function patchedYolo(init?: RequestInit): YoloConfig {
  const body: unknown = JSON.parse(typeof init?.body === 'string' ? init.body : '{}');
  return typeof body === 'object' && body !== null && 'yolo' in body ? (body.yolo ?? {}) : {};
}

/** The daemon's answer to PATCH /yolo: the session keeps the switches while one is on. */
function answered(session: Session, yolo: YoloConfig): Response {
  const on = (yolo.auto_resolve_gates ?? []).length > 0 || yolo.auto_answer_questions === true;
  return new Response(JSON.stringify({ ...session, yolo_enabled: on, ...(on ? { yolo } : {}) }), { status: 200 });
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
      const yolo = patchedYolo(init);
      bodies.push(yolo);
      return Promise.resolve(answered(session, yolo));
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

  it('reads the switches the session keeps and a flip keeps the others', async () => {
    const session = makeSession({
      id: 'ses_kept',
      yolo_enabled: true,
      yolo: { auto_resolve_gates: ['approve_card'], auto_answer_questions: true },
    });
    const bodies: YoloConfig[] = [];
    vi.stubGlobal('fetch', vi.fn((_url: string, init?: RequestInit): Promise<Response> => {
      const yolo = patchedYolo(init);
      bodies.push(yolo);
      return Promise.resolve(answered(session, yolo));
    }));
    useSessionStore.getState().setClient(createSpec003ApiClient('http://daemon.test'));
    renderWorkspace(session);
    expect(screen.getByTestId('session-yolo-toggle').textContent).toContain('YOLO on');
    fireEvent.click(screen.getByTestId('session-yolo-toggle'));
    const cardSwitch = screen.getByTestId<HTMLInputElement>('session-yolo-toggle-switch-approve_card');
    expect(cardSwitch.checked).toBe(true);
    fireEvent.click(screen.getByTestId('session-yolo-toggle-switch-approve_fix'));
    await waitFor(() => { expect(bodies).toHaveLength(1); });
    expect(bodies[0]).toEqual({ auto_resolve_gates: ['approve_card', 'approve_fix'], auto_answer_questions: true });
  });

  it('sends fast clicks one after another, each with the switches before it', async () => {
    const session = makeSession({ id: 'ses_fast', status: 'Running' });
    const bodies: YoloConfig[] = [];
    const answers: (() => void)[] = [];
    vi.stubGlobal('fetch', vi.fn((_url: string, init?: RequestInit): Promise<Response> => {
      const yolo = patchedYolo(init);
      bodies.push(yolo);
      return new Promise((resolve) => { answers.push(() => { resolve(answered(session, yolo)); }); });
    }));
    useSessionStore.getState().setClient(createSpec003ApiClient('http://daemon.test'));
    renderWorkspace(session);
    fireEvent.click(screen.getByTestId('session-yolo-toggle'));
    fireEvent.click(screen.getByTestId('session-yolo-toggle-switch-approve_output'));
    fireEvent.click(screen.getByTestId('session-yolo-toggle-switch-approve_fix'));
    // Both show at once; only the first change is on its way.
    expect(screen.getByTestId<HTMLInputElement>('session-yolo-toggle-switch-approve_output').checked).toBe(true);
    expect(screen.getByTestId<HTMLInputElement>('session-yolo-toggle-switch-approve_fix').checked).toBe(true);
    await waitFor(() => { expect(bodies).toHaveLength(1); });
    expect(bodies[0]?.auto_resolve_gates).toEqual(['approve_output']);
    fireEvent.click(screen.getByTestId('session-yolo-toggle-switch-select_items'));
    // The next change waits for the answer and then carries every flip made meanwhile.
    answers[0]?.();
    await waitFor(() => { expect(bodies).toHaveLength(2); });
    expect(bodies[1]?.auto_resolve_gates).toEqual(['approve_output', 'approve_fix', 'select_items']);
    answers[1]?.();
    await waitFor(() => { expect(useSessionStore.getState().yoloFlips['ses_fast']).toEqual([]); });
    expect(useSessionStore.getState().sessions[0]?.yolo?.auto_resolve_gates).toEqual(['approve_output', 'approve_fix', 'select_items']);
  });

  it('says in plain words when the session was busy and reads the session again', async () => {
    const session = makeSession({ id: 'ses_busy', status: 'Running' });
    const calls: string[] = [];
    vi.stubGlobal('fetch', vi.fn((url: string, init?: RequestInit): Promise<Response> => {
      calls.push(`${init?.method ?? 'GET'} ${url}`);
      if (init?.method === 'PATCH') {
        const busy = { error: 'conflict', detail: 'The session was busy, so the change may take a moment to apply.' };
        return Promise.resolve(new Response(JSON.stringify(busy), { status: 409 }));
      }
      return Promise.resolve(new Response(JSON.stringify(session), { status: 200 }));
    }));
    useSessionStore.getState().setClient(createSpec003ApiClient('http://daemon.test'));
    renderWorkspace(session);
    fireEvent.click(screen.getByTestId('session-yolo-toggle'));
    fireEvent.click(screen.getByTestId('session-yolo-toggle-switch-approve_output'));
    const alert = await screen.findByTestId('session-yolo-toggle-error');
    expect(alert.getAttribute('role')).toBe('alert');
    expect(alert.textContent).toContain('YOLO did not change. Try again.');
    await waitFor(() => { expect(calls).toContain('GET http://daemon.test/api/sessions/ses_busy'); });
    expect(screen.getByTestId<HTMLInputElement>('session-yolo-toggle-switch-approve_output').checked).toBe(false);
  });

  it('sends a switch clicked while the busy session is read again, keeping the failure shown until then', async () => {
    const session = makeSession({ id: 'ses_reload', status: 'Running' });
    const bodies: YoloConfig[] = [];
    const reads: (() => void)[] = [];
    vi.stubGlobal('fetch', vi.fn((_url: string, init?: RequestInit): Promise<Response> => {
      if (init?.method !== 'PATCH') {
        return new Promise((resolve) => { reads.push(() => { resolve(new Response(JSON.stringify(session), { status: 200 })); }); });
      }
      const yolo = patchedYolo(init);
      bodies.push(yolo);
      if (bodies.length === 1) return Promise.resolve(new Response(JSON.stringify({ error: 'conflict', detail: 'busy' }), { status: 409 }));
      return Promise.resolve(answered(session, yolo));
    }));
    useSessionStore.getState().setClient(createSpec003ApiClient('http://daemon.test'));
    renderWorkspace(session);
    fireEvent.click(screen.getByTestId('session-yolo-toggle'));
    fireEvent.click(screen.getByTestId('session-yolo-toggle-switch-approve_output'));
    await waitFor(() => { expect(reads).toHaveLength(1); });
    // Clicked while the session is read again: the failure stays until this change is sent.
    fireEvent.click(screen.getByTestId('session-yolo-toggle-switch-approve_card'));
    expect(screen.getByTestId('session-yolo-toggle-error').textContent).toContain('Try again');
    expect(bodies).toHaveLength(1);
    reads[0]?.();
    await waitFor(() => { expect(bodies).toHaveLength(2); });
    expect(bodies[1]?.auto_resolve_gates).toEqual(['approve_card']);
    await waitFor(() => { expect(screen.queryByTestId('session-yolo-toggle-error')).toBeNull(); });
    expect(useSessionStore.getState().sessions[0]?.yolo?.auto_resolve_gates).toEqual(['approve_card']);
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
