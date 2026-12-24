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
    unknownEvents: string[];
    isPrintMode: boolean;
    outputFormat: string | null;
    verbose: boolean;
    mcpFail: string | null;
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
    unknownEvents: process.env.FAKE_CLI_UNKNOWN_EVENTS
      ? process.env.FAKE_CLI_UNKNOWN_EVENTS.split(',').filter(Boolean)
      : [],
    isPrintMode: false,
    outputFormat: null,
    verbose: false,
    mcpFail: process.env.FAKE_CLI_MCP_FAIL ?? null,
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
      case '--format':
      case '--setting-sources':
      case '--permission-mode':
      case '--tools':
      case '--allowedTools':
      case '--allowed-tools':
      case '--resume':
      case '--mode':
      case '--session-dir':
      case '--exclude-tools':
      case '--session':
      case '--fork':
      case '--mcp-config': {
        takeValue();
        break;
      }
      case '--strict-mcp-config':
      case '--disable-slash-commands':
      case '--fork-session': {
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
      case '--stream-fixture': {
        opts.streamFixture = takeValue();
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

// FAKE_CLI_TOOL_CALLS names a JSON file of [command, arguments] pairs: each is called through
// the `prometheon-tool` helper on PATH, as an agent would, and what it answered is appended to
// `<file>.out` as one JSON line per run: [{ command, code, out }, ...]. The pair
// ["write-png", { path, mark }] instead writes a small PNG at `path` in the working folder, as
// an agent's own code would.
function callToolsThroughHelper() {
  const file = process.env.FAKE_CLI_TOOL_CALLS;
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

  if (opts.streamFixture) {
    const content = fs.readFileSync(opts.streamFixture, 'utf8');
    process.stdout.write(content.endsWith('\n') ? content : `${content}\n`);
    process.exitCode = opts.exitCode ?? 0;
    return;
  }

  process.stdout.write(
    `${JSON.stringify({
      type: 'usage',
      usage: {
        input_tokens: opts.tokensIn,
        output_tokens: opts.tokensOut,
      },
    })}\n`,
  );

  process.stdout.write(
    `${JSON.stringify({
      type: 'result',
      ok: (opts.exitCode ?? 0) === 0,
      provider: opts.provider,
      model: opts.model,
      effort: opts.effort,
      deliverable: writtenDeliverable,
    })}\n`,
  );

  process.exitCode = opts.exitCode ?? 0;
}

main().catch((err) => {
  process.stderr.write(
    `[fake-cli-provider] fatal: ${err instanceof Error ? err.message : String(err)}\n`,
  );
  process.exitCode = 1;
});
