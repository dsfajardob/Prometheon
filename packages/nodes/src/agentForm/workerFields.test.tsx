import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import type {
  AgentId,
  AgentProfile,
  CreateAgentProfileRequest,
  HarnessCapabilities,
  HarnessOverview,
  UpdateAgentProfileRequest,
} from '@prometheon/contracts';
import { AgentCard } from '../AgentCard';
import { AgentProfileForm } from '../AgentProfileForm';

const EMPTY_CAPS: HarnessCapabilities = {
  structured_stream: true,
  system_prompt: true,
  resume: true,
  fork: false,
  reasoning_stream: false,
  mcp: false,
  sub_agents: false,
  plan_windows: false,
  list_models: false,
  asset_generation: false,
  reasoning: false,
  session_resume: false,
  session_fork: false,
  cost_reporting: false,
  web_tools: false,
  permission_rules: false,
  local_model_server: false,
};

const HARNESSES: readonly HarnessOverview[] = [
  {
    descriptor: {
      harness_id: 'ClaudeCode',
      harness_class: 'ClaudeCodeHarness',
      display_name: 'Claude Code',
      binary_name: 'claude',
      capabilities: EMPTY_CAPS,
      commands: [],
      models: [
        {
          id: 'claude-sonnet-4-6',
          label: 'Claude Sonnet 4.6',
          efforts: ['Low', 'Medium', 'High'],
        },
      ],
    },
    detection: {
      harness_id: 'ClaudeCode',
      installed: true,
      version: '2.1.12',
      resolved_path: '/usr/local/bin/claude',
      login: 'unknown',
    },
  },
];

function makeAgent(overrides: Partial<AgentProfile> = {}): AgentProfile {
  return {
    id: 'agt_worker_01',
    project_id: null,
    name: 'Data Analyst',
    role: 'Extracts typed metrics',
    avatar_cas_hash: null,
    runtime: {
      runtime_kind: 'cli_harness',
      provider: 'ClaudeCode',
      model: 'claude-sonnet-4-6',
      effort: 'Medium',
      system_prompt: 'Be concise.',
      main_prompt: '{{brief}}',
      tools: {
        read: true,
        edit: false,
        shell: false,
        web: false,
        library_item_ids: [],
      },
    },
    output_contract: {
      kind: 'data',
      json_schema: null,
      fields: [
        {
          name: 'score',
          field_type: 'number',
          required: true,
          description: 'Quality score',
        },
      ],
    },
    budgets: { timeout_secs: 300, max_turns: 10, max_consults: 2 },
    ui_meta: {
      category: 'Research',
      archived: false,
      icon_glyph: null,
      icon_color: 'blue',
      brain_write: false,
      stop_on_repeat: true,
      fallback_models: [],
      fallback_when_judging: false,
      quota_windows: [],
      context_mode: 'fresh',
      env_names: ['NODE_ENV'],
      avatar_file: null,
    },
    created_at_utc_ms: 1700000000000,
    updated_at_utc_ms: 1700000000000,
    ...overrides,
  };
}

