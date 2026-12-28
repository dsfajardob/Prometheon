// Deterministic fixture seeding for PLUGVIEW-03 (project, agent, inspector flow, session,
// plugin install/enablement, and theme pack installation via public daemon routes only).
import { execFileSync } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { basename, dirname, join, sep } from 'node:path';

export const STAND_IN = { name: 'Capture', email: 'capture@example.com' };
const CLIS = ['claude', 'codex', 'agy', 'pi', 'opencode'];
const NOT_INSTALLED = ['hermes'];

export const GALLERY_AGENT_ID = 'agt_themed_views_agent';
export const GALLERY_FLOW_ID = 'flw_themed_views';
export const GALLERY_NODE_ID = 'agent-gallery';

/** JSON helper for talking to the isolated capture daemon through its public routes. */
export function createDaemonApi(daemonUrl, origin) {
  return async function api(method, path, body) {
    const res = await fetch(`${daemonUrl}${path}`, {
      method,
      headers: { origin, 'content-type': 'application/json' },
      body: body === undefined ? undefined : JSON.stringify(body),
      signal: AbortSignal.timeout(60000),
    });
    const text = await res.text();
    if (!res.ok) throw Object.assign(new Error(`${method} ${path}: ${res.status} ${text.slice(0, 400)}`), { status: res.status });
    return text ? JSON.parse(text) : null;
  };
}

/** Checks whether a surface's declared data file currently has non-empty items via the read-only data route. */
export async function probeSurfaceNonEmpty(api, pluginId, projectId, surface) {
  if (!surface.data_file || surface.data_file.includes('{')) return false;
  const rel = surface.data_file.split('/').map(encodeURIComponent).join('/');
  try {
    const data = await api('GET', `/api/plugins/${encodeURIComponent(pluginId)}/data/${rel}?project_id=${encodeURIComponent(projectId)}`);
    if (!data || typeof data !== 'object') return false;
    switch (data.kind) {
      case 'table': return Array.isArray(data.rows) && data.rows.length > 0;
      case 'key_value': return Array.isArray(data.entries) && data.entries.length > 0;
      case 'cards': return Array.isArray(data.cards) && data.cards.length > 0;
      case 'text': return typeof data.text === 'string' && data.text.trim().length > 0;
      case 'diff': return Boolean((data.before && data.before.length > 0) || (data.after && data.after.length > 0));
      case 'trace': return Array.isArray(data.steps) && data.steps.length > 0;
      case 'graph': return Array.isArray(data.nodes) && data.nodes.length > 0;
      default: return true;
    }
  } catch {
    return false;
  }
}

function git(work, dir, ...args) {
  const env = { ...process.env, GIT_CONFIG_GLOBAL: join(work, 'gitconfig'), GIT_CONFIG_NOSYSTEM: '1' };
  execFileSync('git', ['-C', dir, ...args], { stdio: 'pipe', env });
}

/**
 * Ensures only fake CLIs are visible to the isolated daemon and writes a fast deterministic
 * fake-cli wrapper using the repo's `tests/fixtures/fake-cli-provider.mjs`.
 */
function ensureFakeClis(work, checkout) {
  if (!existsSync(join(work, 'gitconfig'))) {
    writeFileSync(join(work, 'gitconfig'), `[user]\n\tname = ${STAND_IN.name}\n\temail = ${STAND_IN.email}\n`);
  }
  const fakeProvider = join(checkout, 'tests/fixtures/fake-cli-provider.mjs');
  mkdirSync(join(work, 'bin'), { recursive: true });
  for (const cli of CLIS) {
    writeFileSync(
      join(work, 'bin', cli),
      `#!/bin/sh\nexport FAKE_CLI_PROVIDER="${cli}"\nexec "${process.execPath}" "${fakeProvider}" "$@"\n`,
      { mode: 0o755 },
    );
  }
  for (const cli of NOT_INSTALLED) {
    writeFileSync(join(work, 'bin', cli), '#!/bin/sh\nexit 1\n', { mode: 0o755 });
  }
}

function checkHarnesses(work, detections) {
  const bin = realpathSync(join(work, 'bin')) + sep;
  const found = detections.filter((d) => d.installed);
  const outside = found.filter((d) => !d.resolved_path || !realpathSync(d.resolved_path).startsWith(bin));
  if (outside.length > 0) {
    throw new Error(`Found real CLIs outside capture fakes: ${outside.map((d) => d.harness_id).join(', ')}`);
  }
  return found.map((d) => d.harness_id).sort();
}

/**
 * Builds the 1-step fixture flow used by both the fixture session (`session_view_section`)
 * and the flow editor run (`inspector_panel`).
 * @param {string} agentId
 */
