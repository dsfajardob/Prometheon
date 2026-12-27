import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import type { AppSettings, DefaultCliResolution, EffectivePreferences, HarnessCapabilities, HarnessOverview } from '@prometheon/contracts';
import { Spec002ApiError, createHarnessConfigApiClient, newAgentFallback, useAgentRosterStore, useAppSettingsStore } from '@prometheon/domain';
import { setLocale } from '@prometheon/ui';
import type { HarnessConfigApiClient, WorkerApiClient } from '@prometheon/domain';
import DefaultsSection from './DefaultsSection';
import { defaultsSectionPlugin } from './builtinSections';
import { newAgentFallbackNoteIn } from './defaultCliWords';
import { SettingsClientsContext } from './SettingsPage';

const FORBIDDEN_CLASSES = /#[0-9a-f]{3,8}\b|\b(bg|text|border)-(zinc|slate|gray|neutral)-\d|\bbg-(black|white)\b|\bdark:|transition-all/i;

function harness(id: string, name: string, installed: boolean, hint: string): HarnessOverview {
  return {
    descriptor: {
      harness_id: id, harness_class: `${id}Harness`, display_name: name, binary_name: id.toLowerCase(), install_hint: hint,
      capabilities: { ...caps(), mcp: true },
      commands: [], models: [{ id: `${id}-m1`, label: `${name} M1`, efforts: ['low', 'high'] }, { id: `${id}-m2`, label: `${name} M2`, efforts: [] }],
    },
    detection: { harness_id: id, installed, login: 'unknown' },
  };
}
function caps(): HarnessCapabilities {
  return { structured_stream: false, system_prompt: false, resume: false, fork: false, reasoning_stream: false, mcp: false, sub_agents: false, plan_windows: false, list_models: false, asset_generation: false, reasoning: false, session_resume: false, session_fork: false, cost_reporting: false, web_tools: false, permission_rules: false, local_model_server: false };
}
const HARNESSES = [harness('Alpha', 'Alpha CLI', true, 'brew install alpha'), harness('Beta', 'Beta CLI', false, 'npm i -g beta')];

function setup(settings: AppSettings, cli: DefaultCliResolution, harnessClient?: HarnessConfigApiClient) {
  let current = settings;
  const effective = (): EffectivePreferences => ({ settings: current, sources: {}, default_cli: cli });
  const patchSettings = vi.fn((patch: AppSettings) => { current = { ...current, ...patch }; return Promise.resolve(current); });
  const workerClient: WorkerApiClient = {
    getSettings: vi.fn(() => Promise.resolve(current)), getEffectivePreferences: vi.fn(() => Promise.resolve(effective())), patchSettings,
    checkLocalModels: vi.fn(), uploadAgentAvatar: vi.fn(), deleteAgentAvatar: vi.fn(), agentAvatarUrl: (id) => `/api/agents/${id}/avatar`,
    exportSettings: vi.fn(), importSettings: vi.fn(), resetSettings: vi.fn(), getSettingsStorage: vi.fn(() => Promise.reject(new Error('offline'))),
  };
  useAppSettingsStore.setState({ settings, effective: effective(), projectEffective: {}, loading: false, fieldErrors: {} });
  render(
    <SettingsClientsContext.Provider value={{ harnesses: HARNESSES, workerClient, harnessClient }}>
      <DefaultsSection onDirtyChange={vi.fn()} focusedEntryId={null} />
    </SettingsClientsContext.Provider>,
  );
  return patchSettings;
}

