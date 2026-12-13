import { useState } from 'react';
import type { ReactElement } from 'react';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { Session, TurnId } from '@prometheon/contracts';
import { createStarterSessions } from '@prometheon/domain';
import {
  GRAPH_COLUMN_SPACING,
  GRAPH_ORIGIN_X,
  GRAPH_TURN_CARD_WIDTH,
  SessionGraphView,
  buildSessionGraphTopology,
} from './SessionGraphView';

function makeStarterCalcSession(): Session {
  const sessions = createStarterSessions(1_765_000_000_000);
  const calc = sessions.find((s) => s.id === 'ses_01JCALC_ROUND3');
  if (calc === undefined) {
    throw new Error('Expected starter session ses_01JCALC_ROUND3');
  }
  return calc;
}

function GraphHarness(props: {
  readonly session: Session;
  readonly initialTurnId?: TurnId | null;
  readonly onSelectTurnSpy?: (turnId: TurnId) => void;
  readonly onOpenTurnTabSpy?: (turnId: TurnId) => void;
  readonly onOpenAddTurnSpy?: () => void;
}): ReactElement {
  const {
    session,
    initialTurnId = session.turns[0]?.id ?? null,
    onSelectTurnSpy,
    onOpenTurnTabSpy,
    onOpenAddTurnSpy,
  } = props;
  const [selectedTurnId, setSelectedTurnId] = useState<TurnId | null>(
    initialTurnId,
  );

  return (
    <SessionGraphView
      session={session}
      selectedTurnId={selectedTurnId}
      onSelectTurn={(turnId) => {
        setSelectedTurnId(turnId);
        onSelectTurnSpy?.(turnId);
      }}
      onOpenTurnTab={(turnId) => {
        onOpenTurnTabSpy?.(turnId);
      }}
      onOpenAddTurn={() => {
        onOpenAddTurnSpy?.();
      }}
    />
  );
}

