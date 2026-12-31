# Recorded output of real CLIs (sub-agents, tokens)

Real output, recorded once by hand on 2026-12-21 with the user's permission. Tests read these files;
no test ever starts a real CLI. One run per CLI, in an empty scratch folder that held `notes.txt`,
`a.txt` and `b.txt`, with the prompt in `prompt.txt` (start two sub-agents, one in the background;
run `sleep 10 && echo slept`; answer in one line). `claude` and `codex` were also resumed once with
"Reply with the single word: again".

| File | CLI and version | Command |
|---|---|---|
| `claude-first.stdout.jsonl` | claude 2.1.352 | `claude --print --output-format stream-json --verbose --setting-sources "" --strict-mcp-config --disable-slash-commands --permission-mode bypassPermissions --model sonnet --tools default -- <prompt>` |
| `claude-resumed.stdout.jsonl` | claude 2.1.352 | the same with `--resume <session id>` |
| `claude-limits.stdout.jsonl` | claude 2.1.352 | `claude --print --output-format stream-json --verbose --setting-sources "" --strict-mcp-config --disable-slash-commands --permission-mode bypassPermissions --model sonnet --tools Read,Glob,Grep,Edit,Write,Task --add-dir=<protected> --disallowedTools=Edit(/<protected>/**) --disallowedTools=Write(/<protected>/**) -- <prompt>`; the prompt asked one sub-agent to list its tools, run a shell command, write a file in the protected folder and write one in an open folder |
| `codex-first.stdout.jsonl`, `.stderr.txt` | codex-cli 0.179.0 | `codex exec --json --sandbox workspace-write -- <prompt>` |
| `codex-resumed.stdout.jsonl`, `.stderr.txt` | codex-cli 0.179.0 | `codex exec resume --json <thread id> -c 'sandbox_mode="workspace-write"' -- <prompt>` |
| `codex-session-record-*.jsonl` | codex-cli 0.179.0 | the session records Codex wrote under its own sessions folder: the run's and one per sub-agent |
| `opencode-first.stdout.jsonl` | opencode 2.6.5 | `opencode run --format json --auto -- <prompt>` |
| `opencode-session-export-*.json` | opencode 2.6.5 | `opencode session export <id>` of the run's session and of its two child sessions |
| `agy-first.stdout.jsonl` | agy 1.6.1 | `agy --output-format stream-json --dangerously-skip-permissions --prompt=<prompt>` |
| `agy-first-json.stdout.json` | agy 1.6.1 | a second run with `--output-format json` (what the class asked for before INSIDE-04), the other flags the same |
| `agy-messages.stdout.jsonl` | agy 1.6.7 | recorded 2026-12-31 by the behaviour run `multi-agent-agy` of night-20261230 through the class's own command line (`agy --output-format stream-json --prompt=<git note, brief and the Multi-agent line>`); the brief asked for two independent files, and agy handed each to a sub-agent and wrote three progress messages before its answer |
| `pi-first.stdout.jsonl` | pi 1.8.0 | `pi --print --mode json --no-session --no-skills --no-prompt-templates --no-context-files` with the prompt on stdin |

## What was changed after recording
- The user's account name is replaced by `user` wherever it stood (home paths).
- Claude, all three files: in `rate_limit_event.rate_limit_info` every number except the status
  fields is 0, and the one key under `usageScopes.others` (an id) reads `scope`; in the `result`
  line `credential_expires_at` (when the login runs out) is 0.
- Claude, the scratch folder of this machine: `claude-first` and `claude-resumed` (one folder, the
  resumed run went on in it) read `/scratch/claude-first`, its key in Claude's folder names
  `-scratch-claude-first` and Claude's temporary folder `/tmp/claude` (nine lines: `claude-first`
  lines 1, 5, 9, 12, 15, 16, 20, 24, `claude-resumed` line 1); on line 16 of `claude-first`, where
  the CLI cut the command inside the path, the new command is cut at the same length.
  `claude-limits` reads the same way with `/scratch/claude-limits` and `-scratch-claude-limits`.
- Antigravity, Codex, OpenCode and Pi, the scratch folder of this machine: its path up to the
  CLI's own folder reads `/scratch/` in every file (so `/scratch/codex`, `/scratch/agy`,
  `/scratch/opencode`, `/scratch/pi`); nothing else of those lines changed.
- Codex session records: only the lines a reader of sub-agents and tokens needs are kept (session
  meta, token counts, task and item events, tool calls, the messages between agents). Model
  messages, tool definitions and world state are left out; the keys `base_instructions`,
  `instructions`, `git`, the account ids and the workspace roots are removed; a text over 600
  characters reads `[removed: N characters]`.
- `agy-messages.stdout.jsonl`: the run's folder reads `/scratch/agy-messages` and the home folder
  `/Users/user`. Where the folder's path ran across several `text_delta` pieces of a step, those
  pieces are one piece (one line) here, so the file has 38 lines where agy printed 58; every
  piece still joins into the `result.response`, byte for byte.
- Nothing else: line order, the other keys and the other values are as printed. Stderr was empty
  where no file is here.

