import type { ReactElement } from 'react';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { UserQuestion } from '@prometheon/contracts';
import { Spec002ApiError, createFakeQuestionApiClient, useAttentionStore, useConnectionStore, useNavigationStore, useQuestionStore, useSessionStore } from '@prometheon/domain';
import type { AttentionRow, QuestionApiClient } from '@prometheon/domain';
import { useListHotkeys } from '@prometheon/ui';
import { NeedsYouAnswerRow, answerScopeOf } from './NeedsYouAnswerRow';
import { NeedsYouSection } from './NeedsYouSection';

const SESSION = 'ses_1';
const q = (id: string, extra: Partial<UserQuestion> = {}): UserQuestion => ({
  id, session_id: SESSION, turn_id: 'trn_1', node_id: 'n_1', invocation_id: 'inv_1', round_number: 1, dedup_key: `k_${id}`,
  prompt_text: `Which ${id}?`, rationale: `Why ${id}`, choices: ['Ember', 'Slate', 'Sage'], default_answer: 'Ember', asked_at_utc_ms: Number(id.slice(-1)), ...extra,
});
const ITEM: AttentionRow = {
  id: 'att_question_trn_1', kind: 'AgentQuestion', session_id: SESSION, session_title: 'Site launch', project_name: 'Demo',
  turn_id: 'trn_1', sentence: "Turn 'Plan' waits for your answer", action_label: 'Answer', waiting_since_utc_ms: 1, reason: 'Which qst_1?',
};

/** Home's numbered sessions table, as in `bitfire`: a digit on the page opens a session. */
function NumberedSessions(props: { readonly onOpen: (index: number) => void }): ReactElement {
  useListHotkeys({ count: 6, onSelect: props.onOpen, mode: 'numbered' });
  return <p>sessions</p>;
}

function renderRow(client: QuestionApiClient, item: AttentionRow = ITEM) {
  const onOpenSession = vi.fn();
  const onOpenNumbered = vi.fn();
  const scope = answerScopeOf(item);
  if (scope === null) throw new Error('no scope');
  render(
    <>
      <NumberedSessions onOpen={onOpenNumbered} />
      <ul>
        <NeedsYouAnswerRow item={item} scope={scope} questionClient={client} onOpenSession={onOpenSession}>
          {(open) => <div><p>{item.sentence}</p>{open ? null : <p>{item.reason}</p>}</div>}
        </NeedsYouAnswerRow>
      </ul>
    </>,
  );
  return { onOpenSession, onOpenNumbered };
}

function spied(questions: readonly UserQuestion[], extra: Parameters<typeof createFakeQuestionApiClient>[0] = {}) {
  const fake = createFakeQuestionApiClient({ questions, ...extra });
  return { ...fake, answerQuestions: vi.fn(fake.answerQuestions), answerCardQuestions: vi.fn(fake.answerCardQuestions) } satisfies QuestionApiClient;
}

const toggle = (): HTMLElement => screen.getByTestId(`attention-answer-${ITEM.id}`);
const radio = (questionId: string, name: string | RegExp): HTMLInputElement => {
  const found = within(screen.getByTestId(`answer-question-${questionId}`)).getByRole('radio', { name });
  if (!(found instanceof HTMLInputElement)) throw new Error('not a radio');
  return found;
};
async function openByEnter(): Promise<void> {
  fireEvent.keyDown(toggle(), { key: 'Enter' });
  await screen.findByTestId(`attention-answer-form-${ITEM.id}`);
}

beforeEach(() => {
  window.innerWidth = 1440;
  window.innerHeight = 900;
  useConnectionStore.setState({ reach: 'online' });
  useSessionStore.getState().reset();
  useNavigationStore.getState().resetNavigation();
});
afterEach(() => {
  cleanup();
  useQuestionStore.setState({ sessions: {} });
  useAttentionStore.getState().reset();
});

