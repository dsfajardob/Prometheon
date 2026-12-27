#!/usr/bin/env node
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const SCRIPT_DIR = path.dirname(fileURLToPath(import.meta.url));
const COMMAND_OUTPUT_DIR = path.join(SCRIPT_DIR, 'command-output');

const DEFAULT_VERSIONS = {
  claude: 'claude 2.1.0-fake',
  codex: 'codex 0.114.0-fake',
  agy: 'agy 1.2.0-fake',
  pi: 'pi 0.48.0-fake',
  hermes: 'hermes 0.9.0-fake',
  opencode: 'opencode 1.0.0-fake',
};

function parseNonNegativeInt(raw, fallback) {
  const parsed = Number.parseInt(String(raw ?? ''), 10);
  return Number.isFinite(parsed) && parsed >= 0 ? parsed : fallback;
}

function parseSignedInt(raw, fallback) {
  const parsed = Number.parseInt(String(raw ?? ''), 10);
  return Number.isFinite(parsed) ? parsed : fallback;
}

function sleep(ms) {
  return new Promise((resolve) => {
    setTimeout(resolve, ms);
  });
}

function inferProviderFromArgv1() {
  const scriptName = path.basename(process.argv[1] || '', path.extname(process.argv[1] || ''));
  if (Object.prototype.hasOwnProperty.call(DEFAULT_VERSIONS, scriptName)) {
    return scriptName;
  }
  return null;
}

