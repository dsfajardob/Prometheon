import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import type { EffectivePreferences, HarnessCapabilities, HarnessOverview, Project, UpdateProjectRequest } from '@prometheon/contracts';
import { parseProjectSettings, serializeUpdateProjectRequest, useAgentRosterStore, useAppSettingsStore } from '@prometheon/domain';
import type { WorkerApiClient } from '@prometheon/domain';
import { setLocale } from '@prometheon/ui';
import { ProjectSettingsTab } from './ProjectSettingsTab';

const FORBIDDEN_CLASSES = /#[0-9a-f]{3,8}\b|\b(bg|text|border)-(zinc|slate|gray|neutral)-\d|\bbg-(black|white)\b|\bdark:|transition-all/i;

function harness(id: string, installed: boolean): HarnessOverview {
  const capabilities: HarnessCapabilities = {
    structured_stream: false, system_prompt: false, resume: false, fork: false, reasoning_stream: false, mcp: false, sub_agents: false,
    plan_windows: false, list_models: false, asset_generation: false, reasoning: false, session_resume: false, session_fork: false,
    cost_reporting: false, web_tools: false, permission_rules: false, local_model_server: false,
  };
  return {
    descriptor: { harness_id: id, harness_class: `${id}Harness`, display_name: `${id} CLI`, binary_name: id.toLowerCase(), capabilities, commands: [], models: [] },
    detection: { harness_id: id, installed, login: 'unknown' },
  };
}

const USER: EffectivePreferences = {
  settings: { default_cli: { harness_id: 'Alpha', model: 'alpha-model', effort: 'high' }, default_max_parallel_cards: 2 },
  sources: { default_cli: 'user', default_max_parallel_cards: 'user' },
  default_cli: { status: 'ready', source: 'user', can_run_builder: true },
};

function setup(settings: NonNullable<Project['settings']>) {
  const project: Project = {
    id: 'p1', name: 'Demo', description: '', root_path: '/repos/demo', asset_output_subdir: '.', linked_folders: [],
    core_instruction: '', created_at_utc_ms: 1, updated_at_utc_ms: 1, available: true, settings,
  };
  const projectEff: EffectivePreferences = {
    ...USER,
    settings: { ...USER.settings, ...settings.preferences },
    sources: settings.preferences?.default_cli != null ? { ...USER.sources, default_cli: 'project' } : USER.sources,
  };
  const getEffectivePreferences = vi.fn(() => Promise.resolve(projectEff));
  const settingsClient: Pick<WorkerApiClient, 'getSettings' | 'patchSettings' | 'getEffectivePreferences'> = {
    getSettings: vi.fn(), patchSettings: vi.fn(), getEffectivePreferences,
  };
  const onUpdateProject = vi.fn((req: UpdateProjectRequest) => Promise.resolve({ ...project, settings: req.settings ?? null }));
  render(<ProjectSettingsTab project={project} onUpdateProject={onUpdateProject} settingsClient={settingsClient} />);
  return { onUpdateProject, getEffectivePreferences };
}

