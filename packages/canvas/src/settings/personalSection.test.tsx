import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import type { AppSettings, EffectivePreferences } from '@prometheon/contracts';
import { useAppSettingsStore, useSessionStore } from '@prometheon/domain';
import type { WorkerApiClient } from '@prometheon/domain';
import { makeSession, makeTurn } from '@prometheon/domain/testing';
import { BoardView } from '../session/BoardView';
import { TurnView } from '../session/TurnView';
import PersonalSection from './PersonalSection';
import { personalSectionPlugin } from './builtinSections';
import { SettingsClientsContext } from './SettingsPage';

const FORBIDDEN_CLASSES = /#[0-9a-f]{3,8}\b|\b(bg|text|border)-(zinc|slate|gray|neutral)-\d|\bbg-(black|white)\b|\bdark:|transition-all/i;

function setup(settings: AppSettings): ReturnType<typeof vi.fn> {
  let current = settings;
  const patchSettings = vi.fn((patch: AppSettings) => { current = { ...current, ...patch }; return Promise.resolve(current); });
  const effective = (): EffectivePreferences => ({ settings: current, sources: {}, default_cli: { status: 'none_installed', source: 'app_default', can_run_builder: false } });
  const workerClient: WorkerApiClient = {
    getSettings: vi.fn(() => Promise.resolve(current)), getEffectivePreferences: vi.fn(() => Promise.resolve(effective())), patchSettings,
    checkLocalModels: vi.fn(), uploadAgentAvatar: vi.fn(), deleteAgentAvatar: vi.fn(), agentAvatarUrl: (id) => `/api/agents/${id}/avatar`,
    exportSettings: vi.fn(), importSettings: vi.fn(), resetSettings: vi.fn(), getSettingsStorage: vi.fn(() => Promise.reject(new Error('offline'))),
  };
  useAppSettingsStore.setState({ settings, effective: effective(), projectEffective: {}, loading: false, fieldErrors: {} });
  render(
    <SettingsClientsContext.Provider value={{ workerClient }}>
      <PersonalSection onDirtyChange={vi.fn()} focusedEntryId={null} />
    </SettingsClientsContext.Provider>,
  );
  return patchSettings;
}

