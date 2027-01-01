import { act, cleanup, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { Spec002ApiError, createSpec002ApiClient, createSpec003ApiClient, selectNavSection, useConnectionStore, useNavigationStore, useSessionStore } from '@prometheon/domain';
import type { Spec003ApiClient } from '@prometheon/domain';
import { makeSession } from '@prometheon/domain/testing';
import { WorkspacePages } from './WorkspacePages';
import { createDefaultPluginRegistry } from '../registry';
import { useAsideSessionStore } from '../shell/nav/OpenSessionHeading';

const ARCHIVED = makeSession({ id: 'ses_old', title: 'Old work', project_id: 'prj_1', project_name: 'calc', status: 'Completed', archived_at_utc_ms: 7 });

beforeEach(() => {
  vi.stubGlobal('fetch', () => Promise.resolve(new Response('[]')));
  useSessionStore.getState().reset();
  useNavigationStore.getState().resetNavigation();
});
afterEach(() => {
  cleanup();
  useConnectionStore.setState({ reach: 'connecting' });
  useSessionStore.getState().reset();
  vi.unstubAllGlobals();
});

describe('opening an archived session (1440x900)', () => {
  it('reads it on its own and shows it, where it used to fall back to Home', async () => {
    const getSession = vi.fn(() => Promise.resolve(ARCHIVED));
    const spec003Client = { ...createSpec003ApiClient('http://127.0.0.1:1'), getSession };
    useNavigationStore.getState().openSession(ARCHIVED.id);
    render(
      <WorkspacePages
        activePage="home" activeProject={undefined} savedFlows={[]} spec002Client={createSpec002ApiClient('http://127.0.0.1:1')}
        spec003Client={spec003Client} registry={createDefaultPluginRegistry()} onOpenFlows={vi.fn()} onOpenSessions={vi.fn()}
        onSelectFlow={vi.fn()} onSelectWorkspaceProject={vi.fn()} onRunSingleAgentFlow={vi.fn()}
        renderSessionWorkspace={(session) => <p data-testid="session-shown">{session.title}</p>}
      />,
    );
    expect((await screen.findByTestId('session-shown')).textContent).toBe('Old work');
    expect(getSession).toHaveBeenCalledWith('ses_old');
    // The top bar names the session the page read on its own.
    expect(useAsideSessionStore.getState().session?.id).toBe('ses_old');
    cleanup();
    expect(useAsideSessionStore.getState().session).toBeNull();
  });

  it('closes a session the daemon does not know, so Home shows and the navigation says Home; an unreachable daemon keeps it', async () => {
    const pages = (spec003Client: Spec003ApiClient): ReturnType<typeof render> => render(
      <WorkspacePages
        activePage="home" activeProject={undefined} savedFlows={[]} spec002Client={createSpec002ApiClient('http://127.0.0.1:1')}
        spec003Client={spec003Client} registry={createDefaultPluginRegistry()} onOpenFlows={vi.fn()} onOpenSessions={vi.fn()}
        onSelectFlow={vi.fn()} onSelectWorkspaceProject={vi.fn()} onRunSingleAgentFlow={vi.fn()}
        renderSessionWorkspace={(session) => <p data-testid="session-shown">{session.title}</p>}
      />,
    );
    const offline = vi.fn(() => Promise.reject(new TypeError('Failed to fetch')));
    useNavigationStore.getState().openSession('ses_gone');
    const first = pages({ ...createSpec003ApiClient('http://127.0.0.1:1'), getSession: offline });
    await waitFor(() => { expect(offline).toHaveBeenCalled(); });
    expect(useNavigationStore.getState().activeSessionId).toBe('ses_gone');
    first.unmount();

    const gone = vi.fn(() => Promise.reject(new Spec002ApiError(404, 'Session not found')));
    const second = pages({ ...createSpec003ApiClient('http://127.0.0.1:1'), getSession: gone });
    await waitFor(() => { expect(useNavigationStore.getState().activeSessionId).toBeNull(); });
    expect(selectNavSection(useNavigationStore.getState())).toBe('home');
    second.unmount();

    // Opened from Sessions, it goes back to Sessions.
    useNavigationStore.getState().setActivePage('sessions');
    useNavigationStore.getState().openSession('ses_gone');
    pages({ ...createSpec003ApiClient('http://127.0.0.1:1'), getSession: gone });
    await waitFor(() => { expect(useNavigationStore.getState().activeSessionId).toBeNull(); });
    expect(useNavigationStore.getState().activePage).toBe('sessions');
  });

  it('keeps showing the last listed copy while its folder is unavailable (409), reads it again when the daemon answers, and closes on a real 404', async () => {
    const listed = makeSession({ id: 'ses_listed', title: 'Listed', project_id: 'prj_1', project_name: 'calc', status: 'Running' });
    useSessionStore.getState().setSessions([listed]);
    useConnectionStore.setState({ reach: 'connecting' });
    useNavigationStore.getState().openSession('ses_listed');
    let answer: Spec002ApiError = new Spec002ApiError(409, 'Workspace folder is missing', [{ field: 'root_path', code: 'workspace_unavailable', message: 'missing' }]);
    const read = vi.fn(() => Promise.reject(answer));
    render(
      <WorkspacePages
        activePage="home" activeProject={undefined} savedFlows={[]} spec002Client={createSpec002ApiClient('http://127.0.0.1:1')}
        spec003Client={{ ...createSpec003ApiClient('http://127.0.0.1:1'), getSession: read }} registry={createDefaultPluginRegistry()} onOpenFlows={vi.fn()} onOpenSessions={vi.fn()}
        onSelectFlow={vi.fn()} onSelectWorkspaceProject={vi.fn()} onRunSingleAgentFlow={vi.fn()}
        renderSessionWorkspace={(session) => <p data-testid="session-shown">{session.title}</p>}
      />,
    );
    expect((await screen.findByTestId('session-shown')).textContent).toBe('Listed');
    // The list leaves the session out (its folder cannot be opened): the page keeps its last copy.
    act(() => { useSessionStore.getState().setSessions([]); });
    await waitFor(() => { expect(read).toHaveBeenCalledTimes(1); });
    expect([useNavigationStore.getState().activeSessionId, screen.getByTestId('session-shown').textContent]).toEqual(['ses_listed', 'Listed']);
    // Once the daemon answers (connecting, then online), the session is read again.
    act(() => { useConnectionStore.setState({ reach: 'online' }); });
    await waitFor(() => { expect(read).toHaveBeenCalledTimes(2); });
    expect(useNavigationStore.getState().activeSessionId).toBe('ses_listed');
    act(() => { useConnectionStore.setState({ reach: 'offline' }); });
    answer = new Spec002ApiError(404, 'Session not found');
    act(() => { useConnectionStore.setState({ reach: 'online' }); });
    await waitFor(() => { expect(useNavigationStore.getState().activeSessionId).toBeNull(); });
    expect(read).toHaveBeenCalledTimes(3);
  });
});
