import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { FlowGraph, LinkedFolder, Project, Session, SessionPreflightResponse } from '@prometheon/contracts';
import { createSpec003ApiClient, createStarterAgents, useProjectStore, useSessionStore } from '@prometheon/domain';
import { NewSessionModal } from './NewSessionModal';
import { DERIVED_TITLE_MAX_CHARS, deriveSessionTitle } from './newSession/newSessionHelpers';
import { leaveNewSessionDraft, peekNewSessionDraft } from './newSession/newSessionDraft';
import { NEW_SESSION_MEMORY_KEY, readNewSessionMemory } from './newSession/newSessionMemory';

const agents = createStarterAgents(1_765_000_000_000);

function folder(overrides: Partial<LinkedFolder> = {}): LinkedFolder {
  return {
    id: 'fld_app', path: '/repo/app', label: 'App', is_primary_output: true, access: 'ReadWrite', is_writable_on_disk: true,
    git_branch: 'main', is_git_repo: true, link_status: 'Ready', description: '', ...overrides,
  };
}

function project(id: string, folders: readonly LinkedFolder[] = [folder()]): Project {
  return {
    id, name: `Project ${id}`, description: '', root_path: `/repo/${id}`, asset_output_subdir: 'out', linked_folders: [...folders],
    core_instruction: '', available: true, created_at_utc_ms: 0, updated_at_utc_ms: 0,
  };
}

function flow(id: string, outputKind: 'Cards' | 'Text' | 'Code' = 'Text'): FlowGraph {
  return {
    id, name: `Flow ${id}`, description: '', edges: [],
    nodes: [{ id: 'n_dev', label: 'Dev', position: { x: 0, y: 0 }, kind: { Agent: { agent_id: 'agt', output_globs: [] } }, inputs: [], outputs: [], ui_meta: { turn_id: 's0' } }],
    ui_meta: { is_template: false, turns: [{ id: 's0', order_index: 1, title: 'Work', description: '', output_kind: outputKind }] },
  };
}

function openForm(props: { readonly projects?: readonly Project[]; readonly defaultProjectId?: string; readonly flows?: readonly FlowGraph[]; readonly onCreated?: (s: Session) => void } = {}): void {
  render(
    <NewSessionModal
      isOpen
      projects={props.projects ?? [project('prj_a')]}
      defaultProjectId={props.defaultProjectId}
      agents={agents}
      flows={props.flows}
      onClose={vi.fn()}
      onCreated={props.onCreated ?? vi.fn()}
    />,
  );
}

