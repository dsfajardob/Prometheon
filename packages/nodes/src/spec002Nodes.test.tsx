import type { ReactElement } from 'react';
import type {
  AgentProfile,
  CreateAgentProfileRequest,
  DetectedProvider,
  FlowRoleSlot,
  HarnessOverview,
  SlotReadiness,
  UpdateAgentProfileRequest,
} from '@prometheon/contracts';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { ReactFlowProvider } from '@xyflow/react';
import type { NodeProps } from '@xyflow/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import {
  AgentCard,
  AgentProfileForm,
  BaseFlowSlotNode,
  BaseFlowTerminalNode,
} from './index';
import type {
  BaseFlowSlotFlowNode,
  BaseFlowSlotNodeData,
  BaseFlowTerminalFlowNode,
  BaseFlowTerminalNodeData,
} from './index';

afterEach(() => {
  cleanup();
});

function renderInReactFlow(element: ReactElement): ReturnType<typeof render> {
  return render(<ReactFlowProvider>{element}</ReactFlowProvider>);
}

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
      id: 'Codex',
      display_name: 'Codex',
      binary_name: 'codex',
      installed: false,
      version: null,
      resolved_path: null,
      catalog_models: [
        {
          id: 'gpt-5.4',
          label: 'GPT-5.4',
          supported_efforts: ['Low', 'Medium', 'High', 'Max'],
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
    {
      id: 'Pi',
      display_name: 'Pi',
      binary_name: 'pi',
      installed: false,
      version: null,
      resolved_path: null,
      catalog_models: [],
    },
    {
      id: 'Hermes',
      display_name: 'Hermes',
      binary_name: 'hermes',
      installed: false,
      version: null,
      resolved_path: null,
      catalog_models: [],
    },
    {
      id: 'OpenCode',
      display_name: 'OpenCode',
      binary_name: 'opencode',
      installed: false,
      version: null,
      resolved_path: null,
      catalog_models: [],
    },
  ];
}

function makeHarnessesFixture(): readonly HarnessOverview[] {
  return makeProvidersFixture().map((provider) => ({
    descriptor: {
      harness_id: provider.id,
      harness_class: `${provider.id}Harness`,
      display_name: provider.display_name,
      binary_name: provider.binary_name,
      capabilities: {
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
      },
      commands: [],
      models: provider.catalog_models.map((model) => ({
        id: model.id,
        label: model.label,
        efforts: [...model.supported_efforts],
      })),
    },
    detection: {
      harness_id: provider.id,
      installed: provider.installed,
      version: provider.version ?? null,
      resolved_path: provider.resolved_path ?? null,
      login: 'unknown',
    },
  }));
}

function makeAgentFixture(
  overrides: Partial<AgentProfile> = {},
): AgentProfile {
  return {
    id: 'agt_01JAGENT000000000000000001',
    project_id: null,
    name: 'Backend Dev',
    role: 'Rust & API Engineer',
    avatar_cas_hash: null,
    runtime: {
      runtime_kind: 'cli_harness',
      provider: 'ClaudeCode',
      model: 'claude-sonnet-4-6',
      effort: 'High',
      system_prompt: 'Write clean, strictly typed Rust.',
      main_prompt: 'Implement {{brief}} in {{project.root_path}}.',
      tools: {
        read: true,
        edit: true,
        shell: true,
        web: false,
        library_item_ids: [],
      },
    },
    output_contract: {
      kind: 'code',
      check_command: 'cargo test',
    },
    budgets: {
      timeout_secs: 300,
      max_turns: 12,
      max_consults: 2,
    },
    created_at_utc_ms: 1735689600000,
    updated_at_utc_ms: 1735689600000,
    ...overrides,
  };
}

function makeSlotNodeProps(
  id: string,
  data: BaseFlowSlotNodeData,
  selected: boolean = false,
): NodeProps<BaseFlowSlotFlowNode> {
  return {
    id,
    type: 'base-flow-slot',
    data,
    selected,
    dragging: false,
    zIndex: 0,
    selectable: true,
    deletable: false,
    draggable: false,
    isConnectable: false,
    positionAbsoluteX: 0,
    positionAbsoluteY: 0,
  };
}

