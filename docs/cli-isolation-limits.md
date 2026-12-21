# What a clean run can and cannot keep out, per CLI

An agent should get what its definition gives it and nothing of your machine: no memory of a
coding agent, no instruction file above its working folder, none of your own settings. Each CLI
offers different switches for this, and some offer none. This page says, for each CLI, what a run
switches off, what Prometheon sets but cannot confirm, and what it cannot prevent.

Every switch below was read in that CLI's own `--help` (or `codex features list`) at the version
named, on 2026-12-21. A variable cannot be confirmed that way: a CLI's help does not list the
variables it reads, and a CLI ignores one it does not know.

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
your plan (held back unless the project ticks them).

- Claude Code: `CLAUDE_CODE_OAUTH_TOKEN` is its sign-in variable. No billing variable is named.
- Codex, OpenCode, Pi, Antigravity and Hermes: no sign-in variable and no billing variable is
  named. In a strict project such a CLI gets no variable for its sign-in, so a CLI that signs in
  only through a variable will not find its sign-in there. No variable is treated as one that changes who
  pays; one whose name looks like a secret is still held back by the default rules.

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