const more = (): HTMLElement => screen.getByTestId('new-session-more');
const toggle = (): HTMLElement => screen.getByTestId('new-session-more-options');
const value = (testId: string): string => {
  const el = screen.getByTestId(testId);
  return el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement || el instanceof HTMLSelectElement ? el.value : '';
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

describe('New session: the short form (1440x900)', () => {
  it('shows Project, Brief and Flow with one More options; everything else waits inside; Start is the one filled button', () => {
    openForm({ defaultProjectId: 'prj_a' });
    expect(screen.getByRole('heading', { name: 'New session' })).toBeTruthy();
    expect(more().hidden).toBe(true);
    expect(toggle().getAttribute('aria-expanded')).toBe('false');
    for (const id of ['new-session-project', 'new-session-brief', 'new-session-flow-select']) {
      expect(more().contains(screen.getByTestId(id)), id).toBe(false);
    }
    for (const id of ['new-session-title', 'new-session-template-select', 'new-session-folder-scope']) {
      expect(more().contains(screen.getByTestId(id)), id).toBe(true);
    }
    const modal = screen.getByTestId('new-session-modal');
    const filled = [...modal.querySelectorAll('[data-variant="primary"]')].filter((el) => el.closest('[hidden]') === null);
    expect(filled).toEqual([screen.getByTestId('new-session-submit')]);
    expect(modal.textContent).not.toContain('Appetite');
    // Cancel and Start keep to the right, also on a line of their own under a long info row.
    const actions = screen.getByTestId('new-session-actions');
    expect(actions.contains(screen.getByTestId('new-session-submit'))).toBe(true);
    expect(actions.className).toContain('ml-auto');
  });

  it('names the size "Size", never "Appetite", inside More options', () => {
    openForm({ defaultProjectId: 'prj_a', flows: [flow('flw_sized', 'Cards')] });
    fireEvent.change(screen.getByTestId('new-session-flow-select'), { target: { value: 'flw_sized' } });
    fireEvent.click(toggle());
    expect(more().contains(screen.getByTestId('new-session-appetite'))).toBe(true);
    expect(screen.getByText('Size', { selector: 'span' })).toBeTruthy();
    expect(screen.getByTestId('new-session-modal').textContent).not.toContain('Appetite');
  });

  it('remembers whether More options was left open', () => {
    openForm({ defaultProjectId: 'prj_a' });
    fireEvent.click(toggle());
    expect(more().hidden).toBe(false);
    expect(readNewSessionMemory().moreOptionsOpen).toBe(true);
    cleanup();
    openForm({ defaultProjectId: 'prj_a' });
    expect(more().hidden).toBe(false);
    expect(toggle().getAttribute('aria-expanded')).toBe('true');
    fireEvent.click(toggle());
    cleanup();
    openForm({ defaultProjectId: 'prj_a' });
    expect(more().hidden).toBe(true);
  });

  it('opens More options by itself while a folder refusal sits inside, and says so on the closed line', () => {
    // The default template writes code and the only folder cannot be written.
    openForm({ projects: [project('prj_ro', [folder({ access: 'ReadOnly' })])], defaultProjectId: 'prj_ro' });
    expect(screen.getByTestId('new-session-folder-scope-error').textContent).toContain('writable Git folder');
    expect(more().hidden).toBe(false);
    expect(toggle().getAttribute('aria-expanded')).toBe('true');
    expect(screen.getByTestId('new-session-submit').hasAttribute('disabled')).toBe(true);
    fireEvent.click(toggle());
    expect(more().hidden).toBe(true);
    expect(screen.getByTestId('new-session-more-refusal').textContent).toContain('needs a change');
    // What is remembered is the closed form the person left.
    expect(readNewSessionMemory().moreOptionsOpen).toBe(false);
  });

  it('opens More options by itself when the checks say Git cannot commit in a checked folder', async () => {
    const preflight: SessionPreflightResponse = {
      report: { can_launch: true, skipped_step_ids: [], checks: [] },
      defaults: { title: '', brief: '', yolo_enabled: false, turns: [] },
      inputs: [],
      missing_git_identity: [{ folder_id: 'fld_app', path: '/repo/app', commands: ['git config user.name "<your name>"'] }],
    };
    vi.stubGlobal('fetch', (url: string): Promise<Response> => Promise.resolve(new Response(url.endsWith('/api/sessions/preflight') ? JSON.stringify(preflight) : '[]')));
    render(
      <NewSessionModal isOpen projects={[project('prj_a')]} defaultProjectId="prj_a" agents={[]} flows={[flow('flw_code')]}
        spec003Client={createSpec003ApiClient('http://127.0.0.1:4999')} onClose={vi.fn()} onCreated={vi.fn()} />,
    );
    expect(more().hidden).toBe(true);
    fireEvent.change(screen.getByTestId('new-session-flow-select'), { target: { value: 'flw_code' } });
    const blocker = await screen.findByTestId('new-session-missing-git-identity');
    expect(more().contains(blocker)).toBe(true);
    expect(more().hidden).toBe(false);
  });
});

describe('New session: the title is made from what is there', () => {
  it('takes the typed title, else the first line of the brief cut at 60 characters, else the spec, flow or template name', () => {
    const base = { typed: '', brief: '', fallback: 'New session' };
    expect(deriveSessionTitle({ ...base, typed: '  Mine  ', brief: 'Fix it' })).toBe('Mine');
    expect(deriveSessionTitle({ ...base, brief: '\n  \n  Fix the login bug  \nmore detail' })).toBe('Fix the login bug');
    const long = deriveSessionTitle({ ...base, brief: 'Rework the settings page so that every section loads lazily and keeps its scroll position' });
    expect(Array.from(long).length).toBeLessThanOrEqual(DERIVED_TITLE_MAX_CHARS);
    expect(long).toBe('Rework the settings page so that every section loads lazily…');
    expect(deriveSessionTitle({ ...base, brief: 'Rework the settings page so that every section loads lazilyandmore' })).toBe('Rework the settings page so that every section loads…');
    expect(deriveSessionTitle({ ...base, specTitle: 'Login spec', flowOrTemplateName: 'Build flow' })).toBe('Login spec');
    expect(deriveSessionTitle({ ...base, specTitle: ' ', flowOrTemplateName: 'Build flow' })).toBe('Build flow');
    expect(deriveSessionTitle(base)).toBe('New session');
  });

  it('starts with no title typed, and sends the brief\'s first line, else the template\'s name', async () => {
    const onCreated = vi.fn<(session: Session) => void>();
    openForm({ defaultProjectId: 'prj_a', onCreated });
    expect(screen.getByTestId('new-session-submit').hasAttribute('disabled')).toBe(false);
    fireEvent.change(screen.getByTestId('new-session-brief'), { target: { value: 'Fix the login bug\nThe form rejects valid emails.' } });
    expect(screen.getByTestId('new-session-more-summary').textContent).toContain('Named “Fix the login bug”');
    fireEvent.click(screen.getByTestId('new-session-submit'));
    await waitFor(() => expect(onCreated).toHaveBeenCalledTimes(1));
    expect(onCreated.mock.calls[0]?.[0].title).toBe('Fix the login bug');

    cleanup();
    onCreated.mockClear();
    openForm({ defaultProjectId: 'prj_a', onCreated });
    const select = screen.getByTestId('new-session-template-select');
    const templateName = select instanceof HTMLSelectElement ? select.selectedOptions[0]?.textContent ?? '' : '';
    expect(templateName.length).toBeGreaterThan(0);
    fireEvent.click(screen.getByTestId('new-session-submit'));
    await waitFor(() => expect(onCreated).toHaveBeenCalledTimes(1));
    expect(onCreated.mock.calls[0]?.[0].title).toBe(templateName);
  });
});

describe('New session: what the form remembers and receives', () => {
  it('opens on the last project and its last flow, and ignores a flow that is gone', () => {
    window.localStorage.setItem(NEW_SESSION_MEMORY_KEY, JSON.stringify({ lastProjectId: 'prj_b', lastFlowByProject: { prj_b: 'flw_b', prj_a: 'flw_gone' } }));
    openForm({ projects: [project('prj_a'), project('prj_b')], flows: [flow('flw_a'), flow('flw_b')] });
    expect(value('new-session-project')).toBe('prj_b');
    expect(value('new-session-flow-select')).toBe('flw_b');
    // Another project follows its own memory: its flow is gone, so none is chosen.
    fireEvent.change(screen.getByTestId('new-session-project'), { target: { value: 'prj_a' } });
    expect(value('new-session-flow-select')).toBe('');
    expect(within(screen.getByTestId('new-session-modal')).getByTestId('new-session-template-select')).toBeTruthy();
  });

  it('remembers the flow a session started with, per project; a template start forgets it', async () => {
    const onCreated = vi.fn<(session: Session) => void>();
    openForm({ defaultProjectId: 'prj_a', flows: [flow('flw_a')], onCreated });
    fireEvent.change(screen.getByTestId('new-session-flow-select'), { target: { value: 'flw_a' } });
    fireEvent.click(screen.getByTestId('new-session-submit'));
    await waitFor(() => expect(onCreated).toHaveBeenCalledTimes(1));
    expect(readNewSessionMemory()).toMatchObject({ lastProjectId: 'prj_a', lastFlowByProject: { prj_a: 'flw_a' } });

    cleanup();
    openForm({ defaultProjectId: 'prj_a', flows: [flow('flw_a')], onCreated });
    expect(value('new-session-flow-select')).toBe('flw_a');
    fireEvent.change(screen.getByTestId('new-session-flow-select'), { target: { value: '' } });
    fireEvent.click(screen.getByTestId('new-session-submit'));
    await waitFor(() => expect(onCreated).toHaveBeenCalledTimes(2));
    expect(readNewSessionMemory().lastFlowByProject).toEqual({});
  });

  it('opens with a brief left by Home, focuses Start, and forgets the brief once shown', () => {
    leaveNewSessionDraft('  Add dark mode to the docs site  ');
    openForm({ defaultProjectId: 'prj_a' });
    expect(value('new-session-brief')).toBe('Add dark mode to the docs site');
    expect(document.activeElement).toBe(screen.getByTestId('new-session-submit'));
    expect(peekNewSessionDraft()).toBeNull();
    cleanup();
    openForm({ defaultProjectId: 'prj_a' });
    expect(value('new-session-brief')).toBe('');
    expect(document.activeElement).toBe(screen.getByTestId('new-session-brief'));
  });

  it('picks the only project there is when none is given or remembered', () => {
    openForm({ projects: [project('prj_solo')] });
    expect(value('new-session-project')).toBe('prj_solo');
  });
});

describe('New session: where the delivery timing comes from', () => {
  const summary = (): string => screen.getByTestId('new-session-delivery-summary').textContent ?? '';

  it("starts a flow launch from the project's own timing, before the flow's template, and says so", async () => {
    const saved: Project = { ...project('prj_a'), settings: { delivery_policy: 'Manual' } };
    openForm({ projects: [saved], defaultProjectId: 'prj_a', flows: [flow('tpl_software_factory', 'Code')] });
    fireEvent.change(screen.getByTestId('new-session-flow-select'), { target: { value: 'tpl_software_factory' } });
    fireEvent.click(screen.getByTestId('new-session-delivery-toggle'));
    await waitFor(() => expect(screen.getByTestId('new-session-delivery-timing-source').textContent).toBe('from project settings'));
    expect(summary()).toMatch(/^Manual · /);
  });

  it("starts the Standard product team's flow launch from its template's timing when the project has none", async () => {
    openForm({ defaultProjectId: 'prj_a', flows: [flow('tpl_software_factory', 'Code')] });
    fireEvent.change(screen.getByTestId('new-session-flow-select'), { target: { value: 'tpl_software_factory' } });
    fireEvent.click(screen.getByTestId('new-session-delivery-toggle'));
    await waitFor(() => expect(screen.getByTestId('new-session-delivery-timing-source').textContent).toBe('from the template'));
    expect(summary()).toMatch(/^After each card · /);
  });

  it('never lends a template picked before the flow its timing', async () => {
    openForm({ defaultProjectId: 'prj_a', flows: [flow('flw_code', 'Code')] });
    const templates = screen.getByTestId('new-session-template-select');
    await waitFor(() => expect(templates.querySelector('option[value="tpl_session_direct_harness"]')).not.toBeNull());
    fireEvent.change(templates, { target: { value: 'tpl_session_direct_harness' } });
    fireEvent.change(screen.getByTestId('new-session-flow-select'), { target: { value: 'flw_code' } });
    fireEvent.click(screen.getByTestId('new-session-delivery-toggle'));
    expect(summary()).toMatch(/^After each card · /);
    expect(screen.queryByTestId('new-session-delivery-timing-source')).toBeNull();
  });
});
