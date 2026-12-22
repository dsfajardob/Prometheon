# What a clean run can and cannot keep out, per CLI

An agent should get what its definition gives it and nothing of your machine: no memory of a
coding agent, no instruction file above its working folder, none of your own settings. Each CLI
offers different switches for this, and some offer none. This page says, for each CLI, what a run
switches off, what Prometheon sets but cannot confirm, and what it cannot prevent.

Every switch below was read in that CLI's own `--help` (or `codex features list`) at the version
named, on 2026-12-21. The variables a clean run sets cannot be confirmed that way: none of them
is in its CLI's help, and a CLI ignores one it does not know.

## How a run's environment is built

1. Your environment. When the project's environment rules have decided, only the names they
   passed on are kept; Prometheon reads each value when it starts the CLI and never stores it.
2. The run's own temporary folder (`TMPDIR`, `TEMP`, `TMP`) and the run's ids (`FLOW_*`).
3. The CLI's clean-run variables, listed below.
4. What the run itself sets or removes.

A later step wins over an earlier one. If `PATH` is not passed on, the CLI is still started from
the place where Prometheon found it, but it has no `PATH` to find the programs it starts itself;
a CLI that cannot be found at all fails with a message that says the run has no `PATH`.

## Sign-in and billing variables

A CLI's definition file can name the variables it reads to find your sign-in (passed on to that
CLI's runs, in a strict project too) and the variables that make it bill another account than
your plan (held back from every run unless the project ticks them, and then passed on only to
the runs of a CLI that declares them). The billing variables are exactly the API key and account
token variables that the CLI's own `--help` names, read on 2026-12-21. A variable the help shows
only as an example piped into a command is not one of them.

- Claude Code (`claude --help`, 2.1.352): `ANTHROPIC_API_KEY` changes who pays.
  `CLAUDE_CODE_OAUTH_TOKEN` is its sign-in variable; the help does not name it.