describe('answering on Home', () => {
  it('opens in place on Enter with the first choice focused, sends the picked choice once and says Sent, without leaving Home', async () => {
    const client = spied([q('qst_1')]);
    const { onOpenSession, onOpenNumbered } = renderRow(client);
    expect(useNavigationStore.getState().activePage).toBe('home');
    await openByEnter();
    // The row's own words do not repeat the question the form shows; the toggle closes it.
    expect(screen.getAllByText('Which qst_1?')).toHaveLength(1);
    expect(toggle().textContent).toBe('Close');
    await waitFor(() => { expect(document.activeElement).toBe(radio('qst_1', /^Ember/)); });
    // No heading of its own and no "Ask me more": the row says what waits.
    expect(screen.queryByText(/question waits for your answer/)).toBeNull();
    expect(screen.queryByRole('checkbox')).toBeNull();

    fireEvent.keyDown(radio('qst_1', /^Ember/), { key: '2' });
    expect(radio('qst_1', 'Slate').checked).toBe(true);
    expect(onOpenNumbered).not.toHaveBeenCalled();
    fireEvent.keyDown(radio('qst_1', 'Slate'), { key: 'Enter', metaKey: true });
    await screen.findByText('Sent.');
    expect(client.answerQuestions).toHaveBeenCalledTimes(1);
    expect(client.answerQuestions).toHaveBeenCalledWith(SESSION, { answers: [{ question_id: 'qst_1', mode: 'choice', answer: 'Slate' }] });
    expect(screen.queryByTestId(`attention-answer-form-${ITEM.id}`)).toBeNull();
    expect(screen.queryByTestId(`attention-answer-${ITEM.id}`)).toBeNull();
    expect(onOpenSession).not.toHaveBeenCalled();
    expect(useNavigationStore.getState().activePage).toBe('home');
  });

  it('keeps every digit from the page while open, the focus on the Close button too', async () => {
    const { onOpenNumbered } = renderRow(spied([q('qst_1')]));
    await openByEnter();
    toggle().focus();
    expect(fireEvent.keyDown(toggle(), { key: '3' })).toBe(false);
    expect(onOpenNumbered).not.toHaveBeenCalled();
  });

  it('says Already answered and closes on a 409 for the question', async () => {
    const fake = createFakeQuestionApiClient({ questions: [q('qst_1')] });
    const sentence = "Question 'qst_1' is already answered";
    const client: QuestionApiClient = {
      ...fake,
      answerQuestions: vi.fn(() => Promise.reject(new Spec002ApiError(409, sentence, [{ field: 'answers[0]', code: 'already_answered', message: sentence }]))),
    };
    renderRow(client);
    await openByEnter();
    fireEvent.click(await waitFor(() => radio('qst_1', 'Sage')));
    fireEvent.click(screen.getByTestId('answer-send'));
    await screen.findByText('Already answered.');
    expect(screen.queryByTestId(`attention-answer-form-${ITEM.id}`)).toBeNull();
    expect(document.activeElement).toBe(screen.getByTestId(`attention-answer-ended-${ITEM.id}`));
  });

  it('says the session has ended when it takes no more answers', async () => {
    renderRow(spied([q('qst_1')], { endedSessions: [SESSION] }));
    await openByEnter();
    fireEvent.click(await waitFor(() => radio('qst_1', 'Sage')));
    fireEvent.click(screen.getByTestId('answer-send'));
    await screen.findByText('This session has ended and takes no more answers.');
  });

  it('shows the daemon sentence under the field for a refused secret and stays open', async () => {
    const client = spied([q('qst_1')]);
    renderRow(client);
    await openByEnter();
    fireEvent.click(await waitFor(() => radio('qst_1', 'Something else')));
    fireEvent.change(screen.getByTestId('answer-text-qst_1'), { target: { value: 'use sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789ABCD' } });
    fireEvent.click(screen.getByTestId('answer-send'));
    const alert = await within(screen.getByTestId('answer-question-qst_1')).findByRole('alert');
    expect(alert.textContent).toContain('forbidden secret');
    expect(screen.getByTestId(`attention-answer-form-${ITEM.id}`)).toBeTruthy();
    expect(useNavigationStore.getState().activePage).toBe('home');
  });

  it('shows at most three questions, opens the session for the others, and decides only the ones it shows', async () => {
    const client = spied(['qst_1', 'qst_2', 'qst_3', 'qst_4', 'qst_5'].map((id) => q(id)));
    const { onOpenSession } = renderRow(client);
    await openByEnter();
    await screen.findByTestId('answer-question-qst_3');
    expect(screen.queryByTestId('answer-question-qst_4')).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'Open the session for the other 2 questions' }));
    expect(onOpenSession).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByTestId('answer-you-decide-rest'));
    await screen.findByTestId('answer-question-qst_5');
    expect(client.answerQuestions).toHaveBeenCalledWith(SESSION, {
      answers: ['qst_1', 'qst_2', 'qst_3'].map((id) => ({ question_id: id, mode: 'you_decide' })),
    });
    expect(screen.queryByRole('button', { name: /Open the session for the other/ })).toBeNull();
  });

  it('answers a card question on its card route', async () => {
    const card = { ...ITEM, card_id: 'crd_1', card_code: 'K-1' };
    const client = spied([q('qst_1', { card_id: 'crd_1' })]);
    renderRow(client, card);
    await openByEnter();
    fireEvent.click(await waitFor(() => radio('qst_1', 'Sage')));
    fireEvent.click(screen.getByTestId('answer-send'));
    await screen.findByText('Sent.');
    expect(client.answerCardQuestions).toHaveBeenCalledWith(SESSION, 'crd_1', { answers: [{ question_id: 'qst_1', mode: 'choice', answer: 'Sage' }] });
  });

  it('closes on Escape with the focus back on its button, and says Already answered when nothing waits any more', async () => {
    renderRow(spied([q('qst_1')]));
    await openByEnter();
    await waitFor(() => { expect(document.activeElement).toBe(radio('qst_1', /^Ember/)); });
    fireEvent.keyDown(radio('qst_1', /^Ember/), { key: 'Escape' });
    expect(screen.queryByTestId(`attention-answer-form-${ITEM.id}`)).toBeNull();
    await waitFor(() => { expect(document.activeElement).toBe(toggle()); });
    cleanup();

    renderRow(spied([q('qst_1', { answered_by: 'human', answer_mode: 'choice', answer: 'Ember' })]));
    fireEvent.keyDown(toggle(), { key: 'Enter' });
    await screen.findByText('Already answered.');
  });
});

