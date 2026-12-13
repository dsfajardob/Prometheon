import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import type {
  AgentProfile,
  CreateAgentProfileRequest,
  DetectedProvider,
  EffortLevel,
  UpdateAgentProfileRequest,
} from '@prometheon/contracts';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { AgentCard, InsideAgentEditor } from './index';

afterEach(() => {
  cleanup();
});

function makeProvidersFixture(): readonly DetectedProvider[] {
  return [
    {
      id: 'ClaudeCode',
      display_name: 'Claude Code',
      binary_name: 'claude',
      installed: true,
      version: '2.1.0',
      resolved_path: '/usr/local/bin/claude',
      catalog_models: [
        {
          id: 'claude-opus-4-6',
          label: 'Claude Opus 4.6',
          supported_efforts: ['Low', 'Medium', 'High', 'Max'],
        },
        {
          id: 'claude-sonnet-4-6',
          label: 'Claude Sonnet 4.6',
          supported_efforts: ['Low', 'Medium', 'High'],
        },
        {
          id: 'claude-haiku-4-5',
          label: 'Claude Haiku 4.5',
          supported_efforts: [],
        },
      ],
    },
    {
      id: 'Antigravity',
      display_name: 'Antigravity',
      binary_name: 'agy',
      installed: true,
      version: '1.4.2',
      resolved_path: '/usr/local/bin/agy',
      catalog_models: [
        {
          id: 'gemini-3.1-pro',
          label: 'Gemini 3.1 Pro',
          supported_efforts: ['Low', 'Medium', 'High', 'Max'],
        },
      ],
    },
  ];
}

function makeRichAgentFixture(
  overrides: Partial<AgentProfile> = {},
): AgentProfile {
  return {
    id: 'agt_01JRICH0000000000000000001',
    project_id: null,
    name: 'Antigravity',
    role: 'Raw Antigravity CLI with its default behavior and no custom prompt',
    avatar_cas_hash: null,
    runtime: {
      runtime_kind: 'cli_harness',
      provider: 'ClaudeCode',
      model: 'claude-opus-4-6',
      effort: 'High',
      system_prompt: '',
      main_prompt: '',
      tools: {
        read: true,
        edit: true,
        shell: true,
        web: true,
        library_item_ids: [],
      },
    },
    output_contract: {
      kind: 'code',
      check_command: null,
    },
    budgets: {
      timeout_secs: 1800,
      max_turns: 100,
      max_consults: 10,
    },
    ui_meta: {
      category: 'Cli',
      archived: false,
      icon_glyph: '*',
      icon_color: 'rose',
      brain_write: false,
      stop_on_repeat: true,
      fallback_models: [],
      fallback_when_judging: false,
      quota_windows: [
        { label: '5 hours', used_percent: 0, reset_note: 'reset since' },
        {
          label: 'Week',
          used_percent: 96,
          reset_note: 'resets in 1 d 11 h · read 1 d 13 h ago',
        },
      ],
    },
    created_at_utc_ms: 1735689600000,
    updated_at_utc_ms: 1735689600000,
    ...overrides,
  };
}

