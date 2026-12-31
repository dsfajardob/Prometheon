import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import type { PlansOverviewResponse } from '@prometheon/contracts';
import { usePlanMeterStore } from '@prometheon/domain';
import { ContextBarQuotaStrip } from './ContextBarQuotaStrip';

const MIN = 60_000;

function overviewAt(used: number, readAt: number, resetsAt: number): PlansOverviewResponse {
  return {
    windows: [{
      harness_id: 'ClaudeCode',
      sample: { window_key: 'five_hour', label: '5-hour', used_percent: used, resets_at_utc_ms: resetsAt },
      read_at_utc_ms: readAt,
      level: 'ok',
    }],
    limit_events: [],
    thresholds: { warn_percent: 60, critical_percent: 85 },
  };
}

afterEach(() => {
  cleanup();
  usePlanMeterStore.setState(usePlanMeterStore.getInitialState(), true);
});

describe('ContextBarQuotaStrip pace line', () => {
  it('appears once two readings in memory are ten minutes apart, and the pill stays as it was', () => {
    const now = Date.now();
    usePlanMeterStore.setState({ overview: overviewAt(40, now - 30 * MIN, now + 4 * 60 * MIN) });
    render(<ContextBarQuotaStrip client={null} />);
    fireEvent.click(screen.getByTestId('quota-pill-claude'));
    expect(screen.getByTestId('quota-popover-claude').textContent).toContain('40% used');
    expect(screen.queryByTestId('quota-pace-claude-five_hour')).toBeNull();

    act(() => { usePlanMeterStore.setState({ overview: overviewAt(52, now, now + 4 * 60 * MIN) }); });

    const pace = screen.getByTestId('quota-pace-claude-five_hour');
    expect(pace.textContent).toBe('At the last hour\'s pace: full in about 2 h');
    expect(pace.className).toContain('tabular-nums');
    expect(pace.className).toContain('text-muted-foreground');
    expect(screen.getByTestId('quota-pill-claude').getAttribute('title')).toBe('Claude: 52% used (48% left)');
  });

  it('stays hidden when the window resets before it would fill', () => {
    const now = Date.now();
    usePlanMeterStore.setState({ overview: overviewAt(40, now - 30 * MIN, now + 60 * MIN) });
    render(<ContextBarQuotaStrip client={null} />);
    fireEvent.click(screen.getByTestId('quota-pill-claude'));
    act(() => { usePlanMeterStore.setState({ overview: overviewAt(50, now, now + 60 * MIN) }); });
    expect(screen.getByTestId('quota-popover-claude').textContent).toContain('50% used');
    expect(screen.queryByTestId('quota-pace-claude-five_hour')).toBeNull();
  });
});