export function buildThemedViewsFlow(agentId) {
  return {
    schema_version: 1,
    flow_id: GALLERY_FLOW_ID,
    sort_index: 95,
    name: 'Plugin Views Fixture Flow',
    description: 'Single-step deterministic flow for checking plugin inspector and session slots.',
    is_template: false,
    engine_class: 'TurnRoundFlowEngine',
    start_node: { node_id: 'node-start', label: 'Start', position: { x: 0, y: 200 } },
    end_node: { node_id: 'node-end', label: 'End', position: { x: 460, y: 200 } },
    rounds: [],
    inputs: [],
    loops: [],
    turns: [
      { id: 'step_gallery', order_index: 1, title: 'Gallery step', description: '', output_name: 'summary', output_kind: 'Text' },
    ],
    agents: [
      {
        node_id: GALLERY_NODE_ID,
        label: 'Gallery Agent',
        agent_id: agentId,
        output_kind: 'Text',
        turn_id: 'step_gallery',
        round_id: null,
        parent_loop_id: null,
        gate_role: null,
        consult_agent_names: null,
        output_globs: null,
        position: { x: 160, y: 182 },
      },
    ],
    connections: [
      { id: 'edge-gallery-start', from_node: 'node-start', from_port: 'out', to_node: GALLERY_NODE_ID, to_port: 'prompt', kind: 'Forward', interaction: 'OutputHandoff' },
    ],
  };
}

/**
 * When a theme directory is a Git repository (e.g. sibling `themes/<id>/` repos containing `.git/`,
 * `tools/`, `LICENSES/`, `test.sh`), stages only the manifest-declared pack files into `stageDir`
 * so the daemon's folder walker validates the real pack contents without counting repo metadata.
 */
export function stageThemePackIfGitRepo(folderPath, stageRoot) {
  if (!existsSync(join(folderPath, '.git'))) return folderPath;
  const manifestPath = join(folderPath, 'prometheon-theme.json');
  const manifest = JSON.parse(readFileSync(manifestPath, 'utf8'));
  const id = typeof manifest.id === 'string' && manifest.id.trim() ? manifest.id.trim() : basename(folderPath);
  const dest = join(stageRoot, id);
  rmSync(dest, { recursive: true, force: true });
  mkdirSync(dest, { recursive: true });

  const relFiles = ['prometheon-theme.json', manifest.theme ?? 'theme.json'];
  if (typeof manifest.icons === 'string' && manifest.icons) relFiles.push(manifest.icons);
  if (typeof manifest.vectors === 'string' && manifest.vectors) relFiles.push(manifest.vectors);
  if (typeof manifest.raw_css === 'string' && manifest.raw_css) relFiles.push(manifest.raw_css);
  for (const asset of manifest.assets ?? []) {
    if (typeof asset?.file === 'string' && asset.file) relFiles.push(asset.file);
  }
  const rootReal = realpathSync(folderPath);
  for (const rel of new Set(relFiles)) {
    const src = join(folderPath, rel);
    if (!existsSync(src)) continue;
    const srcReal = realpathSync(src);
    if (srcReal !== rootReal && !srcReal.startsWith(rootReal + sep)) {
      throw new Error(`Refusing theme file outside pack root: ${rel}`);
    }
    const target = join(dest, rel);
    mkdirSync(dirname(target), { recursive: true });
    copyFileSync(srcReal, target);
  }
  return dest;
}

/**
 * Installs a theme pack folder through the public `/api/themes/preview` + `/api/themes` routes.
 */
export async function installThemeFolder(api, folderPath, log, stageRoot = null) {
  const effectivePath = stageRoot ? stageThemePackIfGitRepo(folderPath, stageRoot) : folderPath;
  const source = { kind: 'folder', path: effectivePath };
  const preview = await api('POST', '/api/themes/preview', source);
  const manifest = preview.manifest ?? {};
  if (!preview.unchanged) {
    await api('POST', '/api/themes', {
      source,
      confirmed_notice_hash: preview.notice?.notice_hash ?? preview.notice_hash,
      replace: Boolean(preview.replaces_version),
    });
  }
  const id = manifest.id ?? basename(folderPath);
  log('installed theme', id, `(${preview.unchanged ? 'unchanged' : 'installed'})`);
  return id;
}

/**
 * Installs a plugin folder through the public `/api/plugins/preview` + `/api/plugins/install` routes,
 * turns it on at app and project scopes, and optionally invokes its seed action once.
 */