describe('Personal section (1440x900)', () => {
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { writable: true, value: 900 });
  });
  afterEach(() => { cleanup(); vi.restoreAllMocks(); });

  it('saves each row on change, the name on Enter or blur, Reset sends null, and no Git field exists', async () => {
    const patch = setup({ start_page: 'flows' });
    const options = (id: string): string[] => within(screen.getByTestId(id)).getAllByRole('option').map((o) => o.textContent ?? '');
    expect(options('settings-time-format-select')).toEqual(['24-hour', '12-hour']);
    expect(options('settings-date-format-select')).toHaveLength(3);
    const today = new Date();
    expect(options('settings-date-format-select')).toContain(`${String(today.getFullYear())}-${String(today.getMonth() + 1).padStart(2, '0')}-${String(today.getDate()).padStart(2, '0')}`);
    expect(options('settings-start-screen-select')).toEqual(['Home', 'Dashboard', 'Sessions', 'Agents', 'Library', 'Flows', 'Builder']);

    const name = screen.getByTestId('settings-display-name-input');
    expect(name.getAttribute('maxLength')).toBe('80');
    fireEvent.change(name, { target: { value: '  Ada  ' } });
    fireEvent.keyDown(name, { key: 'Enter' });
    await waitFor(() => { expect(patch).toHaveBeenLastCalledWith({ profile: { display_name: 'Ada' } }); });
    fireEvent.change(name, { target: { value: '' } });
    fireEvent.blur(name);
    await waitFor(() => { expect(patch).toHaveBeenLastCalledWith({ profile: null }); });

    for (const [testId, value, body] of [
      ['settings-time-format-select', 'h12', { locale: { hour_cycle: 'h12' } }],
      ['settings-date-format-select', 'iso', { locale: { date_style: 'iso' } }],
      ['settings-start-screen-select', 'watch', { start_page: 'watch' }],
    ] as const) {
      fireEvent.change(screen.getByTestId(testId), { target: { value } });
      await waitFor(() => { expect(patch).toHaveBeenLastCalledWith(body); });
    }
    fireEvent.click(screen.getByTestId('settings-start-screen-reset'));
    await waitFor(() => { expect(patch).toHaveBeenLastCalledWith({ start_page: null }); });

    expect(screen.getByTestId('settings-git-identity-note').textContent).toContain("each repository's own Git identity");
    expect(screen.queryByText(/email|avatar/i)).toBeNull();
    const classes = Array.from(document.querySelectorAll('[class]')).flatMap((el) => (el.getAttribute('class') ?? '').split(/\s+/));
    expect(classes.filter((c) => FORBIDDEN_CLASSES.test(c))).toEqual([]);
    expect(personalSectionPlugin.order).toBe(10);
  });

  it('lists the three undoable confirmations under Ask before, on by default, each naming its undo', async () => {
    const patch = setup({});
    const actions = ['duplicate_flow', 'delete_flow', 'delete_nodes'] as const;
    for (const action of actions) {
      const row = screen.getByTestId(`settings-ask-${action}`);
      expect(row.textContent).toMatch(/undo/i);
      expect(screen.getByTestId(`settings-ask-${action}-switch`)).toHaveProperty('checked', true);
    }
    expect(screen.getByText('Ask before')).toBeTruthy();
    fireEvent.click(screen.getByTestId('settings-ask-delete_flow-switch'));
    await waitFor(() => { expect(patch).toHaveBeenLastCalledWith({ confirmations: { skip: ['delete_flow'] } }); });
    await waitFor(() => { expect(screen.getByTestId('settings-ask-delete_flow-switch')).toHaveProperty('checked', false); });
    fireEvent.click(screen.getByTestId('settings-ask-delete_flow-reset'));
    await waitFor(() => { expect(patch).toHaveBeenLastCalledWith({ confirmations: null }); });
  });

  it.each([
    ['the display name', { profile: { display_name: 'Ada' } }, 'Ada'],
    ['You without one', {}, 'You'],
  ] as const)('records %s as card author and message speaker', async (_label, settings, expected) => {
    useAppSettingsStore.setState({ settings });
    const addCard = vi.fn(() => Promise.resolve(null));
    const updateTurn = vi.fn(() => Promise.resolve(null));
    useSessionStore.setState({ addCard, updateTurn });
    const turn = makeTurn({ id: 'trn_1', session_id: 'ses_1' });
    const session = makeSession({ id: 'ses_1', turns: [turn], cards: [] });
    const viewProps = { session, agents: [], flows: [], selectedTurnId: turn.id, onSelectTurn: vi.fn(), onOpenView: vi.fn(), visibleViewIds: ['turn', 'board'] as const, onAddTurn: vi.fn() };
    render(<BoardView {...viewProps} />);
    fireEvent.click(screen.getByTestId('board-add-card-toggle'));
    const title = screen.getByPlaceholderText('Card title...');
    fireEvent.change(title, { target: { value: 'A card' } });
    fireEvent.submit(title.closest('form') ?? title);
    await waitFor(() => { expect(addCard).toHaveBeenCalledWith('ses_1', expect.objectContaining({ author_name: expected })); });
    cleanup();
    render(<TurnView {...viewProps} />);
    const message = screen.getByLabelText('Message to this turn');
    fireEvent.change(message, { target: { value: 'hello' } });
    fireEvent.submit(message.closest('form') ?? message);
    await waitFor(() => {
      expect(updateTurn).toHaveBeenCalledWith('ses_1', 'trn_1', expect.objectContaining({ add_conversation: expect.objectContaining({ speaker: expected }) }));
    });
  });
});
