import { useState } from 'react';
import type { ReactElement } from 'react';
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  AgentDecisionRecord,
  HarnessCapabilities,
  HarnessOverview,
  InvocationDetailResponse,
  InvocationRecord,
  Session,
  SessionViewTab,
  UserQuestion,
  YoloConfig,
} from '@prometheon/contracts';
import { createFakeQuestionApiClient, createSpec003ApiClient, useAgentRosterStore, useNavigationStore, useSessionStore } from '@prometheon/domain';
import type { EventStreamClient, EventStreamListener, QuestionApiClient, Spec003ApiClient } from '@prometheon/domain';
import { makeCard, makeSession, makeTurn } from '@prometheon/domain/testing';
import { invocationAsked } from './AnswerGatePanel';
import { buildSessionSummaryMarkdown, buildSessionSummaryText } from './sessionFormatters';
import { SessionWorkspace } from './SessionWorkspace';

const FORBIDDEN = /\b(?:bg|text|border|ring|from|to|via)-(?:zinc|slate|gray|neutral|black|white)\b|#[0-9a-fA-F]{3,8}\b|\bdark:|transition-all/;
const FORBIDDEN_WORDS = /\b(?:consult|dispatch|ticket|hook|asking|batch)\b/i;
const SESSION = 'ses_q';
const CARD = 'crd_C-1';
const q = (id: string, extra: Partial<UserQuestion> = {}): UserQuestion => ({
  id, session_id: SESSION, turn_id: 'trn_1', node_id: 'node_dev', invocation_id: 'inv_1', round_number: 1, dedup_key: `k_${id}`,
  prompt_text: `Which ${id}?`, rationale: `Why ${id}`, choices: ['Left', 'Right'], default_answer: 'Left', asked_at_utc_ms: Number(id.slice(-1)), ...extra,
});
const FREE = q('qst_2', { choices: [], default_answer: 'Use SQLite' });
const ON_CARD = q('qst_3', { card_id: CARD });

function harness(
  questions: readonly UserQuestion[],
  first: SessionViewTab,
  invocations?: readonly InvocationRecord[],
  decisions?: readonly AgentDecisionRecord[],
  spec003Client?: Spec003ApiClient,
) {
  const fake = createFakeQuestionApiClient({ questions, ...(decisions === undefined ? {} : { decisions }) });
  const client = {
    ...fake,
    listDecisions: vi.fn(fake.listDecisions),
    answerQuestions: vi.fn(fake.answerQuestions),
    answerCardQuestions: vi.fn(fake.answerCardQuestions),
  } satisfies QuestionApiClient;
  const listeners: EventStreamListener[] = [];
  const stream: EventStreamClient = {
    openSessionStream: (sessionId, listener) => {
      listeners.push(listener);
      return { sessionId, follow: vi.fn(), unfollow: vi.fn(), getLastSeq: () => 0, close: vi.fn() };
    },
    follow: vi.fn(), unfollow: vi.fn(), subscribeGlobal: () => () => {}, subscribeInvocation: () => () => {},
    getSessionLastSeq: () => 0, getGlobalLastSeq: () => 0, closeAll: vi.fn(),
  };
  const session = makeSession({
    id: SESSION, status: 'Running',
    turns: [makeTurn({ id: 'trn_1', session_id: SESSION, title: 'Plan' }), makeTurn({ id: 'trn_2', session_id: SESSION, title: 'Build' })],
    cards: [makeCard({ code: 'C-1', session_id: SESSION, column: 'InProgress' })],
  });
  function Harness(): ReactElement {
    const [tab, setTab] = useState<SessionViewTab>(first);
    return (
      <SessionWorkspace session={session} activeTab={tab} agents={[]} onChangeTab={setTab} onBackToHome={() => {}}
        questionClient={client} eventStreamClient={stream} {...(invocations === undefined ? {} : { invocations })}
        {...(spec003Client === undefined ? {} : { spec003Client })} />
    );
  }
  render(<Harness />);
  let seq = 0;
  const push = (type: 'question_asked' | 'question_answered', question: UserQuestion): void => {
    seq += 1;
    act(() => {
      for (const listener of listeners) {
        listener.onEvent?.({
          seq, ts_utc_ms: seq, session_id: SESSION, run_id: null, turn_id: null, card_id: null, node_id: null, invocation_id: null,
          top_session_id: null, session_path: null, stream: 'session', eventType: type, event: { type, question_id: question.id, question },
        });
      }
    });
  };
  return { fake, client, session, push, streams: () => listeners.length };
}