function parseArgs(argv) {
  const envSleepMs =
    process.env.FAKE_CLI_SLEEP_MS !== undefined
      ? parseNonNegativeInt(process.env.FAKE_CLI_SLEEP_MS, 0)
      : null;
  const envExitCode =
    process.env.FAKE_CLI_EXIT_CODE !== undefined
      ? parseSignedInt(process.env.FAKE_CLI_EXIT_CODE, 0)
      : null;

  /** @type {{
    provider: string;
    showVersion: boolean;
    fakeVersion: string | null;
    versionToStderr: boolean;
    sleepMs: number | null;
    exitCode: number | null;
    model: string | null;
    effort: string | null;
    systemPrompt: string | null;
    prompt: string | null;
    positionals: string[];
    subcommand: string | null;
    deliverable: string;
    deliverableContent: string | null;
    noDeliverable: boolean;
    tokensIn: number;
    tokensOut: number;
    quotaExhausted: boolean;
    streamFixture: string | null;
    streamScript: string | null;
    unknownEvents: string[];
    isPrintMode: boolean;
    outputFormat: string | null;
    verbose: boolean;
    mcpFail: string | null;
    resumeSession: string | null;
    forkSession: boolean;
    startedFile: string | null;
    resultText: string | null;
    replay: string | null;
  }} */
  const opts = {
    provider: process.env.FAKE_CLI_PROVIDER || inferProviderFromArgv1() || 'claude',
    showVersion: false,
    fakeVersion: process.env.FAKE_CLI_VERSION ?? null,
    versionToStderr: process.env.FAKE_CLI_VERSION_STDERR === '1',
    sleepMs: envSleepMs,
    exitCode: envExitCode,
    model: null,
    effort: null,
    systemPrompt: null,
    prompt: null,
    positionals: [],
    subcommand: null,
    deliverable: process.env.FAKE_CLI_DELIVERABLE || 'agent-output.md',
    deliverableContent: process.env.FAKE_CLI_DELIVERABLE_CONTENT ?? null,
    noDeliverable: process.env.FAKE_CLI_NO_DELIVERABLE === '1',
    tokensIn: parseNonNegativeInt(process.env.FAKE_CLI_TOKENS_IN, 120),
    tokensOut: parseNonNegativeInt(process.env.FAKE_CLI_TOKENS_OUT, 45),
    quotaExhausted: process.env.FAKE_CLI_QUOTA_EXHAUSTED === '1',
    streamFixture: process.env.FAKE_CLI_STREAM_FIXTURE ?? null,
    streamScript: process.env.FAKE_CLI_STREAM_SCRIPT ?? null,
    unknownEvents: process.env.FAKE_CLI_UNKNOWN_EVENTS
      ? process.env.FAKE_CLI_UNKNOWN_EVENTS.split(',').filter(Boolean)
      : [],
    isPrintMode: false,
    outputFormat: null,
    verbose: false,
    mcpFail: process.env.FAKE_CLI_MCP_FAIL ?? null,
    resumeSession: null,
    forkSession: false,
    startedFile: process.env.FAKE_CLI_STARTED_FILE ?? null,
    resultText: process.env.FAKE_CLI_RESULT_TEXT ?? null,
    replay: null,
    // MCP `tools/call` params (`[{"name", "arguments"}]`) sent, one after the other, to the
    // run's tool URL with its ticket before the CLI answers, as a CLI's tool bridge sends them.
    toolCalls: JSON.parse(process.env.FAKE_CLI_TOOL_CALLS ?? '[]'),
    // Optional `ask_user` asking payload (`{"questions": [...]}` or `[...]`), sent either via
    // HTTP (`FAKE_CLI_ASK_USER_TRANSPORT=http`, default) or via `prometheon-tool ask-user` on
    // `PATH` (`FAKE_CLI_ASK_USER_TRANSPORT=helper`), repeated `FAKE_CLI_ASK_USER_REPEAT` times,
    // and exiting cleanly without a deliverable by default.
    askUserJson: process.env.FAKE_CLI_ASK_USER_JSON ?? null,
    askUserTransport: process.env.FAKE_CLI_ASK_USER_TRANSPORT || 'http',
    askUserRepeat: Math.max(1, parseNonNegativeInt(process.env.FAKE_CLI_ASK_USER_REPEAT, 1)),
    askUserResultFile: process.env.FAKE_CLI_ASK_USER_RESULT_FILE ?? null,
    preAskFile: process.env.FAKE_CLI_PRE_ASK_FILE ?? null,
    preAskContent: process.env.FAKE_CLI_PRE_ASK_CONTENT ?? null,
    autoAnswerMode: process.env.FAKE_CLI_AUTO_ANSWER_MODE ?? null,
    autoAnswerSpec: process.env.FAKE_CLI_AUTO_ANSWER_SPEC ?? null,
    autoAnswerFenced: process.env.FAKE_CLI_AUTO_ANSWER_FENCED === '1',
  };

  let i = 0;
  while (i < argv.length) {
    const token = argv[i];

    if (token === '--') {
      opts.positionals.push(...argv.slice(i + 1));
      break;
    }

    if (!token.startsWith('-')) {
      if (
        opts.subcommand === null &&
        opts.positionals.length === 0 &&
        (token === 'exec' || token === 'chat' || token === 'run')
      ) {
        opts.subcommand = token;
      } else {
        opts.positionals.push(token);
      }
      i += 1;
      continue;
    }

    const eqIndex = token.indexOf('=');
    const flag = eqIndex >= 0 ? token.slice(0, eqIndex) : token;
    const inlineValue = eqIndex >= 0 ? token.slice(eqIndex + 1) : null;

    const takeValue = () => {
      if (inlineValue !== null) {
        return inlineValue;
      }
      if (i + 1 < argv.length) {
        i += 1;
        return argv[i];
      }
      return '';
    };

    switch (flag) {
      case '--version':
      case '-V': {
        opts.showVersion = true;
        break;
      }
      case '--provider': {
        opts.provider = takeValue();
        break;
      }
      case '--fake-version': {
        opts.fakeVersion = takeValue();
        break;
      }
      case '--version-stderr': {
        opts.versionToStderr = true;
        break;
      }
      case '--sleep-ms': {
        opts.sleepMs = parseNonNegativeInt(takeValue(), 0);
        break;
      }
      case '--exit-code': {
        opts.exitCode = parseSignedInt(takeValue(), 0);
        break;
      }
      case '--model':
      case '-m': {
        opts.model = takeValue();
        break;
      }
      case '--effort':
      case '--thinking': {
        opts.effort = takeValue();
        break;
      }
      case '-c': {
        const kv = takeValue();
        const effortMatch = kv.match(/^model_reasoning_effort=["']?([^"']+)["']?$/);
        if (effortMatch) {
          opts.effort = effortMatch[1];
        }
        break;
      }
      case '--system-prompt':
      case '--append-system-prompt': {
        opts.systemPrompt = takeValue();
        break;
      }
      case '--prompt':
      case '--query':
      case '-q': {
        opts.prompt = takeValue();
        break;
      }
      case '--output-format': {
        opts.outputFormat = takeValue();
        break;
      }
      case '--verbose': {
        opts.verbose = true;
        break;
      }
      case '--resume':
      case '--session': {
        opts.resumeSession = takeValue();
        break;
      }
      case '--fork': {
        opts.resumeSession = takeValue();
        opts.forkSession = true;
        break;
      }
      case '--format':
      case '--disable':
      case '--setting-sources':
      case '--permission-mode':
      case '--tools':
      case '--allowedTools':
      case '--allowed-tools':
      case '--mode':
      case '--session-dir':
      case '--exclude-tools':
      case '--sandbox':
      case '--mcp-config':
      case '--extension': {
        takeValue();
        break;
      }
      case '--fork-session': {
        opts.forkSession = true;
        break;
      }
      case '--strict-mcp-config':
      case '--disable-slash-commands':
      case '--no-mcp':
      case '--no-session':
      case '--no-tools':
      case '--no-skills':
      case '--no-prompt-templates':
      case '--no-context-files': {
        break;
      }
      case '--deliverable': {
        opts.deliverable = takeValue();
        break;
      }
      case '--deliverable-content': {
        opts.deliverableContent = takeValue();
        break;
      }
      case '--no-deliverable': {
        opts.noDeliverable = true;
        break;
      }
      case '--tokens-in': {
        opts.tokensIn = parseNonNegativeInt(takeValue(), 0);
        break;
      }
      case '--tokens-out': {
        opts.tokensOut = parseNonNegativeInt(takeValue(), 0);
        break;
      }
      case '--quota-exhausted': {
        opts.quotaExhausted = true;
        break;
      }
      case '--unknown-event': {
        const kind = takeValue();
        if (kind) {
          opts.unknownEvents.push(kind);
        }
        break;
      }
      case '--mcp-fail': {
        opts.mcpFail = takeValue();
        break;
      }
      case '--started-file': {
        opts.startedFile = takeValue();
        break;
      }
      case '--result-text': {
        opts.resultText = takeValue();
        break;
      }
      case '--ask-user-json': {
        opts.askUserJson = takeValue();
        break;
      }
      case '--ask-user-helper': {
        opts.askUserTransport = 'helper';
        break;
      }
      case '--ask-user-result-file': {
        opts.askUserResultFile = takeValue();
        break;
      }
      case '--stream-fixture': {
        opts.streamFixture = takeValue();
        break;
      }
      case '--replay': {
        opts.replay = takeValue();
        break;
      }
      case '--stream-script': {
        opts.streamScript = takeValue();
        break;
      }
      case '--print':
      case '-p': {
        opts.isPrintMode = true;
        break;
      }
      case '--json': {
        break;
      }
      default: {
        break;
      }
    }

    i += 1;
  }

  if (opts.prompt === null && opts.positionals.length > 0) {
    opts.prompt = opts.positionals.join(' ');
  }

  return opts;
}

