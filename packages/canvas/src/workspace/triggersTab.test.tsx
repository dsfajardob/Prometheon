import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { CreateSessionRequest, Project, TriggerConfig, TriggerDryRun, TriggerRunRecord } from '@prometheon/contracts';
import { Spec002ApiError, canEnableTrigger, createSpec003ApiClient, useDisclaimerStore, useProjectStore } from '@prometheon/domain';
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

afterEach(() => { cleanup(); vi.unstubAllGlobals(); });

describe('TriggersTab', () => {
  it('brings the trigger opened from Home or a session into view, focused and marked', async () => {
    const scrolled = vi.fn();
    Object.defineProperty(Element.prototype, 'scrollIntoView', { value: scrolled, configurable: true });
    try {
      useProjectStore.getState().focusTrigger('on');
      setup([trigger('off', 0, false), trigger('on', 3, true)]);
      const card = await screen.findByTestId('trigger-on');
      await waitFor(() => { expect(card.getAttribute('data-highlighted')).toBe('true'); });
      expect(document.activeElement).toBe(card);
      expect(scrolled).toHaveBeenCalledTimes(1);
      expect(screen.getByTestId('trigger-off').getAttribute('data-highlighted')).toBeNull();
      expect(useProjectStore.getState().focusedTriggerId).toBeNull();
    } finally {
      Reflect.deleteProperty(Element.prototype, 'scrollIntoView');
    }
  });

  it('a Start now refused for the disclaimer opens its dialog and writes no note', async () => {
    useDisclaimerStore.setState({ client: null, view: null, loadError: null, promptOpen: false });
    const { client } = setup([trigger('on', 3, true)]);
    const refusal = new Spec002ApiError(409, 'Read and accept the local execution disclaimer before agents run.', [
      { field: 'disclaimer', code: 'DISCLAIMER_REQUIRED', message: 'Read and accept.' },
    ]);
    client.runTrigger.mockRejectedValueOnce(refusal);
    fireEvent.click(await screen.findByTestId('trigger-start-on'));
    await waitFor(() => { expect(useDisclaimerStore.getState().promptOpen).toBe(true); });
    expect(screen.queryByTestId('trigger-note-on')).toBeNull();
    useDisclaimerStore.getState().closePrompt();
  });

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

  it('an edit keeps every launch field a to-trigger launch had', async () => {
    const launch: CreateSessionRequest = {
      project_id: project.id, flow_id: 'flow_1', title: 'Again {time}', brief: 'Same as before', yolo_enabled: false, turns: [],
      spec_id: 'spec_1', spec_version: 2, skip_optional_steps: true, max_rounds: 3,
      folder_bindings: [{ folder_id: 'fld_1', target_branch: 'main' }],
      attachments: [{ name: 'a.md', path: 'inbox/a.md', kind: 'Text', hash: null }],
    };
    const saved = { ...trigger('t1', 2, false), kind: { kind: 'local_call' }, launch };
    const bodies: unknown[] = [];
    vi.stubGlobal('fetch', vi.fn((url: string, init: RequestInit) => {
      if (init.method === 'PUT') bodies.push(JSON.parse(typeof init.body === 'string' ? init.body : 'null'));
      const body = url.endsWith('/triggers') || init.method === 'PUT' ? (init.method === 'PUT' ? saved : [saved]) : [];
      return Promise.resolve({ ok: true, status: 200, headers: new Headers(), text: () => Promise.resolve(JSON.stringify(body)) });
    }));
    render(<TriggersTab project={project} flows={[]} spec003Client={createSpec003ApiClient('http://daemon.test')} />);
    fireEvent.click(await screen.findByTestId('trigger-menu-t1'));
    fireEvent.click(screen.getByTestId('trigger-edit-t1'));
    fireEvent.change(screen.getByTestId('trigger-name-input'), { target: { value: 'Renamed' } });
    fireEvent.click(screen.getByTestId('trigger-editor-save'));
    await waitFor(() => { expect(bodies).toHaveLength(1); });
    expect(bodies[0]).toMatchObject({ name: 'Renamed', launch: { ...launch, yolo: {} } });
  });

  it('Delete asks first and removes the trigger only after the confirmation', async () => {
    const t = trigger('on', 3, true);
    const deleteTrigger = vi.fn().mockResolvedValue(undefined);
    const client = { listProjectTriggers: vi.fn().mockResolvedValue([t]), listTriggerRuns: vi.fn().mockResolvedValue([]), deleteTrigger } satisfies TriggersClient;
    render(<TriggersTab project={project} flows={[]} spec003Client={client} />);
    fireEvent.click(await screen.findByTestId('trigger-menu-on'));
    fireEvent.click(screen.getByTestId('trigger-delete-on'));
    expect(screen.getByTestId('trigger-delete-dialog').textContent).toContain('T on');
    expect(deleteTrigger).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId('trigger-delete-confirm'));
    await waitFor(() => { expect(deleteTrigger).toHaveBeenCalledWith('on'); });
    expect(client.listProjectTriggers).toHaveBeenCalledTimes(2);
  });
});
