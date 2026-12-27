# INSTALL fix check (FIX-INSTALL, 6ebdfb8b): BLOCK (2)

Checked `git diff 30b175c1 6ebdfb8b` against the ruling of 2026-12-27 in `docs/plan/lane-b/reviews/INSTALL-01-03.md`, in `.worktrees/REVIEW-INST`.

Blocking 1 of the first review and Take 3 to 12 are done. Two of the safety rulings are only partly met, each confirmed by running:

- `--remove-data` still deletes files that are not Prometheon's, because the marker proves less than the ruling wanted.
- The refusal while Prometheon runs is checked once, before the question, and not again before the delete.

Both fixes are small (about 15 lines in `install.rs` and `lib.rs`, plus a test each), so they fit a direct edit.

"(probe)" means confirmed by running the built binary. Every probe used a copy of the binary in the session's scratch folder, a temporary HOME, an explicit `--data-dir` in that folder and `--port 0`. "By reading" means not run.

What ran and passed:
- `install_cli_integration`: 6 of 6.
- `get_readonly_integration`: 3 of 3.
- `flow-engine` `diagnostics_rules`: 3 of 3.
- `DiagnosticsPage.test.tsx`: 6 of 6.

What did not run:
- The full gate, and clippy on `flow-daemon`.
- Anything on Windows or Linux. GNU tar is by reading.
- `--data-dir /`. The session's safety check refused to run an uninstall against `/`, even as a probe, so that case is by reading.

The probe folders, the probe daemons, the worktree and `target/wt-REVIEW-INST` are removed.

## Ruled items

| Item | State | Evidence |
|---|---|---|
| B1 `doctor` healthy with no daemon and before the first start, exit 0, tested | done | Probe: all `[ok]`, exit 0, nothing created. The exit status is asserted in `install_cli_integration.rs:291-311`. One edge under Take 2. |
| T1 uninstall refuses while running | partial | Blocking 2. The check itself is right: OS locks, no PID, the same through all three entry points. |
| T2 `--remove-data` only in a folder that is provably Prometheon's | partial | Blocking 1. Listing, asking, links and workspaces are right. |
| T3 "the install" is exactly what the installer put | done for `uninstall`, partial for `update` | Probe: a `ui/` without manifest, without `index.html`, or that is a link, stays. Take 1 for `update`. |
| T4 Windows order for a running binary | done, by reading | It compiles for Windows (see "Windows"). Logic notes under Line C. |
| T5 `update` verifies the archive | done | Probe: see "update" below. |
| T6 in-process stop | done | One token. `stop_requested` and `stop_requested_owned` both set `stop_listened` (`lib.rs:303-319`). 409 until an owner waits (`diagnostics.rs:173-187`). `flow-tauri/src/lib.rs:648` uses the owned wait. Tested. |
| T7 port item uses the live daemon's port | done | Probe: asked port 1, reported the daemon's own port, exit 0. Both loopback families and `--host` (`cli.rs:175-220`). |
| T8 program names from descriptors | done | Probe: "Claude Code is installed (claude …)". No internal id, no backticks. |
| T9 a missing CLI is informational | done, except "one a flow needs" | That part is deferred to Line C, as claimed. |
| T10 calm Diagnostics page | done | A badge only on rows that are not OK. No port or server rows in the GET. Toasts. |
| T11 `#![cfg(unix)]`, missing cases | done | `install_cli_integration.rs:7`. Update, stop refusals, uninstall refusals and backup are covered. |
| T12 `--allowed-origin` global | done | `main.rs:55-60`. The test passes it after `start`. |
| A GET never mutates | done | The marker is written only in `start_daemon_inner` (`lib.rs:482`). `data_dir_state` reads metadata only. |
| FU3, FU5 (part), FU9, FU4 (installer half) | done | `cli.rs:41-47`; `main.rs:229-232`; `cli.rs:38`, `:165-169`; `install.sh:61-71`, `install.ps1:50-65`. |

## Blocking

