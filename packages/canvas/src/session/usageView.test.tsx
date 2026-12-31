import { cleanup, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import type { InvocationRecord, PromptSourceBreakdownResponse, SessionUsageReport, UsageTotals } from '@prometheon/contracts';
import { makeCard, makeExec, makeSession, makeTurn } from '@prometheon/domain/testing';
import { InvocationKpis, invocationTokens } from './TurnView';
import { UsageView } from './UsageView';

afterEach(cleanup);

const totals = (key: string | null, over: Partial<UsageTotals> = {}): UsageTotals => ({
  key, invocations: 2, tokens: { input_tokens: 1200, output_tokens: 300, cached_tokens: null },
  input_not_reported: 0, output_not_reported: 0, cached_not_reported: 2, duration_ms: 4000, tool_calls: 3,
  checked_outputs: 2, valid_outputs: 1, limit_hits: 0, ...over,
});

const turn = makeTurn({ id: 'trn_1', title: 'Build', agents: [makeExec({ agent_id: 'agt_dev', agent_name: 'Developer' })] });
const session = makeSession({ id: 'ses_1', turns: [turn], cards: [makeCard({ id: 'crd_1', code: 'C-1', title: 'Pay' })] });

const report: SessionUsageReport = {
  session_id: 'ses_1',
  // Nobody reported input: the header must not read 0.
  totals: totals(null, { tokens: { input_tokens: null, output_tokens: 300, cached_tokens: null }, input_not_reported: 2 }),
  incomplete_agents: ['agt_dev'],
  by_agent: [totals('agt_dev', { tokens: { input_tokens: null, output_tokens: 300, cached_tokens: 0 } })],
  by_harness: [totals('claude')],
  by_turn: [totals('trn_1')],
  by_round: [totals('ses_1:2')],
  top_cards: [totals('crd_1')],
  consults: [{ asker_agent_id: 'agt_dev', target_agent_id: 'agt_qa', consults: 3, tokens: { input_tokens: 40, output_tokens: null, cached_tokens: null } }],
  column_durations: [{ column: 'InProgress', duration_ms: 90_000, cards: 1 }],
  gate_waits: [{ gate_id: 'gat_1', turn_id: 'trn_1', card_id: null, waited_ms: 120_000, open: true }],
};

describe('Session usage from the SQL report (USAGE-04)', () => {
  it('draws only what was measured: no tile or column for a count nobody reported, the incomplete warning and every breakdown', async () => {
    render(<UsageView session={session} usageClient={{ sessionUsage: () => Promise.resolve(report) }} />);
    const agents = await screen.findByTestId('usage-by-agent');
    // Nobody reported input: the total is unknown, so no Tokens tile (never 0, never "not reported").
    expect(screen.queryByTestId('usage-total-tokens')).toBeNull();
    expect(screen.getByTestId('usage-incomplete-warning').textContent).toContain('Developer');
    // Input (nobody reported it) and money (not priced) are unknown on every row: left out. The zeros
    // of Cached and Limit hits stay beside the row's other figures.
    expect(within(agents).getAllByRole('columnheader').map((h) => h.textContent)).toEqual(['Name', 'Runs', 'Output', 'Cached', 'Time', 'Valid outputs', 'Limit hits']);
    const row = within(agents).getByText('Developer').closest('tr');
    expect([...(row?.querySelectorAll('td') ?? [])].map((c) => c.textContent)).toEqual(['Developer', '2', '300', '0', '4 s', '1 of 2', '0']);
    const texts: [string, string][] = [
      ['usage-by-cli', 'claude'], ['usage-by-turn', 'Build'], ['usage-by-round', 'Round 2'], ['usage-top-cards', 'C-1 Pay'],
      ['usage-consults', 'agt_qa'], ['usage-columns', 'In progress'], ['usage-gate-waits', 'Waiting'],
    ];
    for (const [id, text] of texts) expect(screen.getByTestId(id).textContent).toContain(text);
    // A consult whose output nobody reported keeps its input; the Output column is left out.
    expect(within(screen.getByTestId('usage-consults')).getAllByRole('columnheader').map((h) => h.textContent)).toEqual(['Asked by', 'Asked', 'Times', 'Input']);
    const text = screen.getByTestId('session-view-usage').textContent ?? '';
    for (const dead of ['not reported', 'not priced', '0 of 0']) expect(text).not.toContain(dead);
  });

  it('keeps a zero beside a figure that says something, shows Billed once a run was priced, and marks a lone unknown cell quietly', async () => {
    const priced: SessionUsageReport = {
      ...report,
      totals: totals(null, { money: { billed_usd: 1.5, plan_api_equivalent_usd: 0, unpriced_runs: 0, billed_priced_runs: 2, billed_unpriced_runs: 0, plan_priced_runs: 0, plan_unpriced_runs: 0 } }),
      incomplete_agents: [],
      by_agent: [totals('agt_dev'), totals('agt_qa', { tokens: { input_tokens: null, output_tokens: 100, cached_tokens: null } })],
    };
    const cards = makeSession({ id: 'ses_1', turns: [turn], cards: [makeCard({ id: 'crd_1', code: 'C-1', title: 'Pay', column: 'Backlog' })] });
    render(<UsageView session={cards} usageClient={{ sessionUsage: () => Promise.resolve(priced) }} />);
    await waitFor(() => { expect(screen.getByTestId('usage-billed').textContent).toBe('$1.50'); });
    // A card exists, none done: "0 of 1" is drawn; "Passed QA at once" over no done card is not.
    expect(screen.getByTestId('usage-total-cards').textContent).toBe('0 of 1');
    expect(screen.queryByText('Passed QA at once')).toBeNull();
    // One agent's input unknown while another's is known: the column stays, the cell is a dash with its word on hover.
    const qa = within(screen.getByTestId('usage-by-agent')).getByText('agt_qa').closest('tr');
    const inputCell = qa?.querySelectorAll('td')[2];
    expect([inputCell?.textContent, inputCell?.getAttribute('title')]).toEqual(['—', 'not reported']);
  });

  it('shows the session\'s prompt tokens by source, and a plain line when none were recorded', async () => {
    const asked: (string | undefined)[] = [];
    const breakdown = (invocations: number): PromptSourceBreakdownResponse => ({
      session_id: 'ses_1', invocations, total_tokens: invocations === 0 ? 0 : 2400,
      shares: invocations === 0 ? [] : [
        { category: 'plugin_skill', item: 'brain', tokens: 600, parts: 2, percent: 25, estimated: true },
        { category: 'flow', tokens: 1800, parts: 2, percent: 75, estimated: true },
      ],
    });
    for (const invocations of [2, 0]) {
      render(
        <UsageView
          session={session} usageClient={{ sessionUsage: () => Promise.resolve(report) }}
          promptPartsClient={{ summary: (q) => { asked.push(q.session_id); return Promise.resolve(breakdown(invocations)); } }}
        />,
      );
      const section = await screen.findByTestId('usage-prompt-sources');
      if (invocations === 0) {
        expect(within(section).getByTestId('usage-prompt-sources-empty').textContent).toBe('No prompt parts are recorded for this session yet.');
      } else {
        // Every share estimated: said once on the total line, quietly, with what the count covers.
        expect(within(section).getByTestId('usage-prompt-sources-total').textContent).toBe('2,400 prompt tokens over 2 runs · estimated');
        expect(within(section).getByTestId('usage-prompt-sources-scope').textContent).toContain('not what the CLI adds');
        expect(within(section).getByTestId('usage-prompt-sources-shares-0').textContent).toContain('Plugin skill');
        expect(within(section).getByTestId('usage-prompt-sources-shares-0-tokens').textContent).toBe('600 tokens · 25%');
        expect(within(section).queryByTestId('usage-prompt-sources-shares-0-method')).toBeNull();
      }
      cleanup();
    }
    expect(asked).toEqual(['ses_1', 'ses_1']);
  });

  it('a report of no runs reads as nothing run yet, never as not reported', async () => {
    const none: SessionUsageReport = {
      ...report,
      totals: { ...report.totals, invocations: 0, tokens: { input_tokens: null, output_tokens: null, cached_tokens: null } },
      by_agent: [],
    };
    render(<UsageView session={session} usageClient={{ sessionUsage: () => Promise.resolve(none) }} />);
    expect(await screen.findByText('Nothing has run in this session yet.')).toBeTruthy();
    expect(screen.getByTestId('usage-total-tokens').textContent).not.toBe('not reported');
    expect(screen.getByTestId('session-view-usage').textContent).not.toContain('not priced');
  });

  it('an empty report while an agent runs says its usage comes when it finishes, not that nothing ran', async () => {
    const none: SessionUsageReport = { ...report, totals: { ...report.totals, invocations: 0 }, by_agent: [] };
    const busy = makeSession({ id: 'ses_1', turns: [makeTurn({ id: 'trn_1', status: 'Running', agents: [makeExec({ status: 'Running' })] })] });
    render(<UsageView session={busy} usageClient={{ sessionUsage: () => Promise.resolve(none) }} />);
    expect(await screen.findByText('Agents are running: their usage shows here when they finish.')).toBeTruthy();
    expect(screen.queryByText('Nothing has run in this session yet.')).toBeNull();
  });

  it('shows no SQL tables until the report is read', async () => {
    render(<UsageView session={session} usageClient={{ sessionUsage: () => Promise.reject(new Error('offline')) }} />);
    await waitFor(() => { expect(screen.getByTestId('session-view-usage')).toBeTruthy(); });
    expect(screen.queryByTestId('usage-by-agent')).toBeNull();
  });

  it('a turn row shows a custom agent\'s KPIs and never a 0 for counts not reported', () => {
    render(<InvocationKpis kpis={[{ label: 'Coverage', value: 87, unit: '%' }, { label: 'Files', value: 4, unit: null }]} />);
    expect(screen.getByTestId('turn-invocation-kpis').textContent).toBe('Coverage 87 %Files 4');
    const inv = (over: Partial<InvocationRecord>): InvocationRecord => ({
      id: 'inv_1', run_id: 'run_1', node_id: 'n', agent_id: 'agt_dev', iteration: 1, is_demo: false, succeeded: true,
      started_at_utc_ms: 0, duration_ms: 1000, input_tokens: 0, output_tokens: 0, incomplete_metrics: true, ...over,
    });
    expect([invocationTokens(inv({})), invocationTokens(inv({ input_tokens: 1500, incomplete_metrics: false }))])
      .toEqual(['not reported', '1.5k tok']);
    // Its usage record decides: a count left out is not reported, a count the run kept is shown.
    const unreported = { input_tokens: null, output_tokens: null, cached_tokens: null };
    expect([
      invocationTokens(inv({ incomplete_metrics: false, reported_tokens: unreported })),
      invocationTokens(inv({ input_tokens: 40, reported_tokens: unreported })),
      invocationTokens(inv({ reported_tokens: { input_tokens: 0, output_tokens: 0, cached_tokens: null } })),
    ]).toEqual(['not reported', '40 tok', '0 tok']);
  });
});
