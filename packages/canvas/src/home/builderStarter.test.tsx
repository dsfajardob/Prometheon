import { useState } from 'react';
import type { ReactElement } from 'react';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Project } from '@prometheon/contracts';
import { createBuilderApiClient, createStarterAgents, useNavigationStore, useProjectStore, useSessionStore } from '@prometheon/domain';
import { NewSessionModal } from '../session/NewSessionModal';
import { peekNewSessionDraft } from '../session/newSession/newSessionDraft';
import { BuilderStarter } from './BuilderStarter';

const project: Project = {
  id: 'prj_a', name: 'A', description: '', root_path: '/a', asset_output_subdir: 'out', linked_folders: [],
  core_instruction: '', available: true, created_at_utc_ms: 0, updated_at_utc_ms: 0,
};

/** Home's line and the New session form, wired as the shell wires them. */
function HomeLineAndForm(props: { readonly onOpenBuilder: () => void }): ReactElement {
  const [open, setOpen] = useState<boolean>(false);
  return (
    <>
      <BuilderStarter activeProjectId={null} onOpenBuilder={props.onOpenBuilder} onOpenNewSession={(): void => { setOpen(true); }} />
      <NewSessionModal isOpen={open} projects={[project]} defaultProjectId="prj_a" agents={createStarterAgents(1)} onClose={(): void => { setOpen(false); }} onCreated={vi.fn()} />
    </>
  );
}

const input = (): HTMLElement => screen.getByTestId('home-builder-prompt-input');
const submitLine = (): void => {
  const form = input().closest('form');
  if (form === null) throw new Error('the line is not a form');
  fireEvent.submit(form);
};

beforeEach(() => {
  window.localStorage.clear();
  useProjectStore.getState().reset();
  useSessionStore.getState().reset();
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe('Home: one line that starts work', () => {
  it('asks what should be done; Enter opens the New session form with the text as its brief', () => {
    render(<HomeLineAndForm onOpenBuilder={vi.fn()} />);
    expect(input().getAttribute('placeholder')).toBe('What should be done?');
    expect(screen.getByTestId('home-builder-prompt-submit').getAttribute('data-variant')).toBe('secondary');
    fireEvent.change(input(), { target: { value: 'Write the release notes for 2.4' } });
    submitLine();
    const brief = screen.getByTestId('new-session-brief');
    expect(brief instanceof HTMLTextAreaElement ? brief.value : '').toBe('Write the release notes for 2.4');
    expect(peekNewSessionDraft()).toBeNull();
  });

  it('does nothing with empty text: no form, no Builder', () => {
    const onOpenBuilder = vi.fn();
    render(<HomeLineAndForm onOpenBuilder={onOpenBuilder} />);
    fireEvent.change(input(), { target: { value: '   ' } });
    submitLine();
    expect(screen.queryByTestId('new-session-modal')).toBeNull();
    expect(screen.getByTestId('home-builder-prompt-submit').hasAttribute('disabled')).toBe(true);
    expect(screen.getByTestId('home-builder-design-team').hasAttribute('disabled')).toBe(true);
    expect(onOpenBuilder).not.toHaveBeenCalled();
  });

  it('keeps "Design a team instead" for the Builder: it never opens the New session form', () => {
    render(<HomeLineAndForm onOpenBuilder={vi.fn()} />);
    fireEvent.change(input(), { target: { value: 'A planner and a reviewer' } });
    const designTeam = screen.getByTestId('home-builder-design-team');
    expect(designTeam.textContent).toBe('Design a team instead');
    expect(designTeam.getAttribute('data-variant')).toBe('ghost');
    fireEvent.click(designTeam);
    expect(screen.queryByTestId('new-session-modal')).toBeNull();
    expect(peekNewSessionDraft()).toBeNull();
  });

  it('stays on Home and says why when the Builder refuses the chat', async () => {
    const detail = 'Builder chat requires a project workspace';
    vi.stubGlobal('fetch', (): Promise<Response> => Promise.resolve(new Response(JSON.stringify({ status: 422, detail, fields: [] }), { status: 422 })));
    const onOpenBuilder = vi.fn();
    useNavigationStore.getState().setActivePage('home');
    render(<BuilderStarter activeProjectId={null} builderClient={createBuilderApiClient('http://127.0.0.1:4999')} onOpenBuilder={onOpenBuilder} onOpenNewSession={vi.fn()} />);
    fireEvent.change(input(), { target: { value: 'A planner and a reviewer' } });
    fireEvent.click(screen.getByTestId('home-builder-design-team'));
    expect((await screen.findByTestId('home-builder-refusal')).textContent).toContain(detail);
    expect(onOpenBuilder).not.toHaveBeenCalled();
    expect(useNavigationStore.getState().activePage).toBe('home');
    // Typing again clears the old reason.
    fireEvent.change(input(), { target: { value: 'A planner' } });
    await waitFor(() => expect(screen.queryByTestId('home-builder-refusal')).toBeNull());
  });
});
