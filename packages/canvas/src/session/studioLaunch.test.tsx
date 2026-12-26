import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { AgentProfile, AssetWay, AutoDisabledNode, FlowGraph, FlowNode, HarnessOverview, Project, SessionPreflightResponse } from '@prometheon/contracts';
import { createSpec003ApiClient, parseSessionPreflightResponse, useAgentRosterStore, useSessionStore } from '@prometheon/domain';
import { GIVEN_RECHECK_DELAY_MS, NewSessionModal } from './NewSessionModal';

const OFF_SUMMARY = 'Its CLI cannot make pictures itself. The session runs without it.';
const OFF_FIX = 'Choose a CLI that can make pictures for it.';
const BLOCKED = "With the values given, none of the agents step 'Make' would use can run: each is turned off or cannot run on this computer.";
const OFF: AutoDisabledNode = { node_id: 'n_pic', step_id: 's_make', reasons: ['no_picture_maker'], summary: OFF_SUMMARY, remediation: OFF_FIX };

function agentOf(id: string, provider: string, ways: AssetWay[]): AgentProfile {
  return {
    id, name: id, role: 'Makes assets',
    runtime: {
      runtime_kind: 'cli_harness', provider, model: 'm', system_prompt: '', main_prompt: '',
      tools: { read: true, edit: true, shell: false, web: false, library_item_ids: [] },
      asset_worker: { ways, output_path: 'assets/{way}' },
    },
    output_contract: { kind: 'asset', accepted_mimes: [] },
    budgets: { timeout_secs: 60, max_turns: null, max_consults: null },
    created_at_utc_ms: 0, updated_at_utc_ms: 0,
  };
}
const nodeOf = (id: string, label: string, agentId: string): FlowNode => ({
  id, label, position: { x: 0, y: 0 }, kind: { Agent: { agent_id: agentId, output_globs: [] } }, inputs: [], outputs: [], ui_meta: { turn_id: 's_make' },
});
const AGENTS = [agentOf('agt_tpl', 'ClaudeCode', ['code', 'template']), agentOf('agt_pic', 'Antigravity', ['picture'])];
const FLOW: FlowGraph = {
  id: 'flw_art', name: 'Art', description: '', edges: [],
  nodes: [nodeOf('n_tpl', 'Template maker', 'agt_tpl'), nodeOf('n_pic', 'Picture maker', 'agt_pic')],
  ui_meta: {
    is_template: false,
    turns: [{ id: 's_make', order_index: 1, title: 'Make', description: '' }],
    interface: { takes: [{ name: 'way', field_type: 'text', required: false, description: 'template or picture; all runs both.' }] },
  },
};
/** Only Claude Code is in the harness list: Antigravity's name is not known here. */
const CLAUDE: HarnessOverview = {
  descriptor: {
    harness_id: 'ClaudeCode', harness_class: 'ClaudeCodeHarness', display_name: 'Claude Code', binary_name: 'claude',
    default_model: 'm', models: [], commands: [], capabilities: { mcp: true, resume: true, local_model_server: false },
  },
  detection: { harness_id: 'ClaudeCode', installed: true, login: 'signed_in' },
};
/** A flow with two steps that run the same flow inside it, whose one maker is an asset worker. */
const INNER: FlowGraph = { ...FLOW, id: 'flw_inner', name: 'Inner art', nodes: [nodeOf('n_inner', 'Inner maker', 'agt_tpl')] };
const runsInner = (id: string): FlowNode => ({
  id, label: id, position: { x: 0, y: 0 }, kind: { SubFlow: { flow_id: 'flw_inner', output_kind: 'Code' } }, inputs: [], outputs: [], ui_meta: { turn_id: 's_make' },
});
const NESTING: FlowGraph = { ...FLOW, nodes: [...FLOW.nodes, runsInner('n_step_a'), runsInner('n_step_b')] };
const PROJECT: Project = { id: 'prj_a', name: 'A', description: '', root_path: '/a', asset_output_subdir: 'assets', linked_folders: [], core_instruction: '', created_at_utc_ms: 0, updated_at_utc_ms: 0 };

