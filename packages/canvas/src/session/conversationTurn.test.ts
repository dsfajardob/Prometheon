import { describe, expect, it } from 'vitest';
import type { FlowConfigFile, Session } from '@prometheon/contracts';
import type { RunningInvocation } from '@prometheon/domain';
import { originNodeId, runningInvocationOf, turnRoundFlowEngine } from '@prometheon/domain';
import { makeSession, makeTurn } from '@prometheon/domain/testing';
import { conversationTurnNow } from './conversationTurn';

function flow(turns: number | null): FlowConfigFile {
  return {
    schema_version: 1, flow_id: 'flw_talk', name: 'Talk', description: '', is_template: false, engine_class: turnRoundFlowEngine.className,
    start_node: { node_id: 'start', label: 'Start', position: { x: 0, y: 0 } }, end_node: { node_id: 'end', label: 'End', position: { x: 600, y: 0 } },
    turns: [{ id: 'talk', order_index: 1, title: 'Talk', description: '', conversation_turns: turns }],
    inputs: [], loops: [], connections: [],
    agents: [
      { node_id: 'writer', label: 'Writer', agent_id: 'agt_cli_claude', turn_id: 'talk', position: { x: 200, y: 0 } },
      { node_id: 'critic', label: 'Critic', agent_id: 'agt_cli_codex', turn_id: 'talk', position: { x: 200, y: 200 } },
    ],
    talk_lines: [{ id: 'line', from_node: 'writer', to_node: 'critic' }],
  };
}

const turn = makeTurn({ id: 'trn_talk', session_id: 'ses_talk', step_id: 'talk', title: 'Talk', status: 'Running', agents: [] });

function session(turns: number | null): Session {
  return makeSession({ id: 'ses_talk', launch_snapshot: { flow: flow(turns), skipped_step_ids: [], launched_at_utc_ms: 1 }, turns: [turn] });
}

const runs = (nodeId: string): RunningInvocation[] => [{ invocationId: 'inv', turnId: turn.id, cardId: null, agentId: null, nodeId, kind: 'work' }];

describe('conversationTurnNow', () => {
  it('reads the turn from the agent that speaks now', () => {
    expect(conversationTurnNow(session(3), turn, runs('writer'))).toEqual({ now: 1, total: 3 });
    expect(conversationTurnNow(session(3), turn, runs('critic'))).toEqual({ now: 2, total: 3 });
    expect(conversationTurnNow(session(3), turn, runs('writer__turn3'))).toEqual({ now: 3, total: 3 });
  });

  it('takes the speakers of Conversation edges too, and shows a later turn on its agent', () => {
    const edged = session(3);
    const snapshot = edged.launch_snapshot;
    if (snapshot == null) throw new Error('no launch snapshot');
    const talk = { id: 'talk_edge', from_node: 'critic', from_port: 'text', to_node: 'writer', to_port: 'feedback', kind: 'Forward', interaction: 'Conversation' } as const;
    const withEdge: Session = { ...edged, launch_snapshot: { ...snapshot, flow: { ...snapshot.flow, talk_lines: [], connections: [talk] } } };
    expect(conversationTurnNow(withEdge, turn, runs('critic'))).toEqual({ now: 1, total: 3 });
    expect(originNodeId('writer__turn3')).toBe('writer');
    expect(originNodeId('writer__turn1')).toBe('writer__turn1');
    expect(runningInvocationOf(runs('writer__turn3'), { turnId: turn.id, refs: new Set(['writer']) })).toBe('inv');
  });

  it('says nothing for a step that does not talk for turns, or when none of its turns runs', () => {
    expect(conversationTurnNow(session(null), turn, runs('critic'))).toBeNull();
    expect(conversationTurnNow(session(1), turn, runs('critic'))).toBeNull();
    expect(conversationTurnNow(session(3), turn, [])).toBeNull();
    const consult: RunningInvocation[] = [{ ...runs('critic')[0]!, kind: 'consult' }];
    expect(conversationTurnNow(session(3), turn, consult)).toBeNull();
  });
});
