import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import type { CardKind, Session, SessionCard, SessionViewProps } from '@prometheon/contracts';
import { useSessionStore } from '@prometheon/domain';
import { makeCard, makeSession } from '@prometheon/domain/testing';
import { BoardView } from './BoardView';
import { CardDiffPage } from './CardDiffPage';
import { setLocale } from '@prometheon/ui';
import { formatCardKindLabel, formatDeliveryNotice, formatRefusal } from './sessionFormatters';

const SESSION_ID = 'ses_kinds';
const FORBIDDEN_STYLE = /(bg|text|border|ring|from|to|via)-(zinc|slate|gray|neutral|black|white)|#[0-9a-fA-F]{6}\b|transition-all/;

const card = (code: string, extra: Partial<SessionCard> = {}): SessionCard =>
  makeCard({ id: `crd_${code}`, session_id: SESSION_ID, code, title: `Card ${code}`, column: 'HumanReview', ...extra });

const boardProps = (session: Session): SessionViewProps => ({
  session, agents: [], flows: [], selectedTurnId: null,
  onSelectTurn: () => {}, onOpenView: () => {}, visibleViewIds: ['board'], onAddTurn: () => {},
});

beforeEach(() => {
  window.innerWidth = 1440;
  window.innerHeight = 900;
  useSessionStore.setState({ sessions: [], cardDiff: null, gates: [] });
});

afterEach(() => {
  cleanup();
  useSessionStore.getState().closeCardDiff();
});

describe('BoardView card kind badges', () => {
  it('shows a quiet neutral badge for every non-work kind and none for work or absent kind', () => {
    const cases: readonly [string, CardKind, string][] = [
      ['C-1', 'integration', 'Integration'],
      ['C-2', 'regression', 'Regression'],
      ['C-3', 'conflict_fix', 'Conflict fix'],
      ['C-4', 'follow_up', 'Follow-up'],
    ];
    const cards: SessionCard[] = [
      ...cases.map(([code, kind]) => card(code, { kind })),
      card('C-5', { kind: 'work' }),
      card('C-6'),
    ];
    const session = makeSession({ id: SESSION_ID, cards });
    useSessionStore.setState({ sessions: [session] });

    render(<BoardView {...boardProps(session)} />);

    for (const [code, , label] of cases) {
      const badge = screen.getByTestId(`board-card-kind-${code}`);
      expect(badge.textContent).toBe(label);
      expect(badge.className).not.toMatch(FORBIDDEN_STYLE);
    }
    expect(screen.queryByTestId('board-card-kind-C-5')).toBeNull();
    expect(screen.queryByTestId('board-card-kind-C-6')).toBeNull();
  });

  it('prevents dragging and hides Return to the Backlog on integration cards', () => {
    const integration = card('I-1', { kind: 'integration', column: 'InProgress' });
    const work = card('W-1', { kind: 'work', column: 'InProgress' });
    const session = makeSession({ id: SESSION_ID, cards: [integration, work] });
    useSessionStore.setState({ sessions: [session] });

    render(<BoardView {...boardProps(session)} />);

    expect(screen.getByTestId('board-card-I-1').getAttribute('draggable')).toBe('false');
    expect(screen.queryByTestId('board-card-menu-I-1')).toBeNull();
    expect(screen.getByTestId('board-card-W-1').getAttribute('draggable')).toBe('true');
    expect(screen.getByTestId('board-card-menu-W-1')).toBeTruthy();
  });
});

describe('CardDiffPage card kind and related cards', () => {
  it('shows the kind badge and clickable related card links in drawer and expanded modes', () => {
    const c1 = card('C-1');
    const c2 = card('C-2');
    const integration = card('C-9', { kind: 'integration', related_card_ids: [c1.id, 'crd_deleted', c2.id] });
    const followUp = card('C-10', { kind: 'follow_up', related_card_ids: [integration.id] });
    const session = makeSession({ id: SESSION_ID, cards: [c1, c2, integration, followUp] });
    useSessionStore.setState({ sessions: [session] });

    const { rerender } = render(<CardDiffPage session={session} card={integration} folders={[]} client={null} expanded={false} />);
    const badge = screen.getByTestId('card-diff-kind');
    expect(badge.textContent).toBe('Integration');
    expect(badge.className).not.toMatch(FORBIDDEN_STYLE);

    const line = screen.getByTestId('card-diff-related');
    expect(line.textContent).toBe('Related: C-1, C-2');
    expect(line.className).not.toMatch(FORBIDDEN_STYLE);

    fireEvent.click(screen.getByTestId('card-diff-related-C-2'));
    expect(useSessionStore.getState().cardDiff).toEqual({ sessionId: SESSION_ID, cardId: c2.id, expanded: false });

    rerender(<CardDiffPage session={session} card={followUp} folders={[]} client={null} expanded />);
    expect(screen.getByTestId('card-diff-kind').textContent).toBe('Follow-up');
    expect(screen.getByTestId('card-diff-related').textContent).toBe('Related: C-9');

    fireEvent.click(screen.getByTestId('card-diff-related-C-9'));
    expect(useSessionStore.getState().cardDiff).toEqual({ sessionId: SESSION_ID, cardId: integration.id, expanded: true });
  });

  it('shows neither kind badge nor related line for a work card or when related ids are gone', () => {
    const work = card('C-1', { kind: 'work', related_card_ids: ['crd_missing'] });
    const session = makeSession({ id: SESSION_ID, cards: [work] });
    useSessionStore.setState({ sessions: [session] });

    render(<CardDiffPage session={session} card={work} folders={[]} client={null} expanded />);
    expect(screen.queryByTestId('card-diff-kind')).toBeNull();
    expect(screen.queryByTestId('card-diff-related')).toBeNull();
  });
});

describe('session panels in Spanish (LANGUAGE-SWEEP11B)', () => {
  afterEach(() => { setLocale(null); });

  it('words the card kinds, delivery notices and refusals, keeping the daemon words as sent', () => {
    setLocale('es');
    expect([
      formatCardKindLabel('conflict_fix'),
      formatCardKindLabel('work'),
      formatDeliveryNotice({ kind: 'delivered', delivered: 2, conflicts: 1, reasons: ['Main was refused.'] }),
      formatDeliveryNotice({ kind: 'target_conflict', files: 1 }),
      formatRefusal({ code: 'session_busy', said: '', detail: null }),
      formatRefusal({ code: null, said: 'daemon text', detail: null }),
    ]).toEqual([
      'Arreglo de conflicto',
      null,
      'Se entregaron 2 carpetas. 1 carpeta entró en conflicto con el destino. Main was refused.',
      'El destino entra en conflicto en 1 archivo: se añadió una tarjeta para resolverlo.',
      'Un paso de la sesión está en marcha. Retírala cuando termine.',
      'daemon text',
    ]);
    const c1 = card('C-1');
    render(<CardDiffPage session={makeSession({ id: SESSION_ID, cards: [c1, card('C-2', { kind: 'follow_up', related_card_ids: [c1.id] })] })} card={card('C-2', { kind: 'follow_up', related_card_ids: [c1.id] })} folders={[]} client={null} expanded />);
    expect([screen.getByTestId('card-diff-kind').textContent, screen.getByTestId('card-diff-related').textContent, screen.getByTestId('card-diff-collapse').textContent])
      .toEqual(['Seguimiento posterior', 'Relacionadas: C-1', 'Contraer']);
  });
});
