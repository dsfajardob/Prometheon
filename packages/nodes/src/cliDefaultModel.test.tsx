import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type {
  AgentProfile,
  CreateAgentProfileRequest,
  HarnessCapabilities,
  HarnessOverview,
  UpdateAgentProfileRequest,
} from '@prometheon/contracts';
import { getLocale, translate } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import { AgentProfileForm } from './AgentProfileForm';
import { ModelControl } from './ModelControl';
import { formatRuntimePill } from './agentCard/AgentCardIdentityParts';

const BASE_CAPS: HarnessCapabilities = {
  structured_stream: true,
  system_prompt: true,
  resume: true,
  fork: false,
  reasoning_stream: true,
  mcp: false,
  sub_agents: false,
  plan_windows: true,
  list_models: true,
  asset_generation: false,
  reasoning: true,
  session_resume: true,
  session_fork: false,
  cost_reporting: true,
  web_tools: false,
  permission_rules: false,
  local_model_server: false,
  live_tool_events: true,
  holds_tool_limits: false,
};

function makeHarness(
  harnessId: string,
  displayName: string,
  models: HarnessOverview['descriptor']['models'],
  defaultModel: string | null = null,
  installed = true,
): HarnessOverview {
  return {
    descriptor: {
      harness_id: harnessId,
      harness_class: `${harnessId}Harness`,
      display_name: displayName,
      binary_name: harnessId.toLowerCase(),
      default_model: defaultModel,
      capabilities: BASE_CAPS,
      commands: [],
      models,
    },
    detection: {
      harness_id: harnessId,
      installed,
      version: installed ? '2.1.352' : null,
      resolved_path: installed ? `/opt/homebrew/bin/${harnessId.toLowerCase()}` : null,
      login: installed ? 'signed_in' : 'unknown',
    },
  };
}

function makeEmptyModelAgent(): AgentProfile {
  return {
    id: 'agt_cli_default',
    name: 'Claude Default Worker',
    role: 'Developer',
    project_id: null,
    runtime: {
      runtime_kind: 'cli_harness',
      provider: 'ClaudeCode',
      model: '',
      effort: null,
      system_prompt: 'Be helpful.',
      main_prompt: 'Solve {{brief}}.',
      tools: { read: true, edit: true, shell: false, web: false, library_item_ids: [] },
    },
    output_contract: { kind: 'text', expected_files: [] },
    budgets: { timeout_secs: 1800 },
    created_at_utc_ms: 1_700_000_000_000,
    updated_at_utc_ms: 1_700_000_000_000,
  };
}

afterEach(() => {
  cleanup();
});

