# FIX-018-RECORDS review: BLOCK (2)

Reviewed `git diff 40a3f3de c76eca53` (branch `task/FIX-018-RECORDS`) in `.worktrees/REVIEW-REC`.

The daemon side is careful on the straight path: the flag is never set by the 7-day purge, refusals come before anything is removed, and no link under `.prometheon` is followed. Two things block: the second confirmation in the UI can be skipped with a double click, and the daemon deletes the records of whatever folder the project's stored path points at today, which can be another live project's.

"(probe)" means confirmed by running, in temporary folders only: 11 Rust cases against an in-process daemon, 2 vitest cases, one plain-Git check. "By reading" means not run. The change's own tests pass (`retention_recovery_integration` 10 of 10, `recentlyDeleted.test.tsx`). The probe files, the worktree and `target/wt-REVIEW-REC` are removed.

**Windows was not compiled.** `cargo check -p flow-daemon --target x86_64-pc-windows-msvc` stops in the C build of `libsqlite3-sys` (no Windows headers on this machine). By reading: `project_records.rs` has no `#[cfg]` and uses only `std` and `tokio` calls that exist there. A junction or a folder link reads as "not a folder" in `symlink_metadata`, so it takes the `remove_file` then `remove_dir` path (`:112`) and only the link goes; `remove_dir_all` (Rust 1.100) removes links inside as links. The lock is freed before the delete (`:124`). What remains on Windows is item 3 of "Take with the fix".

## Blocking

1. **A double click on "Continue" deletes the records before the list of what goes is shown.**
   `packages/canvas/src/settings/RecentlyDeletedPanel.tsx:116-125`, `:108`; `ProjectRecordsChoice.tsx:56-57`.
   - The second step reuses the first step's button: same element, same place, enabled at once.
   - Probe: tick the box, click "Continue" twice in a row. The first click turns the button into "Delete records"; the second sends `{"delete_records":true}` while the dialog still shows "Checking what this removes…".
   - Keyboard: the focus stays on that button in the second step (probe), so Enter twice, or Enter held down, does the same.
   - "Delete records" is also enabled while the preview is being read and after it failed, so the person can confirm without ever seeing the list. The user decision asks for "confirmed, listing what goes".
   - Fix: give the second step its own button element (own `key` and test id), disabled until the preview has answered. Move the focus to "Back" when the step opens. Ignore the second click of a double click (`event.detail > 1`), or place the button where the first step had none.
   - Test: two clicks in a row send no DELETE; Enter after "Continue" lands on "Back".
   - While there: the first step's text still says "Its sessions and files stay in .prometheon…" with the box ticked (`:102-103`).

2. **The delete follows a link at the project's path and never checks that the folder is still this project's.**
   `crates/flow-daemon/src/project_records.rs:52-54`, `:70`.
   - `prepare` canonicalizes the stored `root_path` and deletes `.prometheon` in whatever folder that resolves to now.
   - Probe: project A is deleted. Its folder is moved away and a link to live project B's folder is put at A's path. "Delete records" of A answers 204: `B/.prometheon/store.db` is gone, B lists 0 sessions, and A's real records are untouched. The preview had shown B's counts under A's name.
   - The run check and the lock do not help: B had no active run, and this daemon's own open store of B is evicted first (`:69`).
   - The module header says "no link is followed"; that holds below `.prometheon`, not for the path to it.
   - Same missing guard (probe, a contrived setup): with the app's data folder at `<project>/.prometheon/data`, creating the project is accepted, and "delete records" answers 204 with `state.db` and every definition file gone under the running daemon.
   - Fix, at the top of `prepare`, before anything is evicted or locked. Refuse (409, own code) unless all of these hold:
     - the stored `root_path` is absolute, is a real folder (not a link) and equals its own `canonicalize` (it was stored canonical, `projects_routes.rs:474`);
     - no other known project, live or removed, has that folder as its root;
     - `<root>/.prometheon` neither holds nor lies inside `state.data_dir`.
   - Then use `root` as it is; drop the `unwrap_or_else(|_| root.clone())` fallback.
   - Tests: the link case and the data-folder case.

