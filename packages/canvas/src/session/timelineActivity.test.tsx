import { cleanup, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { Session, SessionEvent, SessionTimelineResponse } from '@prometheon/contracts';
import { createSpec003ApiClient, useSessionStore } from '@prometheon/domain';
import {
  TimelineView,
  formatOrphanProcessTerminatedActivity,
} from './TimelineView';

afterEach(() => { cleanup(); useSessionStore.getState().reset(); });

function makeSessionWithActivity(
  activity: Session['turns'][number]['activity'],
): Session {
  return {
    id: 'ses_cleanup',
    project_name: 'Demo',
    title: 'Cleanup Test',
    brief: '',
    status: 'Running',
    yolo_enabled: false,
    delivered_round: 0,
    current_round: 1,
    delivery_policy: 'AfterEachRoundIntegration',
    commit_author_mode: 'KeepAgentName',
    turns: [
      {
        id: 'trn_1',
        session_id: 'ses_cleanup',
        order_index: 0,
        round: 1,
        title: 'Build',
        requires: '',
        output_spec: { requirement: 'Optional', expected_kind: null, description: '' },
        human_gate: false,
        status: 'Running',
        duration_ms: 0,
        tokens: { input_tokens: 0, output_tokens: 0 },
        agents: [],
        outputs: [],
        conversation: [],
        activity,
      },
    ],
    cards: [],
    timeline: [],
    assets: [],
    created_at_utc_ms: 1_700_000_000_000,
    updated_at_utc_ms: 1_700_000_060_000,
  };
}

describe('TimelineView orphan cleanup activity lines', () => {
  it('formats orphan_process_terminated events and renders cleanup activity lines', () => {
    const event: Extract<
      SessionEvent,
      { readonly type: 'orphan_process_terminated' }
    > = {
      type: 'orphan_process_terminated',
      process_id: 'prc_01',
      pid: 4242,
      pgid: 4242,
      executable: 'claude',
      reason: 'verified leftover process group from exited daemon 1001',
      run_id: 'run_1',
      turn_id: 'trn_1',
      card_id: null,
      node_id: 'worker',
      agent_id: null,
    };
    const cleanupText = formatOrphanProcessTerminatedActivity(event);
    expect(cleanupText).toContain('Process cleanup:');
    expect(cleanupText).toContain('claude (pid 4242, pgid 4242)');

    const session = makeSessionWithActivity([
      {
        id: 'act_orphan_01',
        text: cleanupText,
        timestamp_utc_ms: 1_700_000_030_000,
      },
      {
        id: 'act_normal_02',
        text: 'Started Build',
        timestamp_utc_ms: 1_700_000_010_000,
      },
    ]);

    render(
      <TimelineView
        session={session}
        agents={[]}
        flows={[]}
        selectedTurnId={null}
        visibleViewIds={['timeline']}
        onSelectTurn={vi.fn()}
        onAddTurn={vi.fn()}
        onOpenView={vi.fn()}
      />,
    );

    const section = screen.getByTestId('timeline-activity-section');
    expect(section.textContent).toContain('claude (pid 4242, pgid 4242)');
    const cleanupRow = screen.getByTestId('timeline-activity-act_orphan_01');
    expect(cleanupRow.getAttribute('data-activity-kind')).toBe(
      'process_cleanup',
    );
    expect(
      screen.getByTestId('timeline-activity-cleanup-badge-act_orphan_01')
        .textContent,
    ).toBe('Process cleanup');
    expect(
      screen.getByTestId('timeline-activity-act_normal_02').getAttribute(
        'data-activity-kind',
      ),
    ).toBe('turn_activity');
  });
});

describe('TimelineView lanes in their tones', () => {
  it('fills a failed or stopped run in its tone, never the colour of work done, and says a limit in words', async () => {
    const at = (s: number): number => 1_700_000_000_000 + s * 1_000;
    const timeline: SessionTimelineResponse = {
      lanes: [{ name: 'Builder', spans: [
        { kind: 'Work', label: 'Build', start_utc_ms: at(0), end_utc_ms: at(20), open: false, succeeded: true },
        { kind: 'Work', label: 'Build again', start_utc_ms: at(20), end_utc_ms: at(40), open: false, succeeded: false },
        { kind: 'Work', label: 'Stopped', start_utc_ms: at(40), end_utc_ms: at(60), open: false, succeeded: false, error_class: 'cancelled' },
      ] }],
      arrows: [],
      marks: [{ kind: 'Limit', at_utc_ms: at(30), label: 'login_gone', succeeded: null }],
    };
    useSessionStore.setState({ client: { ...createSpec003ApiClient('http://127.0.0.1:1'), getSessionTimeline: () => Promise.resolve(timeline) } });
    render(
      <TimelineView session={makeSessionWithActivity([])} agents={[]} flows={[]} selectedTurnId={null} visibleViewIds={['timeline']} onSelectTurn={vi.fn()} onAddTurn={vi.fn()} onOpenView={vi.fn()} />,
    );
    const mark = await screen.findByTestId('timeline-mark-limit-0');
    expect([mark.getAttribute('aria-label'), mark.title.startsWith('Its CLI was signed out · ')]).toEqual(['Its CLI was signed out', true]);
    const fill = (id: string): readonly boolean[] => {
      const bar = screen.getByTestId(`timeline-span-${id}`).className;
      return [bar.includes('bg-status-success'), bar.includes('bg-status-error'), bar.includes('prometheon-tone-caution-mark') || bar.includes('bg-status-warning')];
    };
    expect([fill('Builder:0'), fill('Builder:1'), fill('Builder:2')]).toEqual([[true, false, false], [false, true, false], [false, false, true]]);
  });
});
