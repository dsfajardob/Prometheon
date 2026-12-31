// Seeds the isolated daemon of a capture with content.json, through the public API and fake CLIs
// only (KIT-01). `prepare` makes the projects, agents and flows; `seedSessions` then makes the
// sessions of one step (1: the four running sessions Home shows on 01, nothing waiting; 2: the
// rest). Every session is started after the one before it has reached its state, so the lists
// are in the same order on every run. Anything that does not reach its state throws.
import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join, sep } from 'node:path';
import { fileURLToPath } from 'node:url';

const HERE = dirname(fileURLToPath(import.meta.url));
export const CONTENT = JSON.parse(readFileSync(join(HERE, 'content.json'), 'utf8'));
/** The CLIs that run the fake; hermes is shown not installed, as in every proposal. */
const CLIS = ['claude', 'codex', 'agy', 'pi', 'opencode'];
const NOT_INSTALLED = ['hermes'];
export const STAND_IN = { name: 'Capture', email: 'capture@example.com' };
const sleep = (ms) => new Promise((resolve) => { setTimeout(resolve, ms); });

/** Git with the stand-in identity file and no system config, so nothing of the user's own Git setup reaches the seed. */
function git(work, dir, ...args) {
  const env = { ...process.env, GIT_CONFIG_GLOBAL: join(work, 'gitconfig'), GIT_CONFIG_NOSYSTEM: '1' };
  execFileSync('git', ['-C', dir, ...args], { stdio: 'pipe', env });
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
  // A chat reply is a run like any other; its prompt holds the person's message.
  const chatRules = CONTENT.sessions.filter((s) => s.chat).map((s) => ({ match: s.chat.message, does: 'finish', result: s.chat.reply, chat: true }));
  const windows = Object.fromEntries(Object.entries(CONTENT.plan_windows).map(([name, w]) => [
    name, { utilization: w.utilization, resetsAt: Math.round(seedRef / 1000) + w.resets_in_min * 60 },
  ]));
  const plan = {
    rules: [...chatRules, ...cardRules, ...planRules, ...CONTENT.rules],
    question: CONTENT.question,
    agy_usage: CONTENT.agy_usage.map(([group, label, left, min]) => `${group}\t${label}\t${left}\t${at(min)}\n`).join(''),
    plan_windows: windows,
    logs: { live_log: CONTENT.live_log, deploy_log: CONTENT.deploy_log },
    hold_ms: CONTENT.hold_minutes * 60_000,
  };
  const dir = join(work, 'theme-screens');
  mkdirSync(dir, { recursive: true });
  const file = join(dir, 'plan.json');
  writeFileSync(file, JSON.stringify(plan, null, 2));
  for (const cli of CLIS) {
    writeFileSync(join(work, 'bin', cli), `#!/bin/sh\nexport FAKE_CLI_PROVIDER="${cli}"\nexport THEME_SCREENS_PLAN="${file}"\nexec "${process.execPath}" "${join(HERE, 'fake-cli.mjs')}" "$@"\n`, { mode: 0o755 });
  }
  // Shadows any real one further down the PATH: its version probe fails, so the app shows it not installed and never runs it.
  for (const cli of NOT_INSTALLED) writeFileSync(join(work, 'bin', cli), '#!/bin/sh\necho "not installed in this capture" >&2\nexit 1\n', { mode: 0o755 });
}

/**
 * The flow file: Start, the steps side by side, End right after, so the editor's Fit shows the
 * cards as large as it can beside the palette. A step's frame reaches from 25 px left of its
 * agent's position to 242 px right of it; Start is 76 px wide; GAP is the room between them.
 */
const GAP = 32;
function flowFile(flow, agentIds) {
  const x = (i) => 101 + GAP + i * (267 + GAP);
  const steps = flow.steps;
  const node = (s) => `agent-${s.id}`;
  const last = steps[steps.length - 1];
  return {
    schema_version: 1, flow_id: flow.id, sort_index: 5, name: flow.name, description: flow.description,
    is_template: false, engine_class: 'TurnRoundFlowEngine',
    ...(flow.question_policy ? { question_policy: flow.question_policy } : {}),
    ...(flow.repeat ? { repeat: flow.repeat } : {}),
    start_node: { node_id: 'node-start', label: 'Start', position: { x: 0, y: 200 } },
    end_node: { node_id: 'node-end', label: 'End', position: { x: x(steps.length) - 25, y: 200 } },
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
      // A repeating flow draws its next round: the last step hands back to the first.
      ...(flow.next_round ? [{ id: 'edge-next-round', from_node: node(last), from_port: 'text', to_node: node(steps[0]), to_port: 'prompt', kind: 'Forward', interaction: 'NextRound' }] : []),
    ],
  };
}

/** Stops unless every CLI the app found is one of the capture's fakes, and those not faked are not found. */
function checkHarnesses(work, detections) {
  const bin = realpathSync(join(work, 'bin')) + sep;
  const found = detections.filter((d) => d.installed);
  const outside = found.filter((d) => !d.resolved_path || !realpathSync(d.resolved_path).startsWith(bin));
  if (outside.length > 0) throw new Error(`the app found CLIs outside the capture's fakes: ${outside.map((d) => d.harness_id).join(', ')}; stopping before any of them runs`);
  const stray = found.filter((d) => NOT_INSTALLED.includes(d.harness_id));
  if (stray.length > 0) throw new Error(`${stray.map((d) => d.harness_id).join(', ')} should show as not installed`);
  if (found.length !== CLIS.length) throw new Error(`the app found ${found.length} of the ${CLIS.length} fake CLIs among ${detections.length} it knows`);
  return found.map((d) => d.harness_id).sort();
}

