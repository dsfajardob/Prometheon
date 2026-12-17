import fs from 'node:fs';

function parseArgs(argv) {
  let mcpConfig = null;
  let resumeId = null;
  let allowedTools = null;
  let prompt = '';
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--') {
      prompt = argv.slice(i + 1).join(' ');
      break;
    }
    if (arg === '--mcp-config' && i + 1 < argv.length) {
      mcpConfig = argv[i + 1];
      i += 1;
    } else if (arg === '--resume' && i + 1 < argv.length) {
      resumeId = argv[i + 1];
      i += 1;
    } else if ((arg === '--allowedTools' || arg === '--tools') && i + 1 < argv.length) {
      allowedTools = argv[i + 1];
      i += 1;
    } else if (arg === '--setting-sources' || arg === '--permission-mode' || arg === '--output-format' || arg === '--model' || arg === '--effort' || arg === '--system-prompt') {
      i += 1;
    }
  }
  return { mcpConfig, resumeId, allowedTools, prompt };
}

async function rpcViaSandboxBridge(bridgeDir, url, token, id, bodyStr) {
  const reqFile = `${bridgeDir}/req_${process.pid}_${id}.json`;
  const tmpFile = `${reqFile}.tmp`;
  const resFile = `${bridgeDir}/res_${process.pid}_${id}.json`;
  fs.writeFileSync(tmpFile, JSON.stringify({ url, token, body: bodyStr }));
  fs.renameSync(tmpFile, reqFile);
  const deadline = Date.now() + 10000;
  while (Date.now() < deadline) {
    if (fs.existsSync(resFile)) {
      const raw = fs.readFileSync(resFile, 'utf8');
      fs.unlinkSync(resFile);
      const parsed = JSON.parse(raw);
      if (parsed.status < 200 || parsed.status >= 300) {
        throw new Error(`MCP HTTP ${parsed.status}: ${parsed.text}`);
      }
      return JSON.parse(parsed.text);
    }
    await new Promise((r) => setTimeout(r, 5));
  }
  throw new Error(`Sandbox bridge timeout waiting for ${resFile}`);
}

async function rpc(url, token, id, method, params) {
  const bodyStr = JSON.stringify({ jsonrpc: '2.0', id, method, params });
  try {
    const res = await fetch(url, {
      method: 'POST',
      headers: {
        'Content-Type': 'application/json',
        Authorization: `Bearer ${token}`,
      },
      body: bodyStr,
    });
    if (!res.ok) {
      throw new Error(`MCP HTTP ${res.status}: ${await res.text()}`);
    }
    return res.json();
  } catch (err) {
    const bridgeDir = process.env.PROMETHEON_BUILDER_SANDBOX_BRIDGE_DIR;
    const isEperm = err?.cause?.code === 'EPERM' || err?.code === 'EPERM';
    if (bridgeDir && isEperm) {
      return rpcViaSandboxBridge(bridgeDir, url, token, id, bodyStr);
    }
    throw err;
  }
}

async function readPipedStdin() {
  if (process.stdin.isTTY) return '';
  const chunks = [];
  for await (const chunk of process.stdin) {
    chunks.push(typeof chunk === 'string' ? Buffer.from(chunk) : chunk);
  }
  return Buffer.concat(chunks).toString('utf8');
}

async function main() {
  const parsed = parseArgs(process.argv.slice(2));
  const { mcpConfig, resumeId, allowedTools } = parsed;
  const prompt = parsed.prompt || (await readPipedStdin());
  if (allowedTools !== null && allowedTools !== '') {
    throw new Error(`Expected local tools disabled, got --tools=${allowedTools}`);
  }
  if (!mcpConfig || !fs.existsSync(mcpConfig)) {
    throw new Error(`Missing --mcp-config file: ${mcpConfig}`);
  }
  const mcpDoc = JSON.parse(fs.readFileSync(mcpConfig, 'utf8'));
  if (!mcpDoc?.mcpServers?.prometheon_builder) {
    throw new Error('mcp.json missing prometheon_builder server');
  }
  const cwdEntries = fs.readdirSync(process.cwd());
  if (cwdEntries.length > 0) {
    throw new Error(`Expected empty disposable workdir, found: ${cwdEntries.join(',')}`);
  }

  const mcpUrl = process.env.PROMETHEON_BUILDER_MCP_URL;
  const token = process.env.PROMETHEON_BUILDER_TOKEN;
  if (!mcpUrl || !token) {
    throw new Error('Missing PROMETHEON_BUILDER_MCP_URL or PROMETHEON_BUILDER_TOKEN');
  }

  const initRes = await rpc(mcpUrl, token, 1, 'initialize', { protocolVersion: '2024-11-05' });
  if (initRes.error) throw new Error(`initialize failed: ${JSON.stringify(initRes.error)}`);

  const listRes = await rpc(mcpUrl, token, 2, 'tools/list', {});
  if (!Array.isArray(listRes?.result?.tools)) {
    throw new Error('tools/list did not return tools array');
  }

  let nextId = 3;
  const notes = [];
  if (prompt.includes('edited the draft by hand')) {
    notes.push('ACK_EDITED_BY_HAND');
    const readRes = await rpc(mcpUrl, token, nextId++, 'tools/call', {
      name: 'read_draft',
      arguments: {},
    });
    const draftObj = readRes?.result?.structuredContent?.draft;
    const count = draftObj?.current?.agents?.length ?? 0;
    notes.push(`DRAFT_AGENTS=${count}`);
  }
  if (resumeId) {
    notes.push(`RESUMED=${resumeId}`);
  }

  for (const line of prompt.split('\n')) {
    const trimmed = line.trim();
    if (!trimmed.startsWith('MCP_TOOL:')) continue;
    const rest = trimmed.slice('MCP_TOOL:'.length);
    const sep = rest.indexOf(':');
    if (sep <= 0) continue;
    const toolName = rest.slice(0, sep);
    const args = JSON.parse(rest.slice(sep + 1));
    const callRes = await rpc(mcpUrl, token, nextId++, 'tools/call', {
      name: toolName,
      arguments: args,
    });
    if (callRes.error) {
      throw new Error(`tools/call ${toolName} rpc error: ${JSON.stringify(callRes.error)}`);
    }
    if (callRes?.result?.isError) {
      notes.push(`TOOL_ERR:${toolName}`);
    } else {
      notes.push(`TOOL_OK:${toolName}`);
    }
  }

  if (process.env.FAKE_BUILDER_RECORD_TOKEN_FILE) {
    fs.writeFileSync(
      process.env.FAKE_BUILDER_RECORD_TOKEN_FILE,
      JSON.stringify({ mcpUrl, token, cwd: process.cwd(), mcpConfig }),
    );
  }

  const out = {
    type: 'result',
    session_id: resumeId ?? 'fake-builder-conv-1',
    usage: { input_tokens: 120, output_tokens: 45 },
    total_cost_usd: 0.002,
    result: notes.length > 0 ? notes.join(' ') : 'Builder turn complete.',
  };
  process.stdout.write(`${JSON.stringify(out)}\n`);
}

main().catch((err) => {
  process.stderr.write(`${err instanceof Error ? err.stack : String(err)}\n`);
  process.exit(1);
});
