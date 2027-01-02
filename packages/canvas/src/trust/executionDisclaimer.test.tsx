import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { AgentProfile, DisclaimerView, LinkedFolder, Project, ProjectFlowView } from '@prometheon/contracts';
import { Spec002ApiError, createDisclaimerApiClient, createFlowApiClient, isDisclaimerRequired, useDisclaimerStore } from '@prometheon/domain';
import { ARMED_CONFIRM_DELAY_MS } from '@prometheon/ui';
import { NewSessionModal } from '../session/NewSessionModal';
import { FlowsTab } from '../workspace/FlowsTab';
import { FoldersTab } from '../workspace/FoldersTab';
import { ExecutionDisclaimerDialog } from './ExecutionDisclaimerPanel';

const refusal = { status: 409, detail: 'Read and accept the local execution disclaimer before agents run.', fields: [{ field: 'disclaimer', code: 'DISCLAIMER_REQUIRED', message: 'Read and accept.' }] };

function view(status: DisclaimerView['status'], textVersion = 1): DisclaimerView {
  return {
    disclaimer: {
      schema_version: 1, text_version: textVersion, title: 'Before agents run on this computer', summary: 'They act as you.',
      sections: [{ topic: 'shell_commands', heading: 'They can run commands', body: 'Agents can run shell commands.' }],
      accept_label: 'I understand, let agents run',
    },
    status,
  };
}

/**
 * A fake daemon: answers the disclaimer, records what was accepted and refuses every run. With
 * `stale`, the first accept finds the text raised to version 2 and is refused.
 */
function stubDaemon(accepted: unknown[], stale = false): void {
  let current = view({ status: 'not_accepted' });
  vi.stubGlobal('fetch', (url: string, init?: RequestInit): Promise<Response> => {
    if (url.endsWith('/api/disclaimer/accept')) {
      accepted.push(typeof init?.body === 'string' ? JSON.parse(init.body) : null);
      if (stale && accepted.length === 1) {
        current = view({ status: 'not_accepted' }, 2);
        return Promise.resolve(new Response(JSON.stringify({ status: 409, detail: 'The disclaimer changed (version 2).', fields: [] }), { status: 409 }));
      }
      current = view({ status: 'accepted' }, current.disclaimer.text_version);
    }
    if (url.includes('/api/disclaimer')) return Promise.resolve(new Response(JSON.stringify(current)));
    if (url.includes('/run')) return Promise.resolve(new Response(JSON.stringify(refusal), { status: 409 }));
    return Promise.resolve(new Response('[]'));
  });
}

const folder: LinkedFolder = { id: 'f1', path: '/a/src', label: 'src', is_primary_output: true, access: 'ReadWrite', is_writable_on_disk: true, is_git_repo: true, description: '' };
const project: Project = {
  id: 'prj_a', name: 'A', description: '', root_path: '/a', asset_output_subdir: 'assets', linked_folders: [folder],
  core_instruction: '', created_at_utc_ms: 0, updated_at_utc_ms: 0,
};

function agent(id: string, shell: boolean): AgentProfile {
  return {
    id, name: `Agent ${id}`, role: 'dev', output_contract: { kind: 'any' }, budgets: { timeout_secs: 60 }, created_at_utc_ms: 0, updated_at_utc_ms: 0,
    runtime: { runtime_kind: 'cli_harness', provider: 'fake', model: 'm', system_prompt: '', main_prompt: '', tools: { read: true, edit: true, shell, web: false, library_item_ids: [] } },
  };
}

