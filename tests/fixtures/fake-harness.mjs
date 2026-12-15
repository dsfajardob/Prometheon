import { spawn } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';

function parsePositiveInt(raw, fallback) {
  const parsed = Number.parseInt(String(raw ?? ''), 10);
  return Number.isFinite(parsed) && parsed > 0 ? parsed : fallback;
}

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

function tokenizeDirectives(line) {
  const tokens = [];
  let i = 0;
  while (i < line.length) {
    while (i < line.length && /\s/.test(line[i])) {
      i += 1;
    }
    if (i >= line.length) {
      break;
    }
    let current = '';
    while (i < line.length && !/\s/.test(line[i])) {
      const ch = line[i];
      if (ch === '"' || ch === "'") {
        const quote = ch;
        i += 1;
        while (i < line.length && line[i] !== quote) {
          if (quote === '"' && line[i] === '\\' && i + 1 < line.length) {
            i += 1;
            const esc = line[i];
            if (esc === 'n') current += '\n';
            else if (esc === 'r') current += '\r';
            else if (esc === 't') current += '\t';
            else current += esc;
          } else {
            current += line[i];
          }
          i += 1;
        }
        if (i < line.length) {
          i += 1;
        }
      } else {
        current += ch;
        i += 1;
      }
    }
    tokens.push(current);
  }
  return tokens;
}

function normalizeDirectiveToken(token) {
  if (token.startsWith('--')) {
    return token;
  }
  const eqIdx = token.indexOf('=');
  if (eqIdx < 0) {
    return `--${token.replace(/_/g, '-')}`;
  }
  const rawKey = token.slice(0, eqIdx).replace(/_/g, '-');
  const val = token.slice(eqIdx + 1);
  if (rawKey === 'tokens') return `--tokens-in=${val}`;
  if (rawKey === 'exit') return `--exit-code=${val}`;
  if (rawKey === 'emit-json') return `--result-json=${val}`;
  return `--${rawKey}=${val}`;
}

function applyTokens(opts, argv) {
  const positionals = [];
  let i = 0;
  while (i < argv.length) {
    const token = argv[i];
    if (!token.startsWith('-')) {
      if (
        positionals.length === 0 &&
        (token === 'chat' || token === 'exec' || token === 'run')
      ) {
        i += 1;
        continue;
      }
      positionals.push(token);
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
      case '--model':
      case '-m':
      case '--effort':
      case '--thinking':
      case '-c':
      case '--system-prompt':
      case '--append-system-prompt':
      case '--output-format':
      case '--format': {
        takeValue();
        break;
      }
      case '--edit': {
        opts.edits.push({
          filePath: takeValue(),
          content: null,
          append: null,
        });
        break;
      }
      case '--content': {
        const val = takeValue();
        opts.globalContent = val;
        const lastEdit = opts.edits[opts.edits.length - 1];
        if (lastEdit && lastEdit.content === null && lastEdit.append === null) {
          lastEdit.content = val;
        }
        break;
      }
      case '--append': {
        const val = takeValue();
        opts.globalAppend = val;
        const lastEdit = opts.edits[opts.edits.length - 1];
        if (lastEdit && lastEdit.content === null && lastEdit.append === null) {
          lastEdit.append = val;
        }
        break;
      }
      case '--write-artifact': {
        opts.artifacts.push({
          filePath: takeValue(),
          content: null,
        });
        break;
      }
      case '--artifact-content': {
        const val = takeValue();
        opts.globalArtifactContent = val;
        const lastArtifact = opts.artifacts[opts.artifacts.length - 1];
        if (lastArtifact && lastArtifact.content === null) {
          lastArtifact.content = val;
        }
        break;
      }
      case '--tokens-in': {
        opts.hasTokens = true;
        opts.tokensIn = parseNonNegativeInt(takeValue(), 0);
        break;
      }
      case '--tokens-out': {
        opts.hasTokens = true;
        opts.tokensOut = parseNonNegativeInt(takeValue(), 0);
        break;
      }
      case '--result-json':
      case '--emit-json': {
        opts.resultJson = takeValue();
        break;
      }
      case '--pass-on-iteration': {
        opts.passOnIteration = parsePositiveInt(takeValue(), 1);
        break;
      }
      case '--quota-warning-on-iteration': {
        opts.quotaWarningOnIteration = parsePositiveInt(takeValue(), 1);
        break;
      }
      case '--quota-exhausted-on-iteration': {
        opts.quotaExhaustedOnIteration = parsePositiveInt(takeValue(), 1);
        break;
      }
      case '--quota-exhausted': {
        opts.quotaExhausted = true;
        break;
      }
      case '--spawn-grandchild-sleep': {
        opts.spawnGrandchildSleepMs = parseNonNegativeInt(takeValue(), 0);
        break;
      }
      case '--pid-file': {
        opts.pidFile = takeValue();
        break;
      }
      case '--sleep-ms': {
        opts.sleepMs = parseNonNegativeInt(takeValue(), 0);
        break;
      }
      case '--log-burst': {
        opts.logBurst = parseNonNegativeInt(takeValue(), 0);
        break;
      }
      case '--exit-code': {
        opts.exitCode = parseSignedInt(takeValue(), 0);
        break;
      }
      case '--prompt':
      case '--query':
      case '-q': {
        opts.prompt = takeValue();
        break;
      }
      case '--ignore-sigterm': {
        opts.ignoreSigterm = true;
        break;
      }
      default: {
        break;
      }
    }

    i += 1;
  }

  if (opts.prompt === null && positionals.length > 0) {
    opts.prompt = positionals.join(' ');
  }
}