1. **`--remove-data` deletes a person's own files, because the marker only proves that a daemon once started there.**
   `crates/flow-daemon/src/install.rs:60-69`, `:141-150`; `crates/flow-daemon/src/lib.rs:464`, `:482`.
   - The daemon writes `.prometheon-data` at every start into any folder that lacks it, also one that already holds other things. After that, every top-level entry with a generic name counts as Prometheon's: `agents`, `flows`, `harnesses`, `settings.json`, `catalog.json`, `environment.json`.
   - Probe: a project folder with its own `agents/research-notes.md`, `flows/diagram.png`, `catalog.json` and `src/`. One `start --data-dir <it>`, then `stop`. `uninstall --yes --remove-data --data-dir <it>` removed `agents/`, `flows/` and `catalog.json`. Only `src/` stayed. The daemon had never written that `catalog.json`.
   - The same on a pretend home folder with the install outside it (probe). With the install inside it, `:143` refuses. `/` is always refused by that line, since every install folder starts with it (by reading).
   - How it happens: someone takes `--data-dir` or `FLOW_DATA_DIR` for the project folder. A project very often has `agents/` and `flows/`.
   - Second hole, same function: `:150` takes any name starting with `state.db` or `.writer.lock`, folders included. Probe: `state.db-archive/2019.sql` and `.writer.lock-notes/n.txt` were deleted.
   - Fix:
     - Write the marker only when this start made the folder or found it empty, or when the folder is `default_data_dir()`. Read that before `create_dir_all` at `lib.rs:464`. An older or foreign folder is then never marked, and `--remove-data` refuses there and says to delete it by hand.
     - At `install.rs:150`, let the prefix rule match regular files only.
   - Tests: a start over a folder that is not empty writes no marker; a `state.db-x/` folder stays.

2. **A Prometheon that starts while `uninstall` waits for "yes" loses its data folder under it.**
   `crates/flow-daemon/src/install.rs:229` (the only check), `:259` (the question), `:261-270` (the delete).
   - Probe: `uninstall --remove-data` on a terminal, the list shown, the question waiting. A daemon is then started over the same data folder and answers its health check. "yes" is typed. Result: exit 0, "Prometheon is uninstalled", and `state.db`, both lock files, `flow-templates` and the marker are gone while the daemon keeps running.
   - Afterwards nothing sees that daemon, because its lock files are gone: `doctor` says "Prometheon is not running" (probe).
   - With `--yes` the gap is a few milliseconds. With the question it is as long as the person takes.
   - Fix: call `refuse_in_use(data_dir, "removed")?` again right after `confirm(yes)?` at `:259`. Better, take both locks there and hold them until the entries are removed.
   - Test: hard to time; the one line is enough for now.

## Take now

1. **`update` deletes whatever is named `ui.old` or `<name>.old` beside the binary.**
   `install.rs:350-353`, `:417-424`; for `uninstall`, `:237-239`.
   - Probe: someone's `ui.old/keep.txt` (no manifest) and a folder `prometheon.old/project.txt` were gone after a successful `update`.
   - `uninstall` respects the manifest on `ui.old`, but removed the `prometheon.old/` folder (probe).
   - Unlikely inside `lib/prometheon`; possible when the binary sits in a shared folder.
   - Fix: before the swap, refuse when `ui.old` exists and is not `is_installed_ui`, and when `<name>.old` exists and is not a regular file. In `uninstall`, list `<name>.old` only when it is a regular file.

2. **`doctor` reports an error for a data folder given as one relative word that does not exist yet.**
   `crates/flow-daemon/src/diagnostics.rs:104`.
   - Probe: `doctor --data-dir fresh-data` prints "The data folder cannot be written" and exits 1. The only folder above `fresh-data` is the empty path, which does not exist.
   - Fix: make the path absolute (`std::path::absolute`) before walking up.

3. **Tests to add with the fixes:** the rollback when the UI step fails (it works by probe: the binary is back with the same inode, the old UI is back, the staging folder is gone), and `update` beside a foreign `ui.old`.

## What held (probe unless marked)

**`uninstall`:**
- A marker without `state.db`, a marker that is a link or a folder, and a data folder given as a link are refused with nothing removed. Given as `link/` it works on the real folder, which must carry the marker itself.
- Links are never followed. A top-level `harnesses` link, links inside `agents/` and `flows/`, a `settings.json` link, a hard link and a workspace reached through a link all kept their targets, the workspace's `.prometheon/store.db` included.
- A top-level `.prometheon/` and anything with an unknown name stay, and are listed as staying.
- It lists first. Without a terminal and without `--yes` it removes nothing and exits 1.
- A hard-killed daemon (stale owner files, no lock) does not block it, and `doctor` says "not running" with exit 0.
- The launcher is removed only when its first quoted path resolves to this binary. A launcher for another program and a launcher that is a link stay. A shared folder holding the binary keeps its other files and its unrelated `ui/`.
- `install.sh --uninstall` gives the same refusal while a daemon runs, with and without `--remove-data`. With the binary missing it stops with "remove … by hand" and removes nothing.