function writeStream(stream, text) {
  return new Promise((resolve) => {
    stream.write(text, () => resolve());
  });
}

function writeStdout(text) {
  return writeStream(process.stdout, text);
}

/**
 * Calls one tool of the app on its MCP endpoint with this run's ticket, both read from the
 * environment as a real CLI's MCP client gets them. A call that is not answered, or answered
 * with a tool error, ends this run with that reply.
 */
async function callTool(name, args) {
  const url = process.env.PROMETHEON_TOOL_URL;
  const ticket = process.env.PROMETHEON_RUN_TICKET;
  if (!url || !ticket) {
    throw new Error(`${name}: this run has no tool endpoint`);
  }
  const response = await fetch(url, {
    method: 'POST',
    headers: { authorization: `Bearer ${ticket}`, 'content-type': 'application/json' },
    body: JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'tools/call', params: { name, arguments: args } }),
    signal: AbortSignal.timeout(10_000),
  });
  const text = await response.text();
  let body = null;
  try {
    body = JSON.parse(text);
  } catch {
    body = null;
  }
  if (!response.ok || body?.result?.isError !== false) {
    throw new Error(`${name}: ${response.status} ${text}`);
  }
}

/**
 * Plays a stream fixture line by line. A line `{"fake_cli":{...}}` is an action instead of
 * output, so a test can shape a live run: `pid_file` writes this process's pid there,
 * `sleep_ms` waits, `write` / `write_stderr` write exact text without adding a newline,
 * `append_file` + `line` appends one line to a file (a CLI's own session record),
 * `wait_for_file` (+ `timeout_ms`) waits until the test creates that file, and
 * `mcp_call` + `arguments` calls that tool of the app (see `callTool`).
 */
