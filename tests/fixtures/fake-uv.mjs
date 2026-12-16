import { spawn } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';

function sleep(ms) {
  return new Promise((resolve) => {
    setTimeout(resolve, ms);
  });
}

function parseIntOr(raw, fallback) {
  const parsed = Number.parseInt(String(raw ?? ''), 10);
  return Number.isFinite(parsed) ? parsed : fallback;
}

function readAllStdin() {
  return new Promise((resolve, reject) => {
    const chunks = [];
    process.stdin.on('data', (chunk) => {
      chunks.push(Buffer.isBuffer(chunk) ? chunk : Buffer.from(String(chunk)));
    });
    process.stdin.on('end', () => {
      resolve(Buffer.concat(chunks).toString('utf8'));
    });
    process.stdin.on('error', reject);
  });
}

function parseDirectives(content) {
  const directives = [];
  for (const rawLine of content.split(/\r?\n/)) {
    const match = /^\s*#\s*fake-uv:\s*(.+?)\s*$/.exec(rawLine);
    if (!match) {
      continue;
    }
    const body = match[1];
    const eqIndex = body.indexOf('=');
    if (eqIndex < 0) {
      directives.push({ key: body.trim(), value: '' });
    } else {
      directives.push({
        key: body.slice(0, eqIndex).trim(),
        value: body.slice(eqIndex + 1),
      });
    }
  }
  return directives;
}

function extractPep723Lines(content) {
  const lines = [];
  let inBlock = false;
  for (const rawLine of content.split(/\r?\n/)) {
    const trimmed = rawLine.trimEnd();
    if (!inBlock) {
      if (trimmed === '# /// script') {
        inBlock = true;
      }
      continue;
    }
    if (trimmed === '# ///') {
      return lines;
    }
    if (!trimmed.startsWith('#')) {
      inBlock = false;
      continue;
    }
    lines.push(trimmed.slice(1).trim());
  }
  return [];
}

async function handlePrepareScript(scriptPath) {
  if (!scriptPath || !fs.existsSync(scriptPath)) {
    process.stderr.write(`error: Failed to read script: ${scriptPath ?? ''}\n`);
    process.exit(2);
  }
  const content = fs.readFileSync(scriptPath, 'utf8');
  const directives = parseDirectives(content);
  let failMessage = null;
  let exitCode = 1;

  for (const d of directives) {
    if (d.key === 'prepare-sleep-ms') {
      await sleep(Math.max(0, parseIntOr(d.value, 0)));
    } else if (d.key === 'prepare-fail') {
      failMessage = d.value || 'dependency resolution failed';
    } else if (d.key === 'prepare-exit') {
      exitCode = parseIntOr(d.value, 1);
    }
  }

  const pep723Lines = extractPep723Lines(content);
  for (const line of pep723Lines) {
    if (line.includes('nonexistent') || line.includes('broken-pkg')) {
      failMessage =
        failMessage ??
        `Because ${line} was not found in the package registry, dependency resolution failed.`;
    }
  }

  if (failMessage !== null) {
    process.stderr.write(
      `× No solution found when resolving script dependencies:\n  ╰─▶ ${failMessage}\n`,
    );
    process.exit(exitCode === 0 ? 1 : exitCode);
  }

  process.stderr.write(`Resolved PEP 723 script dependencies for ${path.basename(scriptPath)}\n`);
  process.exit(0);
}

async function validateRequirementsFile(reqPath) {
  if (!reqPath || !fs.existsSync(reqPath)) {
    process.stderr.write(`error: Requirements file not found: ${reqPath ?? ''}\n`);
    process.exit(2);
  }
  const content = fs.readFileSync(reqPath, 'utf8');
  const directives = parseDirectives(content);
  for (const d of directives) {
    if (d.key === 'prepare-sleep-ms') {
      await sleep(Math.max(0, parseIntOr(d.value, 0)));
    } else if (d.key === 'fail' || d.key === 'prepare-fail') {
      process.stderr.write(
        `× No solution found when resolving requirements:\n  ╰─▶ ${d.value || 'invalid requirement'}\n`,
      );
      process.exit(1);
    }
  }
  for (const rawLine of content.split(/\r?\n/)) {
    const line = rawLine.trim();
    if (!line || line.startsWith('#')) {
      continue;
    }
    if (line.includes('nonexistent') || line.includes('broken-pkg') || line.includes('===')) {
      process.stderr.write(
        `× No solution found when resolving requirements:\n  ╰─▶ Package '${line}' was not found in registry\n`,
      );
      process.exit(1);
    }
  }
}

