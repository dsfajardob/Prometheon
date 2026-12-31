import { describe, expect, it } from 'vitest';
import type { AgentMessageRecord, ConversationRecord, TurnConversationItem, UserQuestion } from '@prometheon/contracts';
import type { ConversationsListing, RunningInvocation } from '@prometheon/domain';
import { makeExec, makeSession, makeTurn } from '@prometheon/domain/testing';
import { buildTalk, talkWhoIs } from './talkModel';
import type { Talk, TalkLine, WhoIs } from './talkModel';

const MIN = 60_000;
const T0 = 1_765_000_000_000;
const NAMES: Readonly<Record<string, { readonly agentId: string; readonly name: string }>> = {
  'agent-dev': { agentId: 'agt_dev', name: 'Developer' },
  'agent-arch': { agentId: 'agt_arch', name: 'Architect' },
  'agent-design': { agentId: 'agt_design', name: 'Designer' },
};
const whoIs: WhoIs = (node) => NAMES[node] ?? { name: node };

const conversation = (over: Partial<ConversationRecord> = {}): ConversationRecord => ({
  id: 'talk_1', run_id: 'run_1', talk_line_id: 'tl_1', from_node: 'agent-dev', to_node: 'agent-arch',
  from_agent_id: 'agt_dev', to_agent_id: 'agt_arch', max_messages: 4, used: 2, created_at_utc_ms: T0, ...over,
});
const message = (id: string, kind: 'question' | 'answer', at: number, over: Partial<AgentMessageRecord> = {}): AgentMessageRecord => ({
  id, conversation_id: 'talk_1', thread_id: 'conv_a', kind, content: `${kind} ${id}`, created_at_utc_ms: at,
  sender: kind === 'question' ? 'agent-dev' : 'agent-arch', recipient: kind === 'question' ? 'agent-arch' : 'agent-dev', ...over,
});
const question = (over: Partial<UserQuestion> = {}): UserQuestion => ({
  id: 'qst_1', session_id: 'ses_1', turn_id: 'trn_1', node_id: 'agent-design', invocation_id: 'inv_d', round_number: 1, dedup_key: 'k',
  prompt_text: 'Which layout?', rationale: 'The brief names two.', choices: [], default_answer: 'Grid', asked_at_utc_ms: T0 + 1500, ...over,
});
const note = (id: string, role: string, at: number, speaker = 'You', text = `note ${id}`): TurnConversationItem => ({ id, speaker, role, text, timestamp_utc_ms: at });

const summary = (talk: Talk): string[] => talk.lines.map((line: TalkLine) => {
  if (line.type === 'note') return `note:${line.note.kind}`;
  const who = line.speaker.kind === 'you' ? 'you' : line.speaker.who.name;
  return `${who} ${line.verb.kind}${'to' in line.verb ? ` ${line.verb.to.name}` : ''}${line.grouped ? ' (grouped)' : ''}`;
});

