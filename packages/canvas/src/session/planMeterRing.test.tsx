import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { FlowGraph, PlanMeterView, PlanWindowLevel, PlanWindowState, Project } from '@prometheon/contracts';
import { PlanWindowsContext } from '@prometheon/contracts';
import { createSpec003ApiClient } from '@prometheon/domain';
import { PlanMeterRing } from '@prometheon/nodes';
import { NodeInspectorDrawer } from '@prometheon/inspectors/drawer';
import { NewSessionModal } from './NewSessionModal';

const NOW = Date.now();

function win(harness: string, percent: number, level: PlanWindowLevel): PlanWindowState {
  return {
    harness_id: harness, read_at_utc_ms: NOW, level, stale: false, reset_since: false,
    sample: { window_key: 'five_hour', label: '5 hours', used_percent: percent, resets_at_utc_ms: NOW + 3_600_000 },
  };
}

const view = (windows: readonly PlanWindowState[], atLimit: readonly string[] = []): PlanMeterView => ({ windows, atLimit, nowUtcMs: NOW });

function ring(windows: readonly PlanWindowState[] | null, harness: string | null, atLimit: readonly string[] = []): void {
  const value = windows === null ? null : view(windows, atLimit);
  render(<PlanWindowsContext.Provider value={value}><PlanMeterRing harnessId={harness} testId="ring" /></PlanWindowsContext.Provider>);
}

describe('plan meter on flow nodes and in the start dialog (1440x900, METER-05)', () => {
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { writable: true, value: 900 });
  });
  afterEach(() => { cleanup(); vi.unstubAllGlobals(); });

  it('amber with its number from the warning, red with an icon from critical, no ring when unreported', () => {
    ring([win('ClaudeCode', 82, 'warning')], 'ClaudeCode');
    const amber = screen.getByTestId('ring');
    expect(amber.getAttribute('data-tone')).toBe('amber');
    expect(amber.textContent).toBe('82%');
    expect(amber.querySelectorAll('svg')).toHaveLength(1);
    cleanup();
    ring([win('ClaudeCode', 96, 'critical')], 'ClaudeCode');
    const red = screen.getByTestId('ring');
    expect(red.getAttribute('data-tone')).toBe('red');
    expect(red.textContent).toBe('96%');
    expect(red.querySelectorAll('svg')).toHaveLength(2);
    cleanup();
    ring([win('ClaudeCode', 40, 'ok')], 'ClaudeCode');
    expect(screen.getByTestId('ring').textContent).toBe('');
    cleanup();
    // Another CLI's window, a window read with no share, or no reading yet: no ring at all.
    ring([win('ClaudeCode', 82, 'warning')], 'Codex');
    expect(screen.queryByTestId('ring')).toBeNull();
    ring([{ ...win('Codex', 0, 'unknown'), sample: { window_key: 'w', label: 'week', used_percent: null, resets_at_utc_ms: null } }], 'Codex');
    expect(screen.queryByTestId('ring')).toBeNull();
    ring(null, 'ClaudeCode');
    expect(screen.queryByTestId('ring')).toBeNull();
    // A stale reading that gave no reset: drawn without colour, its age in the title.
    ring([{ ...win('ClaudeCode', 97, 'critical'), stale: true, read_at_utc_ms: NOW - 2 * 3_600_000, sample: { ...win('ClaudeCode', 97, 'critical').sample, resets_at_utc_ms: null } }], 'ClaudeCode');
    const old = screen.getByTestId('ring');
    expect(old.getAttribute('data-tone')).toBe('none');
    expect(old.textContent).toBe('');
    expect(old.getAttribute('title')).toContain('read 2h 00m ago');
    cleanup();
    // A hit that named no window: the CLI itself is at its limit, red without a made-up share.
    ring([], 'Codex', ['Codex']);
    expect(screen.getByTestId('ring').getAttribute('data-tone')).toBe('red');
    expect(screen.getByTestId('ring').textContent).toBe('');
    cleanup();
    // A hit holds a window whose last reading has reset since: still full and red.
    ring([{ ...win('ClaudeCode', 12, 'exhausted'), reset_since: true }], 'ClaudeCode');
    expect(screen.getByTestId('ring').getAttribute('data-tone')).toBe('red');
    expect(screen.getByTestId('ring').textContent).toBe('100%');
  });

  it("the inspector shows the node's CLI windows beside its other limits", () => {
    const node: FlowGraph['nodes'][number] = { id: 'a', label: 'Dev', position: { x: 0, y: 0 }, kind: { Agent: { agent_id: 'agt_a', output_globs: [], overrides: { provider: 'ClaudeCode' } } }, inputs: [], outputs: [] };
    render(
      <PlanWindowsContext.Provider value={view([win('ClaudeCode', 96, 'critical')])}>
        <NodeInspectorDrawer node={node} runtime={undefined} logs={[]} apiBaseUrl="http://127.0.0.1:0" onClose={vi.fn()} />
      </PlanWindowsContext.Provider>,
    );
    expect(screen.getByTestId('inspector-plan-windows').textContent).toBe('Plan · 5 hours96% used');
  });

  it("the start dialog previews the plans of the session's CLIs before launch", () => {
    const flow: FlowGraph = {
      id: 'flw_two', name: 'Two', description: '', edges: [],
      nodes: [
        { id: 'a', label: 'Dev', position: { x: 0, y: 0 }, kind: { Agent: { agent_id: 'agt_a', output_globs: [], overrides: { provider: 'ClaudeCode' } } }, inputs: [], outputs: [], ui_meta: { turn_id: 's0' } },
        { id: 'b', label: 'Qa', position: { x: 0, y: 0 }, kind: { Agent: { agent_id: 'agt_b', output_globs: [], overrides: { provider: 'Codex' } } }, inputs: [], outputs: [], ui_meta: { turn_id: 's0' } },
      ],
      ui_meta: { is_template: false, turns: [{ id: 's0', order_index: 1, title: 'Build', description: '', skippable_when: null }] },
    };
    const project: Project = { id: 'prj', name: 'prj', description: '', root_path: '/p/prj', asset_output_subdir: 'out', linked_folders: [], core_instruction: '', created_at_utc_ms: 0, updated_at_utc_ms: 0 };
    vi.stubGlobal('fetch', (): Promise<Response> => Promise.resolve(new Response('[]')));
    render(
      <PlanWindowsContext.Provider value={view([win('ClaudeCode', 82, 'warning'), { ...win('Codex', 0, 'unknown'), sample: { window_key: 'w', label: 'week', used_percent: null, resets_at_utc_ms: null } }])}>
        <NewSessionModal isOpen projects={[project]} defaultProjectId="prj" agents={[]} flows={[flow]}
          spec003Client={createSpec003ApiClient('http://127.0.0.1:4999')} onClose={vi.fn()} onCreated={vi.fn()} />
      </PlanWindowsContext.Provider>,
    );
    fireEvent.change(screen.getByTestId('new-session-flow-select'), { target: { value: 'flw_two' } });
    expect(screen.getByTestId('new-session-plan-preview').textContent).toBe('Plans: ClaudeCode 5 hours 82% used · Codex not reported');
  });
});