/** The daemon: `picture` reaches only the maker it turned off, so the start fails; other values warn. */
function answerFor(body: string): SessionPreflightResponse {
  const picture = body.includes('"given_values":{"way":"picture"}');
  return {
    report: {
      can_launch: !picture, skipped_step_ids: [],
      checks: picture
        ? [{ id: 'routed_only_disabled', status: 'Fail', summary: BLOCKED, step_id: 's_make', node_id: null, remediation: 'Give other values.' }]
        : [{ id: 'node_auto_disabled:n_pic', status: 'Warn', summary: OFF_SUMMARY, step_id: 's_make', node_id: 'n_pic', remediation: OFF_FIX }],
      auto_disabled_nodes: [OFF],
    },
    defaults: { title: '', brief: '', yolo_enabled: false, turns: [] },
    inputs: [],
  };
}

/** Opens the start dialog on the flow; returns the bodies of every preflight. */
async function openStart(flows: readonly FlowGraph[] = [FLOW]): Promise<string[]> {
  const checked: string[] = [];
  vi.stubGlobal('fetch', (url: string, init?: RequestInit): Promise<Response> => {
    if (url.endsWith('/api/sessions/preflight') && typeof init?.body === 'string') {
      checked.push(init.body);
      return Promise.resolve(new Response(JSON.stringify(answerFor(init.body))));
    }
    return Promise.resolve(new Response('[]'));
  });
  render(<NewSessionModal isOpen projects={[PROJECT]} defaultProjectId="prj_a" agents={AGENTS} flows={flows}
    spec003Client={createSpec003ApiClient('http://127.0.0.1:1')} onClose={vi.fn()} onCreated={vi.fn()} />);
  fireEvent.change(screen.getByTestId('new-session-title'), { target: { value: 'Art' } });
  fireEvent.change(screen.getByTestId('new-session-flow-select'), { target: { value: 'flw_art' } });
  await screen.findByTestId('studio-launch-off-n_pic');
  return checked;
}

const startButton = (): HTMLElement => screen.getByTestId('new-session-submit');

beforeEach(() => { window.innerWidth = 1440; window.innerHeight = 900; useSessionStore.getState().reset(); useAgentRosterStore.setState({ harnesses: [CLAUDE] }); });
afterEach(() => { vi.useRealTimers(); cleanup(); vi.unstubAllGlobals(); useSessionStore.getState().reset(); useAgentRosterStore.getState().reset(); });

