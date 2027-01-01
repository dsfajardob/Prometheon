import { cleanup, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { createSpec002ApiClient, createSpec003ApiClient, useNavigationStore, useSessionStore } from '@prometheon/domain';
import { makeSession } from '@prometheon/domain/testing';
import { WorkspacePages } from './WorkspacePages';
import { createDefaultPluginRegistry } from '../registry';

const ARCHIVED = makeSession({ id: 'ses_old', title: 'Old work', project_id: 'prj_1', project_name: 'calc', status: 'Completed', archived_at_utc_ms: 7 });

beforeEach(() => {
  vi.stubGlobal('fetch', () => Promise.resolve(new Response('[]')));
  useSessionStore.getState().reset();
  useNavigationStore.getState().resetNavigation();
});
afterEach(() => {
  cleanup();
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
  });
});