- Pi (`pi --help`, 1.8.0): its "Environment Variables" list names 36 API key and token
  variables of the providers Pi can use, from `ANTHROPIC_AUTH_TOKEN` to
  `AWS_BEARER_TOKEN_BEDROCK`; all of them change who pays, in the order the help lists them.
  `ANTHROPIC_OAUTH_TOKEN` ("OAuth token, alternative to API key") is its sign-in variable. The
  names of that list that are not a key or a token (addresses, regions, versions, names, ids
  and a deployment map, `AWS_PROFILE`, Pi's own `PI_*` settings) are not declared.
- Codex (`codex --help`, `codex exec --help`, `codex login --help`, codex-cli 0.179.0): its help
  names no such variable. `codex login --help` shows `OPENAI_API_KEY` and `CODEX_ACCESS_TOKEN`
  only as examples piped into `codex login`, not as variables a run reads, and
  `--remote-auth-token-env` takes a name you choose, which a run does not pass.
- OpenCode (`opencode --help`, 2.6.5): its help names no such variable.
- Antigravity (`agy --help`, 1.6.1): its help names no such variable.
- Hermes: not installed, so its help was not read; it declares none.

In a strict project a CLI with no sign-in variable gets none, so a CLI that signs in only through
a variable it does not declare will not find its sign-in there. A variable no CLI declares is not
treated as one that changes who pays; one whose name looks like a secret is still held back by
the default rules.

## Claude Code (`claude`, read at 2.1.352)

Switched off:
- Your user, project and local settings files (`--setting-sources ""`).
- Every MCP server except the run's own (`--strict-mcp-config`).
- Skills and commands (`--disable-slash-commands`).

Set, not confirmable from the CLI's help:
- `CLAUDE_CODE_DISABLE_AUTO_MEMORY=1`, for Claude Code's own memory. It is set on every run
  (work runs and consults alike) and on every personalized command.

Not prevented:
- Settings your organization manages still apply: they are not one of the three sources
  `--setting-sources` takes.
- Whether `CLAUDE.md` files in the working folder and above it are read is not confirmed. The
  help names only `--bare` and `--safe-mode` as switching their discovery off. `--bare` is not
  used because it never reads your plan sign-in; `--safe-mode` is not used.

## Codex (`codex`, read at codex-cli 0.179.0)

Switched off, on new and resumed runs alike:
- Codex's memories, your hooks and your plugins (`--disable memories --disable hooks
  --disable plugins`). `codex features list` names all three features. The older form
  `-c features.<name>=false` is not used: `-c` is marked deprecated.

Set, not confirmable: nothing.

Not prevented:
- Instruction files (`AGENTS.md`) in the working folder and above it may still be read: the help
  shows no switch for them.
- Your own `config.toml`, its MCP servers included, still applies. `codex exec --help` offers
  `--ignore-user-config`, which a run does not pass.

## OpenCode (`opencode`, read at 2.6.5)

Switched off: nothing that the help confirms.

Set, not confirmable from the CLI's help:
- `OPENCODE_CONFIG_DIR`, pointing at the run's own temporary folder, as its configuration folder.
- `OPENCODE_DISABLE_PROJECT_CONFIG=1`, against the project's own OpenCode configuration. It is
  set on every run and on every personalized command.
- `OPENCODE_CONFIG`, on a run that may not edit or run commands, pointing at that run's own
  permission file.

Not prevented:
- Your global OpenCode settings, MCP servers and instruction files may still reach a run.
- A run may be served by your OpenCode background service. `opencode --help` shows
  `--standalone` for a private server; `opencode run` is not given it.

## Pi (`pi`, read at 1.8.0)

Switched off:
- Skills, prompt templates, and `AGENTS.md` / `CLAUDE.md` files (`--no-skills
  --no-prompt-templates --no-context-files`).
- Your MCP servers, when the run has none of its own (`--no-mcp`).

Set, not confirmable: nothing.

Not prevented:
- Your own Pi extensions load in every run (`--no-extensions` exists but is not passed).
- Pi's own folder of settings, sign-in and resources is read by every run.
- When a run has MCP servers of its own, your Pi MCP servers still connect, though their tools
  stay hidden from the run.

## Antigravity (`agy`, read at 1.6.1)

Switched off: nothing.

Set, not confirmable: nothing.

Not prevented:
- Antigravity's own memory, your settings and instruction files may all reach a run: its help
  shows no switch that keeps them out. Its `--disable-slash-commands` (skill expansion off) is
  not passed yet.

## Hermes (`hermes`, not installed when this was checked)

Nothing is switched off or set, and nothing about what a Hermes run reads from your machine was
checked.

## What is and is not masked in stored run text

Before Prometheon stores, logs or sends on a run's text (prompts, reasoning, answers, errors,
tool calls, events, live progress frames and raw CLI stream logs), it replaces values that match
its known secret shapes (`definitions/secret-patterns.json`) with `[secret removed]`. Masking
only touches Prometheon's stored and streamed records; your workspace files are not changed.

### Two places under `.prometheon/` that are left as they are

Two kinds of files inside `<workspace>/.prometheon/` can still hold a key and are intentionally
left untouched:

- **Bytes kept to be put back into your files** — cut patches (`*.cut.patch`), locked documents
  and code diffs (`CodeDiff`). Prometheon keeps those exact bytes so a cut or rolled-back run
  can restore your work cleanly and apply diffs without corruption; replacing part of them with
  `[secret removed]` would either break patch application or overwrite your restored files with
  `[secret removed]`.
- **A CLI's own session files under `.prometheon/harness-sessions/`** — written directly to disk
  by the external CLI process itself rather than by Prometheon.

### Known shape limits and accepted false positives

The masker matches a fixed set of known shapes (`definitions/secret-patterns.json`, `Bearer`
tokens, upper-case secret variable assignments and PEM private key blocks), not every secret a
program can print:

- **Shapes not caught:** lower-case or mixed-case names such as `password:` or `token=` in a URL;
  `bearer` or `BEARER` in lower or all-upper case; header names written with hyphens; a password
  embedded in a URL; PGP private key blocks; dotted tokens assigned to a key variable whose head
  before the first dot is shorter than 16 characters (or has no digit); keys or assignments split
  across an ANSI color code or a line break; and private-key body lines that sit behind a line
  prefix.
- **Accepted false positives:** `Bearer` followed by a 12-letter (or longer) ordinary word, and
  any 16-character (or longer) alphanumeric identifier containing a digit when assigned to an
  upper-case `*_KEY` (or `*_TOKEN`, `*_SECRET`, `*_PASSWORD`, `*_PASS`, `*_AUTH`,
  `*_CREDENTIAL`) variable, are masked as `[secret removed]`.