describe('CLI default empty model ("") & live CLI model discovery UI', () => {
  it('ModelControl always exposes CLI default (and shows discovered default_model name when available)', () => {
    const liveHarness = makeHarness(
      'ClaudeCode',
      'Claude Code',
      [
        { id: 'claude-opus-5-5', label: 'Claude Opus 5.5', efforts: ['low', 'medium', 'high'] },
        { id: 'claude-sonnet-5-5', label: 'Claude Sonnet 5.5', efforts: ['low', 'medium', 'high'] },
      ],
      'claude-opus-5-5',
    );
    const onChange = vi.fn();

    const { rerender } = render(
      <ModelControl
        boundLayer="agent"
        provider="ClaudeCode"
        model=""
        effort={null}
        harnesses={[liveHarness]}
        modelTestId="mc-model"
        onChange={onChange}
      />,
    );

    const select = screen.getByTestId('mc-model');
    expect(select).toBeInstanceOf(HTMLSelectElement);
    if (!(select instanceof HTMLSelectElement)) return;
    expect(select.value).toBe('');
    expect(select.options[0]?.value).toBe('');
    expect(select.options[0]?.textContent).toBe('CLI default (Claude Opus 5.5)');
    expect(Array.from(select.options).map((o) => o.value)).toEqual([
      '',
      'claude-opus-5-5',
      'claude-sonnet-5-5',
    ]);

    // Switching back to empty selects CLI default (`model: null`)
    fireEvent.change(select, { target: { value: 'claude-sonnet-5-5' } });
    expect(onChange).toHaveBeenLastCalledWith({
      provider: 'ClaudeCode',
      model: 'claude-sonnet-5-5',
      effort: null,
    });
    fireEvent.change(select, { target: { value: '' } });
    expect(onChange).toHaveBeenLastCalledWith({
      provider: 'ClaudeCode',
      model: null,
      effort: null,
    });

    // Without live models yet, shows plain "CLI default"
    const emptyHarness = makeHarness('ClaudeCode', 'Claude Code', [], null);
    rerender(
      <ModelControl
        boundLayer="agent"
        provider="ClaudeCode"
        model={null}
        effort={null}
        harnesses={[emptyHarness]}
        modelTestId="mc-model"
        onChange={onChange}
      />,
    );
    expect(select.options[0]?.textContent).toBe('CLI default');
  });

  it('AgentProfileForm edits & saves model: "" cleanly as CLI default without forcing Custom model input', () => {
    const liveHarness = makeHarness(
      'ClaudeCode',
      'Claude Code',
      [{ id: 'claude-opus-5-5', label: 'Claude Opus 5.5', efforts: ['low', 'high'] }],
      'claude-opus-5-5',
    );
    const onSubmit =
      vi.fn<(payload: CreateAgentProfileRequest | UpdateAgentProfileRequest) => void>();

    const { container } = render(
      <AgentProfileForm
        initialAgent={makeEmptyModelAgent()}
        harnesses={[liveHarness]}
        existingAgents={[]}
        onSubmit={onSubmit}
        onCancel={vi.fn()}
      />,
    );

    const modelSelect = container.querySelector('#agent-model');
    expect(modelSelect).toBeInstanceOf(HTMLSelectElement);
    if (!(modelSelect instanceof HTMLSelectElement)) return;
    expect(modelSelect.value).toBe('');
    expect(modelSelect.options[0]?.textContent).toBe('CLI default (Claude Opus 5.5)');
    // Does NOT erroneously fall into the custom model input
    expect(container.querySelector('#agent-custom-model')).toBeNull();

    fireEvent.submit(screen.getByTestId('agent-profile-form'));
    expect(onSubmit).toHaveBeenCalledTimes(1);
    const submitted = onSubmit.mock.calls[0]?.[0];
    expect(submitted?.runtime.runtime_kind).toBe('cli_harness');
    if (submitted?.runtime.runtime_kind === 'cli_harness') {
      expect(submitted.runtime.model).toBe('');
    }
  });

  it('AgentProfileForm starts a new agent on CLI default when harness has models: [] (not yet refreshed)', () => {
    const emptyHarness = makeHarness('Codex', 'Codex', [], null);
    const onSubmit =
      vi.fn<(payload: CreateAgentProfileRequest | UpdateAgentProfileRequest) => void>();

    const { container } = render(
      <AgentProfileForm
        harnesses={[emptyHarness]}
        existingAgents={[]}
        onSubmit={onSubmit}
        onCancel={vi.fn()}
      />,
    );

    const modelSelect = container.querySelector('#agent-model');
    expect(modelSelect).toBeInstanceOf(HTMLSelectElement);
    if (!(modelSelect instanceof HTMLSelectElement)) return;
    expect(modelSelect.value).toBe('');
    expect(modelSelect.options[0]?.textContent).toBe('CLI default');
    expect(container.querySelector('#agent-custom-model')).toBeNull();

    const nameInput = container.querySelector('#agent-name');
    const roleInput = container.querySelector('#agent-role');
    expect(nameInput).toBeInstanceOf(HTMLInputElement);
    expect(roleInput).toBeInstanceOf(HTMLInputElement);
    if (!(nameInput instanceof HTMLInputElement) || !(roleInput instanceof HTMLInputElement)) return;
    fireEvent.change(nameInput, {
      target: { value: 'Codex Helper' },
    });
    fireEvent.change(roleInput, {
      target: { value: 'Coder' },
    });
    fireEvent.submit(screen.getByTestId('agent-profile-form'));

    expect(onSubmit).toHaveBeenCalledTimes(1);
    const submitted = onSubmit.mock.calls[0]?.[0];
    expect(submitted?.runtime.runtime_kind).toBe('cli_harness');
    if (submitted?.runtime.runtime_kind === 'cli_harness') {
      expect(submitted.runtime.model).toBe('');
    }
  });

  it('formatRuntimePill displays live CLI default_model or "CLI default" when runtime.model is empty', () => {
    const t = (key: MessageKey, params?: MessageParams): string =>
      translate(getLocale(), key, params);
    const agent = makeEmptyModelAgent();
    const emptyHarness = makeHarness('ClaudeCode', 'Claude Code', [], null);
    const liveHarness = makeHarness(
      'ClaudeCode',
      'Claude Code',
      [{ id: 'claude-opus-5-5', label: 'Claude Opus 5.5', efforts: [] }],
      'claude-opus-5-5',
    );

    expect(formatRuntimePill(t, agent.runtime, [emptyHarness])).toBe('Claude Code · CLI default');
    expect(formatRuntimePill(t, agent.runtime, [liveHarness])).toBe('Claude Code · Claude Opus 5.5');
  });
});