function parseArgs(argv) {
  /**
   * @type {{
   *   showVersion: boolean,
   *   edits: Array<{ filePath: string, content: string | null, append: string | null }>,
   *   globalContent: string | null,
   *   globalAppend: string | null,
   *   artifacts: Array<{ filePath: string, content: string | null }>,
   *   globalArtifactContent: string | null,
   *   hasTokens: boolean,
   *   tokensIn: number,
   *   tokensOut: number,
   *   resultJson: string | null,
   *   passOnIteration: number | null,
   *   quotaWarningOnIteration: number | null,
   *   quotaExhaustedOnIteration: number | null,
   *   quotaExhausted: boolean,
   *   spawnGrandchildSleepMs: number | null,
   *   pidFile: string | null,
   *   sleepMs: number | null,
   *   logBurst: number | null,
   *   exitCode: number | null,
   *   prompt: string | null,
   *   ignoreSigterm: boolean,
   * }}
   */
  const opts = {
    showVersion: false,
    edits: [],
    globalContent: null,
    globalAppend: null,
    artifacts: [],
    globalArtifactContent: null,
    hasTokens: false,
    tokensIn: 0,
    tokensOut: 0,
    resultJson: null,
    passOnIteration: null,
    quotaWarningOnIteration: null,
    quotaExhaustedOnIteration: null,
    quotaExhausted: false,
    spawnGrandchildSleepMs: null,
    pidFile: null,
    sleepMs: null,
    logBurst: null,
    exitCode: null,
    prompt: null,
    ignoreSigterm: false,
  };

  applyTokens(opts, argv);

  if (opts.prompt !== null && /^#fake(?:\s|$)/.test(opts.prompt)) {
    const nlIndex = opts.prompt.indexOf('\n');
    const firstLine =
      nlIndex >= 0 ? opts.prompt.slice(0, nlIndex).replace(/\r$/, '') : opts.prompt;
    const rest = nlIndex >= 0 ? opts.prompt.slice(nlIndex + 1) : '';
    const directiveBody = firstLine.slice('#fake'.length).trim();
    opts.prompt = rest.length > 0 ? rest : null;
    if (directiveBody.length > 0) {
      const directiveTokens = tokenizeDirectives(directiveBody).map(normalizeDirectiveToken);
      applyTokens(opts, directiveTokens);
    }
  }

  return opts;
}

