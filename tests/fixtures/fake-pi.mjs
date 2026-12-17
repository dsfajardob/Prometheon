#!/usr/bin/env node
// Deterministic stand-in for `pi --print --mode json`. Never calls a model.
// Sessions live in `--session-dir` as `<id>.json` recording the folder they were made in:
// `--session <id>` reopens one only from that folder, `--fork <id>` copies it into this one.
// With `--no-session` nothing is saved and `--session`/`--fork` are refused.
// Like Pi 1.8.0 in json mode, it always exits 0 once it has started:
// a prompt containing "fail" stops with stopReason "error", "length" with stopReason "length",
// and "retry" fails once and then answers after an automatic retry.
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const args = process.argv.slice(2);
const flag = (name) => {
  const at = args.indexOf(name);
  return at >= 0 ? args[at + 1] : undefined;
};
const emit = (event) => process.stdout.write(`${JSON.stringify(event)}\n`);
const fail = (message) => {
  process.stderr.write(`${message}\n`);
  process.exit(1);
};

let prompt = "";
for await (const chunk of process.stdin) prompt += chunk;

const sessionDir = flag("--session-dir");
const ephemeral = args.includes("--no-session");
if (!sessionDir && !ephemeral) fail("missing --session-dir or --no-session");
const sessionFile = (id) => join(sessionDir, `${id}.json`);
const cwd = process.cwd();
const reopen = flag("--session");
const forkFrom = flag("--fork");
let id;
if (ephemeral) {
  if (reopen || forkFrom) fail("--no-session cannot reopen or fork a session");
  id = "ses-ephemeral";
} else if (reopen) {
  if (!existsSync(sessionFile(reopen))) fail(`no session ${reopen}`);
  if (JSON.parse(readFileSync(sessionFile(reopen), "utf8")).cwd !== cwd) {
    fail(`session ${reopen} belongs to another folder; use --fork`);
  }
  id = reopen;
} else {
  mkdirSync(sessionDir, { recursive: true });
  if (forkFrom && !existsSync(sessionFile(forkFrom))) fail(`no session ${forkFrom}`);
  let n = 1;
  while (existsSync(sessionFile(`ses-${n}`))) n += 1;
  id = `ses-${n}`;
  writeFileSync(sessionFile(id), JSON.stringify({ cwd, parent: forkFrom ?? null }));
}

const usage = (input, output, cacheRead, cacheWrite, total) => ({
  input, output, cacheRead, cacheWrite, totalTokens: input + output + cacheRead + cacheWrite,
  cost: { total },
});
const assistant = (text, stopReason, u, extra = {}) => ({
  role: "assistant", content: [{ type: "text", text }], usage: u, stopReason,
  model: "fake-model", provider: "fake", ...extra,
});

emit({ type: "session", version: 3, id, timestamp: "2026-01-01T00:00:00Z", cwd });
emit({ type: "agent_start" });
emit({ type: "turn_start" });
const failed = (stopReason) => emit({
  type: "message_end",
  message: assistant("", stopReason, usage(40, 0, 0, 0, 0.001),
    stopReason === "error" ? { errorMessage: "provider overloaded" } : {}),
});
const stopsOn = prompt.includes("fail") ? "error" : prompt.includes("length") ? "length" : null;
if (stopsOn) {
  failed(stopsOn);
  emit({ type: "agent_end", messages: [] });
  emit({ type: "agent_settled" });
  process.exit(0);
}
if (prompt.includes("retry")) {
  failed("error");
  emit({ type: "agent_end", messages: [] });
  emit({ type: "auto_retry_start" });
  emit({ type: "message_end", message: assistant("Recovered.", "stop", usage(5, 3, 0, 0, 0.001)) });
  emit({ type: "auto_retry_end" });
  emit({ type: "agent_end", messages: [] });
  emit({ type: "agent_settled" });
  process.exit(0);
}
emit({ type: "message_update", assistantMessageEvent: { type: "thinking_end", content: "plan" } });
emit({ type: "message_update", assistantMessageEvent: { type: "text_delta", delta: "Look" } });
emit({ type: "message_end", message: assistant("Look", "toolUse", usage(100, 20, 30, 10, 0.01)) });
emit({ type: "tool_execution_start", toolCallId: "t1", toolName: "read", args: { path: "a.txt" } });
emit({ type: "tool_execution_end", toolCallId: "t1", toolName: "read", result: "ok", isError: false });
emit({ type: "message_update", assistantMessageEvent: { type: "text_delta", delta: "Done." } });
emit({ type: "message_end", message: assistant("Done.", "stop", usage(5, 7, 100, 0, 0.002)) });
emit({ type: "turn_end" });
emit({ type: "agent_end", messages: [] });
emit({ type: "auto_compaction_start" });
emit({ type: "auto_compaction_end" });
emit({ type: "agent_settled" });
