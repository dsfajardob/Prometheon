import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { AgentProfile, DisclaimerView, LinkedFolder, Project, ProjectFlowView } from '@prometheon/contracts';
import { FlowApiError, Spec002ApiError, createDisclaimerApiClient, isDisclaimerRequired, useDisclaimerStore } from '@prometheon/domain';
import { NewSessionModal } from '../session/NewSessionModal';
import { FlowsTab } from '../workspace/FlowsTab';
import { FoldersTab } from '../workspace/FoldersTab';
import { ExecutionDisclaimerDialog } from './ExecutionDisclaimerPanel';

const refusal = { status: 409, detail: 'Read and accept the local execution disclaimer before agents run.', fields: [{ field: 'disclaimer', code: 'DISCLAIMER_REQUIRED', message: 'Read and accept.' }] };

function view(status: DisclaimerView['status']): DisclaimerView {
  return {
    disclaimer: {
      schema_version: 1, text_version: 1, title: 'Before agents run on this computer', summary: 'They act as you.',
      sections: [{ topic: 'shell_commands', heading: 'They can run commands', body: 'Agents can run shell commands.' }],
      accept_label: 'I understand, let agents run',
    },
    status,
  };
}

/** A fake daemon: answers the disclaimer and records what was accepted. */
function stubDaemon(accepted: unknown[]): void {
  let current = view({ status: 'not_accepted' });
  vi.stubGlobal('fetch', (url: string, init?: RequestInit): Promise<Response> => {
    if (url.endsWith('/api/disclaimer/accept')) {
      accepted.push(typeof init?.body === 'string' ? JSON.parse(init.body) : null);
      current = view({ status: 'accepted' });
    }
    if (url.includes('/api/disclaimer')) return Promise.resolve(new Response(JSON.stringify(current)));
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
  useDisclaimerStore.setState({ client: createDisclaimerApiClient('http://127.0.0.1:4999'), view: null, promptOpen: false });
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe('execution disclaimer (1440x900)', () => {
  it('shows inline in the new-session form, gates Start session, and accepting keeps the form', async () => {
    expect(window.innerWidth).toBe(1440);
    const accepted: unknown[] = [];
    stubDaemon(accepted);
    render(
      <>
        <ExecutionDisclaimerDialog />
        <NewSessionModal isOpen projects={[project]} defaultProjectId="prj_a" agents={[]} flows={[]} onClose={vi.fn()} onCreated={vi.fn()} />
      </>,
    );
    fireEvent.change(screen.getByTestId('new-session-title'), { target: { value: 'Keep me' } });
    const panel = await screen.findByTestId('execution-disclaimer-panel');
    expect(screen.getByTestId('new-session-modal').contains(panel)).toBe(true);
    expect(screen.queryByTestId('execution-disclaimer-dialog')).toBeNull();
    expect(screen.getByTestId('new-session-submit')).toHaveProperty('disabled', true);
    expect(screen.getByTestId('execution-disclaimer-confirm')).toHaveProperty('disabled', true);

    fireEvent.click(screen.getByTestId('execution-disclaimer-understood'));
    fireEvent.click(screen.getByTestId('execution-disclaimer-confirm'));
    await waitFor(() => { expect(screen.queryByTestId('execution-disclaimer-panel')).toBeNull(); });
    expect(accepted).toEqual([{ text_version: 1 }]);
    expect(screen.getByTestId('new-session-title')).toHaveProperty('value', 'Keep me');
    expect(screen.getByTestId('new-session-submit')).toHaveProperty('disabled', false);
  });

  it.each([
    ['the session client refusal', new Spec002ApiError(409, refusal.detail, refusal.fields), true],
    ['the flow client refusal (body kept as message)', new FlowApiError(409, 'http_error', JSON.stringify(refusal)), true],
    ['another conflict', new Spec002ApiError(409, 'busy', [{ field: 'x', code: 'BUSY', message: 'busy' }]), false],
    ['a validation error', new Spec002ApiError(422, refusal.detail, refusal.fields), false],
    ['a plain error', new Error('offline'), false],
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
