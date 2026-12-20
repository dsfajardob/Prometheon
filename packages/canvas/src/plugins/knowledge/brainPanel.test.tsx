import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import type {
  PluginHostApi,
  PluginSurfaceDef,
  PluginSurfaceScope,
  PluginToolResult,
  PluginViewData,
  Value,
} from '@prometheon/contracts';
import { BrainPanel } from './BrainPanel';
import { TurnBrainWrites } from './TurnBrainWrites';
import { BRAIN_SURFACE, TURN_BRAIN_WRITES_SURFACE, createKnowledgeUi } from './index';

const BRAIN_SURFACE_DEF: PluginSurfaceDef = {
  id: BRAIN_SURFACE,
  title: 'Brain',
  slot: 'project_section',
  view: 'key_value',
  data_file: 'brain/state.json',
  actions: ['brain_undo', 'brain_clear'],
};

const TURN_SURFACE_DEF: PluginSurfaceDef = {
  id: TURN_BRAIN_WRITES_SURFACE,
  title: 'Brain writes',
  slot: 'session_view_section',
  session_view: 'turn',
  view: 'table',
  data_file: 'brain/history.json',
  actions: ['brain_undo'],
};

const PROJECT_SCOPE: PluginSurfaceScope = {
  kind: 'project',
  workspace: '/tmp/ws',
};

const OK_RESULT: PluginToolResult = {
  plugin_id: 'knowledge',
  tool: 'brain_undo',
  reason: 'action',
  duration_ms: 4,
  outcome: 'ok',
  content: { ok: true },
  is_error: false,
};

function sampleState(): Value {
  return {
    schema_version: 'brain-state.v1',
    last_seq: 5,
    updated_at_utc_ms: 1700000005000,
    values: {
      market: {
        value: 'bull',
        seq: 1,
        written_at_utc_ms: 1700000001000,
        actor: {
          kind: 'agent',
          agent_id: 'analyst',
          node_id: 'node_1',
          session_id: 'sess_1',
          turn_id: 'turn_1',
        },
      },
      'market.latest': {
        value: { price: 42 },
        seq: 4,
        written_at_utc_ms: 1700000004000,
        actor: {
          kind: 'agent',
          agent_id: 'researcher',
          node_id: 'node_2',
          session_id: 'sess_1',
          turn_id: 'turn_2',
        },
      },
      marketing: {
        value: 'campaign-q4',
        seq: 5,
        written_at_utc_ms: 1700000005000,
        actor: {
          kind: 'user',
          label: 'alice',
        },
      },
    },
  };
}

function sampleHistory(): Value {
  return {
    schema_version: 'brain-state.v1',
    last_seq: 5,
    entries: [
      {
        seq: 1,
        op: 'write',
        name: 'market',
        value: 'bull',
        written_at_utc_ms: 1700000001000,
        actor: {
          kind: 'agent',
          agent_id: 'analyst',
          node_id: 'node_1',
          session_id: 'sess_1',
          turn_id: 'turn_1',
        },
        undone: false,
      },
      {
        seq: 2,
        op: 'write',
        name: 'market.latest',
        value: { price: 10 },
        written_at_utc_ms: 1700000002000,
        actor: {
          kind: 'agent',
          agent_id: 'researcher',
          node_id: 'node_2',
          session_id: 'sess_1',
          turn_id: 'turn_1',
        },
        undone: false,
      },
      {
        seq: 3,
        op: 'write',
        name: 'market.latest',
        value: { price: 99 },
        written_at_utc_ms: 1700000003000,
        actor: {
          kind: 'agent',
          agent_id: 'researcher',
          node_id: 'node_2',
          session_id: 'sess_1',
          turn_id: 'turn_1',
        },
        undone: true,
        undone_at_utc_ms: 1700000003500,
        undone_seq: 3,
      },
      {
        seq: 4,
        op: 'write',
        name: 'market.latest',
        value: { price: 42 },
        written_at_utc_ms: 1700000004000,
        actor: {
          kind: 'agent',
          agent_id: 'researcher',
          node_id: 'node_2',
          session_id: 'sess_1',
          turn_id: 'turn_2',
        },
        undone: false,
      },
      {
        seq: 5,
        op: 'write',
        name: 'marketing',
        value: 'campaign-q4',
        written_at_utc_ms: 1700000005000,
        actor: {
          kind: 'user',
          label: 'alice',
        },
        undone: false,
      },
    ],
  };
}

