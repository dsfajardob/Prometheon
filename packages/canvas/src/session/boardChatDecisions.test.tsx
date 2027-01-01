import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { OpenGate, Session, SessionCard, SessionTurn } from '@prometheon/contracts';
import { createSpec003ApiClient, useSessionStore } from '@prometheon/domain';
import { BoardView } from './BoardView';

const FORBIDDEN_TOKEN_RE = /\b(?:bg|text|border|ring|from|to|via)-(?:zinc|slate|gray|neutral|black|white)\b|#[0-9a-fA-F]{3,8}\b|\bdark:|transition-all/;

const TURN: SessionTurn = {
  id: 'trn_build',
  session_id: 'ses_decisions',
  order_index: 0,
  round: 1,
  title: 'Build',
  requires: 'Spec',
  output_spec: { requirement: 'Optional', expected_kind: 'Code', description: '' },
  human_gate: false,
  loop_label: null,
  status: 'Running',
  started_at_utc_ms: 1,
  ended_at_utc_ms: null,
  duration_ms: 0,
  tokens: { input_tokens: 0, output_tokens: 0 },
  agents: [],
  outputs: [],
  conversation: [],
  activity: [],
};

function makeCard(id: string, code: string, overrides: Partial<SessionCard> = {}): SessionCard {
  return {
    id,
    session_id: 'ses_decisions',
    code,
    title: `Card ${code}`,
    brief: `Brief for ${code}`,
    column: 'Backlog',
    tags: [],
    depends_on_codes: [],
    author_name: 'You',
    round: 1,
    iteration: 1,
    max_iterations: 3,
    size: 'M',
    commits_count: 0,
    passed_qa_first_try: false,
    sent_back_count: 0,
    total_tokens: 0,
    updated_at_utc_ms: 1,
    ...overrides,
  };
}

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } });
}