## Take with the fix

1. **The exclude line is removed although a live project still needs it.**
   `project_records.rs:163-190`.
   - The "another project in the same repository" check compares against this folder's top level. A linked worktree has its own top level but shares the main checkout's `info/exclude`.
   - Probe: the main checkout and a linked worktree elsewhere are both projects. Deleting the worktree project's records removes the line from the shared file, and `git status` in the live main project shows `?? .prometheon/`. It returns only when that store is next opened for writing after an eviction; a `git add -A` in between commits the store.
   - Fix: compare exclude files. Resolve `rev-parse --git-path info/exclude` for every other known project and keep the line when any is the same file. Test it.
   - The intended case works (probe): a second project in a subfolder of the same repository keeps the line.

2. **Git still lists the deleted worktrees, so the branches that "stay" are stuck.**
   `crates/flow-daemon/src/retention.rs:467-471`; `crates/flow-git-cas/src/delivery.rs:2047`.
   - Plain-Git probe: after `.prometheon` is deleted, `git switch <branch>` and `git branch -D <branch>` answer "already used by worktree at …/.prometheon/worktrees/…" until `git worktree prune`.
   - By reading: a ticked branch fares worse. `delete_removed_project_branches` runs before the records go and skips a branch checked out in a worktree, so it is neither deleted nor usable.
   - Fix: read the project's Git folders and its chosen branches from the store before closing it. After the delete, run `git worktree prune` in each folder (it removes only entries whose folder is gone), then delete the ticked branches.

3. **A delete that fails midway leaves half a store and does not say so.**
   `project_records.rs:126-134`; `retention.rs:470-472`.
   - Probe (a read-only subfolder): 500 "The records in … could not be deleted: Permission denied". The project stays in Recently Deleted, the exclude line stays, and a retry works once the cause is gone. The order "records, then forget" is right.
   - But `store.db` was already deleted. The message does not say that, and Restore then brings back an empty project without a word (probe: 0 sessions).
   - On Windows any file still open in the folder ends here (by reading).
   - Fix, at least: the 500 says part of the records is already gone and that Restore would give an empty project. Better: rename `.prometheon` aside first (one step, which fails cleanly on Windows while a file is open) and delete the renamed folder.

4. **A body of `[true]` sets the flag.** `retention.rs:421-424`.
   - Probe: `[true]` answers 204 and the records are deleted, because serde reads a struct from an array.
   - Fix: accept only a JSON object or `null` (parse to `Value` first). Add a test of the bodies listed under "What holds".

5. **The exclude rewrite changes other lines.** `project_records.rs:148-152`.
   - Probe: a CRLF file comes back with every line ending as LF and a final newline added. Git reads it the same, but the bytes of the other lines changed.
   - Fix: `split_inclusive('\n')` and keep each kept line as it is. Add it to the unit test.

6. **Tests missing for claims that hold:** the lock refusal (`workspace_locked`), and the line kept for a second project in the same repository.

## Follow-ups

