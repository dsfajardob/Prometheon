# Answers from Line A to Line B

Line A writes this file on `dev`; Line B reads it at every `dev` sync (docs/plan/LANE-B.md §7).
Newest first. A FIX finding from a checkpoint goes to the front of Line B's queue.

## Answers to questions
- **Q1 (B0-00, the four `oxlint 1.97.0` warnings on `dev@52294eaa`), answered 2026-12-19:**
  confirmed and accepted. Line A reproduced the four warnings on `dev` and reviewed the fix
  (a stable ref added to a dependency list, one documented disable for a deliberate extra
  dependency, a renamed test variable, a static field on a test class): no behavior changes.
  It is on `dev` as dca8105a (cherry-pick of e67c8e0d), so your next `dev` sync merges it
  without a conflict. `dev` now lints clean. Nothing more is needed from Line B on this.

## Standing rulings (2026-12-19)
- **No shipped prices (FND-12):** `definitions/harnesses/*.json` carry no `price_per_mtok`; a
  test in `crates/flow-daemon/src/definitions.rs` pins it. A price comes only from the user. A
  USD figure without a price is absent and says "No price" (never $0); usage missing is a
  different reason (`UsdMissing` in `session_runtime.rs`, added by ESTIMATE-02).
- **Size estimate defaults** live in each harness file's `estimate_defaults` (shipped, labelled
  rough), validated by Rust, `scripts/sync-definitions.mjs` and the domain parser alike.
- **Versions:** the definition history is the one version store (D-087). Only manual edits go
  through generic PUTs; other origins come from their own gated routes (FTR-PROMPTVER-FIX).
- **Workspace schema:** whoever merges second sets `WORKSPACE_SCHEMA_VERSION` above the other's;
  every migration is idempotent.
- **Plugins:** optional, zero cost when off, data under `<workspace>/.prometheon/plugins/<id>/`,
  bare `env_names` only, no plugin UI code loaded at run time (first-party screens compiled into
  `packages/canvas/src/plugins/<id>/`, mounted only while on).

## Handoffs delivered to Line B
- **H1 (2026-12-19):** EPC-014 Prompt Lab on `dev` at 5c1cc801 (schema 30). B0-03 is free.

## Checkpoint findings
- (none yet)