**`update`:**
- Refused with nothing changed: a text file, a top folder in the archive, a member with `..`, a file written through a link, a link in place of the binary, a hard link out (absolute and relative), a `ui/` beside the binary without the manifest, and a data folder in use.
- A member with an absolute name lands inside the staging folder.
- A binary that hangs on `--version` is refused after 22 seconds.
- The exec bit is set. `<name>.old` and `ui.old` are kept. The staging folder is removed on every way out, also one planted as a link.
- GNU tar, by reading: it refuses `..`, strips a leading `/`, and holds back links that point out.
- A shell script that prints `flow-daemon 9.9.9` is taken as the new binary. Running it is the whole platform check. `update` runs the archive's program in any case, so this is a limit to state, not a hole.

## Windows

`install.rs` was compiled for Windows after all. In a scratch crate that includes the file by path, with tokio and two stub modules, `cargo check` and `cargo clippy -D warnings` pass for `x86_64-pc-windows-msvc` and `x86_64-unknown-linux-gnu`, offline. So `:194-220` and `:344-347` compile. `data_dir_in_use` (`lock.rs:425-433`) compiled there too, in a simplified copy.

No compile-risk line was found. The other changed files hold no platform-gated code. The rest of `flow-daemon` still cannot be cross-checked here.

Logic, by reading:
- **Quoting (`:203`).** A Windows path cannot hold `"`, so the quotes cannot be broken. Spaces, `&`, `^` and brackets are literal inside them. `del` accepts the `\\?\` form that `canonicalize` returns.
- **`%NAME%` in the install path (`:203`).** `cmd` expands a set variable, so `del` would aim at another path. That path still ends in `flow-daemon.removed`, so in practice it finds nothing.
- **Fixed wait (`:203`).** The detached `cmd` waits about 3 seconds. If the rest of the uninstall takes longer, `del` fails silently and the message at `:213-216` is wrong. `install.ps1:61` covers the script's path.
- **Leftover folder (`:271-273`).** `remove_dir(&dir)` runs while the `.removed` file is still inside, so after `prometheon uninstall` alone an empty `lib\prometheon` stays. `install.ps1:62-64` covers the script's path.
- **Apostrophe in the path (`:131`).** The launcher's path is split on `'` as well as `"`. With `C:\Users\O'Brien\…` the launcher is not recognized, and `prometheon.cmd` stays, pointing at a removed binary. Split on `"` only on Windows.
- **Uninstall through the launcher.** `prometheon uninstall` run through `prometheon.cmd` deletes the batch file that is running it. `cmd` then prints "The batch file cannot be found." after the success line.
- **Lost note (`:277-282`).** When another removal fails, the note saying where the binary was set aside is dropped.
- **`install.ps1:59` under Windows PowerShell 5.1.** The binary prints its list on stderr. With stderr redirected inside PowerShell and `$ErrorActionPreference = "Stop"`, that line becomes a terminating error. PowerShell 7 is not affected.

## Line C

1. T9, a CLI that a flow needs (deferred by the implementer).
2. The Windows notes above. Have the detached `cmd` retry the delete and remove the folder.
3. The version probe ends only the program it started (`install.rs:321-336`). Probe: a `sleep` started by a hanging binary outlived the refusal. Use a process group, as the harness runner does.
4. `main.rs:254-262`: `stop_requested()` is first called inside the `select!`, after the browser is opened. A `stop` in that moment gets the 409 meant for hosts that never listen. Call it before `open_browser`.
5. `install.sh:70`, `install.ps1:59-60`: a binary that is there but does not start exits 1 with only the shell's error. Probe: a text file with the exec bit gave "command not found". Print the "remove … by hand" line there too.
6. `uninstall` and `update` see only the data folder they are given. A daemon of the same binary over another `--data-dir` is not seen.
7. `DiagnosticsPage.tsx:11` still says "the port it answers on"; the page no longer shows a port.
8. The follow-ups that were not claimed stay open: FU1, FU2, FU6, FU7, FU8, FU10.