describe('Defaults section (1440x900)', () => {
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { writable: true, value: 900 });
  });
  afterEach(() => { cleanup(); useAgentRosterStore.getState().reset(); vi.unstubAllGlobals(); vi.restoreAllMocks(); });

  it('offers Automatic and installed CLIs only, fills model and effort from the descriptor, and Automatic removes the key', async () => {
    const patch = setup({ default_cli: { harness_id: 'Alpha', model: 'Alpha-m1' } }, { status: 'ready', source: 'user', can_run_builder: true, chosen: { harness_id: 'Alpha', model: 'Alpha-m1' }, effective: { harness_id: 'Alpha', model: 'Alpha-m1' } });
    const options = (id: string): string[] => Array.from(within(screen.getByTestId(id)).getAllByRole('option')).map((o) => o.textContent ?? '');
    expect(options('settings-default-cli-select')).toEqual(['Automatic (first installed)', 'Alpha CLI']);
    expect(options('settings-default-cli-model')).toEqual(['CLI default', 'Alpha CLI M1', 'Alpha CLI M2']);
    expect(options('settings-default-cli-effort')).toEqual(['Model default', 'low', 'high']);
    expect(screen.getByTestId('settings-default-cli-status').textContent).toContain('use Alpha CLI · Alpha CLI M1.');
    fireEvent.change(screen.getByTestId('settings-default-cli-effort'), { target: { value: 'high' } });
    await waitFor(() => { expect(patch).toHaveBeenLastCalledWith({ default_cli: { harness_id: 'Alpha', model: 'Alpha-m1', effort: 'high' } }); });
    fireEvent.change(screen.getByTestId('settings-default-cli-select'), { target: { value: '' } });
    await waitFor(() => { expect(patch).toHaveBeenLastCalledWith({ default_cli: null }); });
    const classes = Array.from(document.querySelectorAll('[class]')).flatMap((el) => (el.getAttribute('class') ?? '').split(/\s+/));
    expect(classes.filter((c) => FORBIDDEN_CLASSES.test(c))).toEqual([]);
  });

  it.each([
    ['not_set', {}, { status: 'not_set', effective: { harness_id: 'Alpha' } }, 'use Alpha CLI · its default model, the first installed CLI.'],
    ['not_installed', { default_cli: { harness_id: 'Beta' } }, { status: 'not_installed', chosen: { harness_id: 'Beta' }, effective: { harness_id: 'Alpha' } }, 'Beta CLI is not installed. Builder chat will not run until it is installed or you choose another; new agents and templates start from Alpha CLI · its default model meanwhile.'],
    ['none_installed', {}, { status: 'none_installed', can_run_builder: false }, 'No CLI is installed'],
    ['cannot use tools', {}, { status: 'not_set', effective: { harness_id: 'Alpha' }, can_run_builder: false }, 'Builder chat needs a CLI that can use tools.'],
  ] as const)('says what runs: %s', async (name, settings, cli, text) => {
    const refreshHarnesses = vi.fn(() => Promise.resolve([...HARNESSES]));
    const client = name === 'not_installed' ? { ...createHarnessConfigApiClient('http://127.0.0.1:1'), refreshHarnesses } : undefined;
    setup(settings, { source: 'app_default', can_run_builder: true, ...cli }, client);
    expect(screen.getByTestId('settings-default-cli-status').textContent).toContain(text);
    if (name === 'not_installed') {
      expect(screen.getByRole('option', { name: 'Beta CLI (not installed)' })).toBeDefined();
      fireEvent.click(screen.getByTestId('settings-default-cli-check'));
      await waitFor(() => { expect(refreshHarnesses).toHaveBeenCalledTimes(1); });
    }
    if (name === 'none_installed') {
      expect(screen.queryByTestId('settings-default-cli-check')).toBeNull();
      expect(screen.getAllByTestId('settings-default-cli-install-hint').map((e) => e.textContent)).toEqual(['Alpha CLI: brew install alpha', 'Beta CLI: npm i -g beta']);
    }
  });

  it('keeps auto-decide and cards at once under New sessions, saves on Enter, and shows a refused write', async () => {
    const patch = setup({}, { status: 'not_set', source: 'app_default', can_run_builder: true, effective: { harness_id: 'Alpha' } });
    fireEvent.click(screen.getByTestId('settings-default-yolo-switches'));
    fireEvent.click(screen.getByTestId('settings-default-yolo-switches-switch-approve_card'));
    await waitFor(() => { expect(patch).toHaveBeenLastCalledWith({ default_yolo: { auto_resolve_gates: ['approve_card'] } }); });
    const cards = screen.getByTestId('settings-max-parallel-input');
    expect(cards.className).toContain('tabular-nums');
    fireEvent.change(cards, { target: { value: '3' } });
    fireEvent.keyDown(cards, { key: 'Enter' });
    await waitFor(() => { expect(patch).toHaveBeenLastCalledWith({ default_max_parallel_cards: 3 }); });
    patch.mockRejectedValueOnce(new Spec002ApiError(422, 'Refused', [{ field: 'default_max_parallel_cards', code: 'invalid_field', message: 'Too many cards' }]));
    fireEvent.change(cards, { target: { value: '999' } });
    fireEvent.blur(cards);
    expect(await screen.findByText('Too many cards')).toBeDefined();
    expect(screen.getByTestId('settings-cards-at-once-reset')).toBeDefined();
  });

  it('says the Default CLI row, its choices and a new agent fallback in Spanish, keeping CLI names as given', () => {
    setLocale('es');
    try {
      setup({ default_cli: { harness_id: 'Beta' } }, { status: 'not_installed', source: 'user', can_run_builder: true, chosen: { harness_id: 'Beta' }, effective: { harness_id: 'Alpha' } });
      const status = screen.getByTestId('settings-default-cli-status').textContent ?? '';
      expect(status).toContain('Beta CLI no está instalada. El chat del Builder no se ejecutará hasta que esté instalada o elijas otra');
      expect(status).toContain('Alpha CLI · su modelo por defecto');
      const options = Array.from(within(screen.getByTestId('settings-default-cli-select')).getAllByRole('option')).map((o) => o.textContent);
      expect(options).toEqual(['Automática (la primera instalada)', 'Alpha CLI', 'Beta CLI (no instalada)']);
      const fallback = newAgentFallback({ status: 'model_unavailable', source: 'user', can_run_builder: true, chosen: { harness_id: 'Alpha', model: 'old-m' }, effective: { harness_id: 'Alpha', model: 'Alpha-m1' } }, HARNESSES);
      expect(newAgentFallbackNoteIn(fallback, 'es')).toBe('Alpha CLI ya no ofrece old-m. Este agente empieza con Alpha CLI · Alpha CLI M1 en su lugar.');
      expect(newAgentFallbackNoteIn(fallback, 'en')).toBe('Alpha CLI no longer offers old-m. This agent starts from Alpha CLI · Alpha CLI M1 instead.');
      expect(newAgentFallbackNoteIn(null, 'es')).toBeNull();
    } finally {
      setLocale(null);
    }
  });

  it('lists its rows for search at order 20', () => {
    expect(defaultsSectionPlugin.order).toBe(20);
    expect(defaultsSectionPlugin.searchEntries?.().map((e) => e.id)).toEqual(['default-cli', 'default-model', 'default-effort', 'auto-decide', 'cards-at-once']);
  });
});
