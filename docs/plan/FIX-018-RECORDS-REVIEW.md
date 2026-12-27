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

## Fix check (2026-12-27)

**Verdict: BLOCK (1).**

Checked `git diff c76eca53 d40ac75e` and the whole of `crates/flow-daemon/src/project_records.rs` at d40ac75e, in `.worktrees/REVIEW-REC2`.

B1 holds. All five take-now items are done and hold. B2's guards hold for both of the first review's probes and for most of the new ones. One guard does not: "another project uses this folder" compares the stored text, and two stored paths can name one folder. A live project then loses its records.

"(probe)" means run, in temporary folders only: 18 Rust probe tests against an in-process daemon and 3 vitest cases, written into the review worktree and never committed. "By reading" means not run.

The change's own checks pass: `retention_recovery_integration` 18 of 18, the unit test of `project_records`, `recentlyDeleted.test.tsx` 5 of 5, `tsc --build`, `oxlint --type-aware` on the four UI files, and the 68 tests of `packages/ui`. Not run: clippy, the full gate, and Windows (as in the first review). The worktree and `target/wt-REVIEW-REC2` are removed.

### Blocking

1. **A live project on the same folder under another name loses its records.**
   `crates/flow-daemon/src/project_records.rs:109-116`.
   - The ruling: the canonical root must not be any live project's root. The check is `o.root_path == root`, byte for byte.
   - Probe, macOS, nothing renamed:
     - Project A is `/private/var/…/repo`.
     - The same folder is added again as `/System/Volumes/Data/private/var/…/repo`. `canonicalize` leaves that path as it is, so it becomes a second, live project B on the same folder and the same store (201).
     - A is deleted, then purged with `delete_records`: 204. The store is gone and B lists 0 of its 2 sessions.
   - Probe, case:
     - A is `…/repo`, deleted. The folder is renamed `REPO` and added again (live project B, 201), then renamed back.
     - Purging A with records: 204, and B lists 0 of its 3 sessions.
     - Without the rename back the purge is refused ("its path now leads somewhere else"), which is right.
   - Only the folder lock stands in the way, and only while this daemon has B's store open for writing (probe: 409 `workspace_locked`). After a restart, or once that store is idle, nothing does.
   - The store check does not help: the store lists A's path, because A made it.
   - Both doors are narrow (a path typed or browsed through `/System/Volumes/Data`; two case renames). The harm is the one B2 was raised for, and nothing in it needs a race.
   - Fix: compare folders, not text. For every other known project, live or removed, refuse when its root is the same folder as `root`:
     - on Unix, the same `dev` and `ino` (`std::os::unix::fs::MetadataExt`, links followed);
     - elsewhere, the same canonical path without regard to case. `same-file` is already in `Cargo.lock` and does both.
     - A root that cannot be read is not the same folder.
   - Optional, with no migration: the store's `sessions` rows carry `project_id` (`migrations/epc004_session_launch.sql:1`). Refuse when any session names another project. This is closer to the ruling's "the store names this project" than the folder list is.
   - Tests: the two probes above.
   - Outside this task: `projects_routes.rs:477` makes the second project because it compares text too.

### Take with the fix

1. **The exclude line is dropped while kept records are still in the repository.**
   `project_records.rs:344-348`.
   - Only projects Prometheon still knows are asked. A project forgotten the plain way keeps its `.prometheon` and is no longer known.
   - Probe: project R is the repository's root, project S is `sub/` in it. R is forgotten with no body (records kept, the default). S is deleted with its records: 204, the line is gone, and `git status` shows `?? .prometheon/`. A `git add -A` commits R's store.
   - Fix: keep the line while any `.prometheon` folder is left in that work tree. One call does it: `git ls-files --others --ignored --exclude-standard --directory`, read before the line is dropped, kept when an entry is `.prometheon/` or ends in `/.prometheon/`. Test it.