/**
 * Projects, agents and flows, and the checks before any run: the fakes only, the stand-in identity.
 * @param {{ api: (method: string, path: string, body?: unknown) => Promise<any>, work: string, seedRef: number, log: (...a: unknown[]) => void }} ctx
 * `api` throws on any answer that is not 2xx.
 */
export async function prepare({ api, work, seedRef, log }) {
  if (!existsSync(join(work, 'gitconfig'))) writeFileSync(join(work, 'gitconfig'), `[user]\n\tname = ${STAND_IN.name}\n\temail = ${STAND_IN.email}\n`);
  writePlan(work, seedRef);
  const disclaimer = await api('GET', '/api/disclaimer');
  if (disclaimer?.status?.status !== 'accepted') await api('POST', '/api/disclaimer/accept', { text_version: disclaimer?.disclaimer?.text_version });
  const refreshed = await api('POST', '/api/harnesses/refresh');
  const harnesses = await api('GET', '/api/harnesses');
  const list = Array.isArray(harnesses) ? harnesses : (harnesses?.harnesses ?? refreshed?.harnesses ?? []);
  log('fake CLIs found', checkHarnesses(work, list.map((h) => h.detection ?? h)).join(' '));
  // The sessions hold or ask at once: room for all of them beside the cards of the last.
  await api('PATCH', '/api/settings', { concurrency: { global_max_workers: 12, local_model_max_workers: 1, per_harness_caps: {} } });

  const projects = {};
  for (const p of CONTENT.projects) {
    const dir = join(work, 'projects', p.key);
    rmSync(dir, { recursive: true, force: true });
    mkdirSync(dir, { recursive: true });
    git(work, dir, 'init', '-q', '-b', 'main');
    git(work, dir, 'config', 'user.name', STAND_IN.name);
    git(work, dir, 'config', 'user.email', STAND_IN.email);
    writeFileSync(join(dir, 'README.md'), p.readme);
    git(work, dir, 'add', '-A');
    git(work, dir, 'commit', '-q', '-m', 'init');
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
  return { projects, agentIds, sessions: {}, flows: Object.fromEntries(CONTENT.flows.map((f) => [f.name, f.id])) };
}

/**
 * Makes the sessions of `step` and leaves each where its screens need it; returns their states.
 * Step 3 is never part of the ten screens: `seed-step.mjs` asks for it (the sub-agent sessions).
 */
export async function seedSessions({ api, log }, base, step) {
  const states = {};
  for (const s of CONTENT.sessions.filter((x) => x.step === step)) {
    const made = await api('POST', '/api/sessions', {
      project_id: base.projects[s.project].id, flow_id: s.flow, title: s.title, brief: s.brief,
      yolo_enabled: false, turns: [],
    });
    base.sessions[s.key] = made.id;
    const at = CONTENT.flows.find((f) => f.id === s.flow).steps.findIndex((st) => st.id === s.running_step);
    const reached = s.cards
      ? (x) => x.status === 'NeedsYou' && s.cards.every((c) => x.cards?.find((k) => k.code === c.code)?.column === c.column)
      : s.asks ? (x) => x.status === 'NeedsYou' && x.turns?.[0]?.status !== 'Running'
        : s.done ? (x) => x.status === 'Completed'
          : (x) => x.status !== 'NeedsYou' && x.turns?.[at]?.status === 'Running';
    states[s.key] = await settle(api, `session ${s.key}`, () => api('GET', `/api/sessions/${made.id}`), reached, (x) =>
      `${x.status} [${(x.turns ?? []).map((t) => t.status).join(',')}] [${(x.cards ?? []).map((c) => `${c.code}:${c.column}`).join(',')}]`);
    log('session', s.key, states[s.key]);
    if (s.chat) {
      const chat = `cht_default_${made.id}`;
      await api('POST', `/api/chats/${chat}/messages`, { content: s.chat.message });
      const read = async () => { const r = await api('GET', `/api/chats/${chat}/messages`); return Array.isArray(r) ? r : (r?.messages ?? []); };
      states[`${s.key} chat`] = await settle(api, `the chat of ${s.key}`, read,
        (m) => m.some((x) => x.role === 'user') && m.some((x) => x.role !== 'user' && x.role !== 'system' && x.content === s.chat.reply),
        (m) => m.map((x) => `${x.role}:${x.content.length}`).join(','));
      log('chat', s.key, states[`${s.key} chat`]);
    }
  }
  return states;
}

/** Waits until `read()` has reached `reached` and then stops changing; throws when it never does. */
async function settle(api, label, read, reached, show) {
  let last = '';
  let same = 0;
  for (let i = 0; i < 240; i += 1) {
    const value = await read();
    const now = show(value);
    same = now === last ? same + 1 : 0;
    last = now;
    if (same >= 3 && reached(value)) return now;
    await sleep(250);
  }
  throw new Error(`${label} did not reach its state in 60 s: ${last}`);
}
