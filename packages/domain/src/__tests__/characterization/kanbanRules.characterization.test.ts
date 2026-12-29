import { describe, expect, it } from 'vitest';
import { ALL_BOARD_COLUMNS } from '@prometheon/contracts';
import type {
  AgentProfile,
  BoardColumn,
  FlowGraph,
  SessionCard,
  SessionTurn,
  StructuredCardDraft,
} from '@prometheon/contracts';
import {
  computeCardWaves,
  findPartialGroupSelections,
  getUnmetCardDependencies,
  isKanbanBoardAvailable,
  parseStructuredCardsPayload,
  recomputeSessionStatus,
  synchronizeSessionTurnCards,
} from '../../kanbanRules';
import { makeCard, makeExec, makeSession, makeTurn } from '../../testing';

/** Deterministic seeded PRNG (Mulberry32). */
function mulberry32(seed: number): () => number {
  let state = seed >>> 0;
  return (): number => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = Math.imul(state ^ (state >>> 15), 1 | state);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

function shuffleWithRng<T>(items: readonly T[], rand: () => number): T[] {
  const out = [...items];
  for (let i = out.length - 1; i > 0; i -= 1) {
    const j = Math.floor(rand() * (i + 1));
    const left = out[i];
    const right = out[j];
    if (left !== undefined && right !== undefined) {
      out[i] = right;
      out[j] = left;
    }
  }
  return out;
}

/**
 * Generates a deterministic random DAG of `count` cards (5..40) where every edge goes
 * strictly from a higher-index card to a lower-index prerequisite (`depends_on_codes`),
 * optionally including dangling unknown codes and duplicate dependency entries.
 */
function generateRandomCardDag(seed: number): readonly SessionCard[] {
  const rand = mulberry32(seed * 65537 + 17);
  const count = 5 + Math.floor(rand() * 36); // 5..40 cards
  const groupNames = [null, 'grp_core', 'grp_ui', 'grp_api'] as const;
  const cards: SessionCard[] = [];

  for (let i = 0; i < count; i += 1) {
    const code = `C-${String(i + 1)}`;
    const colIdx = Math.floor(rand() * ALL_BOARD_COLUMNS.length);
    const column: BoardColumn = ALL_BOARD_COLUMNS[colIdx] ?? 'Backlog';
    const deps: string[] = [];

    for (let j = 0; j < i; j += 1) {
      // Scale edge probability inversely with graph size to keep DAG density realistic across 5..40 cards.
      if (rand() < Math.min(0.35, 3.2 / count)) {
        deps.push(`C-${String(j + 1)}`);
      }
    }
    // Occasionally include a dangling unknown code and/or duplicate dependency code to verify edge handling.
    if (rand() < 0.15) {
      deps.push(`C-UNKNOWN-${String(i + 1)}`);
    }
    if (deps.length > 0 && rand() < 0.1) {
      const firstDep = deps[0];
      if (firstDep !== undefined) {
        deps.push(firstDep);
      }
    }

    const groupId = groupNames[Math.floor(rand() * groupNames.length)] ?? null;
    cards.push(
      makeCard({
        id: `crd_${String(seed)}_${String(i + 1)}`,
        code,
        title: `Task ${code}`,
        brief: `Brief for ${code}`,
        column,
        group_id: groupId,
        depends_on_codes: deps,
      }),
    );
  }

  return cards;
}

describe('kanbanRules property-style invariants over random DAGs (5..40 cards, pins PERF-005)', () => {
  it('verifies unmet dependencies, exact order preservation, permutation invariance, monotonicity, wave depth, and idempotence across 40 seeded DAGs', () => {
    for (let seed = 1; seed <= 40; seed += 1) {
      const rand = mulberry32(seed * 48271);
      const cards = generateRandomCardDag(seed);
      expect(cards.length).toBeGreaterThanOrEqual(5);
      expect(cards.length).toBeLessThanOrEqual(40);

      const snapshotBefore = structuredClone(cards);
      const shuffled = shuffleWithRng(cards, rand);
      const cardByCode = new Map<string, SessionCard>(cards.map((c) => [c.code, c]));

      const wavesOriginal = computeCardWaves(cards);
      const wavesRepeat = computeCardWaves(cards);
      const wavesShuffled = computeCardWaves(shuffled);

      // Purity & idempotence of computeCardWaves + permutation invariance.
      expect(cards).toEqual(snapshotBefore);
      expect(wavesRepeat).toEqual(wavesOriginal);
      for (const card of cards) {
        expect(wavesShuffled.get(card.id), `seed=${String(seed)} ${card.code}`).toBe(wavesOriginal.get(card.id));
      }

      const nonDoneCount = cards.filter((c) => c.column !== 'Done').length;

      for (const card of cards) {
        const unmet = getUnmetCardDependencies(card, cards);
        const unmetRepeat = getUnmetCardDependencies(card, cards);
        const unmetShuffled = getUnmetCardDependencies(card, shuffled);

        // 1. Idempotence & permutation invariance of getUnmetCardDependencies.
        expect(unmetRepeat, `idempotence seed=${String(seed)} ${card.code}`).toEqual(unmet);
        expect(unmetShuffled, `permutation seed=${String(seed)} ${card.code}`).toEqual(unmet);

        // 2. Exact specification: preserves depends_on_codes order & multiplicity for on-board non-Done deps; excludes Done and unknown codes.
        const expectedUnmet = card.depends_on_codes.filter((depCode) => {
          const dep = cardByCode.get(depCode);
          return dep !== undefined && dep.column !== 'Done';
        });
        expect(unmet, `exact unmet seed=${String(seed)} ${card.code}`).toEqual(expectedUnmet);
        for (const depCode of unmet) {
          const dep = cardByCode.get(depCode);
          expect(dep).toBeDefined();
          expect(dep?.column).not.toBe('Done');
        }

        // 3. Exact wave depth invariant over the unmet prerequisite subgraph.
        const wave = wavesOriginal.get(card.id);
        expect(wave).toBeDefined();
        if (wave === undefined) continue;
        expect(Number.isInteger(wave)).toBe(true);
        expect(wave).toBeGreaterThanOrEqual(1);

        if (card.column === 'Done') {
          expect(wave, `Done card wave seed=${String(seed)} ${card.code}`).toBe(1);
        } else {
          expect(wave).toBeLessThanOrEqual(Math.max(1, nonDoneCount));
          let maxDepWave = 0;
          for (const depCode of unmet) {
            const depCard = cardByCode.get(depCode);
            if (depCard !== undefined) {
              const depWave = wavesOriginal.get(depCard.id) ?? 0;
              expect(wave, `strict prereq order seed=${String(seed)} ${card.code} > ${depCode}`).toBeGreaterThan(
                depWave,
              );
              if (depWave > maxDepWave) maxDepWave = depWave;
            }
          }
          expect(wave, `exact longest-chain wave seed=${String(seed)} ${card.code}`).toBe(maxDepWave + 1);
        }
      }

      // 4. Monotonicity: completing one non-Done card shrinks or preserves every card's unmet deps and wave.
      const nonDoneCards = cards.filter((c) => c.column !== 'Done');
      const toFinish = nonDoneCards[Math.floor(rand() * nonDoneCards.length)];
      if (toFinish !== undefined) {
        const afterFinish = cards.map((c) => (c.id === toFinish.id ? { ...c, column: 'Done' as const } : c));
        const wavesAfter = computeCardWaves(afterFinish);

        for (const card of afterFinish) {
          const prevUnmet = getUnmetCardDependencies(card, cards);
          const nextUnmet = getUnmetCardDependencies(card, afterFinish);
          expect(nextUnmet).not.toContain(toFinish.code);
          expect(nextUnmet).toEqual(prevUnmet.filter((code) => code !== toFinish.code));

          const prevWave = wavesOriginal.get(card.id) ?? 1;
          const nextWave = wavesAfter.get(card.id) ?? 1;
          expect(nextWave, `monotonic wave seed=${String(seed)} ${card.code}`).toBeLessThanOrEqual(prevWave);
        }
      }

      // 5. Completing all cards collapses all unmet dependencies to [] and every wave to 1.
      const allDone = cards.map((c) => ({ ...c, column: 'Done' as const }));
      const allDoneWaves = computeCardWaves(allDone);
      for (const card of allDone) {
        expect(getUnmetCardDependencies(card, allDone)).toEqual([]);
        expect(allDoneWaves.get(card.id)).toBe(1);
      }

      // 6. Select-gate unchosen prerequisites rule equivalence (pins BoardView PERF-005 logic):
      // For any chosen subset of cards with unique codes, a chosen card waits on depCode iff
      // depCode is in getUnmetCardDependencies(card, cards) and not chosen.
      const chosenIds = new Set(cards.filter(() => rand() < 0.4).map((c) => c.id));
      const chosenCodes = new Set(cards.filter((c) => chosenIds.has(c.id)).map((c) => c.code));
      for (const card of cards) {
        if (!chosenIds.has(card.id)) continue;
        const viaBoardRule = card.depends_on_codes.filter((code) => {
          const holders = cards.filter((d) => d.code === code);
          return holders.length > 0 && !holders.some((d) => d.column === 'Done') && !holders.some((d) => chosenIds.has(d.id));
        });
        const viaUnmetAndChosen = getUnmetCardDependencies(card, cards).filter((code) => !chosenCodes.has(code));
        expect(viaBoardRule, `select-gate prereq seed=${String(seed)} ${card.code}`).toEqual(viaUnmetAndChosen);
      }

      // 7. Partial group selection idempotence and sorted determinism across shuffled inputs.
      const warningsA = findPartialGroupSelections(cards, chosenIds);
      const warningsB = findPartialGroupSelections(shuffled, Array.from(chosenIds));
      expect(warningsB).toEqual(warningsA);
      const groupIds = warningsA.map((w) => w.groupId);
      expect(groupIds).toEqual([...groupIds].sort());
    }
  });

  it('verifies transitive prerequisite chain depth and cycle rejection across seeded DAGs', () => {
    // Explicit chain C-1 <- C-2 <- ... <- C-12: wave(C-k) === k; completing C-6 splits chain into 1..5 and 1..6.
    const chain = Array.from({ length: 12 }, (_, i) =>
      makeCard({
        id: `crd_chain_${String(i + 1)}`,
        code: `C-${String(i + 1)}`,
        column: 'Backlog',
        depends_on_codes: i === 0 ? [] : [`C-${String(i)}`],
      }),
    );
    const chainWaves = computeCardWaves(chain);
    for (let i = 0; i < chain.length; i += 1) {
      const card = chain[i];
      if (card !== undefined) {
        expect(chainWaves.get(card.id)).toBe(i + 1);
      }
    }

    const splitChain = chain.map((c) => (c.code === 'C-6' ? { ...c, column: 'Done' as const } : c));
    const splitWaves = computeCardWaves(splitChain);
    expect(splitWaves.get('crd_chain_6')).toBe(1);
    expect(splitWaves.get('crd_chain_7')).toBe(1);
    expect(splitWaves.get('crd_chain_12')).toBe(6);

    // Property check: parseStructuredCardsPayload accepts every generated DAG (including fenced JSON)
    // and rejects every graph once a back-edge cycle is injected.
    for (let seed = 1; seed <= 20; seed += 1) {
      const rand = mulberry32(seed * 19937);
      const cards = generateRandomCardDag(seed);
      const drafts: readonly StructuredCardDraft[] = cards.map((c) => ({
        code: c.code,
        title: c.title,
        brief: c.brief,
        depends_on_codes: [...c.depends_on_codes],
      }));

      const rawParsed = parseStructuredCardsPayload({ cards: drafts });
      expect(rawParsed.ok, `valid DAG seed=${String(seed)}`).toBe(true);

      const fencedParsed = parseStructuredCardsPayload(`\`\`\`json\n${JSON.stringify(drafts)}\n\`\`\``);
      expect(fencedParsed.ok, `fenced DAG seed=${String(seed)}`).toBe(true);

      // Inject a guaranteed cycle: pick a card that already has a valid on-board dependency, or create a 2-cycle.
      const cardWithDep = drafts.find((d) =>
        (d.depends_on_codes ?? []).some((dep) => dep.startsWith('C-') && !dep.startsWith('C-UNKNOWN')),
      );
      let cyclicDrafts: StructuredCardDraft[];
      if (cardWithDep !== undefined && cardWithDep.code != null) {
        const depCode = (cardWithDep.depends_on_codes ?? []).find(
          (dep) => dep.startsWith('C-') && !dep.startsWith('C-UNKNOWN'),
        );
        const targetCode = cardWithDep.code;
        cyclicDrafts = drafts.map((d) =>
          d.code === depCode ? { ...d, depends_on_codes: [...(d.depends_on_codes ?? []), targetCode] } : d,
        );
      } else {
        const pick = drafts[Math.floor(rand() * drafts.length)];
        const selfCode = pick?.code ?? 'C-1';
        cyclicDrafts = drafts.map((d) =>
          d.code === selfCode ? { ...d, depends_on_codes: [...(d.depends_on_codes ?? []), selfCode] } : d,
        );
      }
      const cycleResult = parseStructuredCardsPayload({ cards: cyclicDrafts });
      expect(cycleResult.ok, `injected cycle seed=${String(seed)}`).toBe(false);
      if (!cycleResult.ok) {
        expect(cycleResult.error).toContain('cycle');
      }
    }
  });

  it('terminates defensively in computeCardWaves on cyclic cards and keeps synchronizeSessionTurnCards idempotent', () => {
    expect(computeCardWaves([])).toEqual(new Map());
    expect(getUnmetCardDependencies(makeCard({ code: 'C-1', depends_on_codes: [] }), [])).toEqual([]);
    expect(
      getUnmetCardDependencies(
        makeCard({ code: 'C-1', depends_on_codes: ['C-MISSING'] }),
        [makeCard({ code: 'C-1', column: 'Backlog' })],
      ),
    ).toEqual([]);

    // Every non-Done column counts as unmet; Done is satisfied.
    const columnCards: readonly SessionCard[] = ALL_BOARD_COLUMNS.map((col, idx) =>
      makeCard({ id: `col_${String(idx)}`, code: `C-${col}`, column: col }),
    );
    const waiter = makeCard({
      id: 'waiter',
      code: 'C-WAIT',
      column: 'Backlog',
      depends_on_codes: ALL_BOARD_COLUMNS.map((col) => `C-${col}`),
    });
    expect(getUnmetCardDependencies(waiter, [...columnCards, waiter])).toEqual(
      ALL_BOARD_COLUMNS.filter((col) => col !== 'Done').map((col) => `C-${col}`),
    );

    // Cyclic cards cannot normally pass parser, but computeCardWaves must still terminate safely.
    const cyclicCards: readonly SessionCard[] = [
      makeCard({ id: 'cyc_1', code: 'C-1', column: 'Backlog', depends_on_codes: ['C-2'] }),
      makeCard({ id: 'cyc_2', code: 'C-2', column: 'InProgress', depends_on_codes: ['C-1'] }),
      makeCard({ id: 'cyc_3', code: 'C-3', column: 'Backlog', depends_on_codes: ['C-3'] }),
    ];
    const cyclicWaves = computeCardWaves(cyclicCards);
    for (const card of cyclicCards) {
      const wave = cyclicWaves.get(card.id);
      expect(wave).toBeDefined();
      expect(wave ?? 0).toBeGreaterThanOrEqual(1);
    }

    // synchronizeSessionTurnCards idempotence across repeated syncs with coded drafts.
    const planTurn: SessionTurn = makeTurn({
      id: 'trn_plan',
      output_spec: { requirement: 'Required', expected_kind: 'Cards', description: 'Cards' },
      status: 'Running',
    });
    const session = makeSession({ id: 'ses_sync', turns: [planTurn], cards: [] });
    const req = {
      author_name: 'Planner',
      cards: [
        { code: 'C-1', title: 'Schema', brief: 'Define schema', depends_on_codes: [] },
        { code: 'C-2', title: 'Engine', brief: 'Implement engine', depends_on_codes: ['C-1'] },
      ],
    };

    const first = synchronizeSessionTurnCards(session, 'trn_plan', req, 1_700_000_001_000);
    expect(first.ok).toBe(true);
    if (!first.ok) return;
    expect(first.session.cards.map((c) => c.code)).toEqual(['C-1', 'C-2']);

    const second = synchronizeSessionTurnCards(first.session, 'trn_plan', req, 1_700_000_002_000);
    expect(second.ok).toBe(true);
    if (!second.ok) return;
    expect(second.session.cards.map((c) => ({ id: c.id, code: c.code, deps: c.depends_on_codes }))).toEqual(
      first.session.cards.map((c) => ({ id: c.id, code: c.code, deps: c.depends_on_codes })),
    );

    // Cross-batch cycle injection is rejected without mutating existing session.
    const cyclicUpdate = synchronizeSessionTurnCards(
      second.session,
      'trn_plan',
      {
        author_name: 'Planner',
        cards: [{ code: 'C-1', title: 'Schema', brief: 'Cyclic', depends_on_codes: ['C-2'] }],
      },
      1_700_000_003_000,
    );
    expect(cyclicUpdate.ok).toBe(false);
    if (!cyclicUpdate.ok) {
      expect(cyclicUpdate.error).toContain('cycle');
    }
  });

  it('pins recomputeSessionStatus precedence lattice and contract-driven isKanbanBoardAvailable', () => {
    const doneTurn = makeTurn({ status: 'Done' });
    const runningTurn = makeTurn({ id: 't_run', status: 'Running' });
    const waitingTurn = makeTurn({ id: 't_wait', status: 'WaitingForYou' });
    const failedTurn = makeTurn({ id: 't_fail', status: 'Failed' });
    const pendingTurn = makeTurn({ id: 't_pend', status: 'Pending' });

    expect(recomputeSessionStatus([failedTurn, waitingTurn, runningTurn], [])).toBe('Failed');
    expect(recomputeSessionStatus([waitingTurn, runningTurn], [])).toBe('NeedsYou');
    expect(
      recomputeSessionStatus([runningTurn], [makeCard({ column: 'HumanReview' })]),
    ).toBe('NeedsYou');
    expect(
      recomputeSessionStatus([runningTurn], [makeCard({ column: 'Blocked' })]),
    ).toBe('NeedsYou');
    expect(recomputeSessionStatus([runningTurn], [makeCard({ column: 'InProgress' })])).toBe('Running');
    expect(recomputeSessionStatus([doneTurn], [makeCard({ column: 'Done' })])).toBe('Completed');
    expect(recomputeSessionStatus([doneTurn], [makeCard({ column: 'Backlog' })], 'Paused')).toBe('Paused');
    expect(recomputeSessionStatus([pendingTurn], [])).toBe('Running');

    // Contract-driven Board availability: agent name "Product Manager" alone with Text contract MUST NOT enable Board.
    const textNamedPm: AgentProfile = {
      id: 'agt_pm_text',
      project_id: null,
      name: 'Product Manager',
      role: 'PM',
      avatar_cas_hash: null,
      runtime: {
        runtime_kind: 'cli_harness',
        provider: 'ClaudeCode',
        model: 'claude-sonnet-4-6',
        effort: null,
        system_prompt: '',
        main_prompt: '',
        tools: { read: true, edit: false, shell: false, web: false, library_item_ids: [] },
      },
      output_contract: { kind: 'text', expected_files: [] },
      budgets: { timeout_secs: 60, max_turns: null, max_consults: null },
      created_at_utc_ms: 0,
      updated_at_utc_ms: 0,
    };
    const cardsArbitraryName: AgentProfile = {
      ...textNamedPm,
      id: 'agt_cards_custom',
      name: 'Custom Splitter',
      output_contract: { kind: 'cards', placeholder_note: null },
    };

    const textOnlySession = makeSession({
      turns: [
        makeTurn({
          output_spec: { requirement: 'Required', expected_kind: 'Text', description: '' },
          agents: [makeExec({ agent_id: 'agt_pm_text', agent_name: 'Product Manager' })],
        }),
      ],
    });
    expect(isKanbanBoardAvailable({ session: textOnlySession, agents: [textNamedPm, cardsArbitraryName] })).toBe(false);

    const cardAgentSession = makeSession({
      turns: [
        makeTurn({
          output_spec: { requirement: 'Required', expected_kind: 'Text', description: '' },
          agents: [makeExec({ agent_id: 'agt_cards_custom', agent_name: 'Custom Splitter' })],
        }),
      ],
    });
    expect(isKanbanBoardAvailable({ session: cardAgentSession, agents: [textNamedPm, cardsArbitraryName] })).toBe(true);

    const linkedCardFlow: FlowGraph = {
      id: 'flw_cards_linked',
      name: 'Linked',
      description: '',
      nodes: [],
      edges: [],
      ui_meta: {
        turns: [{ id: 's1', order_index: 1, title: 'Plan', description: '', output_kind: 'Cards' }],
        is_template: false,
      },
    };
    expect(
      isKanbanBoardAvailable({
        session: { ...textOnlySession, flow_id: 'flw_cards_linked' },
        agents: [textNamedPm],
        flows: [linkedCardFlow],
      }),
    ).toBe(true);
  });
});
