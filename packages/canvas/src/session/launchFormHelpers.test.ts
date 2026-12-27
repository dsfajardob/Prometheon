import { afterEach, describe, expect, it, vi } from 'vitest';
import { createSpec003ApiClient } from '@prometheon/domain';
import type {
  CreateSessionRequest,
  FlowInputBindingDef,
  SessionPreflightReport,
} from '@prometheon/contracts';
import { extractInputFields, formatLaunchSummary, setNodeEnabled } from './launchFormHelpers';

const base: CreateSessionRequest = { title: 'T', brief: 'B', yolo_enabled: false, turns: [], flow_id: 'flow-a' };

function input(node_id: string, label: string, value: FlowInputBindingDef['value']): FlowInputBindingDef {
  return { node_id, label, media_kind: 'Text', value, position: { x: 0, y: 0 } };
}

afterEach(() => {
  vi.unstubAllGlobals();
});

describe('launch form helpers', () => {
  it('preflights and launches through the session client with every launch choice', async () => {
    const bodies: Array<[string, unknown]> = [];
    const preflight = {
      report: { can_launch: true, skipped_step_ids: ['s1'], checks: [{ id: 'c', status: 'Warn', summary: 'w' }] },
      defaults: { ...base, project_id: 'p', cards_by: 'user', max_rounds: 2, named_inputs: { goal: 'g' }, node_overrides: [{ node_id: 'n1', changes: { enabled: true } }] },
      inputs: [input('in-1', 'goal', { Text: 't' })],
    };
    vi.stubGlobal('fetch', (url: string, init?: RequestInit): Promise<Response> => {
      bodies.push([url, typeof init?.body === 'string' ? JSON.parse(init.body) : null]);
      return Promise.resolve(new Response(JSON.stringify(preflight), { status: 200 }));
    });
    const client = createSpec003ApiClient('http://127.0.0.1:4999');
    const answer = await client.preflightSession?.(base);
    expect(answer?.report.skipped_step_ids).toEqual(['s1']);
    expect(answer?.defaults.cards_by).toBe('user');
    expect(answer?.defaults.node_overrides).toEqual([{ node_id: 'n1', changes: { enabled: true } }]);
    expect(answer?.inputs[0]?.label).toBe('goal');
    const launch: CreateSessionRequest = {
      ...base,
      attachments: [{ name: 'a.txt', path: 'data:,', kind: 'Text' }],
      input_is_spec: true,
      cards_by: 'agents',
      selected_folder_ids: ['f1'],
      named_inputs: { goal: 'g' },
      node_overrides: [{ node_id: 'n1', changes: { enabled: true } }],
      yolo: { auto_answer_questions: true },
      max_rounds: 4,
    };
    await expect(client.createSession(launch)).rejects.toThrow();
    expect(bodies).toEqual([
      ['http://127.0.0.1:4999/api/sessions/preflight', base],
      ['http://127.0.0.1:4999/api/sessions', launch],
    ]);
  });

  it('extracts declared input fields, preferring values given before', () => {
    const inputs = [input('in-1', 'goal', { Text: 'flow text' }), input('in-2', 'notes', 'Skip')];
    const cases: ReadonlyArray<[CreateSessionRequest['named_inputs'], readonly string[]]> = [
      [undefined, ['flow text', '']],
      [{ 'in-2': 'prior notes' }, ['flow text', 'prior notes']],
      [{ 'in-1': 'new goal', goal: 'by label' }, ['new goal', '']],
    ];
    for (const [named, values] of cases) {
      const fields = extractInputFields(inputs, named);
      expect(fields.map((f) => f.value)).toEqual(values);
      expect(fields.map((f) => [f.nodeId, f.name, f.mediaKind])).toEqual([
        ['in-1', 'goal', 'Text'],
        ['in-2', 'notes', 'Text'],
      ]);
    }
  });

  it('formats a plain-English launch summary', () => {
    const report: SessionPreflightReport = {
      can_launch: false,
      skipped_step_ids: ['s-spec', 's-unknown'],
      checks: [
        { id: 'harness:x', status: 'Fail', summary: 'Missing CLI' },
        { id: 'limit', status: 'Warn', summary: 'Near limit' },
      ],
    };
    const titles = new Map([['s-spec', 'Write the spec']]);
    const cases: ReadonlyArray<[CreateSessionRequest, SessionPreflightReport | null, readonly string[]]> = [
      [base, null, ["Keeps the flow's round limit.", 'Waits for you at each approval.']],
      [
        {
          ...base,
          yolo_enabled: true,
          max_rounds: 1,
          cards_by: 'user',
          input_is_spec: true,
          disabled_node_ids: ['n1', 'n2'],
          attachments: [{ name: 'a.png', path: 'data:,', kind: 'Image' }],
        },
        report,
        [
          '1 check failed, so the session cannot start yet.',
          'Skips 2 steps: Write the spec, s-unknown.',
          'Starts from your brief as a finished spec.',
          'You write the cards.',
          'Runs 1 round at most.',
          'Goes on without waiting for your approvals.',
          'Leaves out 2 nodes for this session.',
          'Hands the agents 1 file.',
        ],
      ],
      [
        { ...base, cards_by: 'agents', max_rounds: 3 },
        { ...report, skipped_step_ids: [], checks: report.checks.filter((c) => c.status === 'Warn') },
        [
          '1 warning to read; the session can still start.',
          'Agents write the cards.',
          'Runs 3 rounds at most.',
          'Waits for you at each approval.',
        ],
      ],
    ];
    for (const [req, rep, lines] of cases) {
      expect(formatLaunchSummary(req, rep, titles)).toEqual(lines);
    }
  });

  it('says the same launch summary in Spanish (LANGUAGE-FIX)', () => {
    const req: CreateSessionRequest = { ...base, yolo_enabled: true, max_rounds: 1, cards_by: 'user', input_is_spec: true, disabled_node_ids: ['n1', 'n2'], attachments: [{ name: 'a.png', path: 'data:,', kind: 'Image' }] };
    const report: SessionPreflightReport = { can_launch: false, skipped_step_ids: ['s-spec'], checks: [{ id: 'harness:x', status: 'Fail', summary: 'Missing CLI' }] };
    expect(formatLaunchSummary(req, report, new Map([['s-spec', 'Write the spec']]), null, 'es')).toEqual([
      '1 comprobación falló, así que la sesión aún no puede empezar.',
      'Omite 1 paso: Write the spec.',
      'Empieza desde tu brief como una especificación terminada.',
      'Tú escribes las tarjetas.',
      'Ejecuta 1 ronda como máximo.',
      'Sigue adelante sin esperar tus aprobaciones.',
      'Deja fuera 2 nodos en esta sesión.',
      'Entrega a los agentes 1 archivo.',
    ]);
    expect(formatLaunchSummary({ ...base, yolo_enabled: false }, null, new Map(), { mode: { kind: 'until_stopped', max_rounds: 10_000 }, delay_secs: 7_200 }, 'es'))
      .toEqual(['Ejecuta 10.000 rondas como máximo, con 2 h entre rondas.', 'Te espera en cada aprobación.']);
  });

  it('records re-enabled nodes as enabled and disabled nodes as disabled', () => {
    const withModel: CreateSessionRequest = {
      ...base,
      disabled_node_ids: ['n1', 'n2'],
      node_overrides: [{ node_id: 'n1', changes: { model: 'm' } }],
    };
    const cases: ReadonlyArray<[CreateSessionRequest, string, boolean, CreateSessionRequest]> = [
      [
        withModel,
        'n1',
        true,
        { ...withModel, disabled_node_ids: ['n2'], node_overrides: [{ node_id: 'n1', changes: { model: 'm', enabled: true } }] },
      ],
      [base, 'n3', true, { ...base, disabled_node_ids: [], node_overrides: [{ node_id: 'n3', changes: { enabled: true } }] }],
      [
        { ...base, node_overrides: [{ node_id: 'n3', changes: { enabled: true } }] },
        'n3',
        false,
        { ...base, disabled_node_ids: ['n3'], node_overrides: [] },
      ],
    ];
    for (const [req, nodeId, enabled, expected] of cases) {
      expect(setNodeEnabled(req, nodeId, enabled)).toEqual(expected);
    }
  });
});
