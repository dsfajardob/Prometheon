import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import type {
  AgentProfile,
  AssetWorkerConfig,
  BrowseDirectoryResponse,
  CreateAgentProfileRequest,
  HarnessOverview,
  UpdateAgentProfileRequest,
} from '@prometheon/contracts';
import { AgentProfileForm } from '../AgentProfileForm';
import type { AssetFolderHost } from '../AssetWorkerFormSection';

type Payload = CreateAgentProfileRequest | UpdateAgentProfileRequest;

const HARNESSES: readonly HarnessOverview[] = [{
  descriptor: {
    harness_id: 'ClaudeCode', harness_class: 'ClaudeCodeHarness', display_name: 'Claude Code', binary_name: 'claude',
    capabilities: { asset_generation: false }, commands: [], models: [{ id: 'model-a', label: 'Model A', efforts: [] }],
  },
  detection: { harness_id: 'ClaudeCode', installed: true, version: '1.0.0', resolved_path: '/usr/local/bin/claude', login: 'unknown' },
}];

const SAVED_BLOCK: AssetWorkerConfig = { ways: ['template', 'by_hand'], output_path: 'art/ui', max_tries: 5, candidate_count: 2, watch_folder: 'inbox' };

const SAVED_WORKER: AgentProfile = {
  id: 'agt_asset_01', project_id: null, name: 'Icon maker', role: 'Makes icons', avatar_cas_hash: null,
  runtime: {
    runtime_kind: 'cli_harness', provider: 'ClaudeCode', model: 'model-a', effort: null, system_prompt: '', main_prompt: '{{brief}}',
    tools: { read: true, edit: true, shell: false, web: false, library_item_ids: [] }, asset_worker: SAVED_BLOCK,
  },
  output_contract: { kind: 'asset', accepted_mimes: [] },
  budgets: { timeout_secs: 300, max_turns: null, max_consults: null },
  created_at_utc_ms: 1, updated_at_utc_ms: 2,
};

function browse(path?: string): Promise<BrowseDirectoryResponse> {
  return Promise.resolve({
    current_path: path ?? '/work/proj', parent_path: '/work', is_writable_on_disk: true, git_branch: null, shortcuts: [],
    entries: [
      { name: 'inbox', path: '/work/proj/inbox', is_writable_on_disk: true, git_branch: null, is_hidden: false },
      { name: 'pics', path: '/elsewhere/pics', is_writable_on_disk: true, git_branch: null, is_hidden: false },
    ],
  });
}

function renderForm(opts: { agent?: AgentProfile; host?: AssetFolderHost } = {}): ReturnType<typeof vi.fn<(p: Payload) => void>> {
  const onSubmit = vi.fn<(p: Payload) => void>();
  render(
    <AgentProfileForm
      harnesses={HARNESSES} existingAgents={[]} onSubmit={onSubmit} onCancel={vi.fn<() => void>()}
      {...(opts.agent !== undefined ? { initialAgent: opts.agent } : {})}
      {...(opts.host !== undefined ? { assetFolderHost: opts.host } : {})}
    />,
  );
  return onSubmit;
}

function submitButton(): HTMLButtonElement {
  const button = screen.getByTestId('agent-form-submit');
  if (!(button instanceof HTMLButtonElement)) throw new Error('no submit button');
  return button;
}

function fieldValue(testId: string): string {
  const field = screen.getByTestId(testId);
  return field instanceof HTMLInputElement || field instanceof HTMLSelectElement ? field.value : '';
}

function fillIdentity(): void {
  fireEvent.change(screen.getByLabelText(/^Name/), { target: { value: 'Banner maker' } });
  fireEvent.change(screen.getByLabelText(/^Role description/), { target: { value: 'Makes banners' } });
}

afterEach(() => { cleanup(); });