async function handleRun(args) {
  let withRequirements = null;
  const positionals = [];

  for (let i = 0; i < args.length; i += 1) {
    const arg = args[i];
    if (arg === '--no-project' || arg === '--isolated' || arg === '--quiet') {
      continue;
    }
    if (arg === '--with-requirements' || arg === '-r') {
      withRequirements = args[i + 1] ?? '';
      i += 1;
      continue;
    }
    if (arg.startsWith('--with-requirements=')) {
      withRequirements = arg.slice('--with-requirements='.length);
      continue;
    }
    if (arg === '--with' || arg === '--python' || arg === '-p') {
      i += 1;
      continue;
    }
    if (arg.startsWith('-')) {
      continue;
    }
    positionals.push(...args.slice(i));
    break;
  }

  if (withRequirements !== null) {
    await validateRequirementsFile(withRequirements);
  }

  if (positionals[0] === 'python' && positionals[1] === '-c') {
    process.stderr.write(
      withRequirements
        ? `Prepared requirements from ${path.basename(withRequirements)}\n`
        : 'Verified Python runtime\n',
    );
    process.exit(0);
  }

  const scriptArg = positionals[0];
  if (!scriptArg) {
    process.stderr.write('error: Missing script path for `uv run`\n');
    process.exit(2);
  }
  const resolvedScript = path.resolve(process.cwd(), scriptArg);
  if (!fs.existsSync(resolvedScript)) {
    process.stderr.write(`error: Failed to spawn: ${scriptArg} (No such file)\n`);
    process.exit(2);
  }

  const content = fs.readFileSync(resolvedScript, 'utf8');
  const directives = parseDirectives(content);
  const rawStdin = await readAllStdin();
  let stdinPayload = null;
  if (rawStdin.trim().length > 0) {
    try {
      stdinPayload = JSON.parse(rawStdin);
    } catch (err) {
      process.stderr.write(`error: Failed to parse JSON stdin: ${String(err)}\n`);
      process.exit(3);
    }
  }

  const envPresent = {};
  const envValues = {};
  let rawStdoutOverride = null;
  let exitCode = 0;

  for (const d of directives) {
    switch (d.key) {
      case 'ignore-sigterm': {
        process.on('SIGTERM', () => {});
        break;
      }
      case 'write-marker': {
        const target = path.resolve(process.cwd(), d.value.trim());
        fs.mkdirSync(path.dirname(target), { recursive: true });
        fs.writeFileSync(target, 'executed\n', 'utf8');
        break;
      }
      case 'spawn-grandchild-pid-file': {
        const pidFile = d.value.trim();
        const grandchild = spawn(process.execPath, ['-e', 'setInterval(() => {}, 1000);'], {
          detached: false,
          stdio: ['ignore', 'inherit', 'inherit'],
        });
        fs.mkdirSync(path.dirname(pidFile), { recursive: true });
        fs.writeFileSync(
          pidFile,
          JSON.stringify({
            child_pid: process.pid,
            grandchild_pid: grandchild.pid ?? 0,
          }),
          'utf8',
        );
        break;
      }
      case 'stderr-chunk': {
        process.stderr.write(`${d.value}\n`);
        break;
      }
      case 'sleep-ms': {
        await sleep(Math.max(0, parseIntOr(d.value, 0)));
        break;
      }
      case 'check-env': {
        const names = d.value
          .split(',')
          .map((item) => item.trim())
          .filter(Boolean);
        for (const name of names) {
          const present = Object.prototype.hasOwnProperty.call(process.env, name);
          envPresent[name] = present;
          if (present) {
            envValues[name] = process.env[name];
          }
        }
        break;
      }
      case 'raw-stdout': {
        rawStdoutOverride = d.value;
        break;
      }
      case 'exit-code': {
        exitCode = parseIntOr(d.value, 0);
        break;
      }
      default: {
        break;
      }
    }
  }

  if (rawStdoutOverride !== null) {
    process.stdout.write(`${rawStdoutOverride}\n`);
  } else {
    const envelope = {
      output: {
        echo_stdin: stdinPayload,
        cwd: process.cwd(),
        env_present: envPresent,
        env_values: envValues,
      },
      usage: {
        input_tokens: 64,
        output_tokens: 32,
      },
      tool_calls: [{ name: 'local_check', duration_ms: 5 }],
      reasoning: 'Analyzed payload via fake-uv',
      kpis: { latency_ms: 12 },
      brief: 'Completed custom program run',
      decisions: ['accepted input schema'],
    };
    process.stdout.write(`${JSON.stringify(envelope)}\n`);
  }

  process.exit(exitCode);
}

async function main() {
  const argv = process.argv.slice(2);
  if (argv.length === 0 || argv[0] === '--version' || argv[0] === '-V') {
    process.stdout.write('uv 0.6.0 (fake-uv)\n');
    process.exit(0);
  }

  const subcommand = argv[0];
  const rest = argv.slice(1);

  if (subcommand === 'lock' || subcommand === 'sync') {
    let scriptPath = null;
    for (let i = 0; i < rest.length; i += 1) {
      if (rest[i] === '--script') {
        scriptPath = rest[i + 1] ?? null;
        i += 1;
      } else if (rest[i].startsWith('--script=')) {
        scriptPath = rest[i].slice('--script='.length);
      }
    }
    await handlePrepareScript(scriptPath);
    return;
  }

  if (subcommand === 'pip') {
    let reqPath = null;
    for (let i = 0; i < rest.length; i += 1) {
      if (rest[i] === '-r' || rest[i] === '--requirement') {
        reqPath = rest[i + 1] ?? null;
        i += 1;
      }
    }
    await validateRequirementsFile(reqPath);
    process.exit(0);
  }

  if (subcommand === 'run') {
    await handleRun(rest);
    return;
  }

  process.stderr.write(`error: unrecognized subcommand '${subcommand}'\n`);
  process.exit(2);
}

main().catch((err) => {
  process.stderr.write(`fake-uv fatal error: ${String(err)}\n`);
  process.exit(1);
});