async function playStreamScript(content) {
  for (const line of content.split('\n')) {
    if (line.trim() === '') {
      continue;
    }
    let action = null;
    try {
      action = JSON.parse(line).fake_cli ?? null;
    } catch {
      action = null;
    }
    if (action === null) {
      await writeStdout(`${line}\n`);
    } else if (action.write !== undefined) {
      await writeStream(process.stdout, String(action.write));
    } else if (action.write_stderr !== undefined) {
      await writeStream(process.stderr, String(action.write_stderr));
    } else if (action.pid_file) {
      fs.writeFileSync(`${action.pid_file}.tmp`, `${process.pid}\n`);
      fs.renameSync(`${action.pid_file}.tmp`, action.pid_file);
    } else if (action.sleep_ms !== undefined) {
      await sleep(parseNonNegativeInt(action.sleep_ms, 0));
    } else if (action.append_file) {
      fs.mkdirSync(path.dirname(action.append_file), { recursive: true });
      fs.appendFileSync(action.append_file, `${action.line ?? ''}\n`);
    } else if (action.mcp_call) {
      await callTool(action.mcp_call, action.arguments ?? {});
    } else if (action.wait_for_file) {
      const deadline = Date.now() + parseNonNegativeInt(action.timeout_ms, 10_000);
      while (!fs.existsSync(action.wait_for_file) && Date.now() < deadline) {
        await sleep(20);
      }
    }
  }
}

async function readPipedStdin() {
  if (process.stdin.isTTY) {
    return '';
  }
  const chunks = [];
  for await (const chunk of process.stdin) {
    chunks.push(typeof chunk === 'string' ? Buffer.from(chunk) : chunk);
  }
  return Buffer.concat(chunks).toString('utf8');
}

// A 1x1 PNG. `write-png` appends its `mark`, so two marks make two different files.
const SMALL_PNG = Buffer.from(
  'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==',
  'base64',
);

// FAKE_CLI_HELPER_CALLS_FILE names a JSON file of [command, arguments] pairs: each is called through
// the `prometheon-tool` helper on PATH, as an agent would, and what it answered is appended to
// `<file>.out` as one JSON line per run: [{ command, code, out }, ...]. The pair
// ["write-png", { path, mark }] instead writes a small PNG at `path` in the working folder, as
// an agent's own code would; ["write-file", { path, text | hex | size | link }] writes the text,
// the bytes in hex, `size` zero bytes, or a link to `link`.
function callToolsThroughHelper() {
  const file = process.env.FAKE_CLI_HELPER_CALLS_FILE;
  if (!file || !fs.existsSync(file)) {
    return;
  }
  const calls = JSON.parse(fs.readFileSync(file, 'utf8'));
  const answers = calls.map(([command, args]) => {
    if (command === 'write-png') {
      fs.mkdirSync(path.dirname(args.path), { recursive: true });
      fs.writeFileSync(args.path, Buffer.concat([SMALL_PNG, Buffer.from(String(args.mark ?? ''))]));
      return { command, code: 0, out: 'written' };
    }
    if (command === 'write-file') {
      fs.mkdirSync(path.dirname(args.path), { recursive: true });
      fs.rmSync(args.path, { force: true });
      if (args.link !== undefined) {
        fs.symlinkSync(args.link, args.path);
      } else if (args.hex !== undefined) {
        fs.writeFileSync(args.path, Buffer.from(args.hex, 'hex'));
      } else {
        fs.writeFileSync(args.path, args.size !== undefined ? Buffer.alloc(args.size) : String(args.text ?? ''));
      }
      return { command, code: 0, out: 'written' };
    }
    const run = spawnSync('prometheon-tool', [command, JSON.stringify(args ?? {})], {
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'pipe'],
      timeout: 20_000,
    });
    return { command, code: run.status, out: `${run.stdout ?? ''}${run.stderr ?? ''}`.trim() };
  });
  fs.appendFileSync(`${file}.out`, `${JSON.stringify(answers)}\n`);
}