2. **After a failed delete and a retry, the ticked branches stay, and nothing says so.**
   `crates/flow-daemon/src/retention.rs:477-483`, `:543`.
   - The first try fails after the move, so `delete_chosen` is never reached. On the retry the store is gone, `chosen_project_branches` answers `None`, and the project is forgotten with its choice.
   - Probe: a ticked branch, a read-only folder in the records. First purge 500, branch there. Retry 204, the branch is still there and the project is gone from Recently Deleted. The dialog had said "Also deletes …".
   - In one go it works (probe): a ticked branch checked out in a worktree inside the records is deleted with them.
   - Fix: once the records are moved aside, prune and delete the chosen branches whether or not the rest of the removal succeeds. Or, on a retry with no store, delete the chosen pairs directly: `delete_app_branches` already refuses names that are not the app's and branches in use.

3. **The folder the records are moved to is not proven to be Prometheon's, and Git sees it.**
   `project_records.rs:29`, `:233`.
   - Whatever is named `<root>/.prometheon-deleting` is deleted first. Probe: a folder of that name with a file of the person's in it is gone after a 204. The module header says only `.prometheon` goes.
   - On a retry with `.prometheon` absent, no store is checked at all (`:129`): that folder goes on the strength of the root checks alone.
   - After a failed delete the folder is not covered by the exclude line. Probe: `git status` shows `?? .prometheon-deleting/`, with what is left of the records in it.
   - Fix: name it with the project's id (`.prometheon-deleting-<id>`), so a leftover is this project's and nothing else is touched. Write a `.gitignore` holding `*` into it right after the move.

### Follow-ups

1. **The folder above the root swapped between the check and the move. Moving aside does not narrow it.**
   `project_records.rs:88-108` (check), `:241-244` (move, remove).
   - `.prometheon` itself swapped for a link is safe, before and after this change: the rename moves the link and only the link is removed (by reading; the same holds for a link at the aside name, probe).
   - A folder above it is followed. Probe: a helper process exchanges the root's parent with a link to the parent of live project B's folder, every 0.4 ms, while the purge is asked again and again. In 8 rounds:
     - 3 times B's `.prometheon` ended as `B/.prometheon-deleting` (its store gone from its place) with a 204;
     - once A's records were moved aside and left there with a 204, the project forgotten;
     - 4 times A's own records went.
   - Nothing is checked after the rename, so the rename buys nothing here. It could: it can be undone, the removal cannot.
   - Fix: keep `dev` and `ino` of the checked `.prometheon` in `RecordsToDelete`. After the rename, compare them with the aside folder's; when they differ, rename back and answer 409. Answer an error, not 204, when the aside folder is not there right after a rename that succeeded.
   - It needs another process of the same person swapping folders within milliseconds, so it does not block.

2. **A folder that is not there answers 204.** `project_records.rs:90`.
   - Probe (the folder moved away, as with a drive that is not mounted): the preview shows all zeros, the purge with `delete_records` answers 204, the project is forgotten and its records are still on the drive.
   - Better: 409 "the folder is not there now", and the project stays so the person can ask again.

3. **A project whose folder was renamed or moved can never delete its records.** `project_records.rs:152`.
   - Probe: the folder is moved, added again at its new place, deleted, purged with records: 409 "its store belongs to another folder". The store still lists the old path.
   - Nothing is deleted, so it is safe. The text does not tell the person what to do (remove the folder by hand). Re-pointing the root folder when a project is added on an existing store would end it; that is outside this task.

4. **`git worktree prune` takes every stale entry of every folder the store lists**, not only those that were inside the records. `project_records.rs:285-288`.
   - Probe: a stale worktree of another live project's repository, outside any `.prometheon`, was pruned because the deleted project's store listed that folder.
   - Git removes only entries whose folder is gone, and the app already prunes this way (`flow-git-cas/src/worktree.rs:631`, `:1316`). Noted, not asked.

### What holds