describe('the agent form for an asset worker', () => {
  it.each([
    { host: undefined, folder: 'assets' },
    { host: { projectRoot: '/work/proj', assetSubdir: 'media/art', onBrowse: browse }, folder: 'media/art' },
    { host: { projectRoot: '/work/proj', assetSubdir: '.', onBrowse: browse }, folder: 'assets' },
  ])('offers three kinds; Asset worker proposes $folder, 3 tries and 1 candidate', ({ host, folder }) => {
    renderForm(host !== undefined ? { host } : {});
    expect(['CLI agent', 'Custom program', 'Asset worker'].map((label) => screen.getByRole('radio', { name: label }).hasAttribute('disabled'))).toEqual([false, false, false]);
    expect(screen.queryByTestId('asset-worker-section')).toBeNull();
    fireEvent.click(screen.getByTestId('agent-kind-asset-worker'));
    expect(screen.getByRole('heading', { name: 'Assets' })).toBeDefined();
    expect(['asset-output-path', 'asset-max-tries', 'asset-candidates'].map(fieldValue)).toEqual([folder, '3', '1']);
  });

  it('shows the kind of a saved agent and lets nobody change it', () => {
    renderForm({ agent: SAVED_WORKER });
    const kinds = ['agent-kind-cli-harness', 'agent-kind-custom-program', 'agent-kind-asset-worker'].map((id) => screen.getByTestId(id));
    expect(kinds.map((kind) => [kind.hasAttribute('disabled'), kind.getAttribute('aria-checked')])).toEqual([[true, 'false'], [true, 'false'], [true, 'true']]);
    fireEvent.click(screen.getByTestId('agent-kind-cli-harness'));
    expect(screen.getByTestId('asset-worker-section')).toBeDefined();
    expect(screen.getByTestId('agent-kind-fixed-hint').textContent).toContain('Fixed once the agent is saved');
  });

  it('shows a way the CLI cannot do as off with its reason, and keeps Save off with no way chosen', () => {
    renderForm();
    fillIdentity();
    fireEvent.click(screen.getByTestId('agent-kind-asset-worker'));
    for (const [way, reason] of [['picture', 'This CLI cannot make pictures itself.'], ['tool', 'No tool from the Library is on.']] as const) {
      expect(screen.getByTestId(`asset-way-${way}`).hasAttribute('disabled')).toBe(true);
      expect(screen.getByTestId(`asset-way-${way}-reason`).textContent).toBe(reason);
    }
    expect(submitButton().disabled).toBe(true);
    expect(screen.getByTestId('asset-ways-error').textContent).toBe('Choose at least one way.');
    fireEvent.click(screen.getByTestId('asset-way-template'));
    expect(submitButton().disabled).toBe(false);
    expect(screen.queryByTestId('asset-ways-error')).toBeNull();
  });

  it.each([
    { pick: 'inbox', watched: 'inbox', refusal: null },
    { pick: 'pics', watched: null, refusal: 'Choose a folder inside the project.' },
  ])('picks the watched folder inside the project: $pick', async ({ pick, watched, refusal }) => {
    const onBrowse = vi.fn(browse);
    const onSubmit = renderForm({ host: { projectRoot: '/work/proj', onBrowse } });
    fillIdentity();
    fireEvent.click(screen.getByTestId('agent-kind-asset-worker'));
    fireEvent.click(screen.getByTestId('asset-way-by_hand'));
    fireEvent.click(screen.getByText('Watch a folder for my pictures'));
    fireEvent.click(await screen.findByText(pick));
    expect(onBrowse).toHaveBeenCalledWith('/work/proj', false);
    fireEvent.click(screen.getByTestId('folder-picker-confirm'));
    expect(screen.queryByTestId('asset-watch-folder-error')?.textContent ?? null).toBe(refusal);
    fireEvent.submit(screen.getByTestId('agent-profile-form'));
    const runtime = onSubmit.mock.calls[0]?.[0].runtime;
    expect(runtime?.runtime_kind === 'cli_harness' ? (runtime.asset_worker?.watch_folder ?? null) : 'not a CLI agent').toBe(watched);
  });

  it('has no password input and no field about a key, token or secret', () => {
    renderForm({ agent: SAVED_WORKER, host: { projectRoot: '/work/proj', onBrowse: browse } });
    const section = screen.getByTestId('asset-worker-section');
    expect(section.querySelectorAll('input[type="password"]').length).toBe(0);
    const words = [...section.querySelectorAll('input, select, textarea, label, legend')].flatMap((el) => [el.getAttribute('name') ?? '', el.getAttribute('id') ?? '', el.textContent]);
    expect(words.filter((word) => /key|token|secret/i.test(word))).toEqual([]);
  });

  it('sends the block on save, and sends it unchanged when only the name changed', () => {
    const created = renderForm();
    fillIdentity();
    fireEvent.click(screen.getByTestId('agent-kind-asset-worker'));
    fireEvent.click(screen.getByTestId('asset-way-template'));
    fireEvent.submit(screen.getByTestId('agent-profile-form'));
    expect(created.mock.calls[0]?.[0]).toMatchObject({
      runtime: { runtime_kind: 'cli_harness', asset_worker: { ways: ['template'], output_path: 'assets', max_tries: 3, candidate_count: 1 } },
      output_contract: { kind: 'asset' },
    });
    cleanup();
    const updated = renderForm({ agent: SAVED_WORKER });
    fireEvent.change(screen.getByLabelText(/^Name/), { target: { value: 'Icon maker 2' } });
    fireEvent.submit(screen.getByTestId('agent-profile-form'));
    const payload = updated.mock.calls[0]?.[0];
    expect(payload?.name).toBe('Icon maker 2');
    expect(payload?.runtime).toEqual(SAVED_WORKER.runtime);
  });
});