async function main() {
  const opts = parseArgs(process.argv.slice(2));

  if (opts.startedFile && !opts.showVersion) {
    fs.mkdirSync(path.dirname(opts.startedFile), { recursive: true });
    fs.writeFileSync(opts.startedFile, `${process.pid}\n`, 'utf8');
  }

  if (opts.sleepMs !== null && opts.sleepMs > 0) {
    await sleep(opts.sleepMs);
  }

  // Claude Code refuses this combination; mirror it so a builder dropping
  // `--verbose` fails the tests instead of every real run.
  if (opts.isPrintMode && opts.outputFormat === 'stream-json' && !opts.verbose) {
    process.stderr.write(
      'Error: When using --print, --output-format=stream-json requires --verbose\n',
    );
    process.exitCode = 1;
    return;
  }

  if (opts.showVersion) {
    if (opts.exitCode !== null && opts.exitCode !== 0) {
      process.stderr.write(`${opts.provider}: fake version probe failure\n`);
      process.exitCode = opts.exitCode;
      return;
    }

    const versionLine =
      opts.fakeVersion ??
      DEFAULT_VERSIONS[opts.provider] ??
      `${opts.provider} 1.0.0-fake`;
    if (opts.versionToStderr) {
      process.stderr.write(`${versionLine}\n`);
    } else {
      process.stdout.write(`${versionLine}\n`);
    }
    process.exitCode = opts.exitCode ?? 0;
    return;
  }

  // `--replay <case>` prints a recorded case of tests/fixtures/recordings/ as the CLI printed it:
  // `<case>.stdout` on stdout, then `<case>.stderr` (when there is one) on stderr. Nothing else.
  if (opts.replay) {
    await writeStdout(fs.readFileSync(`${opts.replay}.stdout`, 'utf8'));
    if (fs.existsSync(`${opts.replay}.stderr`)) {
      await writeStream(process.stderr, fs.readFileSync(`${opts.replay}.stderr`, 'utf8'));
    }
    process.exitCode = opts.exitCode ?? 0;
    return;
  }

  if (
    !opts.isPrintMode &&
    opts.subcommand === null &&
    opts.positionals.length > 0 &&
    /^[a-z0-9-]+$/.test(opts.positionals[0])
  ) {
    const cmdName = opts.positionals[0];
    const fixtureFile = path.join(
      COMMAND_OUTPUT_DIR,
      `${opts.provider}-${cmdName}.txt`,
    );
    if (fs.existsSync(fixtureFile)) {
      process.stdout.write(fs.readFileSync(fixtureFile, 'utf8'));
    } else {
      process.stdout.write(`${opts.provider} ${opts.positionals.join(' ')}\n`);
    }
    process.exitCode = opts.exitCode ?? 0;
    return;
  }

  if (opts.prompt === null && opts.isPrintMode) {
    const piped = await readPipedStdin();
    if (piped.length > 0) {
      opts.prompt = piped;
    }
  }

  if (opts.autoAnswerMode || opts.autoAnswerSpec) {
    opts.noDeliverable = true;
    const src = opts.prompt ?? '';
    const ids = [...src.matchAll(/\(question_id:\s*(qst_[A-Za-z0-9_-]+)\)/g)].map((m) => m[1]);
    if (opts.autoAnswerMode === 'error') {
      process.stderr.write('fake auto-answer responder failed\n');
      process.exitCode = opts.exitCode && opts.exitCode !== 0 ? opts.exitCode : 1;
      return;
    }
    if (opts.autoAnswerMode === 'unparseable') {
      opts.resultText = 'I am unable to provide structured JSON answers right now.';
    } else if (opts.autoAnswerSpec) {
      const specs = JSON.parse(opts.autoAnswerSpec);
      const answers = ids.map((qid, idx) => ({
        question_id: qid,
        ...(specs[idx] ?? { mode: 'default', reason: 'Default matches the brief.' }),
      }));
      const raw = JSON.stringify({ answers }, null, 2);
      opts.resultText = opts.autoAnswerFenced ? `\`\`\`json\n${raw}\n\`\`\`` : raw;
    } else if (opts.autoAnswerMode === 'leave_last_to_human') {
      const answers = ids.map((qid, idx) =>
        idx + 1 === ids.length && ids.length > 0
          ? { question_id: qid, needs_human: true, reason: 'Needs the person to decide.' }
          : { question_id: qid, mode: 'default', reason: 'Default fits the brief.' },
      );
      const raw = JSON.stringify({ answers }, null, 2);
      opts.resultText = opts.autoAnswerFenced ? `\`\`\`json\n${raw}\n\`\`\`` : raw;
    } else {
      const answers = ids.map((qid) => ({
        question_id: qid,
        mode: 'default',
        reason: 'Default fits the brief.',
      }));
      const raw = JSON.stringify({ answers }, null, 2);
      opts.resultText = opts.autoAnswerFenced ? `\`\`\`json\n${raw}\n\`\`\`` : raw;
    }
  }

  if (opts.mcpFail) {
    // Report the named MCP server as failed (Claude's init shape), then hang like a CLI that
    // keeps going without its tools, so only a fast-failing runner finishes quickly.
    process.stdout.write(
      `${JSON.stringify({
        type: 'system',
        subtype: 'init',
        mcp_servers: [{ name: opts.mcpFail, status: 'failed' }],
      })}\n`,
    );
    await sleep(30_000);
  }

  for (const [i, params] of opts.toolCalls.entries()) {
    const res = await fetch(process.env.PROMETHEON_TOOL_URL ?? '', {
      method: 'POST',
      headers: {
        'content-type': 'application/json',
        authorization: `Bearer ${process.env.PROMETHEON_RUN_TICKET ?? ''}`,
      },
      body: JSON.stringify({ jsonrpc: '2.0', id: i + 1, method: 'tools/call', params }),
    });
    process.stderr.write(`tool ${params.name}: HTTP ${res.status}\n`);
  }

  if (opts.preAskFile) {
    const prePath = path.resolve(process.cwd(), opts.preAskFile);
    fs.mkdirSync(path.dirname(prePath), { recursive: true });
    fs.writeFileSync(prePath, opts.preAskContent ?? 'pre-ask-draft\n', 'utf8');
  }

  if (opts.askUserJson !== null) {
    const parsedAsk = JSON.parse(opts.askUserJson);
    const askArgs = Array.isArray(parsedAsk) ? { questions: parsedAsk } : parsedAsk;
    const askReplies = [];
    for (let callIdx = 0; callIdx < opts.askUserRepeat; callIdx += 1) {
      if (opts.askUserTransport === 'helper') {
        const helperRun = spawnSync('prometheon-tool', ['ask-user', JSON.stringify(askArgs)], {
          encoding: 'utf8',
          env: process.env,
        });
        const stdout = (helperRun.stdout ?? '').trim();
        const stderr = (helperRun.stderr ?? '').trim();
        let body = null;
        try {
          body = JSON.parse(stdout || stderr);
        } catch {
          body = stdout || stderr;
        }
        askReplies.push({
          transport: 'helper',
          exitCode: helperRun.status ?? -1,
          stdout,
          stderr,
          body,
        });
        process.stderr.write(`ask-user helper[${callIdx}]: exit ${helperRun.status ?? -1}\n`);
      } else {
        const res = await fetch(process.env.PROMETHEON_TOOL_URL ?? '', {
          method: 'POST',
          headers: {
            'content-type': 'application/json',
            authorization: `Bearer ${process.env.PROMETHEON_RUN_TICKET ?? ''}`,
          },
          body: JSON.stringify({
            jsonrpc: '2.0',
            id: 100 + callIdx,
            method: 'tools/call',
            params: { name: 'ask_user', arguments: askArgs },
          }),
        });
        const body = await res.json().catch(() => null);
        askReplies.push({
          transport: 'http',
          status: res.status,
          body,
        });
        process.stderr.write(`tool ask_user[${callIdx}]: HTTP ${res.status}\n`);
      }
    }
    if (opts.askUserResultFile) {
      fs.mkdirSync(path.dirname(opts.askUserResultFile), { recursive: true });
      fs.writeFileSync(opts.askUserResultFile, JSON.stringify(askReplies, null, 2), 'utf8');
    }
    if (opts.deliverableContent === null) {
      opts.noDeliverable = true;
    }
  }

  if (opts.quotaExhausted) {
    process.stdout.write(
      `${JSON.stringify({
        type: 'quota',
        status: 'exhausted',
        provider: opts.provider,
        reset_unix_ms: 1799999999000,
      })}\n`,
    );
    process.stderr.write('HTTP 429: subscription quota exhausted\n');
    process.exitCode = opts.exitCode ?? 1;
    return;
  }

  let writtenDeliverable = null;
  if (!opts.noDeliverable && opts.deliverable) {
    const targetPath = path.resolve(process.cwd(), opts.deliverable);
    fs.mkdirSync(path.dirname(targetPath), { recursive: true });
    const body =
      opts.deliverableContent ??
      [
        `# Fake CLI Deliverable (${opts.provider})`,
        '',
        `- Provider: ${opts.provider}`,
        `- Model: ${opts.model ?? 'default'}`,
        `- Effort: ${opts.effort ?? 'none'}`,
        opts.systemPrompt !== null ? `- System Prompt: ${opts.systemPrompt}` : null,
        opts.prompt !== null ? `- Prompt: ${opts.prompt}` : null,
        '',
      ]
        .filter((line) => line !== null)
        .join('\n');
    fs.writeFileSync(targetPath, body, 'utf8');
    writtenDeliverable = opts.deliverable;
  }

  callToolsThroughHelper();

  for (const kind of opts.unknownEvents) {
    process.stdout.write(`${JSON.stringify({ type: kind, provider: opts.provider })}\n`);
  }

  if (process.env.FAKE_CLI_SESSION_ID) {
    const sid = process.env.FAKE_CLI_SESSION_ID;
    const init =
      opts.provider === 'pi'
        ? { type: 'session', id: sid }
        : { type: 'system', subtype: 'init', session_id: sid };
    process.stdout.write(`${JSON.stringify(init)}\n`);
  }

  if (opts.streamScript !== null) {
    await playStreamScript(opts.streamScript);
    process.exitCode = opts.exitCode ?? 0;
    return;
  }

  if (opts.streamFixture) {
    const forkSummary = `fork=${opts.forkSession} resume=${opts.resumeSession ?? 'none'}`;
    const content = fs
      .readFileSync(opts.streamFixture, 'utf8')
      .replaceAll('{{FAKE_CLI_FORK_SUMMARY}}', forkSummary);
    if (content.includes('"fake_cli"')) {
      await playStreamScript(content);
    } else {
      process.stdout.write(content.endsWith('\n') ? content : `${content}\n`);
    }
    process.exitCode = opts.exitCode ?? 0;
    return;
  }

  // FAKE_CLI_PLAN_WINDOWS: Claude Code's unified windows as JSON (FTR-METER), e.g.
  // {"five_hour":{"utilization":0.42,"resetsAt":1797916375}}, printed as its rate_limit_event.
  if (process.env.FAKE_CLI_PLAN_WINDOWS) {
    const unifiedWindows = JSON.parse(process.env.FAKE_CLI_PLAN_WINDOWS);
    process.stdout.write(
      `${JSON.stringify({ type: 'rate_limit_event', rate_limit_info: { status: 'allowed', unifiedWindows } })}\n`,
    );
  }

  process.stdout.write(
    `${JSON.stringify({
      type: 'usage',
      // FAKE_CLI_TOKENS_IN=none leaves the input count out; FAKE_CLI_CACHED_TOKENS adds the
      // cache reads (FTR-USAGE).
      usage: {
        ...(process.env.FAKE_CLI_TOKENS_IN === 'none' ? {} : { input_tokens: opts.tokensIn }),
        output_tokens: opts.tokensOut,
        ...(process.env.FAKE_CLI_CACHED_TOKENS === undefined
          ? {}
          : { cache_read_input_tokens: parseNonNegativeInt(process.env.FAKE_CLI_CACHED_TOKENS, 0) }),
      },
    })}\n`,
  );

  const resultEvent = {
    type: 'result',
    ok: (opts.exitCode ?? 0) === 0,
    provider: opts.provider,
    model: opts.model,
    effort: opts.effort,
    deliverable: writtenDeliverable,
    ...(process.env.FAKE_CLI_NUM_TURNS === undefined
      ? {}
      : { num_turns: parseNonNegativeInt(process.env.FAKE_CLI_NUM_TURNS, 0) }),
  };
  if (opts.resultText !== null) {
    resultEvent.subtype = (opts.exitCode ?? 0) === 0 ? 'success' : 'error_during_execution';
    resultEvent.is_error = (opts.exitCode ?? 0) !== 0;
    resultEvent.result = opts.resultText;
  }
  process.stdout.write(`${JSON.stringify(resultEvent)}\n`);

  process.exitCode = opts.exitCode ?? 0;
}

main().catch((err) => {
  process.stderr.write(
    `[fake-cli-provider] fatal: ${err instanceof Error ? err.message : String(err)}\n`,
  );
  process.exitCode = 1;
});