- **B1, the second confirmation** (probe; `RecentlyDeletedPanel.tsx:125-136`).
  - The second step has its own Cancel and its own "Delete records"; step one's buttons are gone from the page.
  - "Delete records" is disabled until the list has rendered: clicks with `detail` 0 to 3 before that send nothing. It stays disabled when the list cannot be read, and an earlier dialog's list does not leave it enabled.
  - Enter on "Continue" lands on Cancel; a second Enter closes the dialog. Enter held down from the row's "Delete now" sends nothing. Enter on "Delete records" is swallowed.
  - After the list shows, a click with `detail` 2 or more sends nothing, and two single clicks send one DELETE.
  - A click with `detail` 0 (Space, or an assistive tool) on the focused "Delete records" confirms. That is a deliberate press.
  - A refused purge shows the daemon's reason, keeps the project listed and can be asked again. A session's purge after it sends no flag. Escape resets everything.
  - `Button`'s `onKeyDown` is passed on only when given (`packages/ui/src/Button.tsx:97`); no other button gives one.
  - The first step no longer says the records stay when the box is ticked.
- **B2, what is refused with nothing deleted** (409 `records_not_this_project`).
  - The stored path now a link to a live project; the data folder inside `.prometheon` (the change's tests).
  - Another Prometheon's data folder deep inside the records (probe).
  - The root replaced by a copy of another live project's folder: "its store belongs to another folder", all three stores kept (probe).
  - A case-only rename of the folder (probe). Adding the live project again through another case answers 409: `canonicalize` gives the case on disk.
  - A linked `.prometheon` (the change's test).
- **B2, what is deleted and is right.**
  - The root replaced by a copy of the project's own folder, whose store lists the root: 204, the copy's records go. The original, moved away, keeps its store and its exclude line (probe). This is what the accepted deviation allows.
  - A live project in a subfolder keeps its store, its session and the exclude line, and `git status` stays clean (probe). The reverse is the change's test. A project cannot be made inside a `.prometheon` (`workspace_stores.rs:120`), so none can sit inside the records.
- **Failure, then retry** (probe).
  - A leftover that cannot be removed: 500 "nothing was deleted", the store untouched, the project listed, and the retry answers 204.
  - A failure midway: `.prometheon` is gone from its place in one step, what is left is in `.prometheon-deleting`, the 500 names it, the project stays listed. The retry removes only that folder and the exclude line.
  - The leftover swapped for a link to another live project's `.prometheon`: the retry removes the link and that store stays.
  - Restore after a failure brings the project back with 0 sessions; the leftover stays until the next delete. The 500 has told the person where it is.
- **The five take-now items.**
  - The line stays for a live project that reads the same exclude file, a linked worktree included (the change's test).
  - Git forgets the worktrees; a ticked branch that was checked out inside the records is deleted (probe).
  - Moved aside, removed, then forgotten (above).
  - Bodies (probe). 422 with nothing changed: `[true]`, `[{"delete_records":true}]`, `true`, `1`, `"x"`, `{`, and `delete_records` as `"true"`, `1` or `[true]`. 204 with the records kept and nothing moved: no body, blanks, `null`, `{}`, `delete_records` as `null` or `false`, `deleteRecords`, `DELETE_RECORDS`.
  - A CRLF exclude file keeps its other bytes, a last line with no newline included (probe).
- **The 7-day purge and a purge with no body keep the records** (probe).
  - `purge_expired` 7 days and 400 days later: the same files in `.prometheon`, nothing moved aside, the exclude line kept.
  - A purge with no body, and the dashboard's forget even with `{"delete_records":true}` as its body: the store is kept.
  - By reading: `project_records` has two callers, both in `recover` behind the flag (`retention.rs:470`, `:479`). `purge_expired` (`:582`) and `forget_project` (`projects_routes.rs:925`) never reach it.
- **Git** (by reading).
  - The prune is `["worktree", "prune"]` through flow-git-cas's runner: closed stdin, no prompt, no `GIT_*` variable, hooks off, 120 s (`flow-git-cas/src/delivery.rs:42`, `:767-769`).
  - A branch is deleted with `branch -D -- <name>`, only a `prometheon/` name, only a (folder, branch) pair ticked at the delete, under the repository's lock, never one open in a worktree (`delivery.rs:2031-2060`).


## Orchestrator ruling on the fix check (2026-12-27)
BLOCK(1) accepted. Fix round 2 on task/FIX-018-RECORDS:
- **B2:** compare folders by identity, not text, against every other known project, live or in Recently Deleted. On Unix use std `MetadataExt` dev+ino. Elsewhere compare canonical paths case-insensitively. No new dependency. Add the review's two probes as tests: a different spelling through another mount path, and a case rename.
- **Take 1:** keep the exclude line while any `.prometheon` folder remains in that repository, including a forgotten project's kept one.
- **Take 2:** a retry after a failed delete still deletes the ticked branches.
- **Take 3:** the aside name is unique per delete. Only the aside path this delete recorded is ever removed, and a folder merely named `.prometheon-deleting` is never deleted.
- **Line C:** the swap of the parent folder between check and move (needs a racing same-user process); a missing folder's 204; a moved project can never delete its records; prune scope.
Note: the reviewer ran one `git worktree prune` in the main checkout. It is harmless (stale entries only); every worktree is still listed.

## Second fix check (2026-12-27)

**Verdict: PASS.** Two small misses, in takes 1 and 2, are worth taking before the merge. Neither deletes anything the person wanted kept.

Checked `git diff d40ac75e 46bd9dbc` and the whole of `crates/flow-daemon/src/project_records.rs` at 46bd9dbc, in `.worktrees/REVIEW-REC3`.

"(probe)" means run, in temporary folders only: 7 Rust probe tests against an in-process daemon, written into the review worktree and never committed, and two plain-Git checks. "By reading" means not run.

The change's own `retention_recovery_integration` passes, 22 of 22. Not run: clippy, the full gate, Windows, and the UI tests (this diff has no UI change). The worktree and `target/wt-REVIEW-REC3` are removed; no `git worktree prune` was run in the main checkout.

### Take before the merge

1. **Take 1: the exclude line is still dropped when Git quotes the path of the kept records.**
   `crates/flow-daemon/src/project_records.rs:359-365`, `:371`.
   - `git ls-files` prints a path with a character outside ASCII, a `"` or a `\` inside quotes, escaped: `"dise\303\261o/.prometheon/"`. That line does not end in `/.prometheon/`, so the kept folder is not seen.
   - Probe: a project in `diseño/` of the repository is forgotten the plain way (records kept). The last other project of that repository is deleted with its records: 204, the line is gone, and `git status` shows `?? "dise\303\261o/"`.
   - Only a kept `.prometheon` below such a name is missed. One at the top of a work tree prints as `.prometheon/` and is seen.
   - Fix: add `-z` to the `ls-files` call and split on NUL. Git then prints every path as it is (plain-Git probe: `diseño/.prometheon/`, `we"ird/.prometheon/`). Add a folder with an accent to the test.

2. **Take 2: on a retry, a ticked branch of another folder stays when it was checked out inside the records.**
   `crates/flow-daemon/src/retention.rs:483-499`; `project_records.rs:314-317`.
   - On the retry the store is gone, so Git is asked to forget worktrees in the root only. In the project's other folders the worktree that was inside the records is still listed, `delete_app_branches` takes the branch as in use and leaves it, and the choice is cleared with the project.
   - Probe: a project with a second Git folder; the ticked branch of that folder checked out in `.prometheon/worktrees/`. In one go both ticked branches go. After a failure and a retry: 204, the root's branch is gone, the second folder's branch is still there (`+ prometheon/session-…`, 2 worktrees listed), and the project is forgotten.
   - Fix: before `delete_chosen` on that path, run `git worktree prune` in each folder named in `chosen`. Test it with the second folder.
   - Same family, outside the ruled wording (probe): after a failed delete, the 7-day purge and a purge with no body leave the ticked branch and forget the choice, because `chosen_project_branches` finds no store (`retention.rs:559`).

### Follow-ups

1. **A leftover is hidden from Git only when the removal itself reports the failure.** `project_records.rs:266-268` (by reading).
   - The `.gitignore` is written in the error path. A daemon stopped in the middle of the removal leaves the folder with none, and the retry forgets the project without a word about it.
   - Write the `.gitignore` right after the move; the removal takes it away with the rest.

2. **`same_folder` answers "not the same" when this project's own root cannot be read.** `project_records.rs:64-70` (by reading). The root was read two lines earlier, so it needs a race. Refusing would be the careful answer.

3. **Two mounts of one network share can report two devices**, so `dev`+`ino` would not match there (by reading; not made here). What stands then is what stood before: the folder lock and the store's folder list. A Linux bind mount keeps device and inode and is caught.

4. `project_records.rs:36`: the comment on `present` still says a leftover goes on a retry. Nothing goes now.

5. One `ls-files` scan per work tree of the repository (`:366`), up to 120 s each. It runs only after the delete has succeeded and no known project shares the exclude file; the first work tree usually answers.

### What holds

- **B2: another project on the same folder is found by device and inode** (probe; `project_records.rs:61-79`, `:130-141`).
  - The same folder through `/System/Volumes/Data/…`, added while the first project is live: purging the first with records answers 409 "another project uses this folder". The live project lists 2 of its 2 sessions and the store is there.
  - The other way round (the alias entry purged while the first is live): 409.
  - Both in Recently Deleted: each purge with records answers 409. Once one is forgotten the plain way, the other deletes its records (204).
  - Case rename, added again, renamed back: 409, 3 of 3 sessions, the store is there.
  - Another live project whose stored path now links to this folder: 409 (links are followed).
  - Another project whose folder cannot be read (its parent at mode 000), and a third whose folder is gone: neither is the same folder; this project's own records go (204) and the unreadable project's store is untouched.
  - A hard link to a folder cannot be made on this volume ("Operation not permitted"). The `/.vol/<dev>/<ino>` spelling cannot be added as a project (422: `canonicalize` fails on it).
  - Elsewhere than Unix the canonical paths are compared without case (by reading; not compiled).
- **Take 1, the cases the ruling named** (probe).
  - A forgotten project's kept records at the top of the repository: the line stays and `git status` is clean (the change's test).
  - Kept records in a linked worktree of the repository: the line stays, and that worktree's `git status` is clean.
  - A locked worktree whose folder is not there cannot be read: the line stays (any doubt keeps it).
  - No `.prometheon` left anywhere: the line goes (the change's test).
- **Take 2, the root folder.** After a failure the ticked branch is still there; the retry deletes it and forgets the project (the change's test). The pairs come from what was ticked at the delete; `delete_app_branches` takes only `prometheon/` names and never a branch in use.
- **Take 3: each delete has its own folder, and nothing else is touched** (probe; `project_records.rs:257-275`, `:292-305`).
  - The name is `.prometheon-deleting-<time>-<pid>`. If something is already there, nothing is moved ("is in the way").
  - Look-alikes stay through a failure, a retry and a later delete: a folder named `.prometheon-deleting`, one named `.prometheon-deleting-1-1`, and a link named `.prometheon-deleting-2-2` with its target.
  - After a failure the leftover holds a `.gitignore` and what could not be removed; `git status` does not show it; the 500 names it and says to remove it by hand.
  - The retry answers 204 and removes nothing: the leftover is still there. The folder added again and deleted again with records: 204, the old leftover still there.
- **Failure, then retry.** The project stays in Recently Deleted after the 500, `.prometheon` is gone from its place in one step, and the retry removes no folder: it drops the exclude line and the ticked branches, then forgets the project.


## Orchestrator ruling on the second fix check (2026-12-27)
PASS. Take both misses before the merge: `git ls-files -z` split on NUL (with a test using a folder name Git quotes), and on a retry prune each folder named in the ticked branches before deleting them (with a test). No further fix check; the orchestrator verifies the tests and a full gate on the dev merge.
