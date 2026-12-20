import { spawn } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { afterEach, describe, expect, it } from 'vitest';
import { createKnowledgeSession, scanWorkspaceFiles, validateNotesSubdir } from './graphCore.mjs';

const PLUGIN_DIR = path.dirname(fileURLToPath(import.meta.url));
const SERVER_PATH = path.join(PLUGIN_DIR, 'server.mjs');
const tempDirs: string[] = [];

function makeTempDir(prefix: string): string {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), prefix));
  tempDirs.push(dir);
  return dir;
}

function writeNote(root: string, relPath: string, content: string): void {
  const full = path.join(root, relPath);
  fs.mkdirSync(path.dirname(full), { recursive: true });
  fs.writeFileSync(full, content, 'utf8');
}

afterEach(() => {
  while (tempDirs.length > 0) {
    const dir = tempDirs.pop();
    if (dir && fs.existsSync(dir)) {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  }
});

function seedThreeHopWorkspace(): { workspaceRoot: string; pluginDataDir: string } {
  const workspaceRoot = makeTempDir('prometheon-knowledge-ws-');
  const pluginDataDir = path.join(workspaceRoot, '.prometheon', 'plugins', 'knowledge');

  writeNote(
    workspaceRoot,
    'Home.md',
    [
      '---',
      'title: Engineering Home',
      'tags: [index, engineering]',
      '---',
      '# Engineering Home',
      'Start at [[architecture/Billing Gateway|Billing Gateway]] or [[guides/Checkout FAQ]].',
    ].join('\n'),
  );

  writeNote(
    workspaceRoot,
    'guides/Checkout FAQ.md',
    [
      '# Checkout Refund & Timeout FAQ',
      'When a customer checkout refund appears delayed, inspect retry routing in [[architecture/Billing Gateway#Retries|Billing Gateway Retries]].',
      'Tagged under #support and #checkout.',
    ].join('\n'),
  );

  writeNote(
    workspaceRoot,
    'architecture/Billing Gateway.md',
    [
      '---',
      'title: Billing Gateway Service',
      'aliases:',
      '  - PayGate',
      'tags:',
      '  - payments',
      '  - architecture',
      '---',
      'Handles charge capture and upstream PSP webhooks.',
      'For settlement windows and idempotency rules, follow [Ledger Settlement Policy](../policies/Ledger Settlement.md).',
    ].join('\n'),
  );

  writeNote(
    workspaceRoot,
    'policies/Ledger Settlement.md',
    [
      '# Ledger Settlement Policy',
      'The authoritative settlement retry window is 72 hours with automatic idempotency key rotation every 6 hours.',
    ].join('\n'),
  );

  writeNote(
    workspaceRoot,
    '.prometheon/documents/project-spec.md',
    [
      '# Project Specification',
      'This spec mentions [[Home]] and [Billing](./architecture/Billing Gateway.md) but must remain a linkless context document.',
    ].join('\n'),
  );

  for (let i = 1; i <= 10; i++) {
    writeNote(workspaceRoot, `archive/Noise-${String(i).padStart(2, '0')}.md`, `# Noise Note ${i}\nShared keyword catalog-noise-entry ${i}.`);
  }

  return { workspaceRoot, pluginDataDir };
}

describe('knowledge plugin manifest, core traversal, budgets, and safety boundaries', () => {
  it('ships a valid v2 prometheon-plugin.json manifest and SKILL.md', () => {
    const manifestRaw = fs.readFileSync(path.join(PLUGIN_DIR, 'prometheon-plugin.json'), 'utf8');
    const manifest: unknown = JSON.parse(manifestRaw);
    expect(manifest).toMatchObject({
      schema_version: 2,
      plugin_id: 'knowledge',
      name: 'Knowledge',
      host_api: { min: 1, max: 1 },
      ui_module: 'knowledge',
      permissions: {
        runs: ['node'],
        reads_env: ['KNOWLEDGE_EMBEDDINGS_URL', 'KNOWLEDGE_EMBEDDINGS_MODEL', 'KNOWLEDGE_EMBEDDINGS_API_KEY', 'KNOWLEDGE_VECTOR_URL'],
        writes: ['.prometheon/plugins/knowledge', '.prometheon/plugins/knowledge/notes', '${brain_notes_dir}'],
        network_hosts: [],
        uses_grants: ['brain_write', 'knowledge_enabled'],
      },
      settings_schema: [
        { key: 'note_limit', scopes: ['app', 'project', 'agent'] },
        { key: 'token_budget', scopes: ['app', 'project', 'agent'] },
        { key: 'notes_subdir', scopes: ['project'] },
        { key: 'brain_notes_dir', field_type: 'string', default_value: '', permission: true, scopes: ['app', 'project'] },
        { key: 'ignore_globs', scopes: ['app', 'project'] },
        { key: 'max_files', scopes: ['app', 'project'] },
        { key: 'max_file_kb', scopes: ['app', 'project'] },
        { key: 'vector_store', field_type: 'enum', options: ['none', 'qdrant', 'chroma'], default_value: 'none', scopes: ['app', 'project'] },
        { key: 'embeddings_url_env', default_value: 'KNOWLEDGE_EMBEDDINGS_URL', scopes: ['app', 'project'] },
        { key: 'embeddings_model_env', default_value: 'KNOWLEDGE_EMBEDDINGS_MODEL', scopes: ['app', 'project'] },
        { key: 'embeddings_api_key_env', default_value: 'KNOWLEDGE_EMBEDDINGS_API_KEY', scopes: ['app', 'project'] },
        { key: 'vector_url_env', default_value: 'KNOWLEDGE_VECTOR_URL', scopes: ['app', 'project'] },
        { key: 'vector_inline_limit', field_type: 'integer', default_value: 64, min: 0, max: 1000, scopes: ['app', 'project'] },
      ],
      contributes: {
        data_globs: ['status.json', 'paths/*.json', 'index/*.json', 'vectors/*.json', 'brain/*.json', 'notes/*.json', 'checks/*.json'],
        actions: [
          { id: 'reindex', tool: 'knowledge_reindex' },
          { id: 'build_vector_index', tool: 'knowledge_build_vector_index' },
          { id: 'brain_undo', tool: 'brain_undo' },
          { id: 'brain_clear', tool: 'brain_clear' },
          { id: 'brain_undo_note', tool: 'brain_undo_note' },
          { id: 'keep_as_check', tool: 'keep_as_check' },
          { id: 'run_checks', tool: 'run_checks' },
        ],
        agents: ['definitions/agents/agt_knowledge_writer.json'],
        flows: ['definitions/flows/tpl_knowledge_notes.json'],
      },
      capabilities: ['mcp_tools', 'skill', 'inspector_trace'],
      env_names: ['KNOWLEDGE_EMBEDDINGS_URL', 'KNOWLEDGE_EMBEDDINGS_MODEL', 'KNOWLEDGE_EMBEDDINGS_API_KEY', 'KNOWLEDGE_VECTOR_URL'],
      skill_file: 'SKILL.md',
      inspector_trace: { label: 'Knowledge path', relative_glob: 'paths/*.json' },
    });
    const skillText = fs.readFileSync(path.join(PLUGIN_DIR, 'SKILL.md'), 'utf8');
    expect(skillText).toContain('brain_overview');
    expect(skillText).toContain('brain_search');
    expect(skillText).toContain('brain_open');
    expect(skillText).toContain('brain_neighbors');
  });

  it('traverses a 3-note chain where the answer sits 2 links away, enforcing note_limit and recording Knowledge Path', () => {
    const { workspaceRoot, pluginDataDir } = seedThreeHopWorkspace();
    const session = createKnowledgeSession({
      workspaceRoot,
      pluginDataDir,
      runId: 'run-3hop',
      settings: { note_limit: 3, notes_subdir: '.' },
    });

    const overview = session.overview();
    expect(overview.total_notes).toBe(15);
    expect(overview.total_links).toBe(4);
    expect(overview.index_notes.map((n: { id: string }) => n.id)).toContain('Home');
    const homeOverview = overview.index_notes.find((n: { id: string }) => n.id === 'Home');
    expect(homeOverview?.in_links).toBe(0);

    const cappedSearch = session.search({ query: 'catalog-noise-entry' });
    expect(cappedSearch.results.length).toBe(8);
    for (const hit of cappedSearch.results) {
      expect('content' in hit).toBe(false);
      expect('body' in hit).toBe(false);
      expect(typeof hit.excerpt).toBe('string');
    }

    const entrySearch = session.search({ query: 'checkout refund timeout' });
    expect(entrySearch.results[0]?.id).toBe('guides/Checkout FAQ');
    expect(entrySearch.results.map((r: { id: string }) => r.id)).not.toContain('policies/Ledger Settlement');

    const hood = session.neighbors({ note: 'guides/Checkout FAQ.md', depth: 2 });
    expect(hood.notes_left).toBe(3);
    expect(hood.hop_1.map((n: { id: string }) => n.id)).toEqual(['architecture/Billing Gateway', 'Home']);
    expect(hood.hop_2.map((n: { id: string }) => n.id)).toContain('policies/Ledger Settlement');

    const hop0 = session.open({ note: 'Checkout Refund & Timeout FAQ' });
    expect(hop0.id).toBe('guides/Checkout FAQ');
    expect(hop0.notes_left).toBe(2);
    expect(hop0.outgoing_links[0]).toMatchObject({
      target_id: 'architecture/Billing Gateway',
      label: 'Billing Gateway Retries',
    });
    expect(hop0.outgoing_links[0]?.line).toContain('[[architecture/Billing Gateway#Retries|Billing Gateway Retries]]');

    const reopenHop0 = session.open({ note: 'guides/Checkout FAQ.md' });
    expect(reopenHop0.reopened).toBe(true);
    expect(reopenHop0.notes_left).toBe(2);
    expect(reopenHop0.knowledge_path.length).toBe(1);

    const hop1 = session.open({ note: 'paygate' });
    expect(hop1.id).toBe('architecture/Billing Gateway');
    expect(hop1.notes_left).toBe(1);
    expect(hop1.backlinks.map((b: { source_id: string }) => b.source_id)).toEqual(['Home', 'guides/Checkout FAQ']);
    expect(hop1.knowledge_path[1]).toMatchObject({
      step: 2,
      note_id: 'architecture/Billing Gateway',
      via_note: 'guides/Checkout FAQ',
    });

    const hop2 = session.open({ note: 'policies/Ledger Settlement' });
    expect(hop2.notes_left).toBe(0);
    expect(hop2.content).toContain('72 hours');
    expect(hop2.knowledge_path[2]).toMatchObject({
      step: 3,
      note_id: 'policies/Ledger Settlement',
      via_note: 'architecture/Billing Gateway',
    });
    expect(hop2.knowledge_path[2]?.via_link).toContain('[Ledger Settlement Policy](../policies/Ledger Settlement.md)');

    const overBudget = session.open({ note: 'Home' });
    expect(overBudget.budget_exhausted).toBe(true);
    expect(overBudget.notes_left).toBe(0);
    expect('content' in overBudget).toBe(false);

    const freeReopenAtZero = session.open({ note: 'policies/Ledger Settlement.md' });
    expect(freeReopenAtZero.reopened).toBe(true);
    expect(freeReopenAtZero.content).toContain('72 hours');

    const savedTracePath = path.join(pluginDataDir, 'paths', 'run-3hop.json');
    expect(fs.existsSync(savedTracePath)).toBe(true);
    const savedTrace: unknown = JSON.parse(fs.readFileSync(savedTracePath, 'utf8'));
    expect(savedTrace).toMatchObject({
      schema_version: 1,
      plugin_id: 'knowledge',
      run_id: 'run-3hop',
      note_limit: 3,
      notes_opened: 3,
      notes_left: 0,
    });
  });

  it('reuses cached index.json until workspace signature changes mid-session and rejects escaping symlinks or unsafe notes_subdir', () => {
    const { workspaceRoot, pluginDataDir } = seedThreeHopWorkspace();
    const outsideDir = makeTempDir('prometheon-knowledge-outside-');
    writeNote(outsideDir, 'outside-secret.md', '# Outside Secret\nForbidden external token phrase.');
    fs.symlinkSync(path.join(outsideDir, 'outside-secret.md'), path.join(workspaceRoot, 'escaped-note.md'));

    const realRoot = fs.realpathSync(workspaceRoot);
    expect(() => validateNotesSubdir(realRoot, '../outside')).toThrow(/safe workspace-relative/);
    expect(() => validateNotesSubdir(realRoot, '/etc')).toThrow(/safe workspace-relative/);

    const scan = scanWorkspaceFiles(realRoot, '.');
    expect(scan.rejectedSymlinks).toContain('escaped-note.md');

    const session = createKnowledgeSession({ workspaceRoot, pluginDataDir, runId: 'run-sig' });
    session.overview();
    expect(session.getStats().rebuildCount).toBe(1);

    session.search({ query: 'settlement' });
    expect(session.getStats().rebuildCount).toBe(1);
    expect(session.search({ query: 'Forbidden external' }).results).toEqual([]);
    expect(session.open({ note: 'escaped-note' }).error).toBe('note_not_found');

    writeNote(workspaceRoot, 'guides/MidSession Runbook.md', '# MidSession Hotfix Runbook\nAdded mid-session with unique phrase aurora-failover.');
    const midSearch = session.search({ query: 'aurora-failover' });
    expect(session.getStats().rebuildCount).toBe(2);
    expect(midSearch.results[0]?.id).toBe('guides/MidSession Runbook');
  });
});

describe('knowledge MCP stdio server end-to-end (newline JSON-RPC and Content-Length framing)', () => {
  it('completes initialize -> tools/list -> tools/call over live child process stdio', async () => {
    const { workspaceRoot, pluginDataDir } = seedThreeHopWorkspace();
    const child = spawn(process.execPath, [SERVER_PATH], {
      env: {
        ...process.env,
        PROMETHEON_PLUGIN_ROOT: PLUGIN_DIR,
        PROMETHEON_WORKSPACE_ROOT: workspaceRoot,
        PROMETHEON_PLUGIN_DATA_DIR: pluginDataDir,
        PROMETHEON_RUN_ID: 'mcp-live-run',
        PROMETHEON_PLUGIN_SETTINGS_JSON: JSON.stringify({ note_limit: 4, notes_subdir: '.' }),
      },
      stdio: ['pipe', 'pipe', 'pipe'],
    });

    const responses = new Map<number, Record<string, unknown>>();
    let rawOut = Buffer.alloc(0);

    const pumpResponses = () => {
      while (rawOut.length > 0) {
        let lead = 0;
        while (lead < rawOut.length && (rawOut[lead] === 0x0d || rawOut[lead] === 0x0a)) lead += 1;
        if (lead > 0) rawOut = rawOut.subarray(lead);
        if (!rawOut.length) break;
        if (/^content-length:/i.test(rawOut.subarray(0, Math.min(rawOut.length, 20)).toString('ascii'))) {
          const sep = rawOut.indexOf('\r\n\r\n');
          if (sep === -1) break;
          const m = rawOut.subarray(0, sep).toString('ascii').match(/content-length:\s*(\d+)/i);
          const len = Number(m?.[1] ?? 0);
          if (rawOut.length < sep + 4 + len) break;
          const parsed: Record<string, unknown> = JSON.parse(rawOut.subarray(sep + 4, sep + 4 + len).toString('utf8'));
          rawOut = rawOut.subarray(sep + 4 + len);
          if (typeof parsed.id === 'number') responses.set(parsed.id, parsed);
        } else {
          const nl = rawOut.indexOf(0x0a);
          if (nl === -1) break;
          const line = rawOut.subarray(0, nl).toString('utf8').trim();
          rawOut = rawOut.subarray(nl + 1);
          if (line) {
            const parsed: Record<string, unknown> = JSON.parse(line);
            if (typeof parsed.id === 'number') responses.set(parsed.id, parsed);
          }
        }
      }
    };

    child.stdout.on('data', (chunk: Buffer) => {
      rawOut = Buffer.concat([rawOut, chunk]);
      pumpResponses();
    });

    const waitForId = (id: number): Promise<Record<string, unknown>> =>
      new Promise((resolve, reject) => {
        const deadline = setTimeout(() => reject(new Error(`Timed out waiting for JSON-RPC id=${id}`)), 4_000);
        const poll = () => {
          const hit = responses.get(id);
          if (hit) {
            clearTimeout(deadline);
            resolve(hit);
          } else {
            setTimeout(poll, 15);
          }
        };
        poll();
      });

    try {
      child.stdin.write(`${JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'initialize', params: { protocolVersion: '2024-11-05' } })}\n`);
      child.stdin.write(`${JSON.stringify({ jsonrpc: '2.0', method: 'notifications/initialized' })}\n`);
      const initRes = await waitForId(1);
      expect(initRes.result).toMatchObject({ protocolVersion: '2024-11-05', serverInfo: { name: 'prometheon-knowledge' } });

      child.stdin.write(`${JSON.stringify({ jsonrpc: '2.0', id: 2, method: 'tools/list', params: {} })}\n`);
      const listRes = await waitForId(2);
      expect(JSON.stringify(listRes.result)).toContain('brain_overview');
      expect(JSON.stringify(listRes.result)).toContain('brain_search');
      expect(JSON.stringify(listRes.result)).toContain('brain_open');
      expect(JSON.stringify(listRes.result)).toContain('brain_neighbors');

      child.stdin.write(
        `${JSON.stringify({ jsonrpc: '2.0', id: 3, method: 'tools/call', params: { name: 'brain_search', arguments: { query: 'checkout refund' } } })}\n`,
      );
      const searchRes = await waitForId(3);
      expect(JSON.stringify(searchRes.result)).toContain('guides/Checkout FAQ');

      const framedBody = JSON.stringify({
        jsonrpc: '2.0',
        id: 4,
        method: 'tools/call',
        params: { name: 'brain_open', arguments: { note: 'policies/Ledger Settlement.md' } },
      });
      child.stdin.write(`Content-Length: ${Buffer.byteLength(framedBody, 'utf8')}\r\n\r\n${framedBody}`);
      const openRes = await waitForId(4);
      expect(JSON.stringify(openRes.result)).toContain('72 hours');
      expect(fs.existsSync(path.join(pluginDataDir, 'paths', 'mcp-live-run.json'))).toBe(true);
    } finally {
      child.kill();
    }
  });
});

describe('knowledge plugin contributed Brain writer agent and optional closing-step flow template', () => {
  const asRecord = (value: unknown): Record<string, unknown> => {
    expect(typeof value === 'object' && value !== null && !Array.isArray(value)).toBe(true);
    return Object.assign({}, value);
  };

  it('loads and validates contributed agent and flow definitions with zero hardcoded ids in Rust or TS source', () => {
    const repoRoot = path.resolve(PLUGIN_DIR, '..', '..');
    const manifest = asRecord(JSON.parse(fs.readFileSync(path.join(PLUGIN_DIR, 'prometheon-plugin.json'), 'utf8')));
    const contributes = asRecord(manifest['contributes']);
    const contribAgents = Array.isArray(contributes['agents']) ? contributes['agents'].filter((x): x is string => typeof x === 'string') : [];
    const contribFlows = Array.isArray(contributes['flows']) ? contributes['flows'].filter((x): x is string => typeof x === 'string') : [];

    expect(contribAgents).toEqual(['definitions/agents/agt_knowledge_writer.json']);
    expect(contribFlows).toEqual(['definitions/flows/tpl_knowledge_notes.json']);

    const agentRel = contribAgents[0] ?? '';
    const agent = asRecord(JSON.parse(fs.readFileSync(path.join(PLUGIN_DIR, agentRel), 'utf8')));
    expect(agent['schema_version']).toBe(1);
    expect(agent['agent_id']).toBe('agt_knowledge_writer');
    expect(agent['backing_kind']).toBe('ConfigFile');
    expect(agent['harness_class']).toBe('ClaudeCodeHarness');
    expect(agent['brain_write']).toBe(false);
    const systemPrompt = typeof agent['system_prompt'] === 'string' ? agent['system_prompt'] : '';
    const mainPrompt = typeof agent['main_prompt'] === 'string' ? agent['main_prompt'] : '';
    const combinedPrompts = `${systemPrompt}\n${mainPrompt}`.toLowerCase();
    expect(combinedPrompts).toContain('brain_write');
    expect(combinedPrompts).toContain('what was built');
    expect(combinedPrompts).toContain('where');
    expect(combinedPrompts).toContain('decisions');
    expect(combinedPrompts).toContain('how to run and test');
    expect(combinedPrompts).toContain('update your own');
    expect(combinedPrompts).toContain('link to');
    expect(combinedPrompts).toContain('without touching');

    const flowRel = contribFlows[0] ?? '';
    const flow = asRecord(JSON.parse(fs.readFileSync(path.join(PLUGIN_DIR, flowRel), 'utf8')));
    expect(flow['schema_version']).toBe(1);
    expect(flow['flow_id']).toBe('tpl_knowledge_notes');
    expect(flow['is_template']).toBe(true);
    expect(flow['engine_class']).toBe('TurnRoundFlowEngine');
    const turns = Array.isArray(flow['turns']) ? flow['turns'].map((t) => asRecord(t)) : [];
    const orderedTurns = [...turns].sort((a, b) => Number(a['order_index'] ?? 0) - Number(b['order_index'] ?? 0));
    const lastTurn = orderedTurns[orderedTurns.length - 1];
    expect(lastTurn?.['optional']).toBe(true);
    const flowAgents = Array.isArray(flow['agents']) ? flow['agents'].map((a) => asRecord(a)) : [];
    const lastTurnAgents = flowAgents.filter((a) => a['turn_id'] === lastTurn?.['id']);
    expect(lastTurnAgents.map((a) => a['agent_id'])).toEqual(['agt_knowledge_writer']);

    const shippedFlowsDir = path.join(repoRoot, 'definitions', 'flows');
    for (const file of fs.readdirSync(shippedFlowsDir).filter((f) => f.endsWith('.json'))) {
      const content = fs.readFileSync(path.join(shippedFlowsDir, file), 'utf8');
      expect(content).not.toContain('agt_knowledge_writer');
      expect(content).not.toContain('tpl_knowledge_notes');
    }

    const walkSourceFiles = (dir: string, exts: string[]): string[] => {
      const out: string[] = [];
      for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
        if (entry.name === 'node_modules' || entry.name === 'target' || entry.name === 'dist') continue;
        const full = path.join(dir, entry.name);
        if (entry.isDirectory()) out.push(...walkSourceFiles(full, exts));
        else if (exts.some((ext) => entry.name.endsWith(ext))) out.push(full);
      }
      return out;
    };

    const sourceFiles = [
      ...walkSourceFiles(path.join(repoRoot, 'crates'), ['.rs']),
      ...walkSourceFiles(path.join(repoRoot, 'packages'), ['.ts', '.tsx']),
    ];
    for (const file of sourceFiles) {
      const content = fs.readFileSync(file, 'utf8');
      expect(content, `${file} must not hardcode agt_knowledge_writer`).not.toContain('agt_knowledge_writer');
      expect(content, `${file} must not hardcode tpl_knowledge_notes`).not.toContain('tpl_knowledge_notes');
    }
  });

  it('writes status.json with counts, gaps, notes and vector status on reindex', () => {
    const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'prometheon-know-status-'));
    tempDirs.push(tmp);
    const ws = path.join(tmp, 'ws');
    const dataDir = path.join(tmp, 'data');
    writeNote(ws, 'index.md', '# Index\n#hub\nSee [[linked]] and [[missing-note]].');
    writeNote(ws, 'linked.md', '# Linked\n#design\nMentions `src/app.ts`.');
    writeNote(ws, 'orphan.md', '# Orphan\nStandalone note.');
    const srcFile = path.join(ws, 'src', 'app.ts');
    fs.mkdirSync(path.dirname(srcFile), { recursive: true });
    fs.writeFileSync(srcFile, 'export const v = 1;\n', 'utf8');
    const future = new Date(Date.now() + 60_000);
    fs.utimesSync(srcFile, future, future);

    const session = createKnowledgeSession({ workspaceRoot: ws, pluginDataDir: dataDir, settings: { vector_store: 'qdrant' }, env: {} });
    session.reindex();
    const status = asRecord(JSON.parse(fs.readFileSync(path.join(dataDir, 'status.json'), 'utf8')));
    expect(status['notes_count']).toBe(3);
    expect(status['tags_count']).toBe(2);
    expect(status['mode']).toBe('graph_and_vectors');
    expect(status['vector_configured']).toBe(true);
    expect(asRecord(status['vector_status'])['ok']).toBe(false);
    expect(String(asRecord(status['vector_status'])['reason'])).toContain('KNOWLEDGE_EMBEDDINGS_URL');
    expect(status['unresolved_links']).toEqual([{ from_path: 'index.md', target: 'missing-note' }]);
    expect(status['orphan_notes']).toEqual([{ id: 'orphan', title: 'Orphan', path: 'orphan.md' }]);
    expect(Array.isArray(status['stale_notes']) ? status['stale_notes'] : []).toHaveLength(1);
    expect(Array.isArray(status['notes']) ? status['notes'] : []).toHaveLength(3);
  });
});
