import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import type { ReactElement } from 'react';
import type { AgentProfile, FallbackEntry, HarnessModelDef, HarnessOverview, InvocationMove, InvocationRecord, LimitHoldSummary, ModelPrice, NodeRunStatus } from '@prometheon/contracts';
import { useRunTelemetryStore } from '@prometheon/domain';
import type { LimitsApiClient } from '@prometheon/domain';
import { AgentProfileForm, FallbackModelsPicker, LimitHoldsProvider, NodeFallbackBadge, describeNodeFallback } from '@prometheon/nodes';
import { LimitHoldStrip } from './LimitHoldStrip';

const FORBIDDEN = /#[0-9a-f]{3,8}\b|\b(bg|text|border)-(zinc|slate|gray|neutral)-\d|\bbg-(black|white)\b|\bdark:|transition-all/i;

const harness = (id: string, models: HarnessModelDef[], installed = true): HarnessOverview => ({
  descriptor: {
    harness_id: id, harness_class: `${id}Harness`, display_name: id, binary_name: id.toLowerCase(),
    capabilities: { permission_rules: true }, commands: [], models, default_model: models[0]?.id ?? null,
  },
  detection: { harness_id: id, installed, login: 'signed_in' },
});
const price = (input: number): ModelPrice => ({ input, output: input });
const HARNESSES: HarnessOverview[] = [
  harness('Held', [{ id: 'held-m', label: 'Held model', efforts: [] }]),
  harness('Alt', [
    { id: 'paid-m', label: 'Paid model', efforts: [], price_per_mtok: price(3) },
    { id: 'plan-m', label: 'Plan model', efforts: ['high'], default_effort: 'high' },
    { id: 'free-m', label: 'Free model', efforts: [], price_per_mtok: price(0) },
    { id: 'local/qwen', label: 'qwen · local', efforts: [] },
  ]),
  harness('Missing', [{ id: 'gone-m', label: 'Gone model', efforts: [] }], false),
];
const agent = (id: string, provider: string, fallbacks: FallbackEntry[] = []): AgentProfile => ({
  id, project_id: null, name: `Agent ${id}`, role: 'Works', avatar_cas_hash: null,
  runtime: { runtime_kind: 'cli_harness', provider, model: 'held-m', system_prompt: '', main_prompt: 'Do it', tools: { read: true, edit: true, shell: false, web: false, library_item_ids: [] } },
  output_contract: { kind: 'any' }, budgets: { timeout_secs: 60, max_turns: null, max_consults: null },
  ui_meta: { category: 'Dev', archived: false, brain_write: false, stop_on_repeat: true, fallback_models: [], fallback_when_judging: false, quota_windows: [], fallbacks },
  created_at_utc_ms: 1, updated_at_utc_ms: 1,
});
const HOLD: LimitHoldSummary = {
  harness_id: 'Held', workspace_root: '/ws', why: 'quota', next_try_at_utc_ms: 1_000_000 + 65_000, retry_in_ms: 65_000, tries: 1,
  affected_agents: ['a1', 'a2'], moved_agents: ['a1'], waiting: [{ invocation_id: 'inv-2', agent_id: 'a2' }],
};
const AGENTS = [agent('a1', 'Held', [{ harness_id: 'Alt', model: 'plan-m', effort: 'high' }]), agent('a2', 'Held')];
const optionTexts = (root: ParentNode): string[] => Array.from(root.querySelectorAll('option')).map((o) => o.textContent);