function makeHost(overrides: Partial<PluginHostApi> = {}): PluginHostApi {
  const loadJson = vi.fn((relPath: string): Promise<Value | null> => {
    if (relPath === 'brain/state.json') {
      return Promise.resolve(sampleState());
    }
    if (relPath === 'brain/history.json') {
      return Promise.resolve(sampleHistory());
    }
    return Promise.resolve(null);
  });
  return {
    loadData: vi.fn(() => Promise.resolve<PluginViewData>({ kind: 'text', text: '' })),
    loadJson,
    refreshTick: 0,
    runAction: vi.fn(() => Promise.resolve(OK_RESULT)),
    loadTraces: vi.fn(() => Promise.resolve([])),
    openSurface: vi.fn(),
    ...overrides,
  };
}

describe('Knowledge Brain UI (STATE-04)', () => {
  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  it('registers brain and turn_brain_writes surfaces in createKnowledgeUi', () => {
    const ui = createKnowledgeUi();
    expect(ui.components[BRAIN_SURFACE]).toBeTypeOf('function');
    expect(ui.components[TURN_BRAIN_WRITES_SURFACE]).toBeTypeOf('function');
  });

  it('loads Brain state and filters by exact prefix or dotted descendants only', async () => {
    const host = makeHost();
    render(
      <BrainPanel
        pluginId="knowledge"
        surface={BRAIN_SURFACE_DEF}
        scope={PROJECT_SCOPE}
        host={host}
      />,
    );

    expect(await screen.findByTestId('brain-row-market')).toBeTruthy();
    expect(screen.getByTestId('brain-row-market.latest')).toBeTruthy();
    expect(screen.getByTestId('brain-row-marketing')).toBeTruthy();
    expect(screen.getByText('analyst (node_1)')).toBeTruthy();
    expect(screen.getByText('alice')).toBeTruthy();

    fireEvent.change(screen.getByTestId('brain-prefix-filter'), {
      target: { value: 'market' },
    });

    expect(screen.getByTestId('brain-row-market')).toBeTruthy();
    expect(screen.getByTestId('brain-row-market.latest')).toBeTruthy();
    expect(screen.queryByTestId('brain-row-marketing')).toBeNull();
    expect(screen.getByTestId('brain-state-count').textContent).toBe('2 / 3');
  });

  it('opens BrainHistoryDrawer with full provenance and allows Undo only on the newest active write', async () => {
    const runAction = vi.fn(() => Promise.resolve(OK_RESULT));
    const loadJson = vi.fn((relPath: string): Promise<Value | null> =>
      Promise.resolve(relPath === 'brain/state.json' ? sampleState() : sampleHistory()),
    );
    const host = makeHost({ runAction, loadJson });

    render(
      <BrainPanel
        pluginId="knowledge"
        surface={BRAIN_SURFACE_DEF}
        scope={PROJECT_SCOPE}
        host={host}
      />,
    );

    fireEvent.click(await screen.findByTestId('brain-row-market.latest'));
    const drawer = await screen.findByTestId('brain-history-drawer');
    expect(within(drawer).getByText('market.latest')).toBeTruthy();
    expect(within(drawer).getAllByText('sess_1').length).toBeGreaterThan(0);
    expect(within(drawer).getAllByText('turn_2').length).toBeGreaterThan(0);
    expect(within(drawer).getAllByText('node_2').length).toBeGreaterThan(0);
    expect(within(drawer).getAllByText('researcher').length).toBeGreaterThan(0);
    expect(within(drawer).getByTestId('brain-history-undone-3')).toBeTruthy();

    // Only newest active write (#4) gets an Undo button; superseded (#2) and undone (#3) do not.
    expect(within(drawer).getByTestId('brain-history-undo-4')).toBeTruthy();
    expect(within(drawer).queryByTestId('brain-history-undo-3')).toBeNull();
    expect(within(drawer).queryByTestId('brain-history-undo-2')).toBeNull();

    const callsBefore = loadJson.mock.calls.length;
    fireEvent.click(within(drawer).getByTestId('brain-history-undo-4'));

    await waitFor(() => {
      expect(runAction).toHaveBeenCalledWith('brain_undo', {
        name: 'market.latest',
        seq: 4,
      });
    });
    await waitFor(() => {
      expect(loadJson.mock.calls.length).toBeGreaterThan(callsBefore);
    });
  });

  it('opens Clear AlertDialog requiring a non-empty exact name or prefix (never clear-all)', async () => {
    const runAction = vi.fn(() => Promise.resolve(OK_RESULT));
    const host = makeHost({ runAction });

    render(
      <BrainPanel
        pluginId="knowledge"
        surface={BRAIN_SURFACE_DEF}
        scope={PROJECT_SCOPE}
        host={host}
      />,
    );

    await screen.findByTestId('brain-row-market');
    fireEvent.click(screen.getByTestId('brain-clear-open'));

    const dialog = await screen.findByTestId('brain-clear-dialog');
    expect(dialog.getAttribute('role')).toBe('alertdialog');

    const confirmBtn = screen.getByTestId<HTMLButtonElement>('brain-clear-confirm');
    expect(confirmBtn.disabled).toBe(true);

    // Exact name clear
    fireEvent.change(screen.getByTestId('brain-clear-scope-input'), {
      target: { value: 'market.latest' },
    });
    expect(confirmBtn.disabled).toBe(false);
    fireEvent.click(confirmBtn);

    await waitFor(() => {
      expect(runAction).toHaveBeenCalledWith('brain_clear', {
        name: 'market.latest',
      });
    });
    await waitFor(() => {
      expect(screen.queryByTestId('brain-clear-dialog')).toBeNull();
    });

    // Prefix clear
    fireEvent.click(screen.getByTestId('brain-clear-open'));
    await screen.findByTestId('brain-clear-dialog');
    fireEvent.click(screen.getByTestId('brain-clear-mode-prefix'));
    fireEvent.change(screen.getByTestId('brain-clear-scope-input'), {
      target: { value: 'market' },
    });
    fireEvent.click(screen.getByTestId('brain-clear-confirm'));

    await waitFor(() => {
      expect(runAction).toHaveBeenCalledWith('brain_clear', {
        prefix: 'market',
      });
    });
  });

  it('reloads BrainPanel when host.refreshTick changes', async () => {
    const loadJson = vi.fn((relPath: string): Promise<Value | null> =>
      Promise.resolve(relPath === 'brain/state.json' ? sampleState() : sampleHistory()),
    );
    const { rerender } = render(
      <BrainPanel
        pluginId="knowledge"
        surface={BRAIN_SURFACE_DEF}
        scope={PROJECT_SCOPE}
        host={makeHost({ loadJson, refreshTick: 1 })}
      />,
    );

    await screen.findByTestId('brain-row-market');
    const callsAfterInitial = loadJson.mock.calls.length;

    rerender(
      <BrainPanel
        pluginId="knowledge"
        surface={BRAIN_SURFACE_DEF}
        scope={PROJECT_SCOPE}
        host={makeHost({ loadJson, refreshTick: 2 })}
      />,
    );

    await waitFor(() => {
      expect(loadJson.mock.calls.length).toBeGreaterThan(callsAfterInitial);
    });
  });

  it('renders TurnBrainWrites for the matching session/turn with Undo only on eligible newest writes, and null when empty', async () => {
    const runAction = vi.fn(() => Promise.resolve(OK_RESULT));
    const host = makeHost({ runAction });

    const { rerender, container } = render(
      <TurnBrainWrites
        pluginId="knowledge"
        surface={TURN_SURFACE_DEF}
        scope={{
          kind: 'session',
          workspace: '/tmp/ws',
          sessionId: 'sess_1',
          view: 'turn',
          turnId: 'turn_1',
        }}
        host={host}
      />,
    );

    // turn_1 wrote #1 (market, newest active -> Undo allowed), #2 (market.latest, superseded by #4 -> no Undo), #3 (undone -> no Undo)
    expect(await screen.findByTestId('turn-brain-write-1')).toBeTruthy();
    expect(screen.getByTestId('turn-brain-write-2')).toBeTruthy();
    expect(screen.getByTestId('turn-brain-write-3')).toBeTruthy();
    expect(screen.queryByTestId('turn-brain-write-4')).toBeNull();

    expect(screen.getByTestId('turn-brain-write-undo-1')).toBeTruthy();
    expect(screen.queryByTestId('turn-brain-write-undo-2')).toBeNull();
    expect(screen.queryByTestId('turn-brain-write-undo-3')).toBeNull();

    fireEvent.click(screen.getByTestId('turn-brain-write-undo-1'));
    await waitFor(() => {
      expect(runAction).toHaveBeenCalledWith('brain_undo', {
        name: 'market',
        seq: 1,
      });
    });

    // Empty turn renders null
    rerender(
      <TurnBrainWrites
        pluginId="knowledge"
        surface={TURN_SURFACE_DEF}
        scope={{
          kind: 'session',
          workspace: '/tmp/ws',
          sessionId: 'sess_1',
          view: 'turn',
          turnId: 'turn_empty',
        }}
        host={host}
      />,
    );

    await waitFor(() => {
      expect(container.innerHTML).toBe('');
    });
  });
});