function makeTerminalNodeProps(
  id: string,
  data: BaseFlowTerminalNodeData,
  selected: boolean = false,
): NodeProps<BaseFlowTerminalFlowNode> {
  return {
    id,
    type: 'base-flow-terminal',
    data,
    selected,
    dragging: false,
    zIndex: 0,
    selectable: true,
    deletable: false,
    draggable: false,
    isConnectable: false,
    positionAbsoluteX: 0,
    positionAbsoluteY: 0,
  };
}

function getSelectOptionValues(select: HTMLSelectElement): string[] {
  return Array.from(select.options).map((opt) => opt.value);
}

describe('SPEC-002 AgentCard, AgentProfileForm & BaseFlowSlotNode (1440x900 desktop baseline)', () => {
  it('AgentCard renders identicon, name, role, provider/model/effort pill, output badge, scope, and action callbacks', () => {
    const providers = makeProvidersFixture();
    const agent = makeAgentFixture();
    const onEdit = vi.fn<(a: AgentProfile) => void>();
    const onDuplicate = vi.fn<(a: AgentProfile) => void>();
    const onDelete = vi.fn<(a: AgentProfile) => void>();

    render(
      <AgentCard
        agent={agent}
        providers={providers}
        scopeLabel="Global"
        onEdit={onEdit}
        onDuplicate={onDuplicate}
        onDelete={onDelete}
      />,
    );

    const avatar = screen.getByTestId(`agent-avatar-${agent.id}`);
    expect(avatar.getAttribute('data-seed')).toBe(agent.id);
    expect(avatar.getAttribute('width')).toBe('40');

    expect(screen.getByText('Backend Dev')).toBeDefined();
    expect(screen.getByText('Rust & API Engineer')).toBeDefined();
    expect(screen.getByTestId(`agent-scope-${agent.id}`).textContent).toBe(
      'Global',
    );
    expect(
      screen.getByTestId(`agent-runtime-pill-${agent.id}`).textContent,
    ).toBe('Claude Code');
    // Model & effort live in the quiet inline selects, not a repeated pill.
    const quickModelSelect = screen.getByTestId(
      `agent-card-model-select-${agent.id}`,
    );
    expect(
      quickModelSelect instanceof HTMLSelectElement && quickModelSelect.value,
    ).toBe('claude-sonnet-4-6');

    const outputBadge = screen.getByTestId(`agent-output-badge-${agent.id}`);
    expect(outputBadge.textContent).toBe('Code');
    expect(outputBadge.className).toContain('text-status-running');
    expect(screen.queryByTestId('cli-missing-badge')).toBeNull();

    fireEvent.click(screen.getByTestId(`agent-edit-${agent.id}`));
    fireEvent.click(screen.getByTestId(`agent-actions-menu-${agent.id}`));
    fireEvent.click(screen.getByTestId(`agent-duplicate-${agent.id}`));
    fireEvent.click(screen.getByTestId(`agent-actions-menu-${agent.id}`));
    fireEvent.click(screen.getByTestId(`agent-delete-${agent.id}`));

    expect(onEdit).toHaveBeenCalledWith(agent);
    expect(onDuplicate).toHaveBeenCalledWith(agent);
    expect(onDelete).toHaveBeenCalledWith(agent);
  });

  it('AgentCard renders amber "CLI Missing" badge when provider is uninstalled and omits actions in compact mode', () => {
    const providers = makeProvidersFixture();
    const codexAgent = makeAgentFixture({
      id: 'agt_01JAGENT000000000000000002',
      name: 'Codex Reviewer',
      role: 'QA Auditor',
      runtime: {
        runtime_kind: 'cli_harness',
        provider: 'Codex',
        model: 'gpt-5.4',
        effort: null,
        system_prompt: '',
        main_prompt: '',
        tools: {
          read: true,
          edit: false,
          shell: false,
          web: false,
          library_item_ids: [],
        },
      },
      output_contract: { kind: 'verdict' },
    });

    const onEdit = vi.fn<(a: AgentProfile) => void>();

    render(
      <AgentCard
        agent={codexAgent}
        providers={providers}
        compact
        onEdit={onEdit}
      />,
    );

    const avatar = screen.getByTestId(`agent-avatar-${codexAgent.id}`);
    expect(avatar.getAttribute('width')).toBe('32');

    const missingBadge = screen.getByTestId('cli-missing-badge');
    expect(missingBadge.textContent).toContain('Not installed');
    expect(missingBadge.className).toContain('text-status-warning');

    const outputBadge = screen.getByTestId(
      `agent-output-badge-${codexAgent.id}`,
    );
    expect(outputBadge.textContent).toBe('Verdict');
    expect(outputBadge.className).toContain('text-status-success');

    expect(screen.queryByTestId(`agent-edit-${codexAgent.id}`)).toBeNull();
  });

  it('AgentProfileForm disables uninstalled CLI providers and contains zero credential inputs or CustomProgram option', () => {
    const harnesses = makeHarnessesFixture();
    const onSubmit =
      vi.fn<
        (payload: CreateAgentProfileRequest | UpdateAgentProfileRequest) => void
      >();
    const onCancel = vi.fn<() => void>();

    const { container } = render(
      <AgentProfileForm
        harnesses={harnesses}
        existingAgents={[]}
        onSubmit={onSubmit}
        onCancel={onCancel}
      />,
    );

    const providerSelectEl = container.querySelector('#agent-provider');
    expect(providerSelectEl).toBeInstanceOf(HTMLSelectElement);
    if (!(providerSelectEl instanceof HTMLSelectElement)) {
      return;
    }

    const codexOption = Array.from(providerSelectEl.options).find(
      (opt) => opt.value === 'Codex',
    );
    const claudeOption = Array.from(providerSelectEl.options).find(
      (opt) => opt.value === 'ClaudeCode',
    );
    const piOption = Array.from(providerSelectEl.options).find(
      (opt) => opt.value === 'Pi',
    );

    expect(claudeOption?.disabled).toBe(false);
    expect(codexOption?.disabled).toBe(true);
    expect(codexOption?.textContent).toContain('(Not installed)');
    expect(piOption?.disabled).toBe(true);
    expect(piOption?.textContent).toContain('(Not installed)');

    // Zero credentials & no CustomProgram option in SPEC-002
    expect(container.textContent).toContain(
      'Inherits active host CLI login — no API keys stored.',
    );
    expect(container.querySelector('input[type="password"]')).toBeNull();
    const allInputs = Array.from(container.querySelectorAll('input'));
    for (const input of allInputs) {
      const combined = `${input.id} ${input.name} ${input.placeholder}`.toLowerCase();
      expect(combined).not.toContain('api_key');
      expect(combined).not.toContain('apikey');
      expect(combined).not.toContain('secret');
      expect(combined).not.toContain('password');
      expect(combined).not.toContain('token');
    }
    expect(container.textContent).not.toContain('CustomProgram');
  });

  it('AgentProfileForm enforces catalog effort rules (disables on Haiku, restricts on Sonnet, enables Max on custom model)', () => {
    const harnesses = makeHarnessesFixture();
    const onSubmit =
      vi.fn<
        (payload: CreateAgentProfileRequest | UpdateAgentProfileRequest) => void
      >();
    const onCancel = vi.fn<() => void>();

    const { container } = render(
      <AgentProfileForm
        harnesses={harnesses}
        existingAgents={[]}
        onSubmit={onSubmit}
        onCancel={onCancel}
      />,
    );

    const modelSelect = container.querySelector('#agent-model');
    const effortSelect = container.querySelector('#agent-effort');
    expect(modelSelect).toBeInstanceOf(HTMLSelectElement);
    expect(effortSelect).toBeInstanceOf(HTMLSelectElement);
    if (
      !(modelSelect instanceof HTMLSelectElement) ||
      !(effortSelect instanceof HTMLSelectElement)
    ) {
      return;
    }

    // 1. Default model claude-opus-4-6 supports Low, Medium, High, Max
    expect(effortSelect.disabled).toBe(false);
    expect(getSelectOptionValues(effortSelect)).toEqual([
      '',
      'Low',
      'Medium',
      'High',
      'Max',
    ]);
    fireEvent.change(effortSelect, { target: { value: 'Max' } });
    expect(effortSelect.value).toBe('Max');

    // 2. Switching to claude-sonnet-4-6 restricts options to Low, Medium, High (no Max) and clears unsupported Max
    fireEvent.change(modelSelect, { target: { value: 'claude-sonnet-4-6' } });
    expect(effortSelect.disabled).toBe(false);
    expect(getSelectOptionValues(effortSelect)).toEqual([
      '',
      'Low',
      'Medium',
      'High',
    ]);
    expect(effortSelect.value).toBe('');

    // 3. Switching to claude-haiku-4-5 (supported_efforts: []) disables Effort select & clears value
    fireEvent.change(modelSelect, { target: { value: 'claude-haiku-4-5' } });
    expect(effortSelect.disabled).toBe(true);
    expect(effortSelect.value).toBe('');
    expect(container.textContent).toContain('Not supported by this model');

    // 4. Choosing "Custom model..." reveals free-text input and enables Max
    fireEvent.change(modelSelect, { target: { value: '__custom__' } });
    const customModelInput = container.querySelector('#agent-custom-model');
    expect(customModelInput).toBeInstanceOf(HTMLInputElement);
    if (!(customModelInput instanceof HTMLInputElement)) {
      return;
    }

    fireEvent.change(customModelInput, {
      target: { value: 'claude-custom-preview' },
    });
    expect(effortSelect.disabled).toBe(false);
    expect(getSelectOptionValues(effortSelect)).toEqual([
      '',
      'Low',
      'Medium',
      'High',
      'Max',
    ]);
    fireEvent.change(effortSelect, { target: { value: 'Max' } });
    expect(effortSelect.value).toBe('Max');

    // Fill required fields and submit
    const nameInput = container.querySelector('#agent-name');
    const roleInput = container.querySelector('#agent-role');
    expect(nameInput).toBeInstanceOf(HTMLInputElement);
    expect(roleInput).toBeInstanceOf(HTMLInputElement);
    if (
      !(nameInput instanceof HTMLInputElement) ||
      !(roleInput instanceof HTMLInputElement)
    ) {
      return;
    }

    fireEvent.change(nameInput, { target: { value: 'Custom Architect' } });
    fireEvent.change(roleInput, { target: { value: 'Systems Architect' } });
    fireEvent.submit(screen.getByTestId('agent-profile-form'));

    expect(onSubmit).toHaveBeenCalledTimes(1);
    const submitted = onSubmit.mock.calls[0]?.[0];
    expect(submitted).toBeDefined();
    if (submitted === undefined) {
      return;
    }
    expect(submitted.runtime.runtime_kind).toBe('cli_harness');
    if (submitted.runtime.runtime_kind === 'cli_harness') {
      expect(submitted.runtime.model).toBe('claude-custom-preview');
      expect(submitted.runtime.effort).toBe('Max');
    }
  });

  it('AgentProfileForm inserts {{brief}} into Main Prompt when clicking variable chip', () => {
    const harnesses = makeHarnessesFixture();
    const onSubmit =
      vi.fn<
        (payload: CreateAgentProfileRequest | UpdateAgentProfileRequest) => void
      >();
    const onCancel = vi.fn<() => void>();

    const { container } = render(
      <AgentProfileForm
        harnesses={harnesses}
        existingAgents={[]}
        onSubmit={onSubmit}
        onCancel={onCancel}
      />,
    );

    const mainPrompt = container.querySelector('#agent-main-prompt');
    expect(mainPrompt).toBeInstanceOf(HTMLTextAreaElement);
    if (!(mainPrompt instanceof HTMLTextAreaElement)) {
      return;
    }

    fireEvent.change(mainPrompt, { target: { value: 'Solve: ' } });
    mainPrompt.setSelectionRange(7, 7);

    fireEvent.click(screen.getByRole('button', { name: '{{brief}}' }));
    expect(mainPrompt.value).toBe('Solve: {{brief}}');
  });

  it('AgentProfileForm rejects case-insensitive duplicate names and path traversal in expected_files, and renders serverErrors inline', () => {
    const harnesses = makeHarnessesFixture();
    const existing = makeAgentFixture({
      id: 'agt_01JEXISTING000000000000001',
      project_id: null,
      name: 'backend dev',
    });
    const onSubmit =
      vi.fn<
        (payload: CreateAgentProfileRequest | UpdateAgentProfileRequest) => void
      >();
    const onCancel = vi.fn<() => void>();

    const { container, rerender } = render(
      <AgentProfileForm
        harnesses={harnesses}
        existingAgents={[existing]}
        onSubmit={onSubmit}
        onCancel={onCancel}
      />,
    );

    const nameInput = container.querySelector('#agent-name');
    const roleInput = container.querySelector('#agent-role');
    const expectedFilesInput = container.querySelector('#agent-expected-files');
    expect(nameInput).toBeInstanceOf(HTMLInputElement);
    expect(roleInput).toBeInstanceOf(HTMLInputElement);
    expect(expectedFilesInput).toBeInstanceOf(HTMLTextAreaElement);
    if (
      !(nameInput instanceof HTMLInputElement) ||
      !(roleInput instanceof HTMLInputElement) ||
      !(expectedFilesInput instanceof HTMLTextAreaElement)
    ) {
      return;
    }

    fireEvent.change(nameInput, { target: { value: 'Backend Dev' } });
    fireEvent.change(roleInput, { target: { value: 'Spec Writer' } });
    fireEvent.change(expectedFilesInput, {
      target: { value: 'docs/spec.md, ../secret.md' },
    });

    fireEvent.submit(screen.getByTestId('agent-profile-form'));

    expect(onSubmit).not.toHaveBeenCalled();
    expect(container.querySelector('#agent-name-error')?.textContent).toContain(
      'already exists',
    );
    expect(
      container.querySelector('#agent-expected-files-error')?.textContent,
    ).toContain('../secret.md');

    // Rerender with serverErrors (409 / 422) and verify inline mapping
    rerender(
      <AgentProfileForm
        harnesses={harnesses}
        existingAgents={[]}
        serverErrors={{
          name: 'Server 409: duplicate agent name',
          'runtime.provider': 'Server 422: provider not installed',
          'runtime.effort': 'Server 422: unsupported effort level',
          'output_contract.expected_files': 'Server 422: invalid expected file',
        }}
        onSubmit={onSubmit}
        onCancel={onCancel}
      />,
    );

    // Clear local errors by typing a fresh value on name & expected_files so serverErrors show cleanly
    fireEvent.change(nameInput, { target: { value: 'Fresh Agent' } });
    fireEvent.change(expectedFilesInput, { target: { value: 'docs/a.md' } });

    expect(container.querySelector('#agent-name-error')?.textContent).toBe(
      'Server 409: duplicate agent name',
    );
    expect(
      container.querySelector('#agent-provider-error')?.textContent,
    ).toBe('Server 422: provider not installed');
    expect(container.querySelector('#agent-effort-error')?.textContent).toBe(
      'Server 422: unsupported effort level',
    );
    expect(
      container.querySelector('#agent-expected-files-error')?.textContent,
    ).toBe('Server 422: invalid expected file');
  });

  it('BaseFlowSlotNode renders slot picker, marks incompatible outputs, embeds compact AgentCard, shows issues & loop handles, and BaseFlowTerminalNode renders endpoints', () => {
    const providers = makeProvidersFixture();
    const textAgent = makeAgentFixture({
      id: 'agt_01JTEXT0000000000000000001',
      name: 'Spec Author',
      role: 'Technical Writer',
      output_contract: { kind: 'text', expected_files: ['docs/spec.md'] },
    });
    const codeAgentMissingCli = makeAgentFixture({
      id: 'agt_01JCODE0000000000000000002',
      name: 'Codex Dev',
      role: 'Software Engineer',
      runtime: {
        runtime_kind: 'cli_harness',
        provider: 'Codex',
        model: 'gpt-5.4',
        effort: 'High',
        system_prompt: '',
        main_prompt: '',
        tools: {
          read: true,
          edit: true,
          shell: true,
          web: false,
          library_item_ids: [],
        },
      },
      output_contract: { kind: 'code', check_command: 'pnpm test' },
    });

    const developerSlot: FlowRoleSlot = {
      slot_key: 'developer',
      label: 'Developer',
      description: 'Implements code changes in the project workspace.',
      required_output: 'Code',
      required: true,
    };

    const onAssignAgent =
      vi.fn<(slotKey: string, agentId: string | null) => void>();

    const invalidReadiness: SlotReadiness = {
      slot_key: 'developer',
      agent_id: textAgent.id,
      valid: false,
      issues: [
        {
          field: 'slot_assignments.developer',
          code: 'incompatible_output_contract',
          message: 'Slot developer requires Code output, got Text.',
        },
      ],
    };

    const { container, rerender } = renderInReactFlow(
      <BaseFlowSlotNode
        {...makeSlotNodeProps('slot-developer', {
          stepBadge: '3',
          slot: developerSlot,
          assignedAgent: textAgent,
          availableAgents: [textAgent, codeAgentMissingCli],
          providers,
          readiness: invalidReadiness,
          isLoopMember: true,
          onAssignAgent,
        })}
      />,
    );

    expect(
      screen.getByTestId('base-flow-step-badge-developer').textContent,
    ).toBe('3');
    expect(
      screen.getByTestId('base-flow-required-output-developer').textContent,
    ).toBe('Requires: Code');
    expect(
      screen.getByTestId('base-flow-loop-badge-developer').textContent,
    ).toContain('Loop');

    // Embedded compact AgentCard
    expect(
      screen.getByTestId('base-flow-slot-agent-card-developer').textContent,
    ).toContain('Spec Author');

    // Inline select picker marks incompatible agent and calls onAssignAgent
    const picker = screen.getByTestId('base-flow-slot-select-developer');
    expect(picker).toBeInstanceOf(HTMLSelectElement);
    if (picker instanceof HTMLSelectElement) {
      expect(picker.className).toContain('nodrag');
      expect(picker.className).toContain('nopan');
      const textOpt = Array.from(picker.options).find(
        (opt) => opt.value === textAgent.id,
      );
      expect(textOpt?.textContent).toContain('incompatible');
      expect(textOpt?.textContent).toContain('requires Code');

      fireEvent.change(picker, { target: { value: codeAgentMissingCli.id } });
      expect(onAssignAgent).toHaveBeenCalledWith(
        'developer',
        codeAgentMissingCli.id,
      );
    }

    // Displays incompatibility issue
    expect(
      screen.getByTestId('base-flow-slot-issues-developer').textContent,
    ).toContain('requires Code');

    // Handles: standard in/out plus loop-in/loop-out when isLoopMember is true
    expect(container.querySelector('[data-handleid="in"]')).not.toBeNull();
    expect(container.querySelector('[data-handleid="out"]')).not.toBeNull();
    expect(container.querySelector('[data-handleid="loop-in"]')).not.toBeNull();
    expect(
      container.querySelector('[data-handleid="loop-out"]'),
    ).not.toBeNull();

    // Rerender with CLI-missing code agent -> shows amber CLI Missing badge inside embedded card
    rerender(
      <ReactFlowProvider>
        <BaseFlowSlotNode
          {...makeSlotNodeProps('slot-developer', {
            stepBadge: '3',
            slot: developerSlot,
            assignedAgent: codeAgentMissingCli,
            availableAgents: [textAgent, codeAgentMissingCli],
            providers,
            isLoopMember: false,
            onAssignAgent,
          })}
        />
      </ReactFlowProvider>,
    );

    expect(screen.getByTestId('cli-missing-badge').textContent).toContain(
      'Not installed',
    );
    expect(container.querySelector('[data-handleid="loop-in"]')).toBeNull();

    cleanup();

    // Verify BaseFlowTerminalNode input & output endpoints
    const { container: terminalContainer } = renderInReactFlow(
      <div>
        <BaseFlowTerminalNode
          {...makeTerminalNodeProps('term-in', {
            terminalKind: 'input',
            title: 'Brief / Spec Input',
            subtitle: 'Markdown brief or project spec',
          })}
        />
        <BaseFlowTerminalNode
          {...makeTerminalNodeProps('term-out', {
            terminalKind: 'output',
            title: 'Project Root Folder Assets',
            detail: './outputs',
          })}
        />
      </div>,
    );

    expect(screen.getByTestId('base-flow-terminal-input').textContent).toContain(
      'Brief / Spec Input',
    );
    expect(
      screen.getByTestId('base-flow-terminal-output').textContent,
    ).toContain('Project Root Folder Assets');
    expect(
      terminalContainer.querySelector(
        '[data-testid="base-flow-terminal-input"] [data-handleid="out"]',
      ),
    ).not.toBeNull();
    expect(
      terminalContainer.querySelector(
        '[data-testid="base-flow-terminal-output"] [data-handleid="in"]',
      ),
    ).not.toBeNull();
  });

  it('AgentProfileForm supports project scope toggle, conditional OutputContract fields, tool checkboxes, budgets, and edit mode payload', () => {
    const harnesses = makeHarnessesFixture();
    const onSubmit =
      vi.fn<
        (payload: CreateAgentProfileRequest | UpdateAgentProfileRequest) => void
      >();
    const onCancel = vi.fn<() => void>();

    const { container, rerender } = render(
      <AgentProfileForm
        projectId="prj_01JPROJECT00000000000001"
        harnesses={harnesses}
        existingAgents={[]}
        onSubmit={onSubmit}
        onCancel={onCancel}
      />,
    );

    // Scope toggle visible when creating inside a project; switch to Global Library
    const globalRadio = screen.getByLabelText('Global Library');
    const projectRadio = screen.getByLabelText('This Project');
    expect(projectRadio).toBeInstanceOf(HTMLInputElement);
    expect(globalRadio).toBeInstanceOf(HTMLInputElement);
    if (projectRadio instanceof HTMLInputElement) {
      expect(projectRadio.checked).toBe(true);
    }
    fireEvent.click(globalRadio);

    const nameInput = container.querySelector('#agent-name');
    const roleInput = container.querySelector('#agent-role');
    const outputKindSelect = container.querySelector('#agent-output-kind');
    const shellCheckbox = container.querySelector('#agent-tool-shell');
    const timeoutInput = container.querySelector('#agent-timeout-secs');
    const maxTurnsInput = container.querySelector('#agent-max-turns');
    const maxConsultsInput = container.querySelector('#agent-max-consults');

    if (
      !(nameInput instanceof HTMLInputElement) ||
      !(roleInput instanceof HTMLInputElement) ||
      !(outputKindSelect instanceof HTMLSelectElement) ||
      !(shellCheckbox instanceof HTMLInputElement) ||
      !(timeoutInput instanceof HTMLInputElement) ||
      !(maxTurnsInput instanceof HTMLInputElement) ||
      !(maxConsultsInput instanceof HTMLInputElement)
    ) {
      throw new Error('Expected form inputs to exist');
    }

    fireEvent.change(nameInput, { target: { value: 'Asset Artist' } });
    fireEvent.change(roleInput, { target: { value: '3D Asset Generator' } });
    fireEvent.click(shellCheckbox);
    fireEvent.change(outputKindSelect, { target: { value: 'Asset' } });

    const acceptedMimesInput = container.querySelector('#agent-accepted-mimes');
    expect(acceptedMimesInput).toBeInstanceOf(HTMLInputElement);
    if (acceptedMimesInput instanceof HTMLInputElement) {
      fireEvent.change(acceptedMimesInput, {
        target: { value: 'image/png, model/gltf-binary' },
      });
    }

    fireEvent.change(timeoutInput, { target: { value: '450' } });
    fireEvent.change(maxTurnsInput, { target: { value: '8' } });
    fireEvent.change(maxConsultsInput, { target: { value: '3' } });

    fireEvent.submit(screen.getByTestId('agent-profile-form'));

    expect(onSubmit).toHaveBeenCalledTimes(1);
    const createdPayload = onSubmit.mock.calls[0]?.[0];
    expect(createdPayload).toBeDefined();
    if (createdPayload !== undefined) {
      expect('project_id' in createdPayload).toBe(true);
      if ('project_id' in createdPayload) {
        expect(createdPayload.project_id).toBeNull();
      }
      expect(createdPayload.output_contract).toEqual({
        kind: 'asset',
        accepted_mimes: ['image/png', 'model/gltf-binary'],
      });
      expect(createdPayload.budgets).toEqual({
        timeout_secs: 450,
        max_turns: 8,
        max_consults: 3,
      });
      if (createdPayload.runtime.runtime_kind === 'cli_harness') {
        expect(createdPayload.runtime.tools.shell).toBe(true);
      }
    }

    // Rerender in Edit mode: scope toggle is hidden and Code check_command submits UpdateAgentProfileRequest
    const existingAgent = makeAgentFixture({
      id: 'agt_01JEDIT000000000000000001',
      project_id: 'prj_01JPROJECT00000000000001',
    });
    rerender(
      <AgentProfileForm
        initialAgent={existingAgent}
        projectId="prj_01JPROJECT00000000000001"
        harnesses={harnesses}
        existingAgents={[existingAgent]}
        onSubmit={onSubmit}
        onCancel={onCancel}
      />,
    );

    expect(screen.queryByRole('radiogroup', { name: 'Agent scope' })).toBeNull();
    const checkCommandInput = container.querySelector('#agent-check-command');
    expect(checkCommandInput).toBeInstanceOf(HTMLInputElement);
    if (checkCommandInput instanceof HTMLInputElement) {
      expect(checkCommandInput.value).toBe('cargo test');
      fireEvent.change(checkCommandInput, {
        target: { value: 'cargo test --workspace' },
      });
    }

    fireEvent.submit(screen.getByTestId('agent-profile-form'));
    expect(onSubmit).toHaveBeenCalledTimes(2);
    const updatedPayload = onSubmit.mock.calls[1]?.[0];
    expect(updatedPayload).toBeDefined();
    if (updatedPayload !== undefined) {
      expect('project_id' in updatedPayload).toBe(false);
      expect(updatedPayload.output_contract).toEqual({
        kind: 'code',
        check_command: 'cargo test --workspace',
      });
    }

    fireEvent.click(screen.getByTestId('agent-form-cancel'));
    expect(onCancel).toHaveBeenCalledTimes(1);
  });

  it('BaseFlowSlotNode renders Single Agent "Any output" worker slot from unassigned to ready state', () => {
    const providers = makeProvidersFixture();
    const readyAgent = makeAgentFixture();
    const workerSlot: FlowRoleSlot = {
      slot_key: 'worker',
      label: 'Worker Agent',
      description: 'Executes one-shot tasks in the project workspace.',
      required_output: null,
      required: true,
    };
    const onAssignAgent =
      vi.fn<(slotKey: string, agentId: string | null) => void>();

    const { rerender } = renderInReactFlow(
      <BaseFlowSlotNode
        {...makeSlotNodeProps('slot-worker', {
          stepBadge: 'Worker',
          slot: workerSlot,
          assignedAgent: null,
          availableAgents: [readyAgent],
          providers,
          onAssignAgent,
        })}
      />,
    );

    expect(screen.getByTestId('base-flow-step-badge-worker').textContent).toBe(
      'Worker',
    );
    expect(
      screen.getByTestId('base-flow-required-output-worker').textContent,
    ).toBe('Any output');
    expect(screen.getByTestId('base-flow-slot-empty-worker')).toBeDefined();

    rerender(
      <ReactFlowProvider>
        <BaseFlowSlotNode
          {...makeSlotNodeProps('slot-worker', {
            stepBadge: 'Worker',
            slot: workerSlot,
            assignedAgent: readyAgent,
            availableAgents: [readyAgent],
            providers,
            onAssignAgent,
          })}
        />
      </ReactFlowProvider>,
    );

    expect(screen.getByTestId('base-flow-ready-worker').textContent).toContain(
      'Ready',
    );
    expect(screen.queryByTestId('cli-missing-badge')).toBeNull();
  });
});