beforeEach(() => {
  useDisclaimerStore.setState({ client: createDisclaimerApiClient('http://127.0.0.1:4999'), view: null, loadError: null, promptOpen: false });
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

const flush = (): Promise<void> => act(async () => { for (let i = 0; i < 8; i += 1) await Promise.resolve(); });

describe('execution disclaimer (1440x900)', () => {
  it('shows inline in the new-session form, arms accept late, gates Start session, and accepting keeps the form', async () => {
    expect(window.innerWidth).toBe(1440);
    vi.useFakeTimers();
    const accepted: unknown[] = [];
    stubDaemon(accepted);
    render(
      <>
        <ExecutionDisclaimerDialog />
        <NewSessionModal isOpen projects={[project]} defaultProjectId="prj_a" agents={[]} flows={[]} onClose={vi.fn()} onCreated={vi.fn()} />
      </>,
    );
    fireEvent.change(screen.getByTestId('new-session-title'), { target: { value: 'Keep me' } });
    await flush();
    const panel = screen.getByTestId('execution-disclaimer-panel');
    expect(screen.getByTestId('new-session-modal').contains(panel)).toBe(true);
    expect(screen.queryByTestId('execution-disclaimer-dialog')).toBeNull();
    expect(screen.getByTestId('new-session-submit')).toHaveProperty('disabled', true);
    expect(screen.getByTestId('execution-disclaimer-confirm')).toHaveProperty('disabled', true);

    fireEvent.click(screen.getByTestId('execution-disclaimer-understood'));
    // Unarmed for its first ARMED_CONFIRM_DELAY_MS on screen (§4.3, APPEARANCE-04 gap 4).
    fireEvent.click(screen.getByTestId('execution-disclaimer-confirm'));
    act(() => { vi.advanceTimersByTime(ARMED_CONFIRM_DELAY_MS - 1); });
    fireEvent.click(screen.getByTestId('execution-disclaimer-confirm'));
    await flush();
    expect(accepted).toEqual([]);
    expect(screen.getByTestId('execution-disclaimer-panel')).toBeTruthy();

    act(() => { vi.advanceTimersByTime(1); });
    fireEvent.click(screen.getByTestId('execution-disclaimer-confirm'));
    await flush();
    expect(screen.queryByTestId('execution-disclaimer-panel')).toBeNull();
    expect(accepted).toEqual([{ text_version: 1 }]);
    expect(screen.getByTestId('new-session-title')).toHaveProperty('value', 'Keep me');
    expect(screen.getByTestId('new-session-submit')).toHaveProperty('disabled', false);
  });

  it('a project flow run the flow client sees refused opens the dialog and no error banner', async () => {
    stubDaemon([]);
    const flows: ProjectFlowView[] = [{ template: { id: 'tpl', name: 'Flow', summary: '', role_slots: [] }, binding: { project_id: 'prj_a', flow_template_id: 'tpl', slot_assignments: {}, updated_at_utc_ms: 0 }, ready_to_run: true, slot_readiness: [] }];
    const run = vi.fn(() => createFlowApiClient('http://127.0.0.1:4999').startRun('flw_x'));
    render(<><ExecutionDisclaimerDialog /><FlowsTab project={project} projectFlows={flows} agents={[]} harnesses={[]} specs={[]} onAssignSlot={vi.fn()} onRunSingleAgentFlow={run} /></>);
    fireEvent.change(screen.getByTestId('single-agent-brief-input'), { target: { value: 'Do it' } });
    fireEvent.click(screen.getByTestId('run-single-agent-button'));
    expect(await screen.findByTestId('execution-disclaimer-dialog')).toBeTruthy();
    await expect(run.mock.results[0]?.value).rejects.toMatchObject({ status: 409, message: refusal.detail });
    expect(screen.queryByText('Flow Validation Error')).toBeNull();
  });

  it('an accept refused for a raised version shows why, clears the box, re-arms for the new version and accepts', async () => {
    vi.useFakeTimers();
    const accepted: unknown[] = [];
    stubDaemon(accepted, true);
    render(<ExecutionDisclaimerDialog />);
    act(() => { useDisclaimerStore.getState().openPrompt(); });
    await flush();
    fireEvent.click(screen.getByTestId('execution-disclaimer-understood'));
    act(() => { vi.advanceTimersByTime(ARMED_CONFIRM_DELAY_MS); });
    fireEvent.click(screen.getByTestId('execution-disclaimer-confirm'));
    await flush();
    expect(screen.getByRole('alert').textContent).toContain('version 2');
    expect(screen.getByTestId('execution-disclaimer-understood')).toHaveProperty('checked', false);
    expect(useDisclaimerStore.getState().view?.disclaimer.text_version).toBe(2);

    // Version changed from 1 -> 2, so the accept button waits again before confirming v2.
    fireEvent.click(screen.getByTestId('execution-disclaimer-understood'));
    fireEvent.click(screen.getByTestId('execution-disclaimer-confirm'));
    await flush();
    expect(accepted).toEqual([{ text_version: 1 }]);

    act(() => { vi.advanceTimersByTime(ARMED_CONFIRM_DELAY_MS); });
    fireEvent.click(screen.getByTestId('execution-disclaimer-confirm'));
    await flush();
    expect(screen.queryByTestId('execution-disclaimer-dialog')).toBeNull();
    expect(accepted).toEqual([{ text_version: 1 }, { text_version: 2 }]);
  });

  it('a disclaimer that cannot be read shows why and Try again reads it again', async () => {
    let broken = true;
    vi.stubGlobal('fetch', (): Promise<Response> => Promise.resolve(broken
      ? new Response(JSON.stringify({ status: 500, detail: 'The disclaimer text is broken.', fields: [] }), { status: 500 })
      : new Response(JSON.stringify(view({ status: 'not_accepted' })))));
    render(<ExecutionDisclaimerDialog />);
    act(() => { useDisclaimerStore.getState().openPrompt(); });
    expect((await screen.findByTestId('execution-disclaimer-load-error')).textContent).toContain('The disclaimer text is broken.');
    broken = false;
    fireEvent.click(screen.getByTestId('execution-disclaimer-retry'));
    expect(await screen.findByTestId('execution-disclaimer-panel')).toBeTruthy();
    fireEvent.keyDown(document.activeElement ?? document.body, { key: 'Escape' });
    await waitFor(() => { expect(screen.queryByTestId('execution-disclaimer-dialog')).toBeNull(); });
  });

  it('opened from Help once accepted, the dialog shows the text to read again, without the box (HELP-02)', async () => {
    vi.stubGlobal('fetch', (): Promise<Response> => Promise.resolve(new Response(JSON.stringify(view({ status: 'accepted' })))));
    render(<ExecutionDisclaimerDialog />);
    act(() => { useDisclaimerStore.getState().openPrompt(); });
    expect((await screen.findByTestId('execution-disclaimer-accepted')).textContent).toBe('You accepted this text.');
    expect(screen.getByTestId('execution-disclaimer-panel').textContent).toContain('They can run commands');
    expect(screen.queryByTestId('execution-disclaimer-confirm')).toBeNull();
  });

  it('opening the dialog after the version was raised never shows the old acceptance', async () => {
    useDisclaimerStore.setState({ view: view({ status: 'accepted' }, 1) });
    vi.stubGlobal('fetch', (): Promise<Response> => Promise.resolve(new Response(JSON.stringify(view({ status: 'outdated_version', accepted_version: 1, current_version: 2 }, 2)))));
    render(<ExecutionDisclaimerDialog />);
    act(() => { useDisclaimerStore.getState().openPrompt(); });
    expect(screen.queryByText(/The disclaimer is accepted/)).toBeNull();
    expect(await screen.findByTestId('execution-disclaimer-panel')).toBeTruthy();
  });

  it.each([
    ['the session client refusal', new Spec002ApiError(409, refusal.detail, refusal.fields), true],
    ['another conflict', new Spec002ApiError(409, 'busy', [{ field: 'x', code: 'BUSY', message: 'busy' }]), false],
    ['a validation error', new Spec002ApiError(422, refusal.detail, refusal.fields), false],
  ])('a launch refused by %s opens the disclaimer dialog: %s', async (_label, error, opens) => {
    stubDaemon([]);
    render(<ExecutionDisclaimerDialog />);
    expect(isDisclaimerRequired(error)).toBe(opens);
    act(() => { useDisclaimerStore.getState().promptIfRequired(error); });
    if (opens) expect(await screen.findByTestId('execution-disclaimer-panel')).toBeTruthy();
    else expect(screen.queryByTestId('execution-disclaimer-dialog')).toBeNull();
  });

  it.each([
    ['folders', [agent('shell', true), agent('calm', false)], 'Agent shell'],
    ['flows', [agent('shell', true), agent('calm', false)], 'Agent shell'],
    ['folders', [agent('calm', false)], null],
    ['flows', [agent('calm', false)], null],
  ])('the %s tab shows one non-blocking shell warning when shell agents target the folders', (tab, agents, named) => {
    const binding = { project_id: 'prj_a', flow_template_id: 'tpl', slot_assignments: Object.fromEntries(agents.map((a) => [a.id, a.id])), updated_at_utc_ms: 0 };
    const flows: ProjectFlowView[] = [{ template: { id: 'tpl', name: 'Flow', summary: '', role_slots: [] }, binding, ready_to_run: false, slot_readiness: [] }];
    if (tab === 'folders') render(<FoldersTab project={project} agents={agents} onUpdateFolders={vi.fn()} />);
    else render(<FlowsTab project={project} projectFlows={flows} agents={agents} harnesses={[]} specs={[]} onAssignSlot={vi.fn()} onRunSingleAgentFlow={vi.fn()} />);
    const notes = screen.queryAllByTestId(`${tab}-shell-warning`);
    expect(notes.length).toBe(named === null ? 0 : 1);
    if (named !== null) expect(notes[0]?.textContent).toContain(named);
    if (named !== null) expect(notes[0]?.textContent).not.toContain('Agent calm');
  });
});