describe('AgentCard redesign & InsideAgentEditor (1440x900 desktop baseline)', () => {
  it('AgentCard renders category badge, Raw CLI pill, shell warning pill, quota bars, list mode, and quick model/effort changes', () => {
    const providers = makeProvidersFixture();
    const agent = makeRichAgentFixture();
    const onSelect = vi.fn<(a: AgentProfile) => void>();
    const onQuickModelChange =
      vi.fn<
        (a: AgentProfile, nextModel: string, nextEffort: EffortLevel | null) => void
      >();

    const { rerender } = render(
      <AgentCard
        agent={agent}
        providers={providers}
        viewMode="cards"
        onSelect={onSelect}
        onQuickModelChange={onQuickModelChange}
      />,
    );

    expect(
      screen.getByTestId(`agent-category-badge-${agent.id}`).textContent,
    ).toBe('>_ CLI');
    expect(
      screen.getByTestId(`agent-raw-cli-badge-${agent.id}`).textContent,
    ).toBe('>_ Raw CLI');
    expect(
      screen.getByTestId(`agent-shell-badge-${agent.id}`).textContent,
    ).toContain('shell');

    const quotaContainer = screen.getByTestId(
      `agent-quota-windows-${agent.id}`,
    );
    expect(quotaContainer.textContent).toContain('5 hours');
    expect(quotaContainer.textContent).toContain('Week');
    expect(quotaContainer.textContent).toContain('96%');

    // Click agent name triggers onSelect
    fireEvent.click(screen.getByRole('button', { name: 'Antigravity' }));
    expect(onSelect).toHaveBeenCalledWith(agent);

    // Quick model select normalizes effort when switching to haiku (no effort support)
    const modelSelect = screen.getByTestId(
      `agent-card-model-select-${agent.id}`,
    );
    fireEvent.change(modelSelect, { target: { value: 'claude-haiku-4-5' } });
    expect(onQuickModelChange).toHaveBeenCalledWith(
      agent,
      'claude-haiku-4-5',
      null,
    );

    // Quick effort select
    const effortSelect = screen.getByTestId(
      `agent-card-effort-select-${agent.id}`,
    );
    fireEvent.change(effortSelect, { target: { value: 'Max' } });
    expect(onQuickModelChange).toHaveBeenCalledWith(
      agent,
      'claude-opus-4-6',
      'Max',
    );

    // List view mode attribute
    rerender(
      <AgentCard
        agent={agent}
        providers={providers}
        viewMode="list"
        onSelect={onSelect}
        onQuickModelChange={onQuickModelChange}
      />,
    );
    expect(
      screen.getByTestId(`agent-card-${agent.id}`).getAttribute('data-view-mode'),
    ).toBe('list');
  });

  it('InsideAgentEditor edits category, icon, fallbacks, prompts, shell warning, brain_write, stop_on_repeat, and submits ui_meta', () => {
    const providers = makeProvidersFixture();
    const agent = makeRichAgentFixture();
    const onSubmit =
      vi.fn<
        (payload: CreateAgentProfileRequest | UpdateAgentProfileRequest) => void
      >();
    const onCancel = vi.fn<() => void>();
    const onDelete = vi.fn<(a: AgentProfile) => void>();

    render(
      <InsideAgentEditor
        agent={agent}
        providers={providers}
        existingAgents={[agent]}
        onSubmit={onSubmit}
        onCancel={onCancel}
        onDelete={onDelete}
      />,
    );

    // Empty prompts notice visible initially
    expect(screen.getByTestId('agent-empty-prompts-notice')).toBeDefined();

    // Shell warning visible initially (agent.runtime.tools.shell = true)
    expect(screen.getByTestId('agent-shell-warning').textContent).toContain(
      'not in a sandbox on any CLI',
    );

    // Choose picture glyph & color
    fireEvent.click(screen.getByTestId('agent-choose-picture-btn'));
    fireEvent.click(screen.getByTestId('agent-glyph-⬡'));
    fireEvent.click(screen.getByTestId('agent-icon-color-emerald'));

    // Change category pill to Dev
    fireEvent.click(screen.getByTestId('agent-category-pill-Dev'));

    // Add fallback chip + custom fallback + Also when it judges
    fireEvent.click(
      screen.getByRole('button', { name: /Claude Haiku 5\.5 \(plan\)/ }),
    );
    fireEvent.click(screen.getByTestId('agent-fallback-add-btn'));
    fireEvent.change(screen.getByTestId('agent-fallback-custom-input'), {
      target: { value: 'local-coder-7b' },
    });
    fireEvent.click(screen.getByTestId('agent-fallback-custom-submit'));
    fireEvent.click(screen.getByLabelText(/Also when it judges/));

    // Enter a prompt -> hides empty prompt notice, Prompt Lab substitutes variables
    const mainPrompt = screen.getByLabelText('Main prompt');
    fireEvent.change(mainPrompt, {
      target: { value: 'Work on {{card.title}} in {{workspace_path}}' },
    });
    expect(screen.queryByTestId('agent-empty-prompts-notice')).toBeNull();

    fireEvent.click(screen.getByTestId('agent-editor-prompt-lab-btn'));
    expect(screen.getByTestId('agent-prompt-lab-panel').textContent).toContain(
      'Work on Auth Middleware in /workspace/prometheon',
    );

    // Toggle Brain write & Archive & Loop guard
    fireEvent.click(screen.getByLabelText(/May write to the Brain/));
    fireEvent.click(screen.getByTestId('agent-stop-on-repeat'));
    fireEvent.click(screen.getByTestId('agent-editor-archive-btn'));
    expect(screen.getByTestId('agent-archived-badge')).toBeDefined();

    // Dry-run Test button
    fireEvent.click(screen.getByTestId('agent-editor-test-btn'));
    expect(screen.getByTestId('agent-editor-test-banner').textContent).toContain(
      'Ready to run',
    );

    // Delete button callback
    fireEvent.click(screen.getByTestId('agent-editor-delete-btn'));
    expect(onDelete).toHaveBeenCalledWith(agent);

    // Submit form
    fireEvent.submit(screen.getByTestId('agent-profile-form'));
    expect(onSubmit).toHaveBeenCalledTimes(1);
    const submitted = onSubmit.mock.calls[0]?.[0];
    expect(submitted).toBeDefined();
    if (submitted !== undefined) {
      expect(submitted.ui_meta).toEqual({
        category: 'Dev',
        archived: true,
        icon_glyph: '⬡',
        icon_color: 'emerald',
        brain_write: true,
        stop_on_repeat: false,
        fallback_models: ['Claude Haiku 5.5 (plan)', 'local-coder-7b'],
        fallback_when_judging: true,
        quota_windows: agent.ui_meta?.quota_windows ?? [],
      });
    }
  });

  it('InsideAgentEditor supports Builder presets and Custom Program (Source File) runtime submission', () => {
    const providers = makeProvidersFixture();
    const onSubmit =
      vi.fn<
        (payload: CreateAgentProfileRequest | UpdateAgentProfileRequest) => void
      >();

    render(
      <InsideAgentEditor
        providers={providers}
        existingAgents={[]}
        onSubmit={onSubmit}
        onCancel={vi.fn<() => void>()}
      />,
    );

    // Apply Builder preset
    fireEvent.click(screen.getByTestId('agent-editor-builder-btn'));
    fireEvent.click(screen.getByTestId('agent-builder-preset-qa-reviewer'));
    const nameInput = screen.getByLabelText(/^Name/);
    expect(nameInput instanceof HTMLInputElement).toBe(true);
    if (nameInput instanceof HTMLInputElement) {
      expect(nameInput.value).toBe('QA Reviewer');
    }

    // Switch to Custom Program (Source File)
    fireEvent.click(screen.getByTestId('agent-kind-custom-program'));
    fireEvent.change(screen.getByLabelText('Source File Path'), {
      target: { value: 'workers/langgraph_qa.py' },
    });
    fireEvent.change(screen.getByLabelText('Recognized Framework'), {
      target: { value: 'LangGraph' },
    });
    fireEvent.click(screen.getByLabelText('I have read this code, enable'));

    fireEvent.submit(screen.getByTestId('agent-profile-form'));
    expect(onSubmit).toHaveBeenCalledTimes(1);
    const payload = onSubmit.mock.calls[0]?.[0];
    expect(payload?.runtime).toEqual({
      runtime_kind: 'custom_program',
      source_path: 'workers/langgraph_qa.py',
      approved_hash: null,
      recognized_framework: 'LangGraph',
      enabled: true,
    });
  });
});