export async function installAndEnablePlugin({ api, pluginDir, project, seedAction, log }) {
  const source = { kind: 'local_folder', path: pluginDir };
  const preview = await api('POST', '/api/plugins/preview', source);
  if (preview.compatibility?.status !== 'compatible') {
    throw new Error(`Plugin ${pluginDir} is incompatible: ${JSON.stringify(preview.compatibility)}`);
  }
  const pluginId = preview.manifest?.plugin_id;
  if (!pluginId) throw new Error(`Plugin preview did not return manifest.plugin_id for ${pluginDir}`);

  const installBody = {
    source,
    approved_review_hash: preview.review_hash,
    expected_pin: preview.pin,
    ...(preview.notice?.notice_hash ? { confirmed_notice_hash: preview.notice.notice_hash } : {}),
  };
  await api('POST', '/api/plugins/install', installBody);
  log('installed plugin', pluginId, preview.manifest?.version ?? '');

  // Enable at app scope and project scope so every slot (app_page, project_section,
  // session_view_section, inspector_panel, agent_section) mounts the plugin's surfaces.
  await api('PUT', `/api/plugins/${encodeURIComponent(pluginId)}/enablement`, {
    scope: { kind: 'app' },
    enabled: true,
  });
  await api('PUT', `/api/plugins/${encodeURIComponent(pluginId)}/enablement`, {
    scope: { kind: 'project', workspace: project.root_path },
    enabled: true,
  });
  log('enabled plugin', pluginId, 'in app and project', project.id);

  const actionToRun = seedAction || (pluginId === 'view-gallery' ? 'seed_gallery' : null);
  if (actionToRun) {
    const res = await api('POST', `/api/plugins/${encodeURIComponent(pluginId)}/actions/${encodeURIComponent(actionToRun)}`, {
      project_id: project.id,
      arguments: {},
    });
    if (res?.outcome !== 'ok' || res?.is_error === true) {
      throw new Error(`Seed action "${actionToRun}" failed: ${JSON.stringify(res)}`);
    }
    log('ran seed action', actionToRun, '-> ok');
  }

  return { pluginId, manifest: preview.manifest };
}

/**
 * Seeds the fixture project, agent, flow, and session needed to render all five plugin slots.
 */
export async function seedThemedViewsWorkspace({ api, work, checkout, log }) {
  ensureFakeClis(work, checkout);

  const disclaimer = await api('GET', '/api/disclaimer');
  if (disclaimer?.status?.status !== 'accepted') {
    await api('POST', '/api/disclaimer/accept', { text_version: disclaimer?.disclaimer?.text_version });
  }
  await api('POST', '/api/harnesses/refresh');
  const harnesses = await api('GET', '/api/harnesses');
  const list = Array.isArray(harnesses) ? harnesses : (harnesses?.harnesses ?? []);
  log('fake CLIs ready:', checkHarnesses(work, list.map((h) => h.detection ?? h)).join(' '));

  // Fixture project (isolated git repository inside work folder).
  const projectDir = join(work, 'projects', 'gallery-ws');
  rmSync(projectDir, { recursive: true, force: true });
  mkdirSync(projectDir, { recursive: true });
  git(work, projectDir, 'init', '-q', '-b', 'main');
  git(work, projectDir, 'config', 'user.name', STAND_IN.name);
  git(work, projectDir, 'config', 'user.email', STAND_IN.email);
  writeFileSync(join(projectDir, 'README.md'), '# Plugin Views Fixture Workspace\n\nDeterministic stand-in workspace for themed plugin view verification.\n');
  git(work, projectDir, 'add', '-A');
  git(work, projectDir, 'commit', '-q', '-m', 'init');

  const project = await api('POST', '/api/projects', {
    name: 'Plugin Gallery Fixture',
    description: 'Deterministic fixture project exercising all five plugin slots.',
    root_path: projectDir,
  });

  // Fixture agent (global ConfigFile agent visible in project Agents tab).
  const agent = await api('POST', '/api/agents/import', {
    schema_version: 1,
    agent_id: GALLERY_AGENT_ID,
    name: 'Gallery Agent',
    role: 'Fixture agent for plugin view checks',
    category: 'Dev',
    backing_kind: 'ConfigFile',
    harness_class: 'ClaudeCodeHarness',
    provider: 'ClaudeCode',
    model: 'claude-sonnet-4-6',
    system_prompt: '',
    main_prompt: '{{brief}}',
    output_contract: { kind: 'any' },
    tools: { read: true, edit: false, shell: false, web: false, library_item_ids: [] },
    fallback_models: [],
    fallback_when_judging: false,
    capabilities: [],
    budgets: { timeout_secs: 120 },
  });

  // Fixture flow (1 step, 1 agent) for both session_view_section and inspector_panel.
  await api('POST', '/api/flows/import', buildThemedViewsFlow(agent.id));

  // Fixture session in the project (completes rapidly via fake-cli-provider).
  const session = await api('POST', '/api/sessions', {
    project_id: project.id,
    flow_id: GALLERY_FLOW_ID,
    title: 'Gallery Fixture Session',
    brief: 'Verify plugin views across themes and slots.',
    yolo_enabled: false,
    turns: [],
  });

  // Wait briefly for the fake session turn to settle so UI isn't mid-transition.
  const end = Date.now() + 25_000;
  while (Date.now() < end) {
    const cur = await api('GET', `/api/sessions/${session.id}`);
    if (cur?.status && cur.status !== 'Running') {
      log('fixture session settled:', session.id, cur.status);
      break;
    }
    await new Promise((r) => { setTimeout(r, 200); });
  }

  return {
    project,
    projectDir,
    agentId: agent.id,
    flowId: GALLERY_FLOW_ID,
    sessionId: session.id,
  };
}