describe('BoardView chat draft acceptance and running-card return confirmation (1440x900)', () => {
  let currentSession: Session;
  let openGates: OpenGate[];
  const requests: { method: string; url: string; body: unknown }[] = [];

  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { writable: true, value: 900 });
    requests.length = 0;
    openGates = [
      {
        gate_id: 'gate_sel',
        session_id: 'ses_decisions',
        kind: 'select_items',
        version: 1,
        prompt: 'Choose cards for Round 1',
        turn_id: null,
        card_id: null,
        opened_at_utc_ms: 1,
      },
    ];
    currentSession = {
      id: 'ses_decisions',
      project_id: null,
      flow_id: null,
      project_name: 'demo',
      title: 'Chat Decisions',
      brief: '',
      status: 'Running',
      yolo_enabled: false,
      delivered_round: 0,
      current_round: 1,
      delivery_policy: 'Manual',
      commit_author_mode: 'KeepAgentName',
      active_turn_id: 'trn_build',
      linked_run_id: null,
      turns: [TURN],
      cards: [
        makeCard('crd_1', 'C-1', { chat_draft: true }),
        makeCard('crd_2', 'C-2'),
        makeCard('crd_3', 'C-3', { column: 'InProgress', pending_chat_return: 'Pause and split into two cards' }),
      ],
      timeline: [],
      assets: [],
      created_at_utc_ms: 1,
      updated_at_utc_ms: 2,
    };

    vi.stubGlobal(
      'fetch',
      vi.fn(async (url: string, init?: RequestInit): Promise<Response> => {
        const method = init?.method ?? 'GET';
        const parsedBody: unknown = typeof init?.body === 'string' && init.body.length > 0 ? JSON.parse(init.body) : null;
        if (url.endsWith('/api/attention')) {
          // The daemon's snapshot: what waits for the person, its notices and what happened.
          return jsonResponse({
            items: openGates.map((g) => ({
              id: `attn-${g.gate_id}`,
              kind: 'HumanReviewGate',
              session_id: g.session_id,
              session_title: currentSession.title,
              project_name: currentSession.project_name,
              turn_id: g.turn_id,
              card_code: null,
              sentence: g.prompt,
              action_label: 'Choose',
              waiting_since_utc_ms: 1,
              gate: g,
            })),
            notices: [],
            activity: [],
          });
        }
        requests.push({ method, url, body: parsedBody });
        if (method === 'PATCH' && url.endsWith('/cards/crd_1')) {
          currentSession = {
            ...currentSession,
            cards: currentSession.cards.map((c) => {
              if (c.id !== 'crd_1') return c;
              const { chat_draft: _cleared, ...rest } = c;
              return rest;
            }),
          };
          return jsonResponse(currentSession);
        }
        if (method === 'PATCH' && url.endsWith('/cards/crd_3')) {
          currentSession = {
            ...currentSession,
            cards: currentSession.cards.map((c) => {
              if (c.id !== 'crd_3') return c;
              const { pending_chat_return: _cleared, ...rest } = c;
              return rest;
            }),
          };
          return jsonResponse(currentSession);
        }
        if (method === 'POST' && url.endsWith('/cards/crd_3/return')) {
          currentSession = {
            ...currentSession,
            cards: currentSession.cards.map((c) => {
              if (c.id !== 'crd_3') return c;
              const { pending_chat_return: _cleared, ...rest } = c;
              return { ...rest, column: 'Backlog' };
            }),
          };
          return jsonResponse(currentSession);
        }
        return jsonResponse(currentSession);
      }),
    );

    useSessionStore.getState().reset();
    useSessionStore.setState({ sessions: [currentSession], client: createSpec003ApiClient('http://daemon') });
  });

  afterEach(() => {
    cleanup();
    vi.unstubAllGlobals();
    useSessionStore.getState().reset();
  });

  function renderBoard() {
    const live = useSessionStore.getState().sessions[0] ?? currentSession;
    return render(
      <BoardView
        session={live}
        agents={[]}
        flows={[]}
        selectedTurnId="trn_build"
        onSelectTurn={() => {}}
        onOpenView={() => {}}
        visibleViewIds={['turn', 'board']}
        onAddTurn={() => {}}
      />,
    );
  }

  it('hides the select-cards checkbox on an unaccepted chat draft and accepts it in one click', async () => {
    const { container, rerender } = renderBoard();
    await screen.findByTestId('board-select-gate');

    // C-2 (accepted Backlog card) shows its selection checkbox; C-1 (chat_draft: true) hides it
    // and displays the "Draft from chat" badge + 1-click "Accept" button.
    expect(screen.getByTestId('board-choose-C-2')).toBeTruthy();
    expect(screen.queryByTestId('board-choose-C-1')).toBeNull();
    expect(screen.getByTestId('board-card-chat-draft-C-1').textContent).toBe('Draft from chat');
    expect(FORBIDDEN_TOKEN_RE.test(container.innerHTML)).toBe(false);

    fireEvent.click(screen.getByTestId('board-accept-draft-C-1'));
    await waitFor(() => {
      expect(requests).toContainEqual({
        method: 'PATCH',
        url: 'http://daemon/api/sessions/ses_decisions/cards/crd_1',
        body: { chat_draft: false },
      });
    });

    const updated = useSessionStore.getState().sessions[0] ?? currentSession;
    rerender(
      <BoardView
        session={updated}
        agents={[]}
        flows={[]}
        selectedTurnId="trn_build"
        onSelectTurn={() => {}}
        onOpenView={() => {}}
        visibleViewIds={['turn', 'board']}
        onAddTurn={() => {}}
      />,
    );
    expect(screen.queryByTestId('board-accept-draft-C-1')).toBeNull();
    expect(screen.getByTestId('board-choose-C-1')).toBeTruthy();
  });

  it('prompts on a running card with pending_chat_return to confirm Return… (pre-populated) or Keep running', async () => {
    const { container, rerender } = renderBoard();
    const prompt = await screen.findByTestId('board-chat-return-request-C-3');
    expect(prompt.textContent).toContain('Chat asked to return this running card to the Backlog');
    expect(prompt.textContent).toContain('Pause and split into two cards');
    expect(FORBIDDEN_TOKEN_RE.test(container.innerHTML)).toBe(false);

    // Clicking "Return…" opens ReturnDialog pre-populated with pending_chat_return.
    fireEvent.click(screen.getByTestId('board-confirm-chat-return-C-3'));
    const commentBox = await screen.findByTestId<HTMLTextAreaElement>('board-return-comment');
    expect(commentBox.value).toBe('Pause and split into two cards');
    fireEvent.click(screen.getByText('Cancel'));
    await waitFor(() => {
      expect(screen.queryByTestId('board-return-dialog')).toBeNull();
    });

    // Clicking "Keep running" (in the card's menu) sends `{ dismiss_chat_return: true }` and clears the prompt.
    fireEvent.click(screen.getByTestId('board-card-menu-C-3'));
    fireEvent.click(screen.getByTestId('board-dismiss-chat-return-C-3'));
    await waitFor(() => {
      expect(requests).toContainEqual({
        method: 'PATCH',
        url: 'http://daemon/api/sessions/ses_decisions/cards/crd_3',
        body: { dismiss_chat_return: true },
      });
    });
    const afterDismiss = useSessionStore.getState().sessions[0] ?? currentSession;
    rerender(
      <BoardView
        session={afterDismiss}
        agents={[]}
        flows={[]}
        selectedTurnId="trn_build"
        onSelectTurn={() => {}}
        onOpenView={() => {}}
        visibleViewIds={['turn', 'board']}
        onAddTurn={() => {}}
      />,
    );
    expect(screen.queryByTestId('board-chat-return-request-C-3')).toBeNull();

    // Re-stage pending_chat_return and confirm in ReturnDialog -> calls `/return` with comment.
    const restaged: Session = {
      ...afterDismiss,
      cards: afterDismiss.cards.map((c) => (c.id === 'crd_3' ? { ...c, pending_chat_return: 'Stop now please' } : c)),
    };
    useSessionStore.setState({ sessions: [restaged] });
    rerender(
      <BoardView
        session={restaged}
        agents={[]}
        flows={[]}
        selectedTurnId="trn_build"
        onSelectTurn={() => {}}
        onOpenView={() => {}}
        visibleViewIds={['turn', 'board']}
        onAddTurn={() => {}}
      />,
    );
    fireEvent.click(screen.getByTestId('board-confirm-chat-return-C-3'));
    expect((await screen.findByTestId<HTMLTextAreaElement>('board-return-comment')).value).toBe('Stop now please');
    fireEvent.click(screen.getByTestId('board-return-submit'));
    await waitFor(() => {
      expect(requests).toContainEqual({
        method: 'POST',
        url: 'http://daemon/api/sessions/ses_decisions/cards/crd_3/return',
        body: { comment: 'Stop now please' },
      });
    });
  });
});
