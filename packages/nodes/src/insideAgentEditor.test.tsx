import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from '@testing-library/react';
import type {
  AgentConfigFileDocument,
  AgentProfile,
  CreateAgentProfileRequest,
  EffortId,
  HarnessCapabilities,
  HarnessCommandReport,
  HarnessId,
  HarnessOverview,
  InvocationPreview,
  InvocationPreviewRequest,
  RunHarnessCommandRequest,
  UpdateAgentProfileRequest,
} from '@prometheon/contracts';
import { afterEach, describe, expect, it, vi } from 'vitest';
import {
  AgentCard,
  InsideAgentEditor,
} from './index';

afterEach(() => {
  cleanup();
});

const EMPTY_CAPABILITIES: HarnessCapabilities = {
  structured_stream: false,
  system_prompt: false,
  resume: false,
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

function makeHarnessesFixture(): readonly HarnessOverview[] {
  return [
    {
      descriptor: {
        harness_id: 'ClaudeCode',
        harness_class: 'ClaudeCodeHarness',
        display_name: 'Claude Code',
        binary_name: 'claude',
        capabilities: EMPTY_CAPABILITIES,
        commands: [],
        models: [
          {
            id: 'claude-opus-4-6',
            label: 'Claude Opus 4.6',
            efforts: ['Low', 'Medium', 'High', 'Max'],
          },
          {
            id: 'claude-sonnet-4-6',
            label: 'Claude Sonnet 4.6',
            efforts: ['Low', 'Medium', 'High'],
          },
          {
            id: 'claude-haiku-4-5',
            label: 'Claude Haiku 4.5',
            efforts: [],
          },
        ],
      },
      detection: {
        harness_id: 'ClaudeCode',
        installed: true,
        version: '2.1.0',
        resolved_path: '/usr/local/bin/claude',
        login: 'unknown',
      },
    },
    {
      descriptor: {
        harness_id: 'Antigravity',
        harness_class: 'AntigravityHarness',
        display_name: 'Antigravity',
        binary_name: 'agy',
        capabilities: EMPTY_CAPABILITIES,
        commands: [],
        models: [
          {
            id: 'gemini-3.1-pro',
            label: 'Gemini 3.1 Pro',
            efforts: ['Low', 'Medium', 'High', 'Max'],
          },
        ],
      },
      detection: {
        harness_id: 'Antigravity',
        installed: true,
        version: '1.4.2',
        resolved_path: '/usr/local/bin/agy',
        login: 'unknown',
      },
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
    const harnesses = makeHarnessesFixture();
    const agent = makeRichAgentFixture();
    const onSelect = vi.fn<(a: AgentProfile) => void>();
    const onQuickModelChange =
      vi.fn<
        (a: AgentProfile, nextModel: string, nextEffort: EffortId | null) => void
      >();

    const { rerender } = render(
      <AgentCard
        agent={agent}
        harnesses={harnesses}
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
    ).toBe('Raw CLI');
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
        harnesses={harnesses}
        viewMode="list"
        onSelect={onSelect}
        onQuickModelChange={onQuickModelChange}
      />,
    );
    expect(
      screen.getByTestId(`agent-card-${agent.id}`).getAttribute('data-view-mode'),
    ).toBe('list');
  });

  it('InsideAgentEditor edits category, icon, fallbacks, prompts, shell warning, stop_on_repeat, and submits ui_meta', () => {
    const harnesses = makeHarnessesFixture();
    const agent = makeRichAgentFixture();
    const onSubmit =
      vi.fn<
        (payload: CreateAgentProfileRequest | UpdateAgentProfileRequest) => void
      >();
    const onCancel = vi.fn<() => void>();
    const onDelete = vi.fn<(a: AgentProfile) => void>();
    const onTestAgent = vi.fn<(a: AgentProfile) => void>();

    render(
      <InsideAgentEditor
        agent={agent}
        harnesses={harnesses}
        existingAgents={[agent]}
        onSubmit={onSubmit}
        onCancel={onCancel}
        onTestAgent={onTestAgent}
        onDelete={onDelete}
      />,
    );

    // Empty prompts notice visible initially
    expect(screen.getByTestId('agent-empty-prompts-notice')).toBeDefined();

    // Shell warning visible initially (agent.runtime.tools.shell = true)
    expect(screen.getByTestId('agent-shell-warning').textContent).toContain(
      'not in a sandbox on any CLI',
    );

    // Choose picture glyph & color via single Picture popover
    fireEvent.click(screen.getByTestId('agent-picture-trigger'));
    fireEvent.click(screen.getByTestId('agent-avatar-icon-color-btn'));
    fireEvent.click(screen.getByTestId('agent-glyph-⬡'));
    fireEvent.click(screen.getByTestId('agent-icon-color-emerald'));

    // Change category pill to Dev
    fireEvent.click(screen.getByTestId('agent-category-pill-Dev'));

    // Add fallback chip (active provider only, adds model id) + custom fallback + Also when it judges
    expect(screen.queryByRole('button', { name: /Gemini 3\.1 Pro/ })).toBeNull();
    fireEvent.click(
      screen.getByRole('button', { name: /Claude Haiku 4\.5/ }),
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

    fireEvent.click(screen.getByTestId('agent-editor-more-actions'));
    fireEvent.click(screen.getByTestId('agent-editor-prompt-lab-btn'));
    expect(screen.getByTestId('agent-prompt-lab-panel').textContent).toContain(
      'Work on Auth Middleware in /workspace/prometheon',
    );

    // No unwired Brain write control; Archive & Loop guard
    expect(screen.queryByLabelText(/May write to the Brain/)).toBeNull();
    fireEvent.click(screen.getByTestId('agent-loop-guard-enabled'));
    expect(screen.queryByTestId('agent-loop-guard-threshold')).toBeNull();
    fireEvent.click(screen.getByTestId('agent-editor-more-actions'));
    fireEvent.click(screen.getByTestId('agent-editor-archive-btn'));
    expect(screen.getByTestId('agent-archived-badge')).toBeDefined();

    // Saved agent Test button triggers onTestAgent without old dry-run banner
    fireEvent.click(screen.getByTestId('agent-editor-test-btn'));
    expect(onTestAgent).toHaveBeenCalledWith(agent);
    expect(screen.queryByTestId('agent-editor-test-banner')).toBeNull();

    // Delete button callback
    fireEvent.click(screen.getByTestId('agent-editor-more-actions'));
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
        brain_write: false,
        stop_on_repeat: true,
        fallback_models: ['claude-haiku-4-5', 'local-coder-7b'],
        fallback_when_judging: true,
        quota_windows: agent.ui_meta?.quota_windows ?? [],
      });
      expect(submitted.loop_guard).toEqual({ enabled: false, repeat_threshold: 6 });
    }
  });

  it('InsideAgentEditor supports Builder presets and Custom Program (Source File) runtime submission', () => {
    const harnesses = makeHarnessesFixture();
    const onSubmit =
      vi.fn<
        (payload: CreateAgentProfileRequest | UpdateAgentProfileRequest) => void
      >();

    const qaTemplate = makeRichAgentFixture({
      id: 'agt_tpl_qa',
      name: 'QA Reviewer',
      role: 'Verifies implementations and emits verdicts',
      output_contract: { kind: 'verdict' },
    });

    render(
      <InsideAgentEditor
        harnesses={harnesses}
        existingAgents={[]}
        templateAgents={[qaTemplate]}
        onSubmit={onSubmit}
        onCancel={vi.fn<() => void>()}
      />,
    );

    // Apply definition-backed role template
    fireEvent.click(screen.getByTestId('agent-editor-more-actions'));
    fireEvent.click(screen.getByTestId('agent-editor-builder-btn'));
    fireEvent.click(screen.getByTestId('agent-builder-preset-agt_tpl_qa'));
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

  it('InsideAgentEditor renders personalized CLI harness commands, executes /status, /usage & /nano-banana, toggles Config JSON, and shows structured Cards notice', async () => {
    const baseHarnesses = makeHarnessesFixture();
    const nanoArtist = makeRichAgentFixture({
      id: 'agt_01JNANOBANANA0000000000001',
      name: 'Nano Banana Artist',
      role: 'Visual & Asset Artist',
      runtime: {
        runtime_kind: 'cli_harness',
        provider: 'Antigravity',
        model: 'gemini-3.1-pro',
        effort: 'High',
        system_prompt: 'Create high-craft visual assets.',
        main_prompt: 'Generate asset for {{brief}}.',
        tools: {
          read: true,
          edit: true,
          shell: false,
          web: true,
          library_item_ids: [],
        },
      },
      output_contract: {
        kind: 'asset',
        accepted_mimes: ['image/png', 'model/gltf-binary'],
      },
      ui_meta: {
        category: 'Artist',
        archived: false,
        icon_glyph: '*',
        icon_color: 'amber',
        brain_write: false,
        stop_on_repeat: true,
        fallback_models: [],
        fallback_when_judging: false,
        quota_windows: [],
        backing_kind: 'ConfigFile',
        harness_class: 'AntigravityHarness',
        config_file_path: 'agents/agt_01JNANOBANANA0000000000001.json',
        capabilities: ['nano-banana'],
      },
    });

    const configDoc: AgentConfigFileDocument = {
      agent_id: nanoArtist.id,
      backing_kind: 'ConfigFile',
      harness_class: 'AntigravityHarness',
      file_path: 'agents/agt_01JNANOBANANA0000000000001.json',
      config: null,
      raw_json: JSON.stringify(
        {
          schema_version: 1,
          harness_class: 'AntigravityHarness',
          capabilities: ['nano-banana'],
        },
        null,
        2,
      ),
    };

    let doctorSignaled = false;
    const onExecuteHarnessCommand = vi.fn<
      (
        harnessId: HarnessId,
        req: RunHarnessCommandRequest,
      ) => Promise<HarnessCommandReport>
    >(async (harnessId, req) => {
      if (req.command === '/doctor') {
        const signaled = doctorSignaled;
        doctorSignaled = true;
        return {
          harness_id: harnessId,
          command: req.command,
          invoked: 'agy doctor',
          exit_code: null,
          timed_out: !signaled,
          executed_at_utc_ms: 1735689600000,
          sections: [],
          raw: `Live output for ${req.command}`,
        };
      }
      return {
        harness_id: harnessId,
        command: req.command,
        invoked: 'agy usage',
        exit_code: 0,
        timed_out: false,
        executed_at_utc_ms: 1735689600000,
        sections: [],
        raw: `Live output for ${req.command}`,
      };
    });

    const harnesses: readonly HarnessOverview[] = baseHarnesses.map((entry) =>
      entry.descriptor.harness_id === 'Antigravity'
        ? {
            ...entry,
            descriptor: {
              ...entry.descriptor,
              commands: [
                {
                  command: '/status',
                  label: 'Session & Quota Status',
                  description: 'Inspect active Antigravity workspace status.',
                  cli_args_preview: '/status',
                },
                {
                  command: '/usage',
                  label: 'Usage & Rolling Windows',
                  description: 'Show Antigravity usage windows.',
                  cli_args_preview: 'agy usage',
                  args: ['usage'],
                },
                {
                  command: '/doctor',
                  label: 'Hanging Check',
                  description: 'Simulates a timed-out subcommand.',
                  cli_args_preview: 'agy doctor',
                  args: ['doctor'],
                },
                {
                  command: '/nano-banana',
                  label: 'Nano Banana Asset Gen',
                  description: 'Generate visual assets via Nano Banana.',
                  cli_args_preview: '/nano-banana',
                },
              ],
            },
          }
        : entry,
    );

    const { rerender } = render(
      <InsideAgentEditor
        agent={nanoArtist}
        harnesses={harnesses}
        existingAgents={[nanoArtist]}
        configDocument={configDoc}
        onExecuteHarnessCommand={onExecuteHarnessCommand}
        onSubmit={vi.fn<
          (payload: CreateAgentProfileRequest | UpdateAgentProfileRequest) => void
        >()}
        onCancel={vi.fn<() => void>()}
      />,
    );

    const panel = screen.getByTestId('agent-personalized-commands');
    expect(panel.textContent).toContain('AntigravityHarness (agy)');
    expect(panel.textContent).toContain('Config File -> AntigravityHarness');
    expect(panel.textContent).toContain(
      'agents/agt_01JNANOBANANA0000000000001.json',
    );

    // Toggle declarative Config JSON preview
    expect(screen.queryByTestId('agent-config-json-preview')).toBeNull();
    fireEvent.click(screen.getByTestId('agent-toggle-config-json'));
    const jsonPreview = screen.getByTestId('agent-config-json-preview');
    expect(jsonPreview.textContent).toContain('"AntigravityHarness"');
    expect(jsonPreview.textContent).toContain('"nano-banana"');

    // Commands without args show as descriptions with no Run button
    expect(panel.textContent).not.toContain('Live host CLI');
    expect(screen.queryByTestId('harness-cmd-/status')).toBeNull();
    expect(screen.queryByTestId('harness-cmd-/nano-banana')).toBeNull();
    expect(screen.getByTestId('harness-cmd-info-/status').textContent).toContain(
      'Inspect active Antigravity workspace status.',
    );
    expect(
      screen.getByTestId('harness-cmd-info-/nano-banana').textContent,
    ).toContain('Interactive session only');

    expect(screen.getByTestId('harness-cmd-/usage')).toBeDefined();
    fireEvent.click(screen.getByTestId('harness-cmd-/usage'));
    await waitFor(() => {
      const outputText =
        screen.getByTestId('harness-command-output').textContent ?? '';
      expect(outputText).not.toContain('Live host CLI');
      expect(outputText).toContain('agy usage');
      expect(outputText).toContain('exit 0');
      expect(outputText).toContain('Live output for /usage');
    });
    expect(onExecuteHarnessCommand).toHaveBeenCalledWith('Antigravity', {
      command: '/usage',
    });

    fireEvent.click(screen.getByTestId('harness-cmd-/doctor'));
    await waitFor(() => {
      const outputText =
        screen.getByTestId('harness-command-output').textContent ?? '';
      expect(outputText).toContain('timed out');
      expect(outputText).not.toContain('ended by signal');
    });

    fireEvent.click(screen.getByTestId('harness-cmd-/doctor'));
    await waitFor(() => {
      const outputText =
        screen.getByTestId('harness-command-output').textContent ?? '';
      expect(outputText).toContain('ended by signal');
      expect(outputText).not.toContain('timed out');
    });

    // Switch Output type to Cards -> displays structured Kanban Cards notice
    fireEvent.change(screen.getByLabelText('Output type'), {
      target: { value: 'Cards' },
    });
    expect(screen.getByTestId('cards-output-notice').textContent).toContain(
      'Structured Kanban Cards',
    );

    // Rerender as Direct CLI Harness Class without async callback -> uses fallback preview
    const rawAgy = makeRichAgentFixture({
      id: 'agt_01JRAWAGY0000000000000001',
      name: 'Antigravity',
      runtime: {
        runtime_kind: 'cli_harness',
        provider: 'Antigravity',
        model: 'gemini-3.1-pro',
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
      output_contract: { kind: 'any' },
      ui_meta: {
        category: 'Cli',
        archived: false,
        icon_glyph: '*',
        icon_color: 'sky',
        brain_write: false,
        stop_on_repeat: true,
        fallback_models: [],
        fallback_when_judging: false,
        quota_windows: [],
        backing_kind: 'CliHarnessClass',
        harness_class: 'AntigravityHarness',
        capabilities: ['nano-banana'],
      },
    });

    rerender(
      <InsideAgentEditor
        agent={rawAgy}
        harnesses={harnesses}
        existingAgents={[rawAgy]}
        onSubmit={vi.fn<
          (payload: CreateAgentProfileRequest | UpdateAgentProfileRequest) => void
        >()}
        onCancel={vi.fn<() => void>()}
      />,
    );

    expect(
      screen.getByTestId('agent-personalized-commands').textContent,
    ).toContain('Direct CLI Harness Class');
    expect(screen.queryByTestId('agent-toggle-config-json')).toBeNull();
    expect(
      screen.getByTestId('harness-cmd-/usage').hasAttribute('disabled'),
    ).toBe(true);
  });

  it('AgentCard decides the asset-generation badge from descriptor.capabilities.asset_generation with a generic label', () => {
    const baseHarnesses = makeHarnessesFixture();
    const pmAgent = makeRichAgentFixture({
      id: 'agt_01JPM00000000000000000001',
      name: 'PM',
      role: 'Product Manager',
      runtime: {
        runtime_kind: 'cli_harness',
        provider: 'Antigravity',
        model: 'gemini-3.1-pro',
        effort: 'High',
        system_prompt: 'Plan milestones.',
        main_prompt: 'Break down {{brief}}.',
        tools: {
          read: true,
          edit: false,
          shell: false,
          web: true,
          library_item_ids: [],
        },
      },
      output_contract: {
        kind: 'cards',
        placeholder_note: 'Structured Kanban board cards output',
      },
      ui_meta: {
        category: 'Product',
        archived: false,
        icon_glyph: '✦',
        icon_color: 'violet',
        brain_write: false,
        stop_on_repeat: true,
        fallback_models: [],
        fallback_when_judging: false,
        quota_windows: [],
        backing_kind: 'CliHarnessClass',
        harness_class: 'AntigravityHarness',
        capabilities: ['nano-banana'],
      },
    });

    // When the harness descriptor does not declare asset_generation, no badge renders even if ui_meta lists legacy strings.
    const { rerender } = render(
      <AgentCard agent={pmAgent} harnesses={baseHarnesses} />,
    );
    expect(
      screen.queryByTestId(`agent-asset-generation-badge-${pmAgent.id}`),
    ).toBeNull();
    expect(
      screen.getByTestId(`agent-output-badge-${pmAgent.id}`).textContent,
    ).toBe('Cards');
    expect(
      screen.queryByTestId(`agent-backing-class-badge-${pmAgent.id}`),
    ).toBeNull();
    const rawCliBadge = screen.getByTestId(`agent-raw-cli-badge-${pmAgent.id}`);
    expect(rawCliBadge.textContent).toBe('Raw CLI');
    expect(rawCliBadge.getAttribute('title')).toBe('AntigravityHarness');

    // When the harness descriptor declares asset_generation: true, the generic badge renders.
    const harnessesWithAssets = baseHarnesses.map((entry) =>
      entry.descriptor.harness_id === 'Antigravity'
        ? {
            ...entry,
            descriptor: {
              ...entry.descriptor,
              capabilities: {
                ...entry.descriptor.capabilities,
                asset_generation: true,
              },
            },
          }
        : entry,
    );
    rerender(<AgentCard agent={pmAgent} harnesses={harnessesWithAssets} />);
    expect(
      screen.getByTestId(`agent-asset-generation-badge-${pmAgent.id}`)
        .textContent,
    ).toBe('Generates assets');
  });

  it('InsideAgentEditor toggles debounced command preview, keeps last preview while loading, ignores stale answers, and distinguishes daemon vs network errors', async () => {
    vi.useFakeTimers();
    try {
      const harnesses = makeHarnessesFixture();
      const agent = makeRichAgentFixture();

      type DeferredPreview = {
        readonly req: InvocationPreviewRequest;
        readonly resolve: (value: InvocationPreview) => void;
        readonly reject: (err: Error) => void;
      };
      const pending: DeferredPreview[] = [];
      const onPreview = vi.fn<
        (
          harnessId: HarnessId,
          req: InvocationPreviewRequest,
        ) => Promise<InvocationPreview>
      >(
        (_harnessId, req) =>
          new Promise<InvocationPreview>((resolve, reject) => {
            pending.push({ req, resolve, reject });
          }),
      );

      const { rerender } = render(
        <InsideAgentEditor
          agent={agent}
          harnesses={harnesses}
          existingAgents={[agent]}
          onPreviewHarnessInvocation={onPreview}
          onSubmit={vi.fn<
            (payload: CreateAgentProfileRequest | UpdateAgentProfileRequest) => void
          >()}
          onCancel={vi.fn<() => void>()}
        />,
      );

      // Collapsed by default: no preview box and no daemon request even after debounce elapses.
      expect(screen.queryByTestId('agent-invocation-preview')).toBeNull();
      act(() => {
        vi.advanceTimersByTime(300);
      });
      expect(pending).toHaveLength(0);

      // Opening the toggle renders the loading state inside the preview box and fetches after debounce.
      fireEvent.click(screen.getByTestId('agent-toggle-command-preview'));
      expect(screen.getByTestId('agent-invocation-preview-loading')).toBeTruthy();
      expect(pending).toHaveLength(0);

      act(() => {
        vi.advanceTimersByTime(150);
      });
      expect(pending).toHaveLength(1);
      expect(onPreview).toHaveBeenCalledWith(
        'ClaudeCode',
        expect.objectContaining({ model: 'claude-opus-4-6' }),
      );

      await act(async () => {
        pending[0]?.resolve({
          program: 'claude',
          args: ['--print', '--model', 'claude-opus-4-6', 'Build {{brief}}'],
        });
      });
      expect(
        screen.getByTestId('agent-invocation-preview-command').textContent,
      ).toBe('claude --print --model claude-opus-4-6 "Build {{brief}}"');

      // One burst of typing sends ONE request after debounce while keeping the last preview visible.
      const mainPromptInput = screen.getByLabelText(/^Main prompt/i);
      fireEvent.change(mainPromptInput, { target: { value: 'Draft 1' } });
      act(() => {
        vi.advanceTimersByTime(50);
      });
      fireEvent.change(mainPromptInput, { target: { value: 'Draft 12' } });
      act(() => {
        vi.advanceTimersByTime(50);
      });
      fireEvent.change(mainPromptInput, { target: { value: 'Draft 123' } });
      act(() => {
        vi.advanceTimersByTime(100);
      });
      expect(pending).toHaveLength(1);
      expect(
        screen.getByTestId('agent-invocation-preview-command').textContent,
      ).toBe('claude --print --model claude-opus-4-6 "Build {{brief}}"');

      act(() => {
        vi.advanceTimersByTime(50);
      });
      expect(pending).toHaveLength(2);
      expect(pending[1]?.req.prompt).toBe('Draft 123');
      expect(
        screen.getByTestId('agent-invocation-preview-command').textContent,
      ).toBe('claude --print --model claude-opus-4-6 "Build {{brief}}"');

      // Change model before the in-flight request settles -> resolve newer first, stale later inside act.
      fireEvent.change(screen.getByLabelText(/^Model/i), {
        target: { value: 'claude-sonnet-4-6' },
      });
      act(() => {
        vi.advanceTimersByTime(150);
      });
      expect(pending).toHaveLength(3);

      await act(async () => {
        pending[2]?.resolve({
          program: 'claude',
          args: ['--print', '--model', 'claude-sonnet-4-6', 'Draft 123'],
        });
      });
      expect(
        screen.getByTestId('agent-invocation-preview-command').textContent,
      ).toBe('claude --print --model claude-sonnet-4-6 "Draft 123"');

      // Resolving the stale request inside act must not overwrite the newer preview.
      await act(async () => {
        pending[1]?.resolve({
          program: 'claude',
          args: ['--print', '--model', 'claude-opus-4-6', 'STALE'],
        });
      });
      expect(
        screen.getByTestId('agent-invocation-preview-command').textContent,
      ).toBe('claude --print --model claude-sonnet-4-6 "Draft 123"');

      // Daemon HTTP error (404/400) shows the daemon's own message, not the offline text.
      fireEvent.change(screen.getByLabelText(/^Model/i), {
        target: { value: 'claude-haiku-4-5' },
      });
      act(() => {
        vi.advanceTimersByTime(150);
      });
      expect(pending).toHaveLength(4);
      await act(async () => {
        pending[3]?.reject(new Error("Unknown harness 'MysteryCli'"));
      });
      expect(
        screen.getByTestId('agent-invocation-preview-error').textContent,
      ).toBe("Unknown harness 'MysteryCli'");
      expect(screen.queryByTestId('agent-invocation-preview-offline')).toBeNull();

      // Network error (TypeError from fetch) shows the offline text.
      fireEvent.change(mainPromptInput, { target: { value: 'Retry offline' } });
      act(() => {
        vi.advanceTimersByTime(150);
      });
      expect(pending).toHaveLength(5);
      await act(async () => {
        pending[4]?.reject(new TypeError('Failed to fetch'));
      });
      expect(
        screen.getByTestId('agent-invocation-preview-offline').textContent,
      ).toContain('offline');

      // Without a preview callback -> shows offline state immediately inside the open box.
      rerender(
        <InsideAgentEditor
          agent={agent}
          harnesses={harnesses}
          existingAgents={[agent]}
          onSubmit={vi.fn<
            (payload: CreateAgentProfileRequest | UpdateAgentProfileRequest) => void
          >()}
          onCancel={vi.fn<() => void>()}
        />,
      );
      expect(
        screen.getByTestId('agent-invocation-preview-offline').textContent,
      ).toContain('offline');
    } finally {
      vi.useRealTimers();
    }
  });

  it('invokes onOpenVersions and closes Builder, Prompt lab, and Choose picture popovers via Escape or Close button with zero placeholder/CustomProgram text', () => {
    const harnesses = makeHarnessesFixture();
    const agent = makeRichAgentFixture();
    const onOpenVersions = vi.fn<(agent: AgentProfile) => void>();
    const { container } = render(
      <InsideAgentEditor
        agent={agent}
        harnesses={harnesses}
        existingAgents={[agent]}
        onSubmit={vi.fn<
          (payload: CreateAgentProfileRequest | UpdateAgentProfileRequest) => void
        >()}
        onCancel={vi.fn<() => void>()}
        onOpenVersions={onOpenVersions}
      />,
    );

    expect(container.querySelector('input[type="password"]')).toBeNull();
    expect(container.textContent?.toLowerCase()).not.toContain('placeholder');
    expect(container.textContent).not.toContain('CustomProgram');

    fireEvent.click(screen.getByTestId('agent-editor-more-actions'));
    fireEvent.click(screen.getByTestId('agent-editor-versions-btn'));
    expect(onOpenVersions).toHaveBeenCalledTimes(1);
    expect(onOpenVersions).toHaveBeenCalledWith(agent);

    fireEvent.click(screen.getByTestId('agent-editor-more-actions'));
    fireEvent.click(screen.getByTestId('agent-editor-builder-btn'));
    expect(screen.getByTestId('agent-builder-popover')).toBeDefined();
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(screen.queryByTestId('agent-builder-popover')).toBeNull();

    fireEvent.click(screen.getByTestId('agent-editor-more-actions'));
    fireEvent.click(screen.getByTestId('agent-editor-prompt-lab-btn'));
    expect(screen.getByTestId('agent-prompt-lab-panel')).toBeDefined();
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(screen.queryByTestId('agent-prompt-lab-panel')).toBeNull();

    const pictureTrigger = screen.getByTestId('agent-picture-trigger');
    fireEvent.click(pictureTrigger);
    expect(screen.getByTestId('agent-picture-picker')).toBeDefined();
    fireEvent.click(pictureTrigger);
    expect(screen.queryByTestId('agent-picture-picker')).toBeNull();

    fireEvent.click(pictureTrigger);
    expect(screen.getByTestId('agent-picture-picker')).toBeDefined();
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(screen.queryByTestId('agent-picture-picker')).toBeNull();
    expect(document.activeElement).toBe(pictureTrigger);
  });

  it('shows a one-line empty state for plan usage when quota_windows is empty and renders reported windows only when present', () => {
    const harnesses = makeHarnessesFixture();
    const { rerender } = render(
      <InsideAgentEditor
        harnesses={harnesses}
        existingAgents={[]}
        onSubmit={vi.fn<
          (payload: CreateAgentProfileRequest | UpdateAgentProfileRequest) => void
        >()}
        onCancel={vi.fn<() => void>()}
      />,
    );

    const draftQuotaCard = screen.getByTestId('agent-plan-quota-card');
    expect(screen.getByTestId('agent-plan-quota-empty').textContent).toBe(
      'No plan usage reported yet.',
    );
    expect(draftQuotaCard.textContent).not.toContain('5 hours');
    expect(draftQuotaCard.textContent).not.toContain('Week');
    expect(draftQuotaCard.textContent).not.toContain('0%');
    expect(draftQuotaCard.textContent).not.toContain('Healthy');

    const emptyQuotaAgent = makeRichAgentFixture({
      id: 'agt_01JEMPTYQUOTA0000000000001',
      ui_meta: {
        category: 'Dev',
        archived: false,
        icon_glyph: 'DV',
        icon_color: 'sky',
        brain_write: false,
        stop_on_repeat: true,
        fallback_models: [],
        fallback_when_judging: false,
        quota_windows: [],
      },
    });
    rerender(
      <InsideAgentEditor
        agent={emptyQuotaAgent}
        harnesses={harnesses}
        existingAgents={[emptyQuotaAgent]}
        onSubmit={vi.fn<
          (payload: CreateAgentProfileRequest | UpdateAgentProfileRequest) => void
        >()}
        onCancel={vi.fn<() => void>()}
      />,
    );
    expect(screen.getByTestId('agent-plan-quota-empty').textContent).toBe(
      'No plan usage reported yet.',
    );
    expect(screen.getByTestId('agent-plan-quota-card').textContent).not.toContain(
      '%',
    );

    const reportedQuotaAgent = makeRichAgentFixture();
    rerender(
      <InsideAgentEditor
        agent={reportedQuotaAgent}
        harnesses={harnesses}
        existingAgents={[reportedQuotaAgent]}
        onSubmit={vi.fn<
          (payload: CreateAgentProfileRequest | UpdateAgentProfileRequest) => void
        >()}
        onCancel={vi.fn<() => void>()}
      />,
    );
    expect(screen.queryByTestId('agent-plan-quota-empty')).toBeNull();
    const reportedCard = screen.getByTestId('agent-plan-quota-card');
    expect(reportedCard.textContent).toContain('5 hours');
    expect(reportedCard.textContent).toContain('Week');
    expect(reportedCard.textContent).toContain('96%');
  });
});