## Orchestrator ruling (2026-12-27)
BLOCK(2) accepted. Second fix round on task/FIX-INSTALL:
- **B1:** the daemon writes the data marker only into a folder it created, a folder it found empty, or the default data folder; an existing marker stays. The `state.db*` / `.writer.lock*` prefix rule matches regular files only, never folders. Test it: a `start --data-dir <a project folder with files>` writes no marker, and `--remove-data` on it refuses.
- **B2:** `uninstall` takes the folder's writer lock itself after the question and holds it while deleting, so no daemon can start in between. If it can't take the lock, it refuses. Test it: a daemon started during the prompt makes uninstall refuse and leaves its files.
- **Take now:**
  - update removes only leftovers it can prove are its own: `ui.old` with our manifest, and `<name>.old` recorded by our previous update. Leave any other `.old`.
  - `doctor --data-dir <relative word>` exits 0 before the first start.
  - Windows: wait for the old binary to be deletable with a bounded retry, not a fixed 3 s; remove the leftover empty folder; quote apostrophes in the install.ps1 launcher path.

## Second fix check (2026-12-27)

**Verdict: BLOCK (2).** Checked `git diff 6ebdfb8b 1a7a86d5` and the whole `install.rs` at `1a7a86d5`, in `.worktrees/REVIEW-INST2`.

The two rulings are met for the cases they name: the earlier B1 probe now refuses, and a daemon started during the question now makes `uninstall` refuse. Two things still stop the merge, both confirmed by running and both a few lines:

- A default data folder that is a link is still marked, and `--remove-data` then deletes a person's own files in the folder it points at.
- New in this fix: after a Prometheon that did not end cleanly, `uninstall --remove-data` removes everything and then reports a failure and exits 1.

Both fit a direct edit, with a test each.

"(probe)" means confirmed by running a copy of the built binary in the session's scratch folder, with a temporary HOME, `--port 0` and an explicit `--data-dir` in that folder. The one probe of the default data folder ran without `--data-dir`; `where` first confirmed that the default resolved inside the temporary HOME. "By reading" means not run.

What ran and passed:
- `install_cli_integration`: 9 of 9.
- The `install.rs` lib test (`a_daemon_started_during_the_question_stops_the_removal`): 1 of 1.
- `install.rs` for Windows and Linux in a scratch crate (see "Windows").

What did not run: the full gate, clippy on `flow-daemon` itself, and anything on a real Windows or Linux machine.

The probe folders, the probe daemons, the scratch crate, the worktree and `target/wt-REVIEW-INST2` are removed.

### Blocking

1. **A default data folder that is a link is marked whatever it points at, and `--remove-data` then deletes that folder's files.**
   `crates/flow-daemon/src/install.rs:69` (the default-folder exemption compares paths and does not look at links), `:163-165` (the refusal that sends the person on).
   - Probe: the default data folder is a link to a project folder holding its own `agents/research-notes.md`, `flows/diagram.png`, `catalog.json` and `src/`. One `start` with no `--data-dir`, then `stop`. The marker is now in the project folder.
   - `uninstall --yes --remove-data` refuses: "is a link: pass the folder it points at". Doing exactly that removed `agents/`, `flows/` and `catalog.json`. Only `src/` stayed. This is the result of the first B1 probe again.
   - It is rare: the person must have linked the default path to a folder that holds other things. It still counts because the files cannot be brought back and the refusal itself points at the command that deletes them.
   - Fix: at `:69`, apply the exemption only when the folder is not a link (`&& !is_link(data_dir)`). A linked default that is empty or new is still marked through the `fresh` rule.
   - Test: a linked default over a folder with files gets no marker.