describe('LimitHoldStrip and typed fallbacks (1440x900)', () => {
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { writable: true, value: 900 });
    useRunTelemetryStore.getState().setLimitHolds([HOLD]);
  });
  afterEach(() => { cleanup(); vi.useRealTimers(); useRunTelemetryStore.getState().setLimitHolds([]); });

  it('counts down to the next try in tabular numbers, names moved and waiting agents, and keeps to DESIGN.md tokens', () => {
    vi.useFakeTimers();
    vi.setSystemTime(1_000_000);
    const { container } = render(<LimitHoldStrip client={null} harnesses={HARNESSES} agents={AGENTS} />);
    const countdown = screen.getByTestId('limit-hold-countdown-Held');
    expect(countdown.textContent).toBe('Next try in 1:05');
    expect(countdown.className).toContain('tabular-nums');
    act(() => { vi.advanceTimersByTime(2_000); });
    expect(countdown.textContent).toBe('Next try in 1:03');
    const row = screen.getByTestId('limit-hold-Held').textContent;
    expect(row).toContain('Held · out of quota');
    expect(row).toContain('Moved: Agent a1');
    expect(row).toContain('Waiting: Agent a2');
    expect(FORBIDDEN.test(container.innerHTML)).toBe(false);
  });

  it('tries the CLI now and moves waiting agents to a chosen model, labelling billed models', async () => {
    const client: LimitsApiClient = {
      list: vi.fn<LimitsApiClient['list']>().mockResolvedValue([HOLD]),
      tryNow: vi.fn<LimitsApiClient['tryNow']>().mockResolvedValue([]),
      switchModel: vi.fn<LimitsApiClient['switchModel']>().mockResolvedValue(undefined),
    };
    render(<LimitHoldStrip client={client} harnesses={HARNESSES} agents={AGENTS} />);
    await waitFor(() => { expect(client.list).toHaveBeenCalled(); });
    fireEvent.click(screen.getByTestId('limit-hold-switch-Held'));
    const select = screen.getByTestId('limit-hold-model-Held');
    expect(optionTexts(select)).toContain('Paid model · Alt · billed');
    expect(optionTexts(select).some((t) => t.includes('Held model'))).toBe(false);
    fireEvent.change(select, { target: { value: 'Alt::paid-m' } });
    await waitFor(() => { expect(client.switchModel).toHaveBeenCalledWith('inv-2', { harness_id: 'Alt', model: 'paid-m', effort: null }); });
    fireEvent.click(screen.getByTestId('limit-hold-try-now-Held'));
    await waitFor(() => { expect(client.tryNow).toHaveBeenCalledWith('Held'); });
    await waitFor(() => { expect(useRunTelemetryStore.getState().limitHolds).toEqual([]); });
  });

  it('proposes installed local, free, plan then billed models, adds typed entries and warns when judging', () => {
    const onChange = vi.fn<(next: FallbackEntry[]) => void>();
    const { container, rerender } = render(
      <FallbackModelsPicker harnesses={HARNESSES} primary={{ harnessId: 'Held', model: 'held-m' }} needs={{ shell: false, mcp: false }}
        value={[]} whenJudging={false} onChange={onChange} onWhenJudgingChange={vi.fn<(next: boolean) => void>()} />,
    );
    expect(optionTexts(container).slice(1)).toEqual(['qwen · local · Alt · local', 'Free model · Alt · free', 'Plan model · Alt', 'Paid model · Alt · billed']);
    fireEvent.change(screen.getByTestId('agent-fallback-add'), { target: { value: 'Alt::plan-m' } });
    expect(onChange).toHaveBeenCalledWith([{ harness_id: 'Alt', model: 'plan-m', effort: 'high' }]);
    rerender(
      <FallbackModelsPicker harnesses={HARNESSES} primary={null} needs={{ shell: false, mcp: false }}
        value={[{ harness_id: 'Alt', model: 'paid-m' }]} whenJudging onChange={onChange} onWhenJudgingChange={vi.fn<(next: boolean) => void>()} />,
    );
    expect(screen.getByTestId('agent-fallback-entry-0').textContent).toContain('billed');
    expect(screen.getByTestId('agent-fallback-judging-warning')).toBeDefined();
    // Models on the agent's own CLI are shown refused, chosen or not.
    rerender(
      <FallbackModelsPicker harnesses={HARNESSES} primary={{ harnessId: 'Alt', model: 'paid-m' }} needs={{ shell: false, mcp: false }}
        value={[{ harness_id: 'Alt', model: 'plan-m' }]} whenJudging={false} onChange={onChange} onWhenJudgingChange={vi.fn<(next: boolean) => void>()} />,
    );
    expect(screen.getByTestId('agent-fallback-entry-0').textContent).toContain('Same CLI: a hold stops both');
    const free = Array.from(container.querySelectorAll('option')).find((o) => o.value === 'Alt::free-m');
    expect(free?.disabled).toBe(true);
    expect(free?.textContent).toContain('Same CLI');
  });

  it('shows the active fallback model on nodes and refuses to test an agent whose CLI is held', () => {
    expect(describeNodeFallback(AGENTS[0], [HOLD])).toEqual({ model: null, moved: true, why: 'quota' });
    expect(describeNodeFallback(AGENTS[1], [HOLD])).toEqual({ model: null, moved: false, why: 'quota' });
    const onTestAgent = vi.fn<(a: AgentProfile) => void>();
    render(
      <LimitHoldsProvider holds={[HOLD]}>
        <AgentProfileForm initialAgent={AGENTS[1]} harnesses={HARNESSES} existingAgents={AGENTS} onSubmit={vi.fn<() => void>()} onCancel={vi.fn<() => void>()} onTestAgent={onTestAgent} />
      </LimitHoldsProvider>,
    );
    fireEvent.click(screen.getByTestId('agent-editor-test-btn'));
    expect(onTestAgent).not.toHaveBeenCalled();
    expect(screen.getByTestId('agent-test-held-warning').textContent).toContain('Held is on hold (out of quota)');
  });

  it('names the model the invocation recorded it moved to, not the first fallback in the list', async () => {
    const moved: InvocationMove = { meant_harness_id: 'Held', meant_model: 'held-m', harness_id: 'Alt', model: 'free-m', reason: 'rate_limit' };
    const record: InvocationRecord = {
      id: 'inv-1', run_id: 'run-1', node_id: 'n1', agent_id: 'a1', iteration: 1, is_demo: false, succeeded: true,
      started_at_utc_ms: 1, duration_ms: 1, input_tokens: 0, output_tokens: 0, incomplete_metrics: false, moved,
    };
    const loadInvocation = vi.fn((): Promise<InvocationRecord> => Promise.resolve(record));
    render(
      <LimitHoldsProvider holds={[HOLD]} loadInvocation={loadInvocation}>
        <NodeFallbackBadge agent={AGENTS[0]} testId="badge" invocationId="inv-1" status="Succeeded" />
      </LimitHoldsProvider>,
    );
    await waitFor(() => { expect(screen.getByTestId('badge').textContent).toBe('On free-m · out of quota'); });
    expect(loadInvocation).toHaveBeenCalledWith('inv-1');
    expect(screen.getByTestId('badge').getAttribute('title')).toContain('meant for held-m');
  });

  it('reads a move once the node ends, once for all its views, and names an outage move', async () => {
    const moved: InvocationMove = { meant_harness_id: 'Held', meant_model: 'held-m', harness_id: 'Alt', model: 'free-m', reason: 'local_server_unreachable' };
    const record: InvocationRecord = {
      id: 'inv-2', run_id: 'run-1', node_id: 'n1', agent_id: 'a1', iteration: 1, is_demo: false, succeeded: true,
      started_at_utc_ms: 1, duration_ms: 1, input_tokens: 0, output_tokens: 0, incomplete_metrics: false, moved,
    };
    const loadInvocation = vi.fn((): Promise<InvocationRecord> => Promise.resolve(record));
    const view = (status: NodeRunStatus): ReactElement => (
      <LimitHoldsProvider holds={[]} loadInvocation={loadInvocation}>
        <NodeFallbackBadge agent={AGENTS[0]} testId="card" invocationId="inv-2" status={status} />
        <NodeFallbackBadge agent={AGENTS[0]} testId="inspector" invocationId="inv-2" status={status} />
      </LimitHoldsProvider>
    );
    const { rerender } = render(view('Running'));
    expect(loadInvocation).not.toHaveBeenCalled();
    rerender(view('Succeeded'));
    await waitFor(() => { expect(screen.getByTestId('card').textContent).toBe('On free-m · CLI outage'); });
    expect(screen.getByTestId('inspector').textContent).toBe('On free-m · CLI outage');
    expect(loadInvocation).toHaveBeenCalledTimes(1);
  });
});