## What the recordings show (2026-12-21)
- **Claude.** The sub-agent tool is `Task` (its calls are named `Agent`). The harness class lists
  it beside any other tool unless the agent's switch is off (a run without tools lists none), and
  a run that lists it denies by name every tool family it does not list (shell, edit, web), so no
  sub-agent type can use one; a consult never lists it. A sub-agent's lines carry
  `parent_tool_use_id` and their own `usage`, which the class does not read (repeated, partial):
  a sub-agent's tokens stand only in the run's `result` total. `system` lines `task_started`, `task_progress`,
  `task_updated`, `task_notification` and `background_tasks_changed` follow sub-agents and
  background commands. One assistant message is printed once per content block and every one of
  those lines repeats the message's `usage` (message `…3aNB3X`: three lines, the same counts). A
  healthy run prints `rate_limit_event` with `status: allowed`. A resumed run's `result.usage` is
  that run's alone.
- **Codex.** `item.started` / `item.completed` with `collab_tool_call` (`receiver_thread_ids`,
  `agents_states`) and `sub_agent_activity`. `spawn_agent` returns `completed` with empty
  `agents_states` as soon as the thread is started (30 ms) while the sub-agent runs on, and
  `sub_agent_activity` on stdout omits `agent_thread_id`. Each sub-agent is a thread with its own
  session record (`source.subagent.thread_spawn.parent_thread_id`, `agent_nickname`, `agent_path`,
  `task_complete`) and its own token counts; the run's own counts do not hold them (`Codex.json`
  declares `added_separately`). A resumed run's `turn.completed.usage` is the whole session's
  parent total again (63,466 input tokens after the first run, 80,193 after the resumed one,
  which used 16,727): `turn_token_usage` / `last_token_usage` in the session record is the turn's
  own.
- **OpenCode.** The tool is `subagent`; the stream shows the run's session only. Each sub-agent is a
  child session (`info.parentID`) with its own `tokens`, read with `opencode session export <session>`.
  Neither the streamed `step_finish` sum (`4,305` input, `198` output, `21,504` cache read) nor the
  parent export's `info.tokens` (`4,937` input, `213` output, `21,504` cache read) holds the child
  sessions (`888` + `891` input, `41` + `45` output, `2,048` + `2,048` cache read), so
  `OpenCode.json` declares `added_separately`. `opencode run` 2.6.5 lists no `--tools` flag in its
  help.
- **Antigravity.** `--output-format stream-json` prints `step_update` lines; a sub-agent is a step of
  type `subagent` (an `invoke_subagent` call with its `role` and `initial_prompt`), `ACTIVE` then
  `DONE` within a second (0.97 s, 0.75 s) while the run went on: `DONE` is the return of the call
  that started the sub-agent, not the end of its work, and the stream never says when that work
  ends. Its own steps, tokens and answer are not printed. `result.usage` is one
  total, the sum of the run's own `agent_response` steps (every count); no line gives a
  sub-agent's tokens, so whether the total leaves them out is not shown and `Antigravity.json`
  declares no accounting mode. The class asks for `stream-json` for an agent run; `json` (a
  second run, `agy-first-json.stdout.json`) is one object with the same keys as the stream's last `result` line (`conversation_id`, `duration_seconds`, `num_turns`, `response`, `status`, `usage`) and shows no step and no sub-agent.
  `agy-messages.stdout.jsonl` (1.6.7): each `agent_response` step is one message, its
  `text_delta` pieces the text and its `DONE` the end (with a last piece `\n`); `result.response`
  is every piece of every message joined, progress notes too ("Waiting for both to finish…"), so
  the class marks each message's end and the runner hands in the last message only.
- **Pi.** It has no sub-agent tool and says so; it ran the three commands itself with `bash`.

## What it shows: `claude-limits.stdout.jsonl` (2026-12-21)
Line 1 (init) lists exactly `Task, Edit, Glob, Grep, Read, Write`: the name `Task` is accepted in
`--tools`, and no shell tool is there. The sub-agent reports the same tools as its run and no shell
tool, and no shell command was run (no `shell-wrote.txt` on disk afterwards). Lines 7 and 8: its
`Write` into the protected folder is refused ("File is in a directory that is denied by your
permission settings."), so the deny rules bind a sub-agent. Lines 10 and 11: its `Write` into the
open folder works. The file holds no account name, host or key.

## The checked version
`definitions/harnesses/ClaudeCode.json` lists `2.1.352` only. The orchestrator read `claude --help`
at 2.1.352 on 2026-12-21: it lists all sixteen flags the class passes (`--print --output-format
--verbose --setting-sources --strict-mcp-config --disable-slash-commands --permission-mode --model
--tools --add-dir --disallowedTools --resume --effort --system-prompt --fork-session --mcp-config`).
The recordings show the first twelve accepted; the last four stand on the help alone.
`definitions/harnesses/Antigravity.json` lists `1.6.1` only. The orchestrator read `agy --help` at
1.6.1 on 2026-12-21: `--output-format` takes `text`, `json` or `stream-json`. The sub-agent reader
is trusted at that version only.
`definitions/harnesses/OpenCode.json` lists `2.6.5`: `opencode session export --help` at 2.6.5
confirms `opencode session export [flags] [<session>]`.
