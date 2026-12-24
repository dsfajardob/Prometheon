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
   In a flow-file run, a step's own `env_names` (in the flow file) also count as kept names for
   that step, at the same level as the agent's own `env_names` and those of any wired MCP
   server, so an imported flow file can name variables for its steps to inherit (a variable that
   changes who pays for that step's CLI is still held back unless ticked).
2. The run's own temporary folder (`TMPDIR`, `TEMP`, `TMP`) and the run's ids (`FLOW_*`).
3. The CLI's clean-run variables, listed below.
4. What the run itself sets or removes.

A later step wins over an earlier one. If `PATH` is not passed on, the CLI is still started from
the place where Prometheon found it, but it has no `PATH` to find the programs it starts itself;
a CLI that cannot be found at all fails with a message that says the run has no `PATH`.

## Sign-in and billing variables

A CLI's definition file can name the variables it reads to find your sign-in (passed on to that
CLI's runs, in a strict project too) and the variables that make it bill another account than
your plan. The billing variables are exactly the API key and account token variables that the
CLI's own `--help` names, read on 2026-12-21. A variable the help shows only as an example piped
into a command is not one of them.

A key changes who pays only for the CLI that reads it. So a billing variable is held back from
the runs of a CLI that declares it unless the project ticks it, strict or not: no name an agent
or the project passes on lets it through there. A CLI whose file has no list at all is held to
every billing variable any CLI declares. To every other process (an agent on a CLI with a list of
its own, a code node, a check command) it is an ordinary name: its name looks like a secret, so
the default rules hold it back, and an agent's own names or a name the project passes on let it
through. For example, Pi declares `OPENAI_API_KEY`: a Pi agent gets it only once the project
ticks it, even if the agent's own definition names it; a Claude Code agent whose own definition
names `OPENAI_API_KEY` gets it with no tick, and one that does not name it does not get it. A
tick is per name: it passes that key to every CLI held to it.

Two starters of a CLI have no agent of a project to tick a key for. The Builder works in no
project: it follows the default rules, and a key that bills for its CLI (every declared key, when
that CLI has no list) reaches it only once it is ticked under "Keys the Builder may use" in
Settings, which stores the key's name in the app's settings, never its value. The short run that
checks whether a CLI's usage limit is over follows the rules and ticks of the held project, read
as a run reads them; it has no agent, so an agent's own names do not reach it (a run whose agent
names its sign-in key can pass where the check is held). When those rules cannot be read, the
check does not start and the hold stays. Both log, by name only, the keys that bill they passed
and held back.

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
- Hermes: not installed, so its help was not read.

The files of Codex, OpenCode, Antigravity and Hermes have no list, so their runs are held to
every name above unless it is ticked.

In a strict project a CLI with no sign-in variable gets none, so a CLI that signs in only through
a variable it does not declare will not find its sign-in there. A variable no CLI declares is not
treated as one that changes who pays anywhere; one whose name looks like a secret is still held
back by the default rules.

What this rule cannot do:
- A program a CLI starts inherits that CLI's environment: another CLI an agent runs in its
  shell, a code node or a program that starts one, an MCP server the CLI starts. That CLI can
  read and bill a key the agent was given, with no tick. Give an agent a key only if every CLI
  it may start may use it.
- To give a CLI a list of its own, put a file named after its id in the `harnesses` folder of
  the app's data folder, read when the app starts: for example `harnesses/Codex.json` holding
  `{"harness_id": "Codex", "billing_env_vars": [{"name": "OPENAI_API_KEY", "effect": "Bills
  that OpenAI account."}]}`. The list replaces the shipped one. An empty list
  (`"billing_env_vars": []`) says the CLI reads none and switches the rule off for it.
- A project rule with `*` (for example `AWS_*`) passes every name it matches, a key that bills
  for another CLI included; only a CLI held to that key still needs the tick.
- A key that a CLI reads although its help does not name it is not known to the app: it is
  treated as an ordinary name.

## Git commits that run repository hooks, and processes kept unfiltered on purpose

When Prometheon commits documents onto a session branch or puts a locked file back in a card
worktree, Git runs the repository's hooks. Because a hook is code in the repository, that `git
commit` starts from a cleared environment and inherits only the variable names the project's
rules pass for a check (`check`, else the project's top-level rules): `PATH`, `HOME`, your SSH
agent (`SSH_AUTH_SOCK`, `SSH_AGENT_PID`) and your signing variables pass by default, while a
held-back secret never reaches a hook. If the project's `.prometheon/settings.json` cannot be
read, the commit is refused before Git starts, naming that file; if the file is missing, the
default rules apply. Nothing is stored and no value is logged. Because a hook commit runs no
coding CLI of Prometheon's, no per-CLI billing rule applies to it: if a hook starts a CLI
itself, that CLI inherits what the hook was given and can bill a key the project passed to
checks, with no tick.

Prometheon does not run the project's environment filter on these processes on purpose:
- CLI detection and sign-in probes: they pass fixed arguments only and keep your environment so
  they can find each CLI and its sign-in.
- Listed personalized commands (such as `/status` and `/usage`): they run only commands listed
  in the CLI's definition file, never user arguments, and keep your environment (plus the CLI's
  clean-run variables).
- Git calls that run no repository hook (status, diff, fetch, plumbing merges and commits, and
  worktree checkpoints with `--no-verify`): they keep your environment so Git can reach your SSH
  agent, credential helper and signing tools.
- A custom program's dependency install step: it starts from an empty environment plus the
  operating-system and `uv` basics, without the project's filter, so the installer can use a
  private package index sign-in before the program itself runs under the filter.
- Plugin MCP servers started by Prometheon itself: they start from an empty environment plus the
  operating-system basics and only the variable names declared in that plugin manifest's
  `env_names` (never your whole environment, and not the project's rules).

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
  prefix; a `Bearer` token of letters only (a token must hold a digit, one of `-._~+/` with a
  letter or digit after it, or end in `=`, so "Bearer authentication" stays a sentence).
- **Accepted false positives:** a 12-character (or longer) word with such a sign after `Bearer`
  (`Bearer self-signed-certificates`), and any 16-character (or longer) alphanumeric identifier
  containing a digit when assigned to an upper-case `*_KEY` (or `*_TOKEN`, `*_SECRET`,
  `*_PASSWORD`, `*_PASS`, `*_AUTH`, `*_CREDENTIAL`) variable, are masked as `[secret removed]`.