describe('SessionGraphView layout & interactivity (1440x900)', () => {
  afterEach(() => {
    cleanup();
  });

  it('positions Turn, Gate, Start, and End nodes without horizontal overlap and routes talk lines on dedicated bottom handles', () => {
    const session = makeStarterCalcSession();
    const topology = buildSessionGraphTopology({
      session,
      filterMode: 'ALL',
      selectedTurnId: session.turns[0]?.id ?? null,
      heatMode: 'none',
      showTalkLines: true,
      onInspect: () => {},
      onInspectAgent: () => {},
    });

    const startNode = topology.nodes.find((n) => n.id === 'graph-start');
    expect(startNode?.position).toEqual({ x: 24, y: 120 });

    const turnNodes = topology.nodes.filter((n) => n.type === 'graph-turn');
    const gateNodes = topology.nodes.filter((n) => n.type === 'graph-gate');
    expect(turnNodes).toHaveLength(session.turns.length);
    expect(gateNodes.length).toBeGreaterThan(0);

    for (const node of topology.nodes) {
      expect(node.style).toEqual({
        background: 'transparent',
        border: 'none',
        padding: 0,
      });
    }

    for (const turnNode of turnNodes) {
      expect(turnNode.draggable).toBe(true);
    }

    // Verify no gate node overlaps any turn node [x, x + GRAPH_TURN_CARD_WIDTH] on the same row
    const estimatedGateWidth = 64;
    for (const gate of gateNodes) {
      expect(gate.draggable).toBe(true);
      const gateRow = Math.floor((gate.position.y - 48) / 330);
      const gateLeft = gate.position.x;
      const gateRight = gate.position.x + estimatedGateWidth;

      for (const turn of turnNodes) {
        const turnRow = Math.floor((turn.position.y - 48) / 330);
        if (turnRow !== gateRow) {
          continue;
        }
        const turnLeft = turn.position.x;
        const turnRight = turn.position.x + GRAPH_TURN_CARD_WIDTH;
        const overlapsHorizontally =
          gateLeft < turnRight && gateRight > turnLeft;
        expect(overlapsHorizontally).toBe(false);
      }
    }

    // Verify End node sits 150px past the final turn column
    const endNode = topology.nodes.find((n) => n.id === 'graph-end');
    const lastTurnNode = turnNodes[turnNodes.length - 1];
    expect(endNode).toBeDefined();
    expect(lastTurnNode).toBeDefined();
    if (endNode !== undefined && lastTurnNode !== undefined) {
      expect(endNode.position.x).toBe(
        lastTurnNode.position.x + GRAPH_TURN_CARD_WIDTH + 150,
      );
      expect(lastTurnNode.position.x).toBeGreaterThanOrEqual(GRAPH_ORIGIN_X);
      expect(GRAPH_COLUMN_SPACING - GRAPH_TURN_CARD_WIDTH).toBe(150);
    }

    // Verify talk-* edges use talk-out -> talk-in and smooth default curve distinct from main out -> in handoff
    const talkEdges = topology.edges.filter((e) => e.id.startsWith('talk-'));
    expect(talkEdges.length).toBeGreaterThan(0);
    for (const talkEdge of talkEdges) {
      expect(talkEdge.type).toBe('default');
      expect(talkEdge.sourceHandle).toBe('talk-out');
      expect(talkEdge.targetHandle).toBe('talk-in');
      expect(talkEdge.label).toBe('Talk');
      expect(talkEdge.style?.stroke).toBe('#eab308');
      expect(talkEdge.style?.strokeDasharray).toBe('4 4');
    }

    const forwardEdges = topology.edges.filter(
      (e) => e.id.startsWith('edge-') && e.id !== 'edge-loop-next-round',
    );
    expect(forwardEdges.length).toBeGreaterThan(0);
    for (const forwardEdge of forwardEdges) {
      expect(forwardEdge.type).toBe('smoothstep');
      expect(forwardEdge.sourceHandle).toBe('out');
      expect(forwardEdge.targetHandle).toBe('in');
    }
  });

  it('selects individual agents inside a Turn node and populates the interactive Turn & Agent Detail Panel', () => {
    const session = makeStarterCalcSession();
    const onSelectTurnSpy = vi.fn<(turnId: TurnId) => void>();
    const onOpenTurnTabSpy = vi.fn<(turnId: TurnId) => void>();
    const onOpenAddTurnSpy = vi.fn<() => void>();

    render(
      <GraphHarness
        session={session}
        initialTurnId="trn_calc_r1"
        onSelectTurnSpy={onSelectTurnSpy}
        onOpenTurnTabSpy={onOpenTurnTabSpy}
        onOpenAddTurnSpy={onOpenAddTurnSpy}
      />,
    );

    // Click Architect inside Turn 1 (1 Spec)
    const architectBtn = screen.getByTestId(
      'graph-turn-agent-trn_calc_1-agt_starter_architect',
    );
    fireEvent.click(architectBtn);

    expect(onSelectTurnSpy).toHaveBeenCalledWith('trn_calc_1');

    const detailPanel = screen.getByTestId('graph-agent-detail-panel');
    expect(detailPanel.textContent).toContain('Architect');
    expect(detailPanel.textContent).toContain('claude-opus-4-6');
    expect(detailPanel.textContent).toContain('8,200 in / 1,700 out');
    expect(detailPanel.textContent).toContain('Calculator & Plot Spec');

    // Click PM inside Turn 1 (1 Spec) -> displays PM metrics & interactive consult target chip
    fireEvent.click(
      screen.getByTestId('graph-turn-agent-trn_calc_1-agt_starter_pm'),
    );
    expect(screen.getByTestId('graph-agent-detail-panel').textContent).toContain(
      '10,200 in / 2,400 out',
    );
    const consultChip = screen.getByTestId('graph-consult-target-Architect');
    fireEvent.click(consultChip);

    // Jumping via consult chip selects 2 Planning (trn_calc_2) where Architect consults Backend Dev & Frontend Dev
    expect(onSelectTurnSpy).toHaveBeenCalledWith('trn_calc_2');
    expect(
      screen.getByTestId('graph-inspector-strip').textContent,
    ).toContain('2 Planning');
    expect(screen.getByTestId('graph-agent-detail-panel').textContent).toContain(
      '24,000 in / 6,800 out',
    );
    expect(
      screen.getByTestId('graph-consult-target-Backend Dev'),
    ).toBeDefined();
    expect(
      screen.getByTestId('graph-consult-target-Frontend Dev'),
    ).toBeDefined();

    // Quick actions in inspector strip
    fireEvent.click(screen.getByRole('button', { name: /Open in Turn tab/i }));
    expect(onOpenTurnTabSpy).toHaveBeenCalledWith('trn_calc_2');

    fireEvent.click(
      screen.getByRole('button', { name: /Add follow-up turn/i }),
    );
    expect(onOpenAddTurnSpy).toHaveBeenCalledTimes(1);

    // Switch turns via graph node and switch agents via inspector agent chips
    fireEvent.click(screen.getByTestId('graph-node-trn_calc_r2'));
    expect(screen.getByTestId('graph-agent-detail-panel').textContent).toContain(
      'Backend Dev',
    );
    fireEvent.click(
      screen.getByTestId('graph-inspector-agent-chip-agt_starter_frontend'),
    );
    expect(screen.getByTestId('graph-agent-detail-panel').textContent).toContain(
      '28,000 in / 10,500 out',
    );
    expect(screen.getByTestId('graph-agent-detail-panel').textContent).toContain(
      'Round 2 commits (C-8..C-15)',
    );
  });

  it('supports Round & Turn filter pills, heat overlay, talk-line toggle, Tidy reset, Follow/Fit controls, and Graph/List switch', () => {
    const session = makeStarterCalcSession();
    render(<GraphHarness session={session} />);

    // Round filter pill (R3 dims non-R3 turns)
    fireEvent.click(screen.getByTestId('graph-filter-round-3'));
    const turn1Node = screen.getByTestId('graph-node-trn_calc_1');
    const turn3Node = screen.getByTestId('graph-node-trn_calc_3');
    expect(turn1Node.className).toContain('opacity-40');
    expect(turn3Node.className).toContain('opacity-100');

    // Turn filter pill
    fireEvent.click(screen.getByTestId('graph-filter-turn-trn_calc_4'));
    expect(
      screen.getByTestId('graph-inspector-strip').textContent,
    ).toContain('4 Review');

    // All turns resets filter opacity
    fireEvent.click(screen.getByTestId('graph-filter-all'));
    expect(screen.getByTestId('graph-node-trn_calc_1').className).toContain(
      'opacity-100',
    );

    // Heat overlay (Token heat highlights highest-token turn R2)
    fireEvent.change(screen.getByLabelText('Graph heat overlay'), {
      target: { value: 'tokens' },
    });
    expect(screen.getByTestId('graph-node-trn_calc_r2').className).toContain(
      'border-amber-500/60',
    );

    // Talk lines toggle
    const talkBtn = screen.getByTestId('graph-toggle-talk-lines');
    expect(talkBtn.textContent).toBe('Hide talk lines');
    fireEvent.click(talkBtn);
    expect(talkBtn.textContent).toBe('Show talk lines');
    fireEvent.click(talkBtn);
    expect(talkBtn.textContent).toBe('Hide talk lines');

    // Follow toggle, Tidy reset layout button, and Fit button
    const followBtn = screen.getByTestId('session-graph-follow');
    expect(followBtn.className).not.toContain('border-emerald-500/50');
    fireEvent.click(followBtn);
    expect(followBtn.className).toContain('border-emerald-500/50');

    const tidyBtn = screen.getByTestId('session-graph-reset-layout');
    expect(tidyBtn.textContent).toContain('Tidy');
    fireEvent.click(tidyBtn);
    fireEvent.click(screen.getByTestId('session-graph-fit'));

    // Graph | List toggle
    fireEvent.click(screen.getByRole('button', { name: 'List' }));
    expect(screen.getByTestId('session-graph-list')).toBeDefined();
    expect(screen.queryByTestId('session-graph-canvas')).toBeNull();

    fireEvent.click(screen.getByRole('button', { name: 'Graph' }));
    expect(screen.getByTestId('session-graph-canvas')).toBeDefined();
  });
});
