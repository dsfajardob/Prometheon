import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import type { AppSettings, HarnessEnvFacts, HarnessOverview } from '@prometheon/contracts';
import { Spec002ApiError, useAppSettingsStore } from '@prometheon/domain';
import type { WorkerApiClient } from '@prometheon/domain';
import { BuilderKeysSettings } from './BuilderKeysSettings';
import { SettingsClientsContext } from './SettingsPage';

const FORBIDDEN_CLASSES = /#[0-9a-f]{3,8}\b|\b(bg|text|border)-(zinc|slate|gray|neutral)-\d|\bbg-(black|white)\b|\bdark:|transition-all/i;

// Claude Code and Pi both declare the first key; Codex has no list of its own, so it adds no row.
const FACTS: Record<string, HarnessEnvFacts> = {
  ClaudeCode: { billing_env_vars: [{ name: 'ANTHROPIC_API_KEY', effect: 'Bills your API account.' }] },
  Pi: { billing_env_vars: [{ name: 'ANTHROPIC_API_KEY', effect: 'Bills that account.' }, { name: 'OPENAI_API_KEY', effect: 'Bills that account.' }] },
  Codex: { billing_undeclared: true },
};

const CLAUDE: HarnessOverview = {
  descriptor: { harness_id: 'ClaudeCode', harness_class: 'ClaudeCodeHarness', display_name: 'Claude Code', binary_name: 'claude', capabilities: {
    structured_stream: false, system_prompt: false, resume: false, fork: false, reasoning_stream: false, mcp: true, sub_agents: false, plan_windows: false, list_models: false,
    asset_generation: false, reasoning: false, session_resume: false, session_fork: false, cost_reporting: false, web_tools: false, permission_rules: false, local_model_server: false,
  }, commands: [], models: [] },
  detection: { harness_id: 'ClaudeCode', installed: true, login: 'unknown' },
};

function setup(settings: AppSettings) {
  let current = settings;
  const patchSettings = vi.fn((patch: AppSettings) => { current = { ...current, ...patch }; return Promise.resolve(current); });
  const workerClient: WorkerApiClient = {
    getSettings: vi.fn(() => Promise.resolve(current)), getEffectivePreferences: vi.fn(() => Promise.reject(new Error('unused'))), patchSettings,
    checkLocalModels: vi.fn(), uploadAgentAvatar: vi.fn(), deleteAgentAvatar: vi.fn(), agentAvatarUrl: (id) => `/api/agents/${id}/avatar`,
    exportSettings: vi.fn(), importSettings: vi.fn(), resetSettings: vi.fn(), getSettingsStorage: vi.fn(() => Promise.reject(new Error('offline'))),
  };
  useAppSettingsStore.setState({ settings, effective: null, projectEffective: {}, loading: false, fieldErrors: {} });
  const environmentClient = { getHarnessFacts: vi.fn(() => Promise.resolve(FACTS)) };
  render(
    <SettingsClientsContext.Provider value={{ workerClient, environmentClient }}>
      <BuilderKeysSettings harnesses={[CLAUDE]} />
    </SettingsClientsContext.Provider>,
  );
  return patchSettings;
}

describe('Keys the Builder may use (1440x900)', () => {
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { writable: true, value: 900 });
  });
  afterEach(() => { cleanup(); vi.restoreAllMocks(); });

  it('offers one tick per key any CLI declares, off by default, saves its name, and says who bills it and how far one tick reaches', async () => {
    const patch = setup({ builder_billing_opt_in: ['GONE_KEY'] });
    const rule = await screen.findByTestId('settings-builder-keys-rule');
    expect(rule.textContent).toContain('A ticked key is billed by whoever issued it, not by your plan.');
    expect(rule.textContent).toContain('One tick gives the key to the Builder on every CLI that is held to it: the CLIs named beside it, and any CLI with no list of its own.');
    // A stored tick no CLI declares any more is shown with its note until the next save.
    expect(screen.getByTestId('settings-builder-key-GONE_KEY')).toHaveProperty('checked', true);
    expect(screen.getByText('No CLI declares this name any more: it is dropped at the next save.')).toBeTruthy();
    fireEvent.click(screen.getByTestId('settings-builder-keys-more'));
    // The union, once per name, with the CLIs that declare it; nothing is ticked.
    const rows = screen.getAllByTestId(/^settings-builder-key-[A-Z]/).filter((el) => el.getAttribute('data-testid') !== 'settings-builder-key-GONE_KEY');
    expect(rows.map((el) => [el.getAttribute('data-testid'), el instanceof HTMLInputElement && el.checked])).toEqual([
      ['settings-builder-key-ANTHROPIC_API_KEY', false], ['settings-builder-key-OPENAI_API_KEY', false],
    ]);
    expect(screen.getByText('· Claude Code, Pi')).toBeTruthy();
    expect(document.querySelectorAll('input:not([type="checkbox"])')).toHaveLength(0);
    fireEvent.click(screen.getByTestId('settings-builder-key-OPENAI_API_KEY'));
    await waitFor(() => { expect(patch).toHaveBeenLastCalledWith({ builder_billing_opt_in: ['GONE_KEY', 'OPENAI_API_KEY'] }); });
    const classes = Array.from(document.querySelectorAll('[class]')).flatMap((el) => (el.getAttribute('class') ?? '').split(/\s+/));
    expect(classes.filter((c) => FORBIDDEN_CLASSES.test(c))).toEqual([]);
  });

  it('shows a refused write under the block', async () => {
    const patch = setup({});
    patch.mockRejectedValueOnce(new Spec002ApiError(422, 'Refused', [{ field: 'builder_billing_opt_in[0]', code: 'unknown_billing_name', message: 'Only a billing variable that a CLI declares can be ticked.' }]));
    fireEvent.click(await screen.findByTestId('settings-builder-keys-more'));
    fireEvent.click(screen.getByTestId('settings-builder-key-ANTHROPIC_API_KEY'));
    expect((await screen.findByTestId('settings-builder-keys-error')).textContent).toBe('Only a billing variable that a CLI declares can be ticked.');
  });
});