describe('Needs you on Home', () => {
  function renderSection(items: readonly AttentionRow[], client: QuestionApiClient) {
    useAttentionStore.setState({ items, notices: [], activity: [], loaded: true });
    const onOpenSession = vi.fn();
    render(<NeedsYouSection sessions={[]} projects={[]} onOpenSession={onOpenSession} onOpenProject={vi.fn()} questionClient={client} />);
    return { onOpenSession };
  }

  it('answers a question row where it is: its button opens the form, no session opens', async () => {
    const client = spied([q('qst_1')]);
    const { onOpenSession } = renderSection([ITEM], client);
    expect(screen.queryByTestId(`attention-open-session-${ITEM.id}`)).toBeNull();
    fireEvent.click(toggle());
    fireEvent.click(await waitFor(() => radio('qst_1', 'Sage')));
    fireEvent.click(screen.getByTestId('answer-send'));
    await screen.findByText('Sent.');
    expect(client.answerQuestions).toHaveBeenCalledTimes(1);
    expect(onOpenSession).not.toHaveBeenCalled();
    expect(useNavigationStore.getState().activePage).toBe('home');
  });

  it('opens the session at its turn for the questions past the three it shows, a card question on the Board with its panel', async () => {
    const card = { ...ITEM, id: 'att_question_crd_1', card_id: 'crd_1', card_code: 'K-1' };
    const ids = ['qst_1', 'qst_2', 'qst_3', 'qst_4'];
    const { onOpenSession } = renderSection([card], spied(ids.map((id) => q(id, { card_id: 'crd_1' }))));
    fireEvent.click(screen.getByTestId(`attention-answer-${card.id}`));
    fireEvent.click(await screen.findByRole('button', { name: 'Open the session for the other question' }));
    expect(onOpenSession).toHaveBeenCalledWith(SESSION, 'board');
    expect(useSessionStore.getState().cardDiff).toEqual({ sessionId: SESSION, cardId: 'crd_1', expanded: false });
  });

  it('Look on a blocked card lands on that card: the Board with its panel open (R11)', () => {
    const blocked: AttentionRow = {
      id: 'att_card_blocked_crd_4', kind: 'BlockedCard', session_id: SESSION, session_title: 'Site launch', project_name: 'Demo',
      card_id: 'crd_4', card_code: 'K-4', sentence: 'Card K-4 is blocked', action_label: 'Look', waiting_since_utc_ms: 1,
    };
    const { onOpenSession } = renderSection([blocked], spied([]));
    fireEvent.click(screen.getByTestId(`attention-open-session-${blocked.id}`));
    expect(onOpenSession).toHaveBeenCalledWith(SESSION, 'board');
    expect(useSessionStore.getState().cardDiff).toEqual({ sessionId: SESSION, cardId: 'crd_4', expanded: false });
  });
});
