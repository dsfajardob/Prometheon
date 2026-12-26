import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { PlanMeterThresholds, PlansOverviewResponse } from '@prometheon/contracts';
import { useNavigationStore, usePlanMeterStore } from '@prometheon/domain';
import type { PlanMeterClient } from '@prometheon/domain';
import { PlanMeterStrip } from './PlanMeterStrip';
import { PlansPage } from './PlansPage';

const NOW = Date.UTC(2026, 11, 26, 12, 0);
const HOUR = 3_600_000;

const overview: PlansOverviewResponse = {
  windows: [
    {
      harness_id: 'ClaudeCode', read_at_utc_ms: NOW - 60_000, level: 'warning', stale: false, reset_since: false,
      sample: { window_key: 'five_hour', label: '5 hours', used_percent: 85, resets_at_utc_ms: NOW + 2 * HOUR },
    },
    {
      harness_id: 'ClaudeCode', read_at_utc_ms: NOW - 24 * HOUR, level: 'unknown', stale: true, reset_since: true,
      sample: { window_key: 'seven_day', label: '7 days', used_percent: 30, resets_at_utc_ms: NOW - HOUR },
    },
  ],
  limit_events: [
    { harness_id: 'Codex', window_key: '5h', hit_at_utc_ms: NOW - 3 * 24 * HOUR },
    { harness_id: 'Codex', window_key: '5h', hit_at_utc_ms: NOW - 2 * HOUR, tokens_before: 302 },
  ],
  thresholds: { warn_percent: 80, critical_percent: 95 },
  clis: [
    { harness_id: 'ClaudeCode', login: 'signed_in', active_sessions: ['ses_1'], active_agents: ['agt_dev', 'agt_qa'] },
    { harness_id: 'Codex', login: 'signed_out', active_sessions: [], active_agents: [], last_limit_at_utc_ms: NOW - 2 * HOUR, tokens_since_last_limit: 1234 },
  ],
};

function client(): PlanMeterClient & { readonly saved: PlanMeterThresholds[] } {
  const saved: PlanMeterThresholds[] = [];
  return {
    saved,
    plans: vi.fn(() => Promise.resolve({ ...overview, thresholds: saved.at(-1) ?? overview.thresholds })),
    savePlanThresholds: vi.fn((t: PlanMeterThresholds) => { saved.push(t); return Promise.resolve(t); }),
  };
}

describe('Plans page (1440x900, METER-04)', () => {
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { writable: true, value: 900 });
    usePlanMeterStore.setState({ overview: null, error: null });
  });
  afterEach(() => { cleanup(); vi.restoreAllMocks(); });

  it('shows countdowns, stale and reset-since readings and the facts of a CLI that prints none', async () => {
    render(<PlansPage client={client()} nowUtcMs={NOW} />);
    const claude = await screen.findByTestId('plan-cli-ClaudeCode');
    expect(claude.textContent).toContain('85% used');
    expect(claude.textContent).toContain('resets in 2h 00m');
    expect(claude.textContent).toContain('In use now: 1 session · 2 agents');
    const week = screen.getByTestId('plan-window-ClaudeCode-seven_day');
    // After its reset the old share is no longer shown, and the age of the reading is said.
    expect(week.textContent).toContain('not reported');
    expect(week.textContent).not.toContain('30%');
    expect(week.textContent).toContain('reset 1h 00m ago: not known until the CLI runs again');
    expect(week.textContent).toContain('read 1d 0h ago');
    const codex = screen.getByTestId('plan-cli-Codex');
    expect(codex.textContent).toContain('Plan windows: not reported by this CLI.');
    expect(codex.textContent).toContain('Signed out');
    expect(screen.getByTestId('plan-since-limit-Codex').textContent).toContain('1,234 tokens used since its last limit');
    expect(codex.textContent).not.toMatch(/%|left|forecast/u);
    const timeline = screen.getByTestId('plans-limit-timeline');
    expect(timeline.querySelectorAll('li')).toHaveLength(2);
    expect(timeline.textContent).toContain('302 tokens since the one before');
  });

  it('checks the thresholds before saving them', async () => {
    const c = client();
    render(<PlansPage client={c} nowUtcMs={NOW} />);
    const amber = await screen.findByTestId('plans-amber');
    fireEvent.change(amber, { target: { value: '95' } });
    fireEvent.click(screen.getByTestId('plans-thresholds-save'));
    expect((await screen.findByRole('alert')).textContent).toContain('The warning comes before critical');
    expect(c.saved).toHaveLength(0);
    fireEvent.change(amber, { target: { value: '70' } });
    fireEvent.change(screen.getByTestId('plans-red'), { target: { value: '90' } });
    fireEvent.click(screen.getByTestId('plans-thresholds-save'));
    await waitFor(() => { expect(c.saved).toEqual([{ warn_percent: 70, critical_percent: 90 }]); });
    await waitFor(() => { expect(usePlanMeterStore.getState().overview?.thresholds.warn_percent).toBe(70); });
  });

  it('the sidebar strip draws one bar per CLI with a share and opens Plans', async () => {
    render(<PlanMeterStrip client={client()} compact={false} />);
    const strip = await screen.findByTestId('sidebar-plan-meters');
    expect(strip.querySelectorAll('[data-testid^="sidebar-plan-meter-"]')).toHaveLength(1);
    expect(strip.getAttribute('aria-label')).toContain('5 hours, 85% used');
    fireEvent.click(strip);
    expect(useNavigationStore.getState().activePage).toBe('plans');
  });
});
