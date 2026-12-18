import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { Project, TriggerConfig, TriggerDryRun, TriggerRunRecord } from '@prometheon/contracts';
import { canEnableTrigger } from '@prometheon/domain';
import { TriggersTab } from './TriggersTab';
import type { TriggersClient } from './TriggersTab';

const project: Project = {
  id: 'prj_1', name: 'App', description: '', root_path: '/tmp/app', asset_output_subdir: 'assets',
  linked_folders: [], core_instruction: '', created_at_utc_ms: 1, updated_at_utc_ms: 1,
};

function trigger(id: string, daily_ceiling: number, enabled: boolean): TriggerConfig {
  return {
    id, project_id: project.id, name: `T ${id}`, enabled, daily_ceiling, overlap: 'queue',
    kind: { kind: 'schedule', schedule: { every: 'interval', minutes: 30 } },
    launch: { title: 'Nightly {time}', brief: '', yolo_enabled: false, turns: [] },
    created_at_utc_ms: 1, updated_at_utc_ms: 1,
  };
}

const HOUR = 3_600_000;
const run = (key: string, outcome: TriggerRunRecord['outcome'], session_id: string | null): TriggerRunRecord => ({
  trigger_id: 'on', idempotency_key: key, outcome, session_id, detail: null, fired_at_utc_ms: 1,
});

function setup(triggers: TriggerConfig[], runs: TriggerRunRecord[] = []) {
  const now = Date.now();
  const plan: TriggerDryRun = {
    next_fire_utc_ms: [1, 2, 3, 4, 5, 6].map((h) => now + h * HOUR),
    launch: { title: 'Nightly 2026-12-18 09:00', brief: 'Check the inbox', yolo_enabled: false, turns: [] },
    outcome: 'started', detail: null,
  };
  const client = {
    listProjectTriggers: vi.fn().mockResolvedValue(triggers),
    listTriggerRuns: vi.fn().mockResolvedValue(runs),
    dryRunTrigger: vi.fn().mockResolvedValue(plan),
    runTrigger: vi.fn().mockResolvedValue(run('call:key:x', 'started', 'ses_new')),
    updateTrigger: vi.fn().mockResolvedValue(triggers[0]),
  } satisfies TriggersClient;
  const onOpenSession = vi.fn();
  const view = render(
    <TriggersTab project={project} flows={[]} spec003Client={client} onOpenSession={onOpenSession} />,
  );
  return { client, onOpenSession, view };
}

afterEach(cleanup);

describe('TriggersTab', () => {
  it('turns a trigger on only with a daily ceiling and shows its next five starts', async () => {
    for (const [ceiling, ok] of [[0, false], [1, true], [2.5, false]] as const) {
      expect(canEnableTrigger({ daily_ceiling: ceiling })).toBe(ok);
    }
    const { client, view } = setup([trigger('off', 0, false), trigger('on', 3, true)]);
    const guarded = await screen.findByTestId('trigger-enabled-off');
    expect(guarded).toHaveProperty('disabled', true);
    expect(screen.getByTestId('trigger-enabled-on')).toHaveProperty('disabled', false);
    const next = await screen.findByTestId('trigger-next-on');
    expect(next.textContent).toMatch(/Next start in (59m|1h 00m)/);
    expect(next.textContent?.split(' · ')).toHaveLength(6);
    fireEvent.click(screen.getByTestId('trigger-enabled-on'));
    await waitFor(() => { expect(client.updateTrigger).toHaveBeenCalledWith('on', expect.objectContaining({ enabled: false, daily_ceiling: 3 })); });
    expect(view.container.innerHTML).not.toMatch(/#[0-9a-f]{3,6}\b|\b(zinc|slate|gray|neutral)-|bg-(black|white)|transition-all/);
  });

  it('Try it previews the launch without starting anything', async () => {
    const { client } = setup([trigger('on', 3, true)]);
    fireEvent.click(await screen.findByTestId('trigger-try-on'));
    const preview = await screen.findByTestId('trigger-preview-on');
    expect(preview.textContent).toContain('Nightly 2026-12-18 09:00');
    expect(preview.textContent).toContain('Check the inbox');
    expect(client.dryRunTrigger).toHaveBeenCalledWith('on', {});
    expect(client.runTrigger).not.toHaveBeenCalled();
  });

  it('Start now fires with a caller key and reports the outcome', async () => {
    const { client } = setup([trigger('on', 3, true)]);
    fireEvent.click(await screen.findByTestId('trigger-start-on'));
    expect((await screen.findByTestId('trigger-note-on')).textContent).toBe('Started');
    expect(client.runTrigger).toHaveBeenCalledWith('on', { idempotency_key: expect.stringMatching(/^ui-\d+$/) });
  });

  it('links each of the last 30 runs to its session and shows Missed apart from Failed', async () => {
    const runs = [run('a', 'started', 'ses_a'), run('b', 'failed', null), run('c', 'missed', null), run('d', 'queued', null)];
    const { client, onOpenSession } = setup([trigger('on', 3, true)], runs);
    fireEvent.click(await screen.findByTestId('trigger-run-link-ses_a'));
    expect(onOpenSession).toHaveBeenCalledWith('ses_a');
    expect(client.listTriggerRuns).toHaveBeenCalledWith('on', 30);
    const strip = screen.getByTestId('trigger-runs-on');
    const missed = strip.querySelector('[data-outcome="missed"]');
    const failed = strip.querySelector('[data-outcome="failed"]');
    expect(missed?.className).not.toBe(failed?.className);
    expect(missed?.getAttribute('title')).toContain('Missed');
    expect(screen.getByTestId('trigger-waiting-on')).toBeTruthy();
  });
});
