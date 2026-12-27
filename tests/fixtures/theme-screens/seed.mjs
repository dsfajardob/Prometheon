// Seeds the isolated daemon of a capture with content.json, through the public API and fake CLIs
// only (KIT-01). Every session is started after the one before it has reached its state, so the
// lists are in the same order on every run. Returns the ids the capture driver needs.
import { execFileSync } from 'node:child_process';
import { mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const HERE = dirname(fileURLToPath(import.meta.url));
const CONTENT = JSON.parse(readFileSync(join(HERE, 'content.json'), 'utf8'));
const CLIS = ['claude', 'codex', 'agy', 'pi', 'opencode'];
const sleep = (ms) => new Promise((resolve) => { setTimeout(resolve, ms); });

function git(dir, ...args) {
  execFileSync('git', ['-C', dir, ...args], { stdio: 'pipe' });
}

/** A repository-local identity, so no screen shows the identity of whoever runs the capture. */
function identity(dir) {
  git(dir, 'config', 'user.name', 'Capture');
  git(dir, 'config', 'user.email', 'capture@example.com');
}

/** The plan the fake CLIs read: what each run does, the quota windows and the live log lines. */
function writePlan(work, seedRef) {
  const at = (min) => new Date(seedRef + min * 60_000).toISOString().replace('.000Z', 'Z');
  // A session with cards: its planner answers them all at once, then each card's run does its part.
  const cardRules = CONTENT.sessions.flatMap((s) => (s.cards ?? []).map((c) => ({ match: c.brief, node: 'agent-build', does: c.does })));
  const planRules = CONTENT.sessions.filter((s) => s.cards).map((s) => ({
    match: s.brief, node: 'agent-plan', does: 'finish',
    result: JSON.stringify({ cards: s.cards.map((c) => ({ code: c.code, title: c.title, brief: c.brief, acceptance_criteria: `${c.title} is in place.`, size: 'S', tags: ['site'], depends_on_codes: c.depends_on ?? [] })) }),
  }));
  const windows = Object.fromEntries(Object.entries(CONTENT.plan_windows).map(([name, w]) => [
    name, { utilization: w.utilization, resetsAt: Math.round(seedRef / 1000) + w.resets_in_min * 60 },
  ]));
  const plan = {
    rules: [...cardRules, ...planRules, ...CONTENT.rules],
    question: CONTENT.question,
    agy_usage: CONTENT.agy_usage.map(([group, label, left, min]) => `${group}\t${label}\t${left}\t${at(min)}\n`).join(''),
    plan_windows: windows,
    live_log: CONTENT.live_log,
    hold_ms: CONTENT.hold_minutes * 60_000,
  };
  const dir = join(work, 'theme-screens');
  mkdirSync(dir, { recursive: true });
  const file = join(dir, 'plan.json');
  writeFileSync(file, JSON.stringify(plan, null, 2));
  for (const cli of CLIS) {
    writeFileSync(join(work, 'bin', cli), `#!/bin/sh\nexport FAKE_CLI_PROVIDER="${cli}"\nexport THEME_SCREENS_PLAN="${file}"\nexec "${process.execPath}" "${join(HERE, 'fake-cli.mjs')}" "$@"\n`, { mode: 0o755 });
  }
}

function flowFile(flow, agentIds) {
  const x = (i) => 472 + i * 352;
  const steps = flow.steps;
  const node = (s) => `agent-${s.id}`;
  return {
    schema_version: 1, flow_id: flow.id, sort_index: 5, name: flow.name, description: flow.description,
    is_template: false, engine_class: 'TurnRoundFlowEngine',
    ...(flow.question_policy ? { question_policy: flow.question_policy } : {}),
    ...(flow.repeat ? { repeat: flow.repeat } : {}),
    start_node: { node_id: 'node-start', label: 'Start', position: { x: 20, y: 200 } },
    end_node: { node_id: 'node-end', label: 'End', position: { x: x(steps.length), y: 200 } },
    rounds: [], inputs: [], loops: [],
    turns: steps.map((s, i) => ({
      id: s.id, order_index: i + 1, title: s.title, description: '', output_name: s.output_name, output_kind: s.output_kind,
      ...Object.fromEntries(['skippable_when', 'step_mode', 'max_parallel_cards', 'app_tools', 'gate'].filter((k) => s[k] !== undefined).map((k) => [k, s[k]])),
    })),
    agents: steps.map((s, i) => ({
      node_id: node(s), label: CONTENT.agents.find((a) => a.key === s.agent)?.name ?? s.agent, agent_id: agentIds[s.agent],
      output_kind: s.output_kind, turn_id: s.id, round_id: null, parent_loop_id: null, gate_role: null,
      consult_agent_names: null, output_globs: null, position: { x: x(i), y: 182 },
    })),
    connections: [
      { id: 'edge-start', from_node: 'node-start', from_port: 'out', to_node: node(steps[0]), to_port: 'prompt', kind: 'Forward', interaction: 'OutputHandoff' },
      ...steps.slice(1).map((s, i) => ({
        id: `edge-${s.id}`, from_node: node(steps[i]), from_port: 'workspace', to_node: node(s), to_port: 'workspace', kind: 'Forward', interaction: 'OutputHandoff',
      })),
    ],
  };
}

/**
 * @param {{ api: (method: string, path: string, body?: unknown) => Promise<any>, work: string, seedRef: number, log: (...a: unknown[]) => void }} ctx
 * `api` throws on any answer that is not 2xx.
 */
export async function seed({ api, work, seedRef, log }) {
  writePlan(work, seedRef);
  identity(join(work, 'ws'));
  const disclaimer = await api('GET', '/api/disclaimer');
  if (disclaimer?.status?.status !== 'accepted') await api('POST', '/api/disclaimer/accept', { text_version: disclaimer?.disclaimer?.text_version });
  await api('POST', '/api/harnesses/refresh');
  // Six sessions hold or ask at once: room for all of them beside the cards of the last.
  await api('PATCH', '/api/settings', { concurrency: { global_max_workers: 12, local_model_max_workers: 1, per_harness_caps: {} } });

  const projects = {};
  for (const p of CONTENT.projects) {
    const dir = join(work, 'projects', p.key);
    rmSync(dir, { recursive: true, force: true });
    mkdirSync(dir, { recursive: true });
    git(dir, 'init', '-q', '-b', 'main');
    identity(dir);
    writeFileSync(join(dir, 'README.md'), p.readme);
    git(dir, 'add', '-A');
    git(dir, 'commit', '-q', '-m', 'init');
    projects[p.key] = await api('POST', '/api/projects', { name: p.name, description: p.description, root_path: dir });
  }

  // Agents come in as definition files with fixed ids: an agent's picture is drawn from its id.
  const tools = { read: true, edit: true, shell: false, web: false, library_item_ids: [] };
  const agentIds = {};
  for (const a of CONTENT.agents) {
    const made = await api('POST', '/api/agents/import', {
      schema_version: 1, agent_id: `agt_theme_${a.key}`, name: a.name, role: a.role, category: a.category, backing_kind: 'ConfigFile',
      harness_class: `${a.provider}Harness`, provider: a.provider, model: a.model, system_prompt: '', main_prompt: '{{brief}}',
      output_contract: a.output, tools, fallback_models: [], fallback_when_judging: false, capabilities: [], budgets: { timeout_secs: 3600 },
    });
    agentIds[a.key] = made.id;
  }
  for (const f of CONTENT.flows) await api('POST', '/api/flows/import', flowFile(f, agentIds));

  const sessions = {};
  for (const s of CONTENT.sessions) {
    const made = await api('POST', '/api/sessions', {
      project_id: projects[s.project].id, flow_id: s.flow, title: s.title, brief: s.brief,
      yolo_enabled: false, turns: [],
    });
    sessions[s.key] = made.id;
    // Each session is left where its screens need it: a turn running, its question asked, or its
    // cards in their columns.
    const step = CONTENT.flows.find((f) => f.id === s.flow).steps.findIndex((st) => st.id === s.running_step);
    const reached = s.cards
      ? (x) => x.status === 'NeedsYou' && s.cards.every((c) => x.cards?.find((k) => k.code === c.code)?.column === c.column)
      : s.asks ? (x) => x.status === 'NeedsYou' : (x) => x.turns?.[step]?.status === 'Running';
    log('session', s.key, await settle(api, made.id, reached));
  }
  return { projects, agentIds, sessions, flows: Object.fromEntries(CONTENT.flows.map((f) => [f.name, f.id])) };
}

/** Waits until the session has reached `reached` and then stops changing. */
async function settle(api, id, reached) {
  let last = '';
  let same = 0;
  for (let i = 0; i < 160; i += 1) {
    const s = await api('GET', `/api/sessions/${id}`);
    const now = `${s.status} [${(s.turns ?? []).map((t) => t.status).join(',')}] [${(s.cards ?? []).map((c) => `${c.code}:${c.column}`).join(',')}]`;
    same = now === last ? same + 1 : 0;
    last = now;
    if (reached(s) && same >= 3) return now;
    await sleep(250);
  }
  return `not reached: ${last}`;
}