describe('starting a studio flow (STUDIO-03, 1440x900)', () => {
  it('reads given_values and auto_disabled_nodes, keeps them absent when not sent, and refuses an unknown reason', () => {
    const base = answerFor('');
    const cases: ReadonlyArray<[string, unknown, SessionPreflightResponse | null]> = [
      ['both sent', { ...base, defaults: { ...base.defaults, given_values: { way: 'all' } } }, { ...base, defaults: { ...base.defaults, given_values: { way: 'all' } } }],
      ['none sent', { ...base, report: { can_launch: true, skipped_step_ids: [], checks: [] } }, { ...base, report: { can_launch: true, skipped_step_ids: [], checks: [] } }],
      ['null kept', { ...base, report: { ...base.report, auto_disabled_nodes: null }, defaults: { ...base.defaults, given_values: null } }, { ...base, report: { ...base.report, auto_disabled_nodes: null }, defaults: { ...base.defaults, given_values: null } }],
      ['a CLI not installed', { ...base, report: { ...base.report, auto_disabled_nodes: [{ ...OFF, reasons: ['cli_not_installed'] }] } }, { ...base, report: { ...base.report, auto_disabled_nodes: [{ ...OFF, reasons: ['cli_not_installed'] }] } }],
      ['unknown reason', { ...base, report: { ...base.report, auto_disabled_nodes: [{ ...OFF, reasons: ['no_gpu'] }] } }, null],
    ];
    for (const [label, raw, parsed] of cases) {
      const read = (): SessionPreflightResponse => parseSessionPreflightResponse(JSON.parse(JSON.stringify(raw)));
      if (parsed === null) expect(read, label).toThrow('StartNodeDisableReason');
      else expect(read(), label).toEqual({ ...parsed, missing_git_identity: null });
    }
  });

  it('shows what the flow takes and each asset maker with its CLI and ways; a maker off here is quiet text', async () => {
    await openStart();
    expect(screen.getByLabelText('How to make it')).toBe(screen.getByTestId('new-session-given-way'));
    expect(screen.getByText('template or picture; all runs both.')).toBeTruthy();
    const rows: ReadonlyArray<[string, string]> = [
      ['n_tpl', 'Template maker Claude Code · Templates, Code'],
      // A CLI the harness list does not know is never named by its raw id.
      ['n_pic', "Picture maker Unknown CLI · Its CLI's picture maker · Off on this computer"],
    ];
    for (const [id, text] of rows) {
      const line = screen.getByTestId(`studio-launch-worker-${id}`).firstElementChild;
      expect(Array.from(line?.children ?? [], (part) => part.textContent).join(' '), id).toBe(text);
    }
    expect(screen.getByTestId('studio-launch-off-n_pic').textContent).toBe(`${OFF_SUMMARY} ${OFF_FIX}`);
    // Said once, calmly: never again as a warning box, and Start stays open.
    expect(screen.queryByTestId('new-session-preflight-node_auto_disabled:n_pic')).toBeNull();
    expect(screen.getByTestId('studio-launch-readiness').querySelector('[role="alert"]')).toBeNull();
    await waitFor(() => expect(startButton()).toHaveProperty('disabled', false));
    // DESIGN.md tokens only.
    expect(screen.getByTestId('studio-launch-readiness').outerHTML).not.toMatch(/(bg|text|border)-(zinc|slate|gray|neutral|black|white)|transition-all|dark:|#[0-9a-fA-F]{3,8}\b/);
  });

  it('lists the asset makers of the flows inside too, each flow once however many steps run it', async () => {
    await openStart([NESTING, INNER]);
    const rows = Array.from(screen.getByTestId('studio-launch-readiness').querySelectorAll('[data-testid^="studio-launch-worker-"]'), (row) => [
      row.getAttribute('data-testid'),
      Array.from(row.firstElementChild?.children ?? [], (part) => part.textContent).join(' '),
    ]);
    expect(rows).toEqual([
      ['studio-launch-worker-n_tpl', 'Template maker Claude Code · Templates, Code'],
      ['studio-launch-worker-n_pic', "Picture maker Unknown CLI · Its CLI's picture maker · Off on this computer"],
      ['studio-launch-worker-flw_inner/n_inner', 'Inner art › Inner maker Claude Code · Templates, Code'],
    ]);
  });

  it('checks the start once typing pauses (never per letter), at once when cleared, and holds Start while it reaches only makers that are off', async () => {
    const checked = await openStart();
    const way = (): HTMLElement => screen.getByTestId('new-session-given-way');
    const steps: ReadonlyArray<[string, boolean]> = [['all', false], ['picture', true], ['all', false]];
    for (const [value, held] of steps) {
      const before = checked.length;
      vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
      for (let n = 1; n <= value.length; n += 1) fireEvent.change(way(), { target: { value: value.slice(0, n) } });
      await vi.advanceTimersByTimeAsync(GIVEN_RECHECK_DELAY_MS - 1);
      expect(checked.length, value).toBe(before);
      await vi.advanceTimersByTimeAsync(1);
      expect(checked.slice(before), value).toEqual([expect.stringContaining(`"given_values":{"way":"${value}"}`)]);
      vi.useRealTimers();
      await waitFor(() => expect(startButton(), value).toHaveProperty('disabled', held));
      expect(screen.queryByTestId('studio-launch-blocked-s_make')?.textContent ?? null, value).toBe(held ? `${BLOCKED} Give other values.` : null);
      expect(screen.queryByTestId('new-session-preflight-routed_only_disabled'), value).toBeNull();
    }
    // Clearing the value gives nothing (every route runs) and checks at once, with no wait.
    const before = checked.length;
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
    fireEvent.change(way(), { target: { value: '' } });
    expect(checked.slice(before)).toEqual([expect.stringContaining('"given_values":null')]);
    vi.useRealTimers();
    await waitFor(() => expect(startButton()).toHaveProperty('disabled', false));
  });
});
