import { describe, expect, it } from 'vitest';
import type { AgentMessageRecord, ConversationRecord, InvocationRecord, TurnConversationItem, UserQuestion } from '@prometheon/contracts';
import type { ConversationsListing, RunningInvocation } from '@prometheon/domain';
import { makeExec, makeSession, makeTurn } from '@prometheon/domain/testing';
import { buildTalk, closingProse, closingRuns, talkWhoIs } from './talkModel';
import type { Talk, TalkLine, TalkRuns, WhoIs } from './talkModel';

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

const run = (id: string, node: string, start: number, over: Partial<InvocationRecord> = {}): InvocationRecord => ({
  id, run_id: 'run_1', node_id: node, agent_id: NAMES[node]?.agentId ?? node, iteration: 1, is_demo: false, succeeded: true,
  started_at_utc_ms: start, duration_ms: MIN, input_tokens: 10, output_tokens: 5, incomplete_metrics: false, kind: 'work', ...over,
});
const runs = (records: readonly InvocationRecord[], words: Readonly<Record<string, string | null>>, connections: TalkRuns['connections'] = []): TalkRuns => ({
  records, words: new Map(Object.entries(words)), connections,
});

const summary = (talk: Talk): string[] => talk.lines.map((line: TalkLine) => {
  if (line.type === 'note') {
    if (line.note.kind === 'ended') return `note:ended ${line.note.who.name} ${line.note.outcome}`;
    if (line.note.kind === 'handoff') return `note:handoff ${line.note.from.name} ${line.note.handed} ${line.note.to.name}`;
    return `note:${line.note.kind}`;
  }
  if (line.outcome !== undefined && line.outcome !== 'succeeded') return `${line.speaker.kind === 'you' ? 'you' : line.speaker.who.name} ${line.verb.kind} (${line.outcome})`;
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

describe('closing words', () => {
  it('says what each agent said when its run ended, among the consults; a try tried again and a consult run say nothing of their own', () => {
    const listing: ConversationsListing = {
      conversations: [conversation()],
      messages: [message('m1', 'question', T0 + MIN + 10), message('m2', 'answer', T0 + MIN + 20)],
    };
    const records = [
      // The developer's first try failed; its second is the one that speaks.
      run('inv_dev_1', 'agent-dev', T0, { succeeded: false, error_class: 'timeout' }),
      run('inv_arch_c', 'agent-arch', T0 + MIN + 10, { kind: 'consult', duration_ms: 5 }),
      run('inv_dev_2', 'agent-dev', T0 + MIN),
      run('inv_arch', 'agent-arch', T0 + 3 * MIN),
      run('inv_arch_r2', 'agent-arch', T0 + 5 * MIN, { iteration: 2 }),
    ];
    expect(closingRuns(records, []).map((r) => r.id)).toEqual(['inv_dev_2', 'inv_arch', 'inv_arch_r2']);
    // A revision after a check sent the work back is a turn of the talk: both runs that ended well speak.
    const revised = [run('inv_pm_1', 'agent-design', T0), run('inv_pm_2', 'agent-design', T0 + 2 * MIN)];
    expect(closingRuns(revised, []).map((r) => r.id)).toEqual(['inv_pm_1', 'inv_pm_2']);
    const words = { inv_dev_1: 'Timed out.', inv_arch_c: 'Use the queue.', inv_dev_2: 'Built the queue worker.', inv_arch: 'Reviewed the plan.', inv_arch_r2: 'Round two holds.' };
    const talk = buildTalk(makeTurn({ id: 'trn_1', status: 'Done' }), listing, [], whoIs, { runs: runs(records, words) });
    expect(summary(talk)).toEqual(['Developer asks Architect', 'Architect answers Developer', 'Developer says', 'Architect says', 'Architect says']);
    // The step ran two rounds: each line says its round, so two of one agent never share a face.
    expect(talk.lines.slice(2).map((l) => (l.type === 'say' ? l.work : null))).toEqual([
      { cardId: null, round: 1 }, { cardId: null, round: 1 }, { cardId: null, round: 2 },
    ]);
    expect(talk.lines.slice(2).map((l) => [l.id, l.at, l.type === 'say' ? l.text : ''])).toEqual([
      ['run-inv_dev_2', T0 + 2 * MIN, 'Built the queue worker.'], ['run-inv_arch', T0 + 4 * MIN, 'Reviewed the plan.'], ['run-inv_arch_r2', T0 + 6 * MIN, 'Round two holds.'],
    ]);
    const dev = talk.lines[2];
    expect(dev?.type === 'say' && dev.speaker.kind === 'agent' ? [dev.speaker.who, dev.bubble, dev.grouped] : null).toEqual([NAMES['agent-dev'], 'agent', false]);
    // Off, the talk is as before.
    expect(summary(buildTalk(makeTurn({ status: 'Done' }), listing, [], whoIs, { runs: runs(records, words), closingWords: false }))).toEqual(['Developer asks Architect', 'Architect answers Developer']);
  });

  it('gives data, an empty answer and a run not read yet no words: one muted line says how it ended, the failure in its tone', () => {
    expect([closingProse('{"verdict":"approve"}'), closingProse('```json\n[1, 2]\n```'), closingProse('  \n '), closingProse(null)]).toEqual([null, null, null, null]);
    expect(closingProse('  Done: the header is fixed.\n')).toBe('Done: the header is fixed.');
    const records = [
      run('inv_json', 'agent-dev', T0),
      run('inv_fail', 'agent-arch', T0 + MIN, { succeeded: false, error_class: 'internal_error' }),
      run('inv_fail_said', 'agent-design', T0 + 2 * MIN, { succeeded: false, error_class: 'internal_error' }),
      run('inv_stop', 'agent-dev', T0 + 3 * MIN, { succeeded: false, error_class: 'cancelled', card_id: 'crd_2' }),
      run('inv_unread', 'agent-design', T0 + 4 * MIN, { card_id: 'crd_3' }),
    ];
    const words = { inv_json: '{"cards": []}', inv_fail: null, inv_fail_said: 'I could not reach the build.', inv_stop: '' };
    const talk = buildTalk(makeTurn({ status: 'Failed' }), null, [], whoIs, { runs: runs(records, words) });
    expect(summary(talk)).toEqual([
      'note:ended Developer succeeded', 'note:ended Architect failed', 'Designer says (failed)', 'note:ended Developer stopped',
    ]);
  });

  it('says a hand-off to an agent of the step that ran after it, in place of "finished"; a failed run hands nothing on', () => {
    const edges = [
      { from_node: 'agent-dev', from_port: 'text', to_node: 'agent-arch' },
      { from_node: 'agent-dev', from_port: 'workspace', to_node: 'agent-arch' },
      { from_node: 'agent-arch', from_port: 'workspace', to_node: 'agent-design' },
      // An agent of another step never ran here: no hand-off to it.
      { from_node: 'agent-arch', from_port: 'text', to_node: 'agent-later' },
    ];
    const records = [run('inv_dev', 'agent-dev', T0), run('inv_arch', 'agent-arch', T0 + 2 * MIN), run('inv_design', 'agent-design', T0 + 4 * MIN, { succeeded: false, error_class: 'internal_error' })];
    const talk = buildTalk(makeTurn({ status: 'Failed' }), null, [], whoIs, { runs: runs(records, { inv_dev: '{"spec": 1}', inv_arch: 'The plan holds.', inv_design: null }, edges) });
    expect(summary(talk)).toEqual([
      'note:handoff Developer both Architect', 'Architect says', 'note:handoff Architect files Designer', 'note:ended Designer failed',
    ]);
    // The next agent still running counts as having it; one that started before the end does not.
    const going: RunningInvocation = { invocationId: 'inv_arch_live', turnId: 'trn_1', cardId: null, agentId: 'agt_arch', nodeId: 'agent-arch', kind: 'work' };
    const live = buildTalk(makeTurn({ id: 'trn_1', status: 'Running' }), null, [], whoIs, { running: [going], runs: runs([records[0] ?? run('x', 'x', 0)], { inv_dev: null }, edges) });
    expect(summary(live)).toEqual(['note:handoff Developer both Architect']);
    const before = buildTalk(makeTurn({ status: 'Done' }), null, [], whoIs, { runs: runs([run('inv_dev', 'agent-dev', T0), run('inv_arch', 'agent-arch', T0 - MIN)], { inv_dev: null }, edges) });
    expect(summary(before)).toEqual(['note:ended Developer succeeded']);
  });

  it('keeps a masked name and masked words as the daemon stored them; a try that asked the person speaks through its question', () => {
    const masked: WhoIs = (node) => (node === 'agent-dev' ? { agentId: 'agt_dev', name: 'Dev [secret removed]' } : whoIs(node));
    const asked = question({ node_id: 'agent-design', invocation_id: 'inv_ask' });
    const records = [run('inv_dev', 'agent-dev', T0), run('inv_ask', 'agent-design', T0, { succeeded: false, error_class: 'cancelled' })];
    const talk = buildTalk(makeTurn({ status: 'Running' }), null, [asked], masked, { runs: runs(records, { inv_dev: 'Used key [secret removed] to deploy.', inv_ask: '' }) });
    expect(summary(talk)).toEqual(['Designer asks-you', 'Dev [secret removed] says']);
    const said = talk.lines[1];
    expect(said?.type === 'say' ? said.text : null).toBe('Used key [secret removed] to deploy.');
    // After the answer, the try that went on speaks for the same work.
    const resumed = [...records, run('inv_after', 'agent-design', T0 + 2 * MIN, { started_at_utc_ms: T0 + 2 * MIN })];
    expect(closingRuns(resumed, [asked]).map((r) => r.id)).toEqual(['inv_dev', 'inv_after']);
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
