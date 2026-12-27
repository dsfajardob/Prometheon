# Recorded CLI streams, one folder per harness id (QUALITY-01)

Each folder `<harness_id>/` (the `harness_id` of `definitions/harnesses/<id>.json`) holds six
cases: `normal`, `usage`, `tool`, `quota_warning`, `quota_exhausted` and `unknown`. A case is

- `<case>.stdout` and, when the CLI printed any, `<case>.stderr`: exactly what the CLI printed;
- `<case>.expect.json`: what a replay must yield, written from the recording and the contracts
  (`crates/flow-contracts`, `docs/`), never from a harness class's parser. `events` lists event
  types of `HarnessStreamEvent` that `parse_stream_line` must produce (`a|b`: either one);
  `exit_code`, `quota`, `input_tokens` and `output_tokens` are what `HeadlessHarnessAdapter`
  must report. `source` names the recording a case comes from. A `known` entry names a gap
  between the spec and a class: that case runs only in the ignored test;
- `<case>.synthetic.txt`: present when no recording has the case, and says what it stands for.

`crates/flow-harnesses/tests/recorded_streams_replay.rs` and
`crates/flow-daemon/tests/recorded_replay_integration.rs` replay them through
`tests/fixtures/fake-cli-provider.mjs --replay <folder>/<case>`.

The recorded cases come from `tests/fixtures/subagents/` (real runs of 2026-12-21, see its
README), sanitized once more: home folders read `/scratch/profile`, `/tmp/` reads `/scratch/tmp/`,
and every UUID (session, thread, message ids) is replaced by a fixed fake one, so no CLI's own
session record on a test machine can be found from them. Nothing else changed.
