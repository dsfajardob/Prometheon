// Fixture pack pairing builder and flow builders for KIT-02 reach & integrity checks.
import { cpSync, existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

/** All 8 pairings of `nav.model` × `node.card` required by KIT-02 / D-105. */
export const NAV_CARD_PAIRINGS = [
  { id: 'pairing-sidebar-standard', nav: 'sidebar', card: 'standard', baseFixture: 'extreme-topbar', toastCorner: 'bottom-left' },
  { id: 'pairing-sidebar-banner', nav: 'sidebar', card: 'banner', baseFixture: 'extreme-topbar', toastCorner: 'bottom-left' },
  { id: 'pairing-topbar-standard', nav: 'topbar', card: 'standard', baseFixture: 'extreme-topbar', toastCorner: 'bottom-right' },
  { id: 'extreme-topbar', nav: 'topbar', card: 'banner', staticFixture: true },
  { id: 'pairing-dock-standard', nav: 'dock', card: 'standard', baseFixture: 'extreme-dock' },
  { id: 'extreme-dock', nav: 'dock', card: 'banner', staticFixture: true },
  { id: 'pairing-rail-standard', nav: 'rail', card: 'standard', baseFixture: 'extreme-rail' },
  { id: 'extreme-rail', nav: 'rail', card: 'banner', staticFixture: true },
];

/** Minimal pure-slot packs built on `base` tokens for isolated same-boxes and port checks. */
export const ISOLATED_SLOT_PACKS = [
  {
    id: 'reach-banner-only',
    name: 'Reach Banner Only',
    description: 'Minimal pack toggling only node.card to banner for same-boxes width/height checks.',
    slots: { 'node.card': 'banner' },
  },
  {
    id: 'reach-foot-ports',
    name: 'Reach Foot Ports',
    description: 'Minimal pack toggling node.ports to foot with socket ports for pointer connect/delete checks.',
    slots: { 'node.ports': 'foot' },
    graph: { ports: { shape: 'socket', lit: 'edge' } },
  },
];

/**
 * Writes derived pairing packs and isolated slot packs into `destDir` so the driver can install
 * them through the public `/api/themes` routes without mutating repo fixtures.
 * @param {string} fixturesThemesDir Path to `tests/fixtures/themes`
 * @param {string} destDir Scratch directory under `<out>/work/pairings`
 * @returns {{ pairings: Array<{ id: string, nav: string, card: string, dir: string }>, isolated: Record<string, string> }}
 */
export function materializePairingPacks(fixturesThemesDir, destDir) {
  mkdirSync(destDir, { recursive: true });
  const pairings = [];
  for (const p of NAV_CARD_PAIRINGS) {
    if (p.staticFixture) {
      pairings.push({ id: p.id, nav: p.nav, card: p.card, dir: join(fixturesThemesDir, p.id) });
      continue;
    }
    const srcDir = join(fixturesThemesDir, p.baseFixture);
    const outDir = join(destDir, p.id);
    mkdirSync(outDir, { recursive: true });
    if (existsSync(join(srcDir, 'assets'))) {
      cpSync(join(srcDir, 'assets'), join(outDir, 'assets'), { recursive: true });
    }
    const manifest = JSON.parse(readFileSync(join(srcDir, 'prometheon-theme.json'), 'utf8'));
    const theme = JSON.parse(readFileSync(join(srcDir, 'theme.json'), 'utf8'));
    manifest.id = p.id;
    manifest.name = `Pairing ${p.nav} ${p.card}`;
    manifest.description = `Derived integrity pairing: nav.model=${p.nav}, node.card=${p.card}.`;
    theme.slots = {
      ...theme.slots,
      'nav.model': p.nav,
      'node.card': p.card,
      ...(p.toastCorner ? { 'toast.corner': p.toastCorner } : {}),
    };
    writeFileSync(join(outDir, 'prometheon-theme.json'), `${JSON.stringify(manifest, null, 2)}\n`);
    writeFileSync(join(outDir, 'theme.json'), `${JSON.stringify(theme, null, 2)}\n`);
    pairings.push({ id: p.id, nav: p.nav, card: p.card, dir: outDir });
  }

  const isolated = {};
  for (const spec of ISOLATED_SLOT_PACKS) {
    const outDir = join(destDir, spec.id);
    mkdirSync(outDir, { recursive: true });
    const touches = ['layout', ...(spec.graph ? ['graph'] : [])];
    const manifest = {
      schema_version: 1,
      id: spec.id,
      name: spec.name,
      description: spec.description,
      version: '1.0.0',
      author: 'Prometheon tests',
      core: { min: '0.1.0' },
      contract: 1,
      modes: ['light', 'dark'],
      theme: 'theme.json',
      touches,
      assets: [],
    };
    const theme = {
      slots: spec.slots,
      ...(spec.graph ? { graph: spec.graph } : {}),
    };
    writeFileSync(join(outDir, 'prometheon-theme.json'), `${JSON.stringify(manifest, null, 2)}\n`);
    writeFileSync(join(outDir, 'theme.json'), `${JSON.stringify(theme, null, 2)}\n`);
    isolated[spec.id] = outDir;
  }

  return { pairings, isolated };
}

/**
 * Builds a deterministic 2-agent flow for GRAPH-05 pointer connect / delete / redrag tests
 * under both `node.ports: sides` and `node.ports: foot`.
 * @param {string} agentId
 */
export function buildPortsFlow(agentId) {
  return {
    schema_version: 1,
    flow_id: 'flw_reach_ports',
    sort_index: 90,
    name: 'Reach Ports Check',
    description: 'Two-agent flow for pointer edge connect, delete, and redrag verification.',
    is_template: false,
    engine_class: 'TurnRoundFlowEngine',
    start_node: { node_id: 'node-start', label: 'Start', position: { x: 0, y: 200 } },
    end_node: { node_id: 'node-end', label: 'End', position: { x: 900, y: 200 } },
    rounds: [],
    inputs: [],
    loops: [],
    turns: [
      { id: 'step_ports', order_index: 1, title: 'Ports step', description: '', output_name: 'final', output_kind: 'Text' },
    ],
    agents: [
      {
        node_id: 'agent-left', label: 'Left Agent', agent_id: agentId, output_kind: 'Text',
        turn_id: 'step_ports', round_id: null, parent_loop_id: null, gate_role: null,
        consult_agent_names: null, output_globs: null, position: { x: 180, y: 180 },
      },
      {
        node_id: 'agent-right', label: 'Right Agent', agent_id: agentId, output_kind: 'Text',
        turn_id: 'step_ports', round_id: null, parent_loop_id: null, gate_role: null,
        consult_agent_names: null, output_globs: null, position: { x: 560, y: 180 },
      },
    ],
    connections: [
      { id: 'edge-ports-start', from_node: 'node-start', from_port: 'out', to_node: 'agent-left', to_port: 'prompt', kind: 'Forward', interaction: 'OutputHandoff' },
      { id: 'edge-ports-link', from_node: 'agent-left', from_port: 'workspace', to_node: 'agent-right', to_port: 'workspace', kind: 'Forward', interaction: 'OutputHandoff' },
    ],
  };
}

/**
 * Builds a deterministic acyclic flow with exactly 200 forward edges across 3 steps (30 agents)
 * for the GRAPH-08 browser 200-edge panning frame-time benchmark.
 * @param {string} agentId
 */
export function buildBench200Flow(agentId) {
  const stepCounts = [10, 10, 10];
  // Put all 30 agents in one Step so FlowCanvas renders all 200 intra-step edges directly (not collapsed into a macro spine).
  const turns = [
    { id: 'bench_step_1', order_index: 1, title: 'Benchmark 200', description: '', output_name: 'bench_out', output_kind: 'Text' },
  ];
  const agents = [];
  const stepNodes = [[], [], []];
  for (let s = 0; s < stepCounts.length; s += 1) {
    for (let i = 0; i < stepCounts[s]; i += 1) {
      const nodeId = `bench-s${s + 1}-n${i + 1}`;
      stepNodes[s].push(nodeId);
      agents.push({
        node_id: nodeId,
        label: `S${s + 1} Agent ${i + 1}`,
        agent_id: agentId,
        output_kind: 'Text',
        turn_id: 'bench_step_1',
        round_id: null,
        parent_loop_id: null,
        gate_role: null,
        consult_agent_names: null,
        output_globs: null,
        position: { x: 160 + s * 360, y: 60 + i * 165 },
      });
    }
  }
  const connections = [
    {
      id: 'bench-e-start-1',
      from_node: 'node-start',
      from_port: 'out',
      to_node: stepNodes[0][0],
      to_port: 'prompt',
      kind: 'Forward',
      interaction: 'OutputHandoff',
    },
  ];
  // 100 intra-step edges: Stage 1 (10) -> Stage 2 (10)
  for (let i = 0; i < 10; i += 1) {
    for (let j = 0; j < 10; j += 1) {
      connections.push({
        id: `bench-e-12-${i + 1}-${j + 1}`,
        from_node: stepNodes[0][i],
        from_port: 'workspace',
        to_node: stepNodes[1][j],
        to_port: 'workspace',
        kind: 'Forward',
        interaction: 'OutputHandoff',
      });
    }
  }
  // 100 intra-step edges: Stage 2 (10) -> Stage 3 (10) -> 200 rendered agent-to-agent edges
  for (let i = 0; i < 10; i += 1) {
    for (let j = 0; j < 10; j += 1) {
      connections.push({
        id: `bench-e-23-${i + 1}-${j + 1}`,
        from_node: stepNodes[1][i],
        from_port: 'workspace',
        to_node: stepNodes[2][j],
        to_port: 'workspace',
        kind: 'Forward',
        interaction: 'OutputHandoff',
      });
    }
  }
  return {
    schema_version: 1,
    flow_id: 'flw_reach_bench_200',
    sort_index: 91,
    name: 'Reach Bench 200',
    description: 'Deterministic 200-edge DAG for GRAPH-08 panning frame-time benchmark.',
    is_template: false,
    engine_class: 'TurnRoundFlowEngine',
    start_node: { node_id: 'node-start', label: 'Start', position: { x: 0, y: 800 } },
    end_node: { node_id: 'node-end', label: 'End', position: { x: 1280, y: 800 } },
    rounds: [],
    inputs: [],
    loops: [],
    turns,
    agents,
    connections,
  };
}
