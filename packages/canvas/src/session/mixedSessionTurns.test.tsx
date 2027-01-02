import { cleanup, render, screen, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { FlowConfigFile, FlowTurnDef, Session } from '@prometheon/contracts';
import { turnRoundFlowEngine, useSessionStore } from '@prometheon/domain';
import { makeSession, makeTurn } from '@prometheon/domain/testing';
import { SessionTurnLine } from './SessionTurnLine';
import { TurnView } from './TurnView';

const FORBIDDEN_CLASSES = /#[0-9a-f]{3,8}\b|\b(bg|text|border|ring|fill)-(zinc|slate|gray|neutral|black|white)\b|\bdark:|transition-all/i;

const STEPS: readonly FlowTurnDef[] = [
  { id: 'research', order_index: 1, title: 'Research', description: '', output_name: 'findings', output_kind: 'Text', segment: 'before' },
  { id: 'plan', order_index: 2, title: 'Plan', description: '', output_kind: 'Cards' },
  { id: 'build', order_index: 3, title: 'Build', description: '', step_mode: 'per_card_loop', inputs: [{ mode: 'none', source: 'a_research' }] },
  { id: 'notes', order_index: 4, title: 'Notes', description: '', segment: 'after' },
  { id: 'wrap', order_index: 5, title: 'Wrap up', description: '', segment: 'after', after_cadence: 'session_end' },
];

function session(marked: boolean): Session {
  const turns = marked ? [...STEPS] : STEPS.map((step) => ({ ...step, segment: null, after_cadence: null }));
  const flow: FlowConfigFile = {
    schema_version: 1, flow_id: 'flw_marked', name: 'Marked', description: '', is_template: false, engine_class: turnRoundFlowEngine.className,
    start_node: { node_id: 'start', label: 'Start', position: { x: 0, y: 0 } }, end_node: { node_id: 'end', label: 'End', position: { x: 900, y: 0 } },
    turns, inputs: [], loops: [],
    agents: STEPS.map((step) => ({ node_id: `a_${step.id}`, label: step.title, turn_id: step.id, position: { x: 0, y: 0 } })),
    connections: ['plan', 'build'].map((to) => ({ id: `e_${to}`, from_node: 'a_research', from_port: 'out', to_node: `a_${to}`, to_port: 'in', kind: 'Forward', interaction: 'OutputHandoff' })),
  };
  return makeSession({
    id: 'ses_marked', current_round: 2,
    launch_snapshot: { flow, skipped_step_ids: [], launched_at_utc_ms: 1 },
    turns: STEPS.map((step, i) => makeTurn({ id: `trn_${step.id}`, session_id: 'ses_marked', step_id: step.id, title: step.title, order_index: i, round: 1 })),
  });
}

describe('Steps marked before or after the card rounds in session screens (1440x900)', () => {
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { configurable: true, writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { configurable: true, writable: true, value: 900 });
    useSessionStore.getState().reset();
  });
  afterEach(() => { cleanup(); useSessionStore.getState().reset(); });

  it('SessionTurnLine groups Before, Round N, After each round and At end, and leaves an unmarked session as it was', () => {
    const { container, unmount } = render(<SessionTurnLine session={session(true)} selectedTurnId={null} onSelectTurn={vi.fn()} />);
    const groups: ReadonlyArray<readonly [string, readonly string[]]> = [
      ['Before', ['research']], ['Round 2', ['plan', 'build']], ['After each round', ['notes']], ['At end', ['wrap']],
    ];
    expect(screen.getAllByRole('group').map((g) => g.getAttribute('aria-label'))).toEqual(groups.map(([label]) => label));
    for (const [label, steps] of groups) {
      const group = screen.getByRole('group', { name: label });
      expect(within(group).getAllByRole('button').map((b) => b.getAttribute('data-testid'))).toEqual(steps.map((id) => `turn-line-node-trn_${id}`));
      expect(within(group).getByText(label).className).toContain('tabular-nums');
    }
    expect(container.innerHTML).not.toMatch(FORBIDDEN_CLASSES);
    unmount();

    // Unmarked, the five turns of round 1 stay one "Round 1" group, as before.
    render(<SessionTurnLine session={session(false)} selectedTurnId={null} onSelectTurn={vi.fn()} />);
    expect(screen.getAllByRole('group').map((g) => g.getAttribute('aria-label'))).toEqual(['Round 1']);
    expect(within(screen.getByRole('group', { name: 'Round 1' })).getAllByRole('button')).toHaveLength(STEPS.length);
    expect(screen.getByTestId('session-turn-line').textContent).not.toMatch(/Before|After|At end/);
  });

  it('TurnView says when a marked step runs, names the before output that feeds a step and what an after turn receives', () => {
    const cases: ReadonlyArray<readonly [string, string, string | null, string | null]> = [
      ['research', 'Once, before cards', null, null],
      ['plan', '1', 'findings · Text', null],
      ['build', '1', null, null],
      ['notes', 'After each round · Round 2', null, 'The finished cards and deliveries of this round'],
      ['wrap', 'Once, at session end', null, 'The finished cards and deliveries of the session'],
    ];
    const marked = session(true);
    const props = { agents: [], flows: [], onSelectTurn: vi.fn(), onOpenView: vi.fn(), visibleViewIds: ['turn'] as const, onAddTurn: vi.fn() };
    for (const [step, runs, fromBefore, receives] of cases) {
      const { container, unmount } = render(<TurnView {...props} session={marked} selectedTurnId={`trn_${step}`} />);
      expect(screen.getByTestId('turn-meta-runs').textContent).toBe(runs);
      expect(screen.queryByTestId('turn-meta-from-before')?.textContent ?? null).toBe(fromBefore);
      expect(screen.queryByTestId('turn-meta-receives')?.textContent ?? null).toBe(receives);
      expect(container.innerHTML).not.toMatch(FORBIDDEN_CLASSES);
      unmount();
    }

    render(<TurnView {...props} session={session(false)} selectedTurnId="trn_notes" />);
    expect(screen.getByText('Round')).toBeTruthy();
    expect(screen.getByTestId('turn-meta-runs').textContent).toBe('1');
    expect(screen.queryByTestId('turn-meta-from-before')).toBeNull();
    expect(screen.queryByTestId('turn-meta-receives')).toBeNull();
  });
});