1. `project_records.rs:55-59` checks runs only (by reading, not probed). A session whose driver is alive between two runs (`SessionDrivers::driving`, `routes.rs:584`) is not refused: its store is closed under it and its folder goes. Refuse while a session of the store is driven. Removing a project does not stop its sessions either; that is older than this change.
2. `project_records.rs:124`: the lock is freed just before the removal, so another opener has a very short window. On Unix it could be held until the folder is gone.
3. An exclude file that is a link is replaced by a plain file without the line; the link's target keeps it (probe). The existing code that adds the line does the same (`flow-git-cas/src/worktree.rs:497-501`).
4. A plain file named `.prometheon` is deleted (probe), and a link of that name is removed (the change's own test). `validate_workspace_subdir` (`workspace_stores.rs:53-70`) never accepts either as a store, so they are not Prometheon's records. Leaving them and answering "no records here" would be the more careful reading.
5. After 7 days the project leaves Recently Deleted (`retention.rs:111`), and with it the only place that offers the choice; the dashboard's "Forget for good" has none. The decision allows this (the person removes the folder).
6. `ProjectRecordsChoice.tsx:7` joins the path with `/`, so a Windows folder shows as `C:\…\app/.prometheon`; with no folder it reads "its folder/.prometheon".

## What holds

- **The flag is set only by an explicit `true`.**
  - `purge_expired` and the dashboard's `forget_project` never reach `project_records`.
  - Probe: the expired purge, run far in the future, leaves the records folder unchanged. The change asserts the same (`tests/retention_recovery_integration.rs:714`), and a purge with no body keeps the folder (`:449`).
  - Probe, 204 with the records kept: no body, an empty body, `null`, `{}`, `{"delete_records":null}`, `{"delete_records":false}`, `{"deleteRecords":true}`.
  - Probe, 422 with nothing changed: `{"delete_records":"true"}`, `{"delete_records":1}`, `{`.
  - Extra fields are ignored. The flag on a session answers 422. A project that is not deleted answers 404 and keeps its records.
- **Refusals come before anything is removed** (probe).
  - An active run answers 409. A lock held elsewhere answers 409 `workspace_locked`, with the store intact and the project still listed.
  - A store handle another request still holds is closed; it then fails instead of writing into a deleted folder.
- **Links under `.prometheon`.** A linked `.prometheon` loses only the link, and a link inside keeps its target (the change's tests). `.prometheon` is looked at again at delete time and `remove_dir_all` follows nothing, so swapping it between the check and the delete redirects nothing. A hard link loses only its name inside.
- **The exclude file.** Only the exact line goes. A missing file, a folder that is not a Git repository and a file that is not UTF-8 are left alone.
- **The preview of a deleted project is read-only** (probe): a POST with no lock, no upgrade and no state change, and nothing is created when the folder is absent. SQLite's `-shm` and `-wal` files appear beside `store.db`, as with every read in the daemon.
- **UI.** The box is off by default, a plain Forget sends no body, and the choice is reset when the dialog closes. Classes are `DESIGN.md` tokens; the native checkbox matches `DeleteImpactDialog`.

## Orchestrator ruling (2026-12-27)
BLOCK(2) accepted. One fix round on task/FIX-018-RECORDS:
- **B1:** the second step has its own confirm button, a different control from Continue. It is disabled until the list of what goes has rendered, and focus moves to Cancel. A guard sends the purge at most once per open dialog, and Enter never confirms the destructive step. Test a double click and Enter-Enter: neither sends the flag.
- **B2:** before deleting, prove the folder is still this project's:
  - the stored root must not be a link (or resolve somewhere other than the stored path);
  - the canonical `.prometheon` must sit directly in the canonical root;
  - the store inside must name this project's workspace id (if the store holds no id, refuse);
  - the canonical root must not be any live project's root, and must not contain or equal FLOW_DATA_DIR;
  - refuse if the data marker is found under it.
  Any failure answers 409 with the reason and deletes nothing. Test each probe from the review.
- **Take now, all five:**
  - keep the exclude line when any live project shares that Git common dir, worktrees included;
  - after deleting, run `git worktree prune` for that repo (fixed arguments, timeout, closed stdin);
  - delete in this order: rename `.prometheon` aside atomically, remove it, and only then forget the project. On failure, answer an error naming what's left, keep the project in Recently Deleted so a retry works, and never leave half a store in place;
  - the body must be an object (an array gives 422);
  - keep CRLF line endings.

## Fix round 1 (2026-12-27)
d40ac75e: B1, B2 and all five take-now items. Accepted by the orchestrator:
- the store holds no project id, so identity is "the store lists this root among its folders"; no migration;
- a project whose folder contains the data folder (e.g. the home folder) can never delete its records from the app. That is conservative and acceptable; the 409 must say why.
A Fable fix check follows.