describe('buildTalk', () => {
  it('merges a consult, a question to the person with its answer and a note into one list in time order', () => {
    const listing: ConversationsListing = {
      conversations: [conversation()],
      // The read may hold them in any order: the talk does not.
      messages: [message('m2', 'answer', T0 + 2000), message('m1', 'question', T0 + 1000)],
    };
    const turn = makeTurn({ id: 'trn_1', status: 'Done', conversation: [note('n1', 'Operator', T0 + 3000)] });
    const answered = question({ answered_by: 'human', answer_mode: 'free_text', answer: 'Grid, please.', answered_at_utc_ms: T0 + 2500 });
    const talk = buildTalk(turn, listing, [answered], whoIs);
    expect(summary(talk)).toEqual([
      'Developer asks Architect',
      'Designer asks-you',
      'Architect answers Developer',
      'you answers Designer',
      'you says',
    ]);
    const ask = talk.lines[1];
    expect(ask?.type === 'say' && ask.speaker.kind === 'agent' ? ask.speaker.who : null).toEqual({ agentId: 'agt_design', name: 'Designer' });
    expect(talk.lines.map((l) => (l.type === 'say' ? l.bubble : 'system'))).toEqual(['agent', 'agent', 'agent', 'user', 'user']);
    expect(talk.lines[0]?.type === 'say' ? talk.lines[0].thread : null).toEqual({ conversationId: 'talk_1', threadId: 'conv_a', first: true });
    expect(talk.waiting).toEqual([]);
  });

  it('shares one face between lines of one speaker to one peer within two minutes', () => {
    const turn = makeTurn({
      status: 'Done',
      conversation: [note('a', 'Reviewer', T0), note('b', 'Operator', T0 + MIN), note('c', 'Operator', T0 + 4 * MIN), note('d', 'Planner', T0 + 4 * MIN + 1, 'Planner'), note('e', 'Operator', T0 + 4 * MIN + 2)],
    });
    expect(summary(buildTalk(turn, null, [], whoIs))).toEqual(['you says', 'you says (grouped)', 'you says', 'Planner says', 'you says']);
  });

  it('keeps each source in its own order: a note stamped two minutes early stays after the note before it; brief and Operator', () => {
    const turn = makeTurn({
      status: 'Done',
      agents: [makeExec({ agent_id: 'agt_plan', agent_name: 'Planner' })],
      conversation: [
        note('n1', 'Operator', T0 + 10 * MIN),
        // Stamped by a browser whose clock is two minutes behind the daemon.
        note('n2', 'Reviewer', T0 + 8 * MIN, 'Dana'),
        note('n3', 'brief', T0 + 11 * MIN, 'User', 'Add a dark mode.'),
        note('n4', 'answer', T0 + 12 * MIN, 'Planner', 'Done.'),
      ],
    });
    const talk = buildTalk(turn, null, [question({ asked_at_utc_ms: T0 + 9 * MIN, answered_by: 'human', answer: 'Grid', answer_mode: 'choice', answered_at_utc_ms: T0 + 9 * MIN + 1 })], whoIs);
    expect(talk.lines.map((l) => l.id)).toEqual(['question-qst_1', 'answer-qst_1', 'n1', 'n2', 'n3', 'n4']);
    expect(talk.lines[3]?.at).toBe(T0 + 10 * MIN);
    const brief = talk.lines[4];
    expect(brief?.type === 'note' ? brief.note : null).toEqual({ kind: 'brief', text: 'Add a dark mode.' });
    const planner = talk.lines[5];
    expect(planner?.type === 'say' && planner.speaker.kind === 'agent' ? planner.speaker.who : null).toEqual({ agentId: 'agt_plan', name: 'Planner' });
    const dana = talk.lines[3];
    expect(dana?.type === 'say' ? dana.speaker : null).toEqual({ kind: 'you', name: 'Dana' });
  });

  it('ends with "is answering" while the answer is on its way, and says it never came once the step ended', () => {
    const listing: ConversationsListing = { conversations: [conversation()], messages: [message('m1', 'question', T0)] };
    const running = makeTurn({ id: 'trn_1', status: 'Running' });
    const asking = { messages: [], asking: [{ conversationId: 'talk_1', threadId: 'conv_a', to: 'agent-arch' }] };
    expect(buildTalk(running, listing, [], whoIs, { live: asking }).waiting).toEqual([{ key: 'talk_1|conv_a', who: NAMES['agent-arch'] }]);
    const consultRun: RunningInvocation = { invocationId: 'inv_c', turnId: 'trn_1', cardId: null, agentId: 'agt_arch', nodeId: 'agent-arch', kind: 'consult' };
    expect(buildTalk(running, listing, [], whoIs, { running: [consultRun] }).waiting).toHaveLength(1);
    // Running with nothing known about the answer: no promise and no failure yet.
    const unknown = buildTalk(running, listing, [], whoIs);
    expect([unknown.waiting, summary(unknown)]).toEqual([[], ['Developer asks Architect']]);
    const ended = buildTalk(makeTurn({ id: 'trn_1', status: 'Failed' }), listing, [], whoIs);
    expect([ended.waiting, summary(ended)]).toEqual([[], ['Developer asks Architect', 'note:no-answer']]);
  });

  it('shows a live question at once from its preview, then only the stored one; a full talk line ends with its limit', () => {
    const turn = makeTurn({ id: 'trn_1', status: 'Running' });
    const live = {
      messages: [{ seq: 7, at: T0 + 5, kind: 'question' as const, conversationId: 'talk_1', threadId: 'conv_a', from: 'agent-dev', to: 'agent-arch', preview: 'Queue or cron?' }],
      asking: [{ conversationId: 'talk_1', threadId: 'conv_a', to: 'agent-arch' }],
    };
    const before = buildTalk(turn, { conversations: [], messages: [] }, [], whoIs, { live });
    expect(before.lines.map((l) => [l.id, l.type === 'say' ? l.text : '', l.type === 'say' && l.live])).toEqual([['live-7', 'Queue or cron?', true]]);
    expect(before.waiting).toHaveLength(1);
    const full = conversation({ used: 2, max_messages: 2 });
    const stored: ConversationsListing = {
      conversations: [full],
      messages: [message('m1', 'question', T0, { content: 'Queue or cron? We run hourly.' }), message('m2', 'answer', T0 + 900)],
    };
    const after = buildTalk(turn, stored, [], whoIs, { live: { messages: live.messages, asking: [] } });
    expect(after.lines.map((l) => l.id)).toEqual(['m1', 'm2', 'limit-talk_1']);
    expect(after.waiting).toEqual([]);
  });

  it('names who answered a question to the person when it was not the person', () => {
    const turn = makeTurn({ status: 'Done' });
    const forYou = question({ id: 'q1', answered_by: 'orchestrator', answer: 'Grid', answer_mode: 'free_text', answered_at_utc_ms: T0 + 2000,
      attribution: { agent_id: 'agt_lead', agent_name: 'Lead', harness_id: 'claude', harness_display_name: 'Claude Code' } });
    const fallback = question({ id: 'q2', asked_at_utc_ms: T0 + 3000, answered_by: 'default_fallback', answer: 'Grid', answer_mode: 'default', answered_at_utc_ms: T0 + 4000 });
    const left = question({ id: 'q3', asked_at_utc_ms: T0 + 5000, answered_by: 'human', answer_mode: 'you_decide', answered_at_utc_ms: T0 + 6000 });
    expect(summary(buildTalk(turn, null, [forYou, fallback, left], whoIs))).toEqual([
      'Designer asks-you', 'Lead answers-for-you Designer', 'Designer asks-you', 'note:default', 'Designer asks-you', 'note:left-to',
    ]);
  });
});

