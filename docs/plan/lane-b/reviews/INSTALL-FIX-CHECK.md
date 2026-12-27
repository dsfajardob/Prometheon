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