describe('Project settings tab: defaults for this project (1440x900)', () => {
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { writable: true, value: 900 });
    useAgentRosterStore.setState({ harnesses: [harness('Alpha', true), harness('Beta', true), harness('Gamma', false)] });
    useAppSettingsStore.setState({ settings: {}, effective: USER, projectEffective: {}, loading: false, fieldErrors: {} });
  });
  afterEach(() => { cleanup(); useAgentRosterStore.getState().reset(); vi.restoreAllMocks(); });

  it('shows the inherited values from your settings, then a project value with Reset, and saves it as preferences', async () => {
    const { onUpdateProject, getEffectivePreferences } = setup({ yolo: { auto_answer_questions: true } });
    await waitFor(() => { expect(getEffectivePreferences).toHaveBeenCalledWith('p1'); });
    const select = screen.getByTestId('project-settings-default-cli-select');
    expect(select).toHaveProperty('value', 'Alpha');
    expect(within(select).getAllByRole('option').map((o) => o.textContent)).toEqual(['Alpha CLI', 'Beta CLI']);
    expect(screen.getByTestId('project-settings-default-cli-source').textContent).toBe('From your settings');
    expect(screen.getByTestId('project-settings-cards-input')).toHaveProperty('value', '2');
    expect(screen.queryByTestId('project-settings-default-cli-reset')).toBeNull();

    fireEvent.change(select, { target: { value: 'Beta' } });
    expect(screen.getByTestId('project-settings-default-cli-source').textContent).toBe('Set for this project');
    fireEvent.click(screen.getByTestId('project-settings-default-cli-reset'));
    expect(screen.getByTestId('project-settings-default-cli-source').textContent).toBe('From your settings');
    expect(select).toHaveProperty('value', 'Alpha');

    fireEvent.change(screen.getByTestId('project-settings-cards-input'), { target: { value: '4' } });
    expect(screen.getByTestId('project-settings-cards-at-once-source').textContent).toBe('Set for this project');
    // A project CLI never carries the user's model or effort across.
    fireEvent.change(select, { target: { value: 'Beta' } });
    fireEvent.click(screen.getByTestId('project-settings-save'));
    await waitFor(() => { expect(onUpdateProject).toHaveBeenCalledTimes(1); });
    expect(onUpdateProject.mock.calls[0]?.[0].settings).toMatchObject({ yolo: { auto_answer_questions: true } });
    expect(onUpdateProject.mock.calls[0]?.[0].settings?.preferences).toEqual({ default_cli: { harness_id: 'Beta' }, default_max_parallel_cards: 4 });
    const classes = Array.from(document.querySelectorAll('[class]')).flatMap((el) => (el.getAttribute('class') ?? '').split(/\s+/));
    expect(classes.filter((c) => FORBIDDEN_CLASSES.test(c))).toEqual([]);
  });

  it('shows a saved override as set for this project, and Reset returns it to your settings on save', async () => {
    const { onUpdateProject } = setup({ preferences: { default_cli: { harness_id: 'Beta' } } });
    expect(screen.getByTestId('project-settings-default-cli-select')).toHaveProperty('value', 'Beta');
    expect(screen.getByTestId('project-settings-default-cli-source').textContent).toBe('Set for this project');
    fireEvent.click(screen.getByTestId('project-settings-default-cli-reset'));
    await waitFor(() => { expect(screen.getByTestId('project-settings-default-cli-select')).toHaveProperty('value', 'Alpha'); });
    fireEvent.click(screen.getByTestId('project-settings-save'));
    await waitFor(() => { expect(onUpdateProject).toHaveBeenCalledTimes(1); });
    expect(onUpdateProject.mock.calls[0]?.[0].settings?.preferences).toEqual({ default_cli: null, default_max_parallel_cards: null });
  });

  it('keeps the YOLO switches and preferences read from the daemon when another field is saved', async () => {
    const wire = { yolo: { auto_resolve_gates: ['approve_card'], auto_answer_questions: true }, preferences: { default_cli: { harness_id: 'Beta', model: null }, default_max_parallel_cards: 3 } };
    const { onUpdateProject } = setup(parseProjectSettings(wire, 'settings'));
    fireEvent.change(screen.getByTestId('project-settings-description'), { target: { value: 'Changed' } });
    fireEvent.click(screen.getByTestId('project-settings-save'));
    await waitFor(() => { expect(onUpdateProject).toHaveBeenCalledTimes(1); });
    const req = onUpdateProject.mock.calls[0]?.[0];
    expect(req !== undefined ? serializeUpdateProjectRequest(req).settings : null).toMatchObject(wire);
  });

  it('speaks Spanish, keeps the project name and env names as given, and refuses a value in Spanish', async () => {
    setLocale('es');
    try {
      setup({ env_names: ['CARGO_HOME'] });
      expect(screen.getByTestId('project-settings-tab').textContent).toContain('Ajustes del proyecto');
      expect(screen.getByTestId('project-settings-name')).toHaveProperty('value', 'Demo');
      expect(screen.getByTestId('project-settings-commit-author-KeepAgentName').textContent).toBe('Mantener el nombre del agente');
      expect(screen.getByTestId('project-settings-env-remove-CARGO_HOME').getAttribute('aria-label')).toBe('Quitar CARGO_HOME');
      fireEvent.change(screen.getByTestId('project-settings-env-input'), { target: { value: 'A=1' } });
      expect(screen.getByTestId('project-settings-env-error').textContent).toBe("Escribe solo el nombre de la variable (sin '=' ni valor).");
      expect(screen.getByTestId('project-settings-save').textContent).toBe('Guardar ajustes');
    } finally {
      setLocale(null);
    }
  });
});