const panel = (): HTMLElement => screen.getByTestId('answer-panel');
const block = (id: string): HTMLElement => screen.getByTestId(`answer-question-${id}`);
const choose = (id: string, name: RegExp): HTMLElement => {
  const radio = within(block(id)).getByRole('radio', { name });
  fireEvent.click(radio);
  return radio;
};

beforeEach(() => {
  window.innerWidth = 1440;
  window.innerHeight = 900;
  vi.stubGlobal('fetch', vi.fn(() => Promise.reject(new Error('offline'))));
  useSessionStore.getState().reset();
  useAgentRosterStore.getState().reset();
});
afterEach(() => { cleanup(); vi.unstubAllGlobals(); useSessionStore.getState().reset(); useAgentRosterStore.getState().reset(); useNavigationStore.getState().resetNavigation(); });

describe('worker questions on the session screen', () => {
  it('answers the turn own questions with a choice and a free text, sends Ask me more, and keeps a card question out', async () => {
    const { client, streams } = harness([q('qst_1'), FREE, ON_CARD], 'turn');
    await screen.findByTestId('answer-question-qst_1');
    expect(streams()).toBe(1);
    expect(screen.queryByTestId('answer-question-qst_3')).toBeNull();
    expect(within(block('qst_1')).getByText('Why qst_1')).toBeTruthy();
    // Nothing is preselected; the default is tagged on its choice, or offered as its own option.
    expect(within(panel()).getAllByRole('radio').every((radio) => !(radio instanceof HTMLInputElement) || !radio.checked)).toBe(true);
    expect(within(block('qst_1')).getByRole('radio', { name: /^Left/ }).closest('label')?.textContent).toBe('LeftDefault');
    expect(within(block('qst_2')).getByRole('radio', { name: 'Default: Use SQLite' })).toBeTruthy();
    const send = screen.getByTestId('answer-send');
    expect(send.hasAttribute('disabled')).toBe(true);
    expect(FORBIDDEN.test(panel().outerHTML)).toBe(false);

    choose('qst_1', /^Right/);
    choose('qst_2', /Something else/);
    expect(send.hasAttribute('disabled')).toBe(false);
    fireEvent.change(screen.getByTestId('answer-text-qst_2'), { target: { value: ' Use Postgres ' } });
    fireEvent.click(screen.getByRole('checkbox', { name: 'Ask me more if needed' }));
    fireEvent.click(send);
    await waitFor(() => { expect(document.activeElement?.textContent).toBe('Nothing waits for your answer.'); });
    expect(client.answerQuestions).toHaveBeenCalledWith(SESSION, {
      answers: [{ question_id: 'qst_1', mode: 'choice', answer: 'Right' }, { question_id: 'qst_2', mode: 'free_text', answer: 'Use Postgres' }],
      ask_more: true,
    });
    // The card question still waits: the header's chip is the one announcement of it.
    expect(screen.getByTestId('session-answer-chip').textContent).toBe('Answer 1 question');
  });

  it('moves the focus to the next question after a send, and You decide the rest names the turn own questions', async () => {
    const { client } = harness([q('qst_1'), q('qst_4')], 'turn');
    await screen.findByTestId('answer-question-qst_4');
    choose('qst_1', /^Left/);
    expect(panel().textContent).toContain('The agent goes on once every question is answered.');
    fireEvent.click(screen.getByTestId('answer-send'));
    await waitFor(() => { expect(block('qst_4').contains(document.activeElement)).toBe(true); });
    expect(screen.queryByTestId('answer-question-qst_1')).toBeNull();
    fireEvent.click(screen.getByTestId('answer-you-decide-rest'));
    await waitFor(() => { expect(document.activeElement?.textContent).toBe('Nothing waits for your answer.'); });
    // The session route's you_decide_rest would also answer the cards' and other turns' questions.
    expect(client.answerQuestions).toHaveBeenLastCalledWith(SESSION, { answers: [{ question_id: 'qst_4', mode: 'you_decide' }] });
  });

  it('opens the card panel from its badge, answers on the card route without Ask me more, and the badge follows the stream', async () => {
    const { client, push } = harness([ON_CARD], 'board');
    fireEvent.click(await screen.findByTestId('board-card-question-C-1'));
    await waitFor(() => { expect(block('qst_3').contains(document.activeElement)).toBe(true); });
    expect(screen.queryByRole('checkbox', { name: 'Ask me more if needed' })).toBeNull();
    choose('qst_3', /^Right/);
    fireEvent.click(screen.getByTestId('answer-you-decide-rest'));
    await waitFor(() => { expect(screen.queryByTestId('board-card-question-C-1')).toBeNull(); });
    expect(client.answerQuestions).not.toHaveBeenCalled();
    expect(client.answerCardQuestions).toHaveBeenCalledWith(SESSION, CARD, { answers: [{ question_id: 'qst_3', mode: 'choice', answer: 'Right' }], you_decide_rest: true });
    const next = q('qst_5', { card_id: CARD, invocation_id: 'inv_2' });
    push('question_asked', next);
    expect(screen.getByTestId('board-card-question-C-1')).toBeTruthy();
    push('question_answered', { ...next, answer_mode: 'you_decide', answered_by: 'orchestrator', answer_reason: 'The spec says so' });
    expect(screen.queryByTestId('board-card-question-C-1')).toBeNull();
  });

  it.each([
    { name: 'a secret', underQuestion: true, sentence: /forbidden secret/ },
    { name: 'a conflict', underQuestion: false, sentence: /already answered/ },
  ])('shows $name in place and keeps what was typed', async ({ underQuestion, sentence }) => {
    const { fake, push } = harness([q('qst_1')], 'turn');
    await screen.findByTestId('answer-question-qst_1');
    // Answered meanwhile (the automatic answer): the store learns it only from the stream.
    if (!underQuestion) await fake.answerQuestions(SESSION, { answers: [{ question_id: 'qst_1', mode: 'default' }] });
    const radio = choose('qst_1', /Something else/);
    const text = underQuestion ? 'use sk-ant-a1a1a1a1a1a1a1a1a1a1' : 'Keep it';
    fireEvent.change(screen.getByTestId('answer-text-qst_1'), { target: { value: text } });
    fireEvent.click(screen.getByTestId('answer-send'));
    const alert = await within(panel()).findByRole('alert');
    expect(alert.textContent).toMatch(sentence);
    expect(block('qst_1').contains(alert)).toBe(underQuestion);
    expect(screen.getByTestId('answer-text-qst_1')).toHaveProperty('value', text);
    expect(radio).toHaveProperty('checked', true);
    if (underQuestion) return;
    push('question_answered', { ...q('qst_1'), answer: 'Left', answer_mode: 'default', answered_by: 'orchestrator', answer_reason: 'r' });
    expect(screen.queryByTestId('answer-question-qst_1')).toBeNull();
    expect(within(panel()).getByRole('alert').textContent).toMatch(sentence);
  });

  it('shows a question with markup as plain text', async () => {
    const markup = 'Pick <b>one</b> of <a href="https://example.test">these</a>';
    harness([q('qst_1', { prompt_text: markup, rationale: '<i>because</i>', choices: ['<b>A</b>', 'B'], default_answer: 'B' })], 'turn');
    await screen.findByTestId('answer-question-qst_1');
    // The question shows in the answer panel and, as the agent's line, in the step's Talk.
    expect(within(panel()).getByText(markup)).toBeTruthy();
    expect(within(screen.getByTestId('conversation-threads-panel')).getByText(markup)).toBeTruthy();
    expect(within(panel()).queryByRole('link')).toBeNull();
    expect(panel().querySelector('b, i, a')).toBeNull();
    expect(screen.getByTestId('conversation-threads-panel').querySelector('b, i, a')).toBeNull();
  });

  it('counts the waiting questions in one header chip that jumps to the first, a turn one then a card one', async () => {
    harness([q('qst_1', { turn_id: 'trn_2' }), ON_CARD], 'usage');
    const chip = await screen.findByTestId('session-answer-chip');
    expect(chip.textContent).toBe('Answer 2 questions');
    expect(chip.className).toContain('tabular-nums');
    expect(chip.getAttribute('data-part')).toBe('chip');
    // Away from the question the chip is the one announcement: no banner, no "waits" line.
    expect(screen.queryByTestId('session-questions-banner')).toBeNull();
    expect(document.body.textContent).not.toMatch(/questions? waits?/);
    fireEvent.click(chip);
    // The chip lands on the Turn view with the first choice of the first question focused.
    await waitFor(() => { expect(document.activeElement).toBe(within(block('qst_1')).getAllByRole('radio')[0]); });
    expect(screen.getByTestId('session-tab-turn').getAttribute('aria-current')).toBe('page');
    expect(within(screen.getByTestId('session-view-turn')).getByRole('heading', { name: 'Build' })).toBeTruthy();
    expect(document.body.textContent?.match(/questions? waits? for your answer/g)).toHaveLength(1);
    choose('qst_1', /^Right/);
    fireEvent.click(screen.getByTestId('answer-send'));
    await waitFor(() => { expect(chip.textContent).toBe('Answer 1 question'); });
    fireEvent.click(chip);
    await waitFor(() => { expect(block('qst_3').contains(document.activeElement)).toBe(true); });
    expect(screen.getByTestId('session-tab-board').getAttribute('aria-current')).toBe('page');
    expect(screen.getByTestId('card-diff-drawer')).toBeTruthy();
  });

  it('calls a run that asked "Asked a question", never failed, cancelled or stopped', async () => {
    const run = (id: string): InvocationRecord => ({
      id, run_id: 'run_1', node_id: 'node_dev', agent_id: 'agt_dev', iteration: 1, is_demo: false, succeeded: false, started_at_utc_ms: 1,
      duration_ms: 5, input_tokens: 1, output_tokens: 1, incomplete_metrics: false, error_class: 'cancelled', turn_id: 'trn_1',
    });
    expect(invocationAsked([q('qst_1')], 'inv_1')).toBe(true);
    expect(invocationAsked([q('qst_1')], 'inv_9')).toBe(false);
    harness([q('qst_1')], 'turn', [run('inv_1'), run('inv_9')]);
    const asked = await screen.findByTestId('turn-invocation-row-inv_1');
    await waitFor(() => { expect(asked.textContent).toContain('Asked a question'); });
    expect(asked.textContent).not.toMatch(/Failed|Cancelled|Stopped/);
    expect(screen.getByTestId('turn-invocation-row-inv_9').textContent).toContain('Failed');
  });

  it('opens a run that asked in the inspector as "Asked a question", and a failed run as failed', async () => {
    const run = (id: string): InvocationDetailResponse => ({
      id, run_id: 'run_1', node_id: 'node_dev', agent_id: 'agt_dev', iteration: 1, is_demo: false, succeeded: false, started_at_utc_ms: 1,
      duration_ms: 5, input_tokens: 1, output_tokens: 1, incomplete_metrics: false, error_class: 'cancelled', error_message: 'Cancelled', turn_id: 'trn_1',
    });
    const spec003Client = {
      ...createSpec003ApiClient('http://daemon.test'), listAttention: vi.fn(async () => ({ items: [], notices: [], activity: [] })),
      getInvocationDetail: vi.fn(async (id: string) => run(id)),
    };
    harness([q('qst_1')], 'turn', [run('inv_1'), run('inv_9')], undefined, spec003Client);
    fireEvent.click(await screen.findByTestId('turn-invocation-row-inv_1'));
    await waitFor(() => { expect(screen.getByTestId('invocation-status-badge').textContent).toBe('Asked a question'); });
    expect(screen.getByTestId('invocation-inspector-drawer').textContent).not.toMatch(/Failed|Cancelled|Stopped/);
    fireEvent.click(screen.getByTestId('turn-invocation-row-inv_9'));
    await waitFor(() => { expect(screen.getByTestId('invocation-status-badge').textContent).toBe('Failed'); });
  });

  it('is reached, chosen and sent by keyboard alone', async () => {
    const { client } = harness([q('qst_1')], 'turn');
    const group = await screen.findByRole('radiogroup', { name: 'Which qst_1?' });
    const radios = within(group).getAllByRole('radio');
    expect([...radios, screen.getByTestId('answer-you-decide-rest'), screen.getByRole('checkbox', { name: 'Ask me more if needed' })].every((el) => el.tabIndex >= 0)).toBe(true);
    radios[0]?.focus();
    fireEvent.keyDown(document.activeElement ?? group, { key: 'ArrowDown' });
    fireEvent.keyDown(document.activeElement ?? group, { key: 'ArrowDown' });
    expect(document.activeElement).toBe(radios[2]);
    expect(radios[2]).toHaveProperty('checked', true);
    const box = screen.getByRole('textbox', { name: 'Your answer' });
    fireEvent.change(box, { target: { value: 'Both' } });
    fireEvent.keyDown(box, { key: 'Enter' });
    expect(client.answerQuestions).not.toHaveBeenCalled();
    fireEvent.keyDown(box, { key: 'Enter', ctrlKey: true });
    await waitFor(() => { expect(client.answerQuestions).toHaveBeenCalledWith(SESSION, { answers: [{ question_id: 'qst_1', mode: 'free_text', answer: 'Both' }] }); });
  });

  it('shows Decided for you and Agent decisions & assumptions on Summary, includes both in copied Markdown and plain text, and omits human or pending items', async () => {
    const capabilities: HarnessCapabilities = {
      structured_stream: false, system_prompt: false, resume: false, fork: false, reasoning_stream: false, mcp: false, sub_agents: false,
      plan_windows: false, list_models: false, asset_generation: false, reasoning: false, session_resume: false, session_fork: false,
      cost_reporting: false, web_tools: false, permission_rules: false, local_model_server: false,
    };
    const claudeHarness: HarnessOverview = {
      descriptor: {
        harness_id: 'claude',
        harness_class: 'ClaudeCodeHarness',
        display_name: 'Claude Code',
        binary_name: 'claude',
        capabilities,
        commands: [],
        models: [{ id: 'claude-sonnet-4-6', label: 'Claude Sonnet 4.6', efforts: [] }],
      },
      detection: { harness_id: 'claude', installed: true, login: 'unknown' },
    };
    useAgentRosterStore.setState({ harnesses: [claudeHarness] });

    const byOrchestrator = q('qst_1', {
      prompt_text: 'Which storage engine?',
      answer: 'SQLite',
      answer_mode: 'choice',
      answered_by: 'orchestrator',
      answer_reason: 'The request calls for one local file.',
      attribution: {
        agent_id: 'agt_lead',
        agent_name: 'Lead',
        harness_id: 'claude',
        harness_display_name: 'Claude Code',
        model_id: 'claude-sonnet-4-6',
      },
      answered_at_utc_ms: 10,
    });
    const byDefaultModel = q('qst_2', {
      prompt_text: 'Timestamp zone?',
      answer: 'UTC',
      answer_mode: 'free_text',
      answered_by: 'orchestrator',
      answer_reason: 'Keeps logs comparable across machines.',
      attribution: {
        agent_id: 'agt_lead',
        agent_name: 'Lead',
        harness_id: 'claude',
        harness_display_name: 'Claude Code',
      },
      answered_at_utc_ms: 11,
    });
    const byFallback = q('qst_3', {
      prompt_text: 'Retry ceiling?',
      answer: 'Left',
      answer_mode: 'default',
      answered_by: 'default_fallback',
      answer_reason: 'No answering agent was available.',
      answered_at_utc_ms: 12,
    });
    const byHuman = q('qst_4', {
      prompt_text: 'Human choice?',
      answer: 'Right',
      answer_mode: 'choice',
      answered_by: 'human',
      answered_at_utc_ms: 13,
    });
    const waiting = q('qst_5', { prompt_text: 'Still waiting?' });
    const decisions: readonly AgentDecisionRecord[] = [
      {
        session_id: SESSION,
        turn_id: 'trn_1',
        node_id: 'node_dev',
        invocation_id: 'inv_1',
        summary: 'Enabled WAL journaling on workspace store',
        rationale: 'Allows concurrent read-only opens.',
        decided_at_utc_ms: 20,
      },
      {
        session_id: SESSION,
        turn_id: 'trn_2',
        node_id: 'node_dev',
        invocation_id: 'inv_2',
        summary: 'Kept migrations idempotent',
        decided_at_utc_ms: 21,
      },
    ];

    const writeText = vi.fn(() => Promise.resolve());
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } });

    const { client, session } = harness(
      [byOrchestrator, byDefaultModel, byFallback, byHuman, waiting],
      'summary',
      undefined,
      decisions,
    );

    const decidedSection = await screen.findByTestId('summary-decided-for-you');
    const decisionsSection = await screen.findByTestId('summary-agent-decisions');
    expect(client.listDecisions).toHaveBeenCalledWith(SESSION);
    expect(Boolean(decidedSection.compareDocumentPosition(decisionsSection) & Node.DOCUMENT_POSITION_FOLLOWING)).toBe(true);

    expect(screen.getByTestId('summary-decided-for-you-count').textContent).toBe('3');
    expect(screen.getByTestId('summary-decided-for-you-count').className).toContain('tabular-nums');
    expect(screen.getByTestId('summary-agent-decisions-count').textContent).toBe('2');
    expect(screen.getByTestId('summary-agent-decisions-count').className).toContain('tabular-nums');

    expect(screen.getByTestId('summary-decided-by-qst_1').textContent).toBe('Lead · Claude Code · Claude Sonnet 4.6');
    expect(screen.getByTestId('summary-decided-reason-qst_1').textContent).toBe('The request calls for one local file.');
    expect(screen.getByTestId('summary-decided-qst_1').textContent).toContain('Which storage engine?');
    expect(screen.getByTestId('summary-decided-qst_1').textContent).toContain('SQLite');

    expect(screen.getByTestId('summary-decided-by-qst_2').textContent).toBe('Lead · Claude Code · default model');
    expect(screen.getByTestId('summary-decided-by-qst_3').textContent).toBe('Default taken');
    expect(screen.getByTestId('summary-decided-reason-qst_3').textContent).toBe('No answering agent was available.');
    expect(screen.queryByTestId('summary-decided-qst_4')).toBeNull();
    expect(screen.queryByTestId('summary-decided-qst_5')).toBeNull();

    expect(screen.getByTestId('summary-decision-0').textContent).toContain('Enabled WAL journaling on workspace store');
    expect(screen.getByTestId('summary-decision-0').textContent).toContain('Allows concurrent read-only opens.');
    expect(screen.getByTestId('summary-decision-1').textContent).toBe('Kept migrations idempotent');

    const summaryEl = screen.getByTestId('session-view-summary');
    expect(FORBIDDEN.test(summaryEl.outerHTML)).toBe(false);
    expect(FORBIDDEN_WORDS.test(summaryEl.textContent ?? '')).toBe(false);

    fireEvent.click(screen.getByTestId('summary-copy-markdown'));
    await waitFor(() => { expect(writeText).toHaveBeenCalledTimes(1); });
    const copiedMarkdown = buildSessionSummaryMarkdown(session, {
      questions: [byOrchestrator, byDefaultModel, byFallback, byHuman, waiting],
      decisions,
      harnesses: [claudeHarness],
    });
    expect(writeText).toHaveBeenCalledWith(copiedMarkdown);
    expect(copiedMarkdown.indexOf('## Decided for you')).toBeGreaterThan(0);
    expect(copiedMarkdown.indexOf('## Agent decisions & assumptions')).toBeGreaterThan(
      copiedMarkdown.indexOf('## Decided for you'),
    );
    expect(copiedMarkdown).toContain(
      '- **Which storage engine?** → SQLite (Lead · Claude Code · Claude Sonnet 4.6) — The request calls for one local file.',
    );
    expect(copiedMarkdown).toContain(
      '- **Retry ceiling?** → Left (Default taken) — No answering agent was available.',
    );
    expect(copiedMarkdown).toContain('- Enabled WAL journaling on workspace store — Allows concurrent read-only opens.');
    expect(copiedMarkdown).toContain('- Kept migrations idempotent');
    expect(copiedMarkdown).not.toContain('Human choice?');

    fireEvent.click(screen.getByTestId('summary-export-menu'));
    fireEvent.click(await screen.findByTestId('summary-write-text'));
    const plainPre = await screen.findByTestId('summary-plain-text');
    const plainText = plainPre.textContent ?? '';
    expect(plainText).toBe(
      buildSessionSummaryText(session, {
        questions: [byOrchestrator, byDefaultModel, byFallback, byHuman, waiting],
        decisions,
        harnesses: [claudeHarness],
      }),
    );
    expect(plainText.indexOf('Decided for you:')).toBeGreaterThan(0);
    expect(plainText.indexOf('Agent decisions & assumptions:')).toBeGreaterThan(plainText.indexOf('Decided for you:'));
    expect(plainText).toContain(
      '* Which storage engine? -> SQLite (Lead · Claude Code · Claude Sonnet 4.6) — The request calls for one local file.',
    );
    expect(plainText).toContain('* Enabled WAL journaling on workspace store — Allows concurrent read-only opens.');
  });

  it('omits Decided for you and Agent decisions & assumptions when both are empty', async () => {
    const byHuman = q('qst_1', { answer: 'Left', answer_mode: 'choice', answered_by: 'human', answered_at_utc_ms: 2 });
    const waiting = q('qst_2');
    const { client, session } = harness([byHuman, waiting], 'summary', undefined, []);
    const summaryEl = await screen.findByTestId('session-view-summary');
    await waitFor(() => { expect(client.listDecisions).toHaveBeenCalledWith(SESSION); });
    expect(screen.queryByTestId('summary-decided-for-you')).toBeNull();
    expect(screen.queryByTestId('summary-agent-decisions')).toBeNull();
    expect(summaryEl.textContent).not.toContain('Decided for you');
    expect(summaryEl.textContent).not.toContain('Agent decisions & assumptions');
    expect(FORBIDDEN.test(summaryEl.outerHTML)).toBe(false);
    expect(FORBIDDEN_WORDS.test(summaryEl.textContent ?? '')).toBe(false);

    const md = buildSessionSummaryMarkdown(session, { questions: [byHuman, waiting], decisions: [] });
    const txt = buildSessionSummaryText(session, { questions: [byHuman, waiting], decisions: [] });
    expect(md).not.toContain('Decided for you');
    expect(md).not.toContain('Agent decisions & assumptions');
    expect(txt).not.toContain('Decided for you');
    expect(txt).not.toContain('Agent decisions & assumptions');
  });

  it('toggles "Answer the agents\' questions" in the YOLO popover through auto_answer_questions', async () => {
    const baseSession = makeSession({ id: SESSION, status: 'Running' });
    const bodies: YoloConfig[] = [];
    vi.stubGlobal('fetch', vi.fn((url: string, init?: RequestInit): Promise<Response> => {
      expect(url).toBe(`http://daemon.test/api/sessions/${SESSION}/yolo`);
      expect(init?.method).toBe('PATCH');
      const raw: unknown = JSON.parse(typeof init?.body === 'string' ? init.body : '{}');
      const yolo: YoloConfig =
        typeof raw === 'object' && raw !== null && 'yolo' in raw && typeof raw.yolo === 'object' && raw.yolo !== null
          ? raw.yolo
          : {};
      bodies.push(yolo);
      const on = (yolo.auto_resolve_gates ?? []).length > 0 || yolo.auto_answer_questions === true;
      const updated: Session = { ...baseSession, yolo_enabled: on, ...(on ? { yolo } : {}) };
      return Promise.resolve(new Response(JSON.stringify(updated), { status: 200 }));
    }));
    useSessionStore.getState().setClient(createSpec003ApiClient('http://daemon.test'));
    useSessionStore.getState().setSessions([baseSession]);

    function LiveYolo(): ReactElement {
      const live = useSessionStore((s) => s.sessions[0]) ?? baseSession;
      return <SessionWorkspace session={live} activeTab="summary" agents={[]} onChangeTab={() => {}} onBackToHome={() => {}} />;
    }
    render(<LiveYolo />);

    expect(screen.getByTestId('session-yolo-toggle').textContent).toContain('YOLO off');
    fireEvent.click(screen.getByTestId('session-yolo-toggle'));
    const popover = screen.getByTestId('session-yolo-toggle-popover');
    expect(FORBIDDEN.test(popover.outerHTML)).toBe(false);
    expect(FORBIDDEN_WORDS.test(popover.textContent ?? '')).toBe(false);

    const autoAnswerSwitch = within(popover).getByRole('switch', { name: /Answer the agents' questions/ });
    expect(autoAnswerSwitch.getAttribute('data-testid')).toBe('session-yolo-toggle-switch-auto_answer_questions');
    expect(autoAnswerSwitch.tabIndex).toBeGreaterThanOrEqual(0);
    expect(autoAnswerSwitch).toHaveProperty('checked', false);

    fireEvent.click(autoAnswerSwitch);
    await waitFor(() => { expect(bodies).toHaveLength(1); });
    expect(bodies[0]).toEqual({ auto_answer_questions: true });
    await waitFor(() => { expect(screen.getByTestId('session-yolo-toggle').textContent).toContain('YOLO on'); });
    expect(autoAnswerSwitch).toHaveProperty('checked', true);

    fireEvent.click(screen.getByTestId('session-yolo-toggle-switch-approve_card'));
    await waitFor(() => { expect(bodies).toHaveLength(2); });
    expect(bodies[1]).toEqual({ auto_resolve_gates: ['approve_card'], auto_answer_questions: true });

    fireEvent.click(autoAnswerSwitch);
    await waitFor(() => { expect(bodies).toHaveLength(3); });
    expect(bodies[2]).toEqual({ auto_resolve_gates: ['approve_card'], auto_answer_questions: false });
    expect(autoAnswerSwitch).toHaveProperty('checked', false);
  });
});