async function main() {
  const opts = parseArgs(process.argv.slice(2));
  if (opts.showVersion) {
    process.stdout.write('fake-harness 1.0.0\n');
    process.exitCode = opts.exitCode ?? 0;
    return;
  }
  const iteration = parsePositiveInt(process.env.FLOW_ITERATION, 1);
  const nodeId = process.env.FLOW_NODE_ID || 'unknown-node';

  if (opts.ignoreSigterm) {
    process.on('SIGTERM', () => {
      // Intentionally ignored to verify SIGKILL escalation when requested.
    });
  }

  if (opts.prompt !== null) {
    process.stdout.write(`[fake-harness] prompt: ${opts.prompt}\n`);
  }

  for (const edit of opts.edits) {
    if (!edit.filePath) {
      continue;
    }
    const targetPath = path.resolve(process.cwd(), edit.filePath);
    fs.mkdirSync(path.dirname(targetPath), { recursive: true });

    if (edit.append !== null) {
      fs.appendFileSync(targetPath, edit.append, 'utf8');
    } else if (edit.content !== null) {
      fs.writeFileSync(targetPath, edit.content, 'utf8');
    } else if (opts.globalAppend !== null) {
      fs.appendFileSync(targetPath, opts.globalAppend, 'utf8');
    } else if (opts.globalContent !== null) {
      fs.writeFileSync(targetPath, opts.globalContent, 'utf8');
    } else {
      const defaultBody = `Edited by ${nodeId} on iteration ${iteration}\n`;
      fs.writeFileSync(targetPath, defaultBody, 'utf8');
    }
  }

  for (const artifact of opts.artifacts) {
    if (!artifact.filePath) {
      continue;
    }
    const targetPath = path.resolve(process.cwd(), artifact.filePath);
    fs.mkdirSync(path.dirname(targetPath), { recursive: true });
    const body =
      artifact.content ??
      opts.globalArtifactContent ??
      `Artifact from ${nodeId} on iteration ${iteration}\n`;
    fs.writeFileSync(targetPath, body, 'utf8');
  }

  if (opts.logBurst !== null && opts.logBurst > 0) {
    for (let idx = 0; idx < opts.logBurst; idx += 1) {
      if (idx % 2 === 0) {
        process.stdout.write(`[burst] stdout line ${idx}\n`);
      } else {
        process.stderr.write(`[burst] stderr line ${idx}\n`);
      }
    }
  }

  if (opts.hasTokens) {
    process.stdout.write(
      `${JSON.stringify({
        type: 'usage',
        usage: {
          input_tokens: opts.tokensIn,
          output_tokens: opts.tokensOut,
        },
      })}\n`,
    );
  }

  if (opts.quotaWarningOnIteration !== null && iteration >= opts.quotaWarningOnIteration) {
    process.stdout.write(
      `${JSON.stringify({
        type: 'quota',
        status: 'warning',
        message: 'Approaching subscription quota',
      })}\n`,
    );
  }

  if (opts.passOnIteration !== null) {
    process.stdout.write(
      `${JSON.stringify({
        tests_passed: iteration >= opts.passOnIteration,
        iteration,
      })}\n`,
    );
  }

  if (opts.resultJson !== null) {
    try {
      const parsed = JSON.parse(opts.resultJson);
      process.stdout.write(`${JSON.stringify(parsed)}\n`);
    } catch {
      process.stdout.write(`${opts.resultJson}\n`);
    }
  }

  const quotaExhausted =
    opts.quotaExhausted ||
    (opts.quotaExhaustedOnIteration !== null && iteration >= opts.quotaExhaustedOnIteration);

  if (quotaExhausted) {
    process.stdout.write(
      `${JSON.stringify({
        type: 'quota',
        status: 'exhausted',
        provider: 'fake-cli',
        reset_unix_ms: 1799999999000,
      })}\n`,
    );
    process.stderr.write('HTTP 429: subscription quota exhausted\n');
  }

  if (opts.spawnGrandchildSleepMs !== null) {
    const ms = opts.spawnGrandchildSleepMs;
    const grandchildCode = opts.ignoreSigterm
      ? `process.on('SIGTERM', () => {}); setTimeout(() => {}, ${ms});`
      : `setTimeout(() => {}, ${ms});`;
    const grandchild = spawn(process.execPath, ['-e', grandchildCode], {
      stdio: 'ignore',
    });

    if (typeof grandchild.pid === 'number') {
      if (opts.pidFile) {
        const pidPath = path.resolve(process.cwd(), opts.pidFile);
        fs.mkdirSync(path.dirname(pidPath), { recursive: true });
        const tmpPath = `${pidPath}.${process.pid}.tmp`;
        fs.writeFileSync(tmpPath, `${grandchild.pid}\n`, 'utf8');
        fs.renameSync(tmpPath, pidPath);
      }
      process.stdout.write(`${JSON.stringify({ grandchild_pid: grandchild.pid })}\n`);
    }

    await sleep(ms);
    grandchild.unref();
  }

  if (opts.sleepMs !== null && opts.sleepMs > 0) {
    await sleep(opts.sleepMs);
  }

  if (opts.exitCode !== null) {
    process.exitCode = opts.exitCode;
  } else if (quotaExhausted) {
    process.exitCode = 1;
  } else {
    process.exitCode = 0;
  }
}

main().catch((err) => {
  process.stderr.write(`[fake-harness] fatal: ${err instanceof Error ? err.message : String(err)}\n`);
  process.exitCode = 1;
});