describe('WORKER-03 agent profile v2 fields & avatar (1440x900)', () => {
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { writable: true, value: 900 });
  });

  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  it('maps 409/422 server errors inline for name, env_names[0], and output_contract.fields[0]', () => {
    const agent = makeAgent();
    render(
      <AgentProfileForm
        initialAgent={agent}
        harnesses={HARNESSES}
        existingAgents={[agent]}
        serverErrors={{
          name: '409: Agent name already exists',
          'env_names[0]': '422: Invalid environment variable name',
          'output_contract.fields[0].name': '422: Reserved data field name',
          'output_contract.fields[0].description': '422: Must be a single line',
        }}
        onSubmit={vi.fn()}
        onCancel={vi.fn()}
      />,
    );

    expect(screen.getByText('409: Agent name already exists')).toBeDefined();
    expect(screen.getByText('422: Invalid environment variable name')).toBeDefined();
    expect(screen.getByText('422: Reserved data field name')).toBeDefined();
    expect(screen.getByText('422: Must be a single line')).toBeDefined();
    expect(screen.queryByTestId('agent-form-error-banner')).toBeNull();
  });

  it('enforces names-only env_names chips with zero password/value inputs, edits context_mode & Data fields', () => {
    const agent = makeAgent();
    const onSubmit =
      vi.fn<(payload: CreateAgentProfileRequest | UpdateAgentProfileRequest) => void>();

    const { container } = render(
      <AgentProfileForm
        initialAgent={agent}
        harnesses={HARNESSES}
        existingAgents={[agent]}
        onSubmit={onSubmit}
        onCancel={vi.fn()}
      />,
    );

    // HC2: Zero password inputs in the entire form.
    expect(container.querySelectorAll('input[type="password"]').length).toBe(0);

    // Run section groups Context mode and Environment variables without counters.
    const runSection = screen.getByTestId('agent-run-section');
    expect(runSection.querySelector('h2')?.textContent).toBe('Run');
    expect(runSection.contains(screen.getByTestId('agent-context-mode'))).toBe(true);
    expect(runSection.contains(screen.getByTestId('agent-env-names-field'))).toBe(true);
    expect(screen.getByTestId('agent-env-names-field').textContent).not.toMatch(/\b1\b/);
    // Data fields editor has no counter and uses shared Select with chevron.
    const dataFieldsEditor = screen.getByTestId('data-fields-editor');
    expect(dataFieldsEditor.textContent).not.toMatch(/\b1\b/);
    expect(
      screen.getByTestId('data-field-type-0').parentElement?.querySelector('svg'),
    ).not.toBeNull();

    // Reject KEY=value and case-insensitive duplicates; accept valid name.
    const envInput = screen.getByTestId('agent-env-name-input');
    fireEvent.change(envInput, { target: { value: 'SECRET=123' } });
    fireEvent.click(screen.getByTestId('agent-env-name-add-btn'));
    expect(screen.getByText(/variable name only/i)).toBeDefined();

    fireEvent.change(envInput, { target: { value: 'node_env' } });
    fireEvent.click(screen.getByTestId('agent-env-name-add-btn'));
    expect(screen.getByText(/already listed/i)).toBeDefined();

    fireEvent.change(envInput, { target: { value: 'RUST_LOG' } });
    fireEvent.click(screen.getByTestId('agent-env-name-add-btn'));
    expect(screen.getByTestId('env-name-chip-RUST_LOG')).toBeDefined();

    // Switch context_mode to resume and add a second data field.
    fireEvent.click(screen.getByTestId('agent-context-mode-resume'));
    fireEvent.click(screen.getByTestId('data-field-add-btn'));
    fireEvent.change(screen.getByTestId('data-field-name-1'), {
      target: { value: 'passed' },
    });
    fireEvent.change(screen.getByTestId('data-field-type-1'), {
      target: { value: 'yes_no' },
    });
    fireEvent.change(screen.getByTestId('data-field-description-1'), {
      target: { value: 'Whether checks passed' },
    });

    fireEvent.submit(screen.getByTestId('agent-profile-form'));
    expect(onSubmit).toHaveBeenCalledTimes(1);
    const submitted = onSubmit.mock.calls[0]?.[0];
    expect(submitted?.ui_meta?.context_mode).toBe('resume');
    expect(submitted?.ui_meta?.env_names).toEqual(['NODE_ENV', 'RUST_LOG']);
    expect(submitted?.output_contract).toEqual({
      kind: 'data',
      json_schema: null,
      fields: [
        {
          name: 'score',
          field_type: 'number',
          required: true,
          description: 'Quality score',
        },
        {
          name: 'passed',
          field_type: 'yes_no',
          required: true,
          description: 'Whether checks passed',
        },
      ],
    });
  });

  it('reopening a saved agent preserves env_names, context_mode, and data fields', () => {
    const base = makeAgent();
    if (base.ui_meta == null) throw new Error('Expected ui_meta');
    const saved = makeAgent({
      output_contract: {
        kind: 'data',
        json_schema: null,
        fields: [
          { name: 'score', field_type: 'number', required: true, description: 'Quality score' },
          { name: 'summary', field_type: 'text', required: false, description: 'Short summary' },
        ],
      },
      ui_meta: { ...base.ui_meta, context_mode: 'resume', env_names: ['NODE_ENV', 'RUST_LOG'] },
    });

    render(<AgentProfileForm initialAgent={saved} harnesses={HARNESSES} existingAgents={[saved]} onSubmit={vi.fn()} onCancel={vi.fn()} />);
    expect(screen.getByTestId('env-name-chip-NODE_ENV')).toBeDefined();
    expect(screen.getByTestId('env-name-chip-RUST_LOG')).toBeDefined();
    expect(screen.getByTestId('data-field-name-0').getAttribute('value')).toBe('score');
    expect(screen.getByTestId('data-field-name-1').getAttribute('value')).toBe('summary');
  });

  it('uploads and removes avatar without calling fetch, uses daemon avatar_file and versioned URL, and falls back to identicon', async () => {
    const fetchSpy = vi.fn<typeof fetch>();
    vi.stubGlobal('fetch', fetchSpy);

    const baseAgent = makeAgent();
    if (baseAgent.ui_meta == null) throw new Error('Expected ui_meta');
    const withAvatar = makeAgent({
      updated_at_utc_ms: 1700000009999,
      ui_meta: { ...baseAgent.ui_meta, avatar_file: 'agt_worker_01.avatar.png' },
    });
    const onUploadAvatar = vi.fn<(id: AgentId, file: File) => Promise<AgentProfile | null>>().mockResolvedValue(withAvatar);
    const onDeleteAvatar = vi.fn<(id: AgentId) => Promise<boolean>>().mockResolvedValue(true);
    const resolveAvatarUrl = (id: AgentId, v: number): string => `http://127.0.0.1:4321/api/agents/${id}/avatar?v=${String(v)}`;
    const onSubmit = vi.fn<(payload: CreateAgentProfileRequest | UpdateAgentProfileRequest) => void>();

    render(
      <AgentProfileForm
        initialAgent={baseAgent} harnesses={HARNESSES} existingAgents={[baseAgent]}
        resolveAvatarUrl={resolveAvatarUrl} onUploadAvatar={onUploadAvatar} onDeleteAvatar={onDeleteAvatar}
        onSubmit={onSubmit} onCancel={vi.fn()}
      />,
    );

    const pngFile = new File([new Uint8Array([0x89, 0x50, 0x4e, 0x47])], 'local-pic.png', { type: 'image/png' });
    fireEvent.change(screen.getByTestId('agent-avatar-file-input'), { target: { files: [pngFile] } });

    await waitFor(() => { expect(onUploadAvatar).toHaveBeenCalledWith('agt_worker_01', pngFile); });
    const previewImg = screen.getByTestId('agent-identity-icon-preview');
    expect(previewImg.tagName).toBe('IMG');
    expect(previewImg.getAttribute('src')).toBe('http://127.0.0.1:4321/api/agents/agt_worker_01/avatar?v=1700000009999');

    fireEvent.submit(screen.getByTestId('agent-profile-form'));
    expect(onSubmit.mock.calls[0]?.[0]?.ui_meta?.avatar_file).toBe('agt_worker_01.avatar.png');

    // Open Picture popover, check actions, and remove picture.
    const pictureTrigger = screen.getByRole('button', { name: 'Picture' });
    fireEvent.click(pictureTrigger);
    expect(screen.getByTestId('agent-avatar-upload-btn')).toBeDefined();
    expect(screen.getByTestId('agent-avatar-icon-color-btn')).toBeDefined();
    expect(document.activeElement).toBe(screen.getByTestId('agent-avatar-upload-btn'));

    // Switch to Icon and colour inside popover, then Escape returns focus to trigger.
    fireEvent.click(screen.getByTestId('agent-avatar-icon-color-btn'));
    expect(screen.getByTestId('agent-glyph-⬡')).toBeDefined();
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(screen.queryByTestId('agent-picture-picker')).toBeNull();
    expect(document.activeElement).toBe(pictureTrigger);

    // Reopen popover and click Remove picture.
    fireEvent.click(pictureTrigger);
    fireEvent.click(screen.getByTestId('agent-avatar-remove-btn'));
    await waitFor(() => { expect(onDeleteAvatar).toHaveBeenCalledWith('agt_worker_01'); });
    expect(screen.getByTestId('agent-identity-icon-preview').tagName).not.toBe('IMG');

    // Remove picture is hidden when no picture is set.
    fireEvent.click(pictureTrigger);
    expect(screen.queryByTestId('agent-avatar-remove-btn')).toBeNull();
    fireEvent.keyDown(window, { key: 'Escape' });

    cleanup();
    const { rerender } = render(<AgentCard agent={withAvatar} harnesses={HARNESSES} avatarUrl={resolveAvatarUrl(withAvatar.id, withAvatar.updated_at_utc_ms)} />);
    const cardAvatar = screen.getByTestId('agent-avatar-agt_worker_01');
    expect(cardAvatar.tagName).toBe('IMG');
    expect(cardAvatar.getAttribute('src')).toBe('http://127.0.0.1:4321/api/agents/agt_worker_01/avatar?v=1700000009999');
    fireEvent.error(cardAvatar);
    expect(screen.getByTestId('agent-avatar-agt_worker_01').tagName).not.toBe('IMG');
    rerender(<AgentCard agent={withAvatar} harnesses={HARNESSES} />);
    expect(screen.getByTestId('agent-avatar-agt_worker_01').tagName).not.toBe('IMG');
    rerender(<AgentCard agent={baseAgent} harnesses={HARNESSES} />);
    expect(screen.getByTestId('agent-avatar-agt_worker_01').tagName).not.toBe('IMG');
    expect(fetchSpy).not.toHaveBeenCalled();
  });
});