describe('talkWhoIs', () => {
  it('names a node by the agent its conversation recorded, then the launched flow, then its own id', () => {
    const turn = makeTurn({ agents: [makeExec({ agent_id: 'agt_arch', agent_name: 'Architect' })] });
    const session = makeSession({
      turns: [turn],
      launch_snapshot: {
        flow: {
          schema_version: 1, flow_id: 'flw_t', name: 'T', description: '', is_template: false, engine_class: 'TurnRoundFlowEngine',
          start_node: { node_id: 'start', label: 'Start', position: { x: 0, y: 0 } }, end_node: { node_id: 'end', label: 'End', position: { x: 600, y: 0 } },
          turns: [], inputs: [], loops: [], connections: [],
          agents: [{ node_id: 'agent-qa', label: 'QA node', agent_id: null, position: { x: 0, y: 0 } }],
        },
        skipped_step_ids: [],
        launched_at_utc_ms: 1,
      },
    });
    const who = talkWhoIs(session, turn, [conversation({ to_node: 'agent-x', to_agent_id: 'agt_arch' })], []);
    expect([who('agent-x'), who('agent-qa'), who('agent-zz')]).toEqual([{ agentId: 'agt_arch', name: 'Architect' }, { name: 'QA node' }, { name: 'agent-zz' }]);
  });
});