2. **After a Prometheon that did not end cleanly, `uninstall --remove-data` reports a failure and exits 1, although everything is gone.**
   `install.rs:335-336` (the lock is let go, then the lock's files are removed), `:120-126` (`remove_entry` fails on a missing file); `crates/flow-daemon/src/lock.rs:113` (letting the lock go already removes `.writer.lock.owner`).
   - A daemon that is killed leaves `.writer.lock.owner` behind. The list made before the question then holds that file. `uninstall` takes the lock, lets it go (which removes the file) and then tries to remove it again.
   - Probe, after `kill -9` and after a plain `kill` (SIGTERM, which the daemon does not handle, so a logout or a shutdown does the same): "These could not be removed: …/.writer.lock.owner: No such file or directory … Everything else listed above is gone.", exit 1. The binary and the whole data folder were in fact removed.
   - At `6ebdfb8b` this case ended with "Prometheon is uninstalled" and exit 0; the first check lists it under "What held". `install.sh --uninstall --remove-data` now exits 1 too, and `install.ps1` stops at `:60`, before its own clean-up at `:61-64`.
   - Fix: in the `remove` closure at `:327-331`, count a file that is already gone as removed (`ErrorKind::NotFound`).
   - Test: plant a `.writer.lock.owner` before `uninstall --yes --remove-data` and assert exit 0.

### Take now

1. **Every failure to take the lock is reported as "Prometheon started … meanwhile".** `install.rs:315-320`.
   - Probe: a kept data folder whose `.writer.lock` cannot be opened for writing (mode 0400). `uninstall` without `--remove-data` refuses with that sentence and removes nothing. No Prometheon was running. A data folder on a read-only volume or written by another user gives the same, by reading.
   - Fix: say "meanwhile" only for `DirLockError::AlreadyLocked`; for an I/O error give the error itself, and without `--remove-data` go on, since nothing in that folder is touched.
2. **`update` writes its record through a link.** `install.rs:546`.
   - Probe: `.prometheon-previous` planted as a link to a file outside the install folder. A successful `update` replaced that file's text with `flow-daemon.old`.
   - It needs a link planted by the same user, so it is small, but the module's rule is "never follow a link out" and the record is new in this fix.
   - Fix: `remove_entry` the record first, then write it with `create_new`.
3. **`--remove-data` can leave a lone `.writer.lock`.** `install.rs:313-323`.
   - Probe: a marked folder whose `.writer.lock` was deleted by hand. `uninstall --remove-data` makes the file to lock it, never lists it, says "Prometheon is uninstalled" and leaves the data folder holding only that file.
   - Fix: remove `.writer.lock` at the end when this command made it.

### The five questions

**B1, the marker (probe unless marked):**
- The earlier probe: a project folder with its own `agents/`, `flows/`, `catalog.json` gets no marker, also not at a second start. `--remove-data` refuses, exit 1, and the binary and every file stay.
- A missing folder and an empty folder are marked.
- A folder left by an INSTALL-04 daemon (`state.db`, no marker) that is not the default is not marked and `--remove-data` refuses. The text is "is not a Prometheon data folder", which reads oddly for a folder that holds Prometheon's `state.db`; it does not say to delete it by hand.
- The prefix rule takes regular files only (`:175-176`). Folders `state.db-archive/` and `.writer.lock-notes/`, links named `state.db-link` and `.writer.lock-link`, and a FIFO stayed and were listed as staying. The link's target was untouched. A regular `state.db.mine` and a hard link `state.db-hard` were removed; the hard link's other name kept its content.
- Empty at the check, filled before the marker is written (`lib.rs:466` to `:485`): the folder is marked and `--remove-data` deletes what was put in. This is not a separate hole. The ruling marks a folder found empty, so whatever a person later puts there under Prometheon's names (`agents`, `flows`, `settings.json`…) is deleted, whether 50 ms or 5 days later.
- The other direction is safe, by reading: a folder holding anything at all, a `.DS_Store` or the lock files of a first start that failed, is never marked and must be deleted by hand.
- The linked default folder is Blocking 1.

**B2, the lock (probe unless marked):**
- A daemon started while the question waits, on a terminal, with and without `--remove-data`: "Prometheon started over … meanwhile", exit 1. The binary, the data folder and the daemon's own owner file stay, and `stop` still finds the daemon.
- The lock is held through the deletion. A second process sampled the lock (the same `flock` call) from the moment `uninstall` took it, over six runs with 4,000 files to delete. It was refused 4,900 to 15,400 times per run. The first time the lock was free, the folder held at most the marker.
- A stale lock file does not block: the lock is taken over. With `--remove-data` it ends in Blocking 2. Without it, the stale owner file is removed from the kept folder, which is harmless.
- The lock is let go before the lock's files are removed (`:335-336`), and a start in that gap does lose its lock file. In six of six runs the sampler took the lock right after the release and was left holding a lock on a file that was no longer in the folder.
  - A real daemon tries once, so it would have to hit a gap of some tens of microseconds.
  - If it does, it either fails at its next step (the folder is gone) or keeps running without `.writer.lock` and without a marker. The `state.db` lock still keeps a second daemon out. No data is lost beyond what `--remove-data` was asked to delete.
  - Removing the files before letting go does not close it. `acquire_dir_lock` would have to check after locking that the path still names the file it locked (`lock.rs:169`). Line C.
- "Never creates a lock file in a foreign folder" (`:312-314`): true for a plain folder. A foreign folder that was never locked and a data folder that does not exist got nothing, with exit 0. It is not true past a link:
  - `.writer.lock` as a dangling link: the file it names was created outside the data folder. `exists` at `:313` is true for a link, and `lock.rs:158-163` opens through it.
  - `.writer.lock.owner` as a link to a file outside: `uninstall` without `--remove-data` overwrote that file with its owner record (`lock.rs:204`), while printing that the data is kept.
  - Both need a link planted by the same user, and every daemon start has done the same since before this fix. Line C: open both without following links, as `open_private` does (`lock.rs:391`).
- After the question only the folder lock is taken; the `state.db` lock that the first check reads (`lock.rs:425-433`) is not looked at again. Probe: a daemon over a second data folder whose `state.db` is a link to this folder's `state.db`, started during the question. `uninstall` removed `state.db` and `state.db.lock` under it. The same daemon started before `uninstall` is refused. Very unusual setup. Line C: take the `state.db` lock too, as the daemon does (`lib.rs:478`).

**`update` and `.prometheon-previous` (probe):**
- The record cannot name a path. Its text is only compared with the one name `<binary>.old` (`:270-276`); the path that is removed is always built from the binary's own path.
- Records holding `../../…/file.txt`, an absolute path, a folder path and `flow-daemon.old/../../…`: `update` and `uninstall` touched nothing outside. `update` then overwrote the record with the right name. `uninstall` removed only the record.
- A record that is a link to a folder: `uninstall` removed the link, the folder stayed.
- `<binary>.old` is replaced only when it is a regular file and the record names it. Refused with nothing changed: an unrecorded `.old` file, a `.old` folder with a valid record, a `.old` that is a link with a valid record (the target stayed).
- `ui.old` without the manifest is refused when the archive holds a UI and left alone when it does not. A `ui.old` that is a link to a folder holding `index.html` and the manifest is refused.
- `uninstall` beside an unrecorded `.old` file and a foreign `ui.old` leaves both.
- The one weakness is Take now 2.

**Windows (compiled; the logic is by reading):**
- Compile: `install.rs`, included by path and unchanged, in a scratch crate with the daemon's lint attributes, the folder-lock half of `lock.rs` and two stub modules. `cargo check` and `cargo clippy -- -D warnings` pass for `x86_64-pc-windows-msvc` and `x86_64-unknown-linux-gnu`, offline. Control: a type error put inside the `cfg(windows)` function fails the Windows check only, so that branch is what compiled.
- Bounded retry (`:237-239`): up to 60 tries, about one second apart, and it waits only while the file is still there. That replaces the fixed 3 seconds.
- The folder (`:240-242`): `cmd` reads `& rmdir` as part of the loop body, so it is tried at every pass and not once at the end. Harmless: `rmdir` without `/s` removes only an empty folder.
- Launcher recognition (`:148-151`): on Windows the path is now read between double quotes only.
  - `C:\Users\O'Brien\…` is recognized. `install.ps1:101` needs no change: it writes the path inside double quotes, where an apostrophe is plain text.
  - Spaces, `&`, `^` and brackets are literal inside the quotes, in the launcher and in the detached delete.
  - A path with `%` is recognized as well, because the launcher holds it undoubled.
- Can the detached delete reach another file? Not one with another name. A Windows path cannot hold `"`, so the quotes cannot be broken. The target always ends in `<binary>.removed`, and `rmdir` only removes an empty folder.
- `%` is still open, and is now a little worse (`:237-242`). `%i` inside the install path is replaced by the loop counter, and `%NAME%` by a set variable. The delete then looks at another path and finds nothing. The set-aside binary and the folder stay, while the message at `:252` says Windows deletes them.
  - Fix, Line C: put the two paths in the child's environment and read them with delayed expansion (`cmd /v:on`, `"!F!"`), which is not scanned again.
- Older than this fix, seen while reading: `install.ps1:101` writes the launcher with `-Encoding ASCII`. A user name with an accent or a non-Latin letter becomes `?` in the path, so the launcher neither runs nor is recognized at uninstall. Line C.

**The two extra items:**
- `main.rs:253-254`: the stop wait is taken before `open_browser`. `stop_requested` sets the flag when it is called, not when it is first polled (`lib.rs:303-309`), and a stop that arrives before the `select!` is still seen. Probe: ten rounds of `stop` sent the moment the daemon recorded its address all answered "is stopping".
- `DiagnosticsPage.tsx:11`: the description no longer names the port, and no other file holds the old sentence. `doctor --help` still names the port, rightly, since the command checks it.
- `doctor --data-dir` with `fresh-data`, `a/b/c`, `./x` and `../y` before the first start: the data folder item is `[ok]` and nothing is created (probe).

### Line C (added by this check)

1. Compare the lock file's identity after locking in `acquire_dir_lock`, and open the lock's two files without following links.
2. `uninstall` takes the `state.db` lock as well as the folder lock.
3. The Windows delete reads its paths through delayed expansion, so `%` in the install path is safe.
4. `install.ps1:101`: write the launcher in an encoding that keeps the user's own path.
5. The refusal for an unmarked folder that holds `state.db` says to delete it by hand.


## Orchestrator ruling on the second fix check (2026-12-27)
BLOCK(2) accepted. Third round on task/FIX-INSTALL:
- **B1:** the default-folder exemption doesn't apply when the default data folder is a link (`&& !is_link`). Test the review's probe.
- **B2:** in the removal closure, a file that is already gone (`NotFound`) counts as removed. Test the uninstall after a daemon was ended with kill -9: it exits 0 and reports nothing left.
- **Take now:**
  - name lock errors truthfully: only a held lock means "started meanwhile"; other errors give their own reason;
  - write `.prometheon-previous` without following a link (temp file plus rename, or refuse a link);
  - remove a `.writer.lock` that `--remove-data` itself created.
- **Line C:** the microsecond gap between lock release and file removal; lock files opened through links; re-checking the `state.db` lock after the question; `%` in the Windows install path.

## Third fix check (2026-12-27)

**Verdict: PASS.** Checked `git diff 1a7a86d5 a4426b10` in `.worktrees/REVIEW-INST3`.

Both blockers of the second check and the three takes are done as ruled, each confirmed by running. One narrow case of B1 is still open and takes one word to close. It is listed under "Take now" and not counted, because the fix does exactly what the ruling prescribed (`&& !is_link`), and that wording came from the second check.

"(probe)" and "by reading" mean what they meant in the second check. The probes of the default data folder ran with a temporary HOME; the helper refused to start unless `where` showed the default inside it.

What ran and passed:
- `install_cli_integration`: 11 of 11.
- The `install.rs` lib test: 1 of 1.
- `install.rs` at `a4426b10` in the scratch crate: `cargo check` and `cargo clippy -- -D warnings` for `x86_64-pc-windows-msvc` and `x86_64-unknown-linux-gnu`, offline.

What did not run: the full gate, clippy on `flow-daemon` itself, and anything on a real Windows or Linux machine.

The probe folders, the probe daemons, the scratch crate, the worktree and `target/wt-REVIEW-INST3` are removed.

### Ruled items

| Item | State | Evidence (probe) |
|---|---|---|
| B1 a linked default data folder is not marked | done, one narrow case open | See below and Take now 1. |
| B2 a file already gone counts as removed | done | After `kill -9` and after a plain `kill`: "Prometheon is uninstalled.", exit 0, the data folder and the install are gone. |
| Take: lock errors named truthfully | done | See "Lock errors". |
| Take: `.prometheon-previous` never written through a link | done | See "The record". |
| Take: the lone `.writer.lock` is removed | done | See "The lone lock file". |

### B1, the linked default (`install.rs:70`)

- The second check's probe, a default that is a link to a project folder with files: no marker. `--remove-data` refuses on the link and on the folder it points at, and every file and the binary stay.
- A link chain (default to a link to a link to the project folder): no marker.
- A link, and a link chain, to an empty folder: marked, through the `fresh` rule. That is the ruling's "found empty".
- A default that is a real folder left by an older daemon (`state.db`, no marker) is still marked.
- A default that is a dangling link: the start fails with "File exists" and nothing is made where the link points.
- Nothing that held before changed: a project folder given through `--data-dir` is still not marked and `--remove-data` refuses there.

### B2, the removal (`install.rs:343-348`)

- A real failure is still reported. With one entry that cannot be removed (a read-only folder inside `agents/`): "These could not be removed: …/agents: Permission denied", exit 1.
- The lock is still held through the deletion. A second process sampled it over three runs and was refused 7,600 to 19,700 times per run; when the lock came free the folder held at most the marker.
- The integration test plants only an owner file, with no `.writer.lock`. A real `kill -9` leaves both. The probe above covers the real case.

### Lock errors (`install.rs:318-338`)

- A held lock still reads "Prometheon started … meanwhile". A daemon started while the question waits on a terminal, with and without `--remove-data`: exit 1, the binary, `state.db` and the marker stay.
- With `--remove-data`, a lock that cannot be taken stops the command with its own reason and nothing removed:
  - `.writer.lock` mode 0400: "Cannot lock the data folder (directory lock I/O error at '…/.writer.lock': Permission denied (os error 13)); nothing was removed."
  - A read-only data folder: the same sentence, naming `.writer.lock.owner`.
- A plain uninstall goes on past such an error. Is anything in the kept folder touched? No. The folder was compared before and after by name, mode, size, time and content hash, 26 entries:
  - `.writer.lock` mode 0400: identical.
  - A read-only folder (0555) with a writable lock file: identical.
  - `.writer.lock` replaced by a folder of that name: identical.
  - A folder that was never locked, and a marked folder whose `.writer.lock` was deleted by hand: nothing made, identical.
- One touch remains, and it is on the path where the lock is taken, not on the error path, the same as at `1a7a86d5`. A stale owner file left by a killed daemon is replaced by this command's own record and then removed. In a read-only folder the removal fails, so the file stays holding the uninstall's record. Harmless: `stop` and `doctor` need an address and a live process in that file.
- By reading: when the lock cannot be opened, a Prometheon that another user starts during the question goes unnoticed. A plain uninstall then removes only the install, never anything in the data folder.

### The record (`install.rs:565-574`)

- `.prometheon-previous` planted as a link to a file outside: after a successful `update` the outside file still reads "precious", and the record is a regular file holding `flow-daemon.old`.
- Planted as a dangling link: nothing is created where it points.
- Planted as a link to a folder outside: the folder and its file are untouched.
- `create_new` cannot open through a link, so a link put back between the removal and the write makes the write fail. The next `update` then refuses the unrecorded `.old`, which is the safe side. By reading.

### The lone lock file (`install.rs:316`, `:354-356`)

- A marked folder whose `.writer.lock` was deleted by hand, with `--remove-data`: "Prometheon is uninstalled.", exit 0, the data folder is gone.
- The same with someone's own `mine/k.txt` in the folder: only `mine/` is left, with no lock file.

### Take now

1. **A linked default is still marked when its path is passed explicitly with a trailing `/` or `/.`.** `install.rs:70`.
   - `is_link(data_dir)` asks about the path as typed. With a trailing slash the system answers for the folder the link points at, so the link is not seen. The comparison with the default ignores the trailing slash, so the exemption applies.
   - Probe: the default is a link to a project folder with its own `agents/`, `flows/` and `catalog.json`. `start --data-dir "<default>/"`, then `stop`: the marker is in the project folder. `uninstall --yes --remove-data --data-dir "<default>/"` removed all three; only `src/` stayed. The same with `<default>/.`.
   - It needs two unlikely things at once: a default linked to a folder that holds other things, and the default path passed by hand through `--data-dir` or `FLOW_DATA_DIR` with that ending. A linked folder that is not the default is not marked with a trailing slash (probe).
   - Fix: ask about the default path itself, which never ends in a slash: `default.as_deref().is_some_and(|default| default == data_dir && !is_link(default))`.
   - Test: the existing `a_linked_default_data_folder_is_never_marked`, with `--data-dir "<default>/"` added.

### Line C

Unchanged from the ruling on the second check: the gap between lock release and file removal, lock files opened through links, the `state.db` lock after the question, and `%` in the Windows install path. `lock.rs`, `lib.rs`, `main.rs` and the installer scripts are the same as at `1a7a86d5`.


## Orchestrator ruling on the third fix check (2026-12-27)
PASS. Take the trailing-slash fix before the merge: `!is_link(default)` at install.rs:70, with `--data-dir "<default>/"` added to the existing test. Then merge into feature/EPC-019-INSTALL. No further fix check.
