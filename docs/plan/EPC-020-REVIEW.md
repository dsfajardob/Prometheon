# EPC-020 PLATFORM review: PASS

Reviewed `git diff review/base-020 HEAD` (HEAD `2f868f3f`, PLATFORM-01..05 and their joins with INSTALL's `main.rs` / `cli.rs`) in `.worktrees/REVIEW-020`. Nothing blocks the merge; six items belong in the fix round.

"(probe)" means confirmed by running a single test file over `FakePlatformServices` (Rust) or stub clients (vitest). The probe files are deleted and the worktree is clean. Nothing was run on Windows or Linux: findings about them are from reading and say so.

## Blocking

None.

## Take with the fix round

1. `crates/flow-daemon/src/platform_routes.rs:263-285` (`path_allowed`), used at `:245-257`. The allow-list admits everything below the data folder and the project folders, files included, and hands it to the OS launcher. A script or an app bundle inside a project is therefore started, not shown: `<project>/run.command` and `<project>/Evil.app` both answer `opened` and reach the opener (probe); on Windows `explorer.exe` does the same for a `.bat` or `.exe`. The acceptance names the folders only, and the one caller (the Settings button) sends a folder. It does not block because the boundary holds (Rulings 5) and no caller sends a file today, but the route should not be able to start programs. Fix: open folders only, and on macOS not a bundle (a folder ending in `.app` is launched by `open`); reveal a file in the file manager or refuse it.

2. `platform_routes.rs:264` against `:257`. The path that is checked is the canonical one; the path that is opened is the request's. A daemon started with a relative data folder (`--data-dir data`; `DaemonConfig::default()` is `.flow-data`) reports that relative path from `GET /api/settings/storage`, the route allows it, and the opener refuses it: "Open data folder" always answers `failed: only a full path can be opened` (probe). It also means a link changed between the check and the open is followed unchecked. Fix: hand the canonical path to the opener. On Windows `canonicalize` adds a `\\?\` prefix that `explorer.exe` may not take: strip it (not run).

3. `platform_routes.rs:288-302` (`is_loopback_url`). The hand parsing lets through text that no browser reads as a loopback address, and anything at all after the host: `http://[::1]evil.example/`, `http://localhost:80:80/`, a path holding `"` and `,`, and a path holding a line break all answer `opened` (probe). `preview_manager.rs:78-87` (`check_url`) already refuses whitespace and control characters. On Windows this text goes to `explorer.exe` (`crates/flow-harnesses/src/platform/windows.rs:77-79`), which splits its own command line at commas and quotes, so a URL or a folder holding `,` may open something else (not run). Fix: parse with `http::Uri` as `NormalizedOrigin` does, require a host that is `localhost` or a loopback IP and a numeric port, and refuse control characters, whitespace and `"`.

4. `crates/flow-daemon/src/session_driver.rs:884-889`. The share of the guard follows `halt.is_none()`, not whether work is going on, which is wrong in both directions. (a) A pausing or finishing session gives its share back at the driver's next wake while its CLI still runs: with status `Pausing` and the CLI alive, one ask took `awake_held` from 1 to 0 (probe). A sibling run that ends or a round event wakes the driver the same way. (b) An ended session whose status is not `Cancelled` or `Stopped` has no halt, so every later pass over it takes a guard and drops it, one `caffeinate` or `systemd-inhibit` started and killed per wake: three passes over a `Completed` session took `awake_acquired` from 1 to 4 (probe). Fix, one rule for both: hold while `self.running` or `self.checking` is not empty.

5. `packages/canvas/src/settings/RuntimeLimitsSection.tsx:84` and `:99`. Runtime and limits now shows two switches for `keep_awake_while_running`: the older one in `packages/canvas/src/pages/SettingsGeneralPanel.tsx:231-243` and the new one in `packages/canvas/src/platform/PlatformServicesPanel.tsx:113-125`. Each reads the setting once and keeps its own state, so turning the new one on leaves the older one showing off on the same screen (probe). `DESIGN.md` §6: "DON'T show the same control twice on one screen". Fix: remove the older switch (PLATFORM-05 criterion 2 puts the toggle in the panel) and move its case at `packages/canvas/src/home/HomeOverviewPage.test.tsx:717-728`.

6. `PlatformServicesPanel.tsx:147-151`, fed by `crates/flow-harnesses/src/platform.rs:1608-1617`. A tool that serves two services (`open`, `xdg-open`) is listed twice in `host_tools`, so its "is not installed" line renders twice under one React key (React warns), below two capability rows that already carry the same guidance: four lines for one missing tool (probe). The line also tells a macOS user to install `caffeinate`, `osascript` or `open` "with your system's package manager", although they are part of macOS. Fix: drop the list, since each capability row already shows the backend's guidance, or list each tool name once with that guidance.

## Follow-ups

1. `crates/flow-daemon/src/preview_manager.rs:94-108` (`spawn_open`) is a second OS opener outside `PlatformServices` (`open`, `xdg-open`, `rundll32 url.dll,FileProtocolHandler`). The launcher's Windows opener changed from that `rundll32` to `explorer.exe`, which has never run. Route `HostPreviewOpener` through the platform and settle on one Windows command.

2. `crates/flow-harnesses/src/platform.rs:329-352` and `:1475-1477` (`adopt`). `adopt` takes any pid. Pid 1 becomes group 1, and `kill()` or a plain drop then calls `kill(-1, SIGKILL)` (`:511-520` only stops at 0), which signals every process of the user. Dropping the box also ends the group with no way to disarm it after a clean exit, so a reused pid can be hit. No production code calls `adopt` yet. Before one does: refuse a pid of 1 or less and add the disarm the notes already list.

3. `platform.rs:1632-1658` with `platform_routes.rs:107-111`. `held` says a guard object exists, not that the computer is kept awake. A `systemd-inhibit` that polkit refuses, or a `tail` without `--pid` (BusyBox), exits at once and the guard stays. A `try_wait` on the child would notice. Linux only, not run.

4. `crates/flow-harnesses/src/platform/paths.rs:57-81`. The trait's `is_writable_dir` creates and removes a file in the folder and has no production caller; the daemon's probes use `may_write` (`:100-111`), which writes nothing. A GET handler that adopts the trait method would break "a GET never changes state". Make the trait method the one that writes nothing, or say in its doc that it writes.

5. `paths.rs:143-146` (`find_on_path`). Relative and empty `PATH` entries are joined as they are, so a file named `open`, `xdg-open` or `notify-send` in the daemon's current folder is taken when `PATH` holds `.` or an empty entry. The CLI detector filters these (`crates/flow-harnesses/src/provider_detect.rs:287`); filter by `is_absolute()` here too.

6. `platform.rs:12-36`. The macro's `open_path` and `open_url` call `self.open`, and the trait's default `open` calls them back. A backend that uses the macro without its own `open` recurses until the stack ends. Nothing enforces the override.

7. `platform_routes.rs:63-70`. `PlatformHub::default()` puts `FakePlatformServices` into non-test code so that `SessionDrivers` can derive `Default`. No production path uses it today (only `lib.rs:605-611` builds the hub). Gate it behind `cfg(any(test, feature = "test-support"))`, so a later `..Default::default()` cannot ship a daemon whose notifications and openers go nowhere.

8. `crates/flow-daemon/tests/platform_integration.rs:7`. The whole file is `#![cfg(unix)]`, so Windows CI runs none of the route, allow-list, notification or launcher cases. Only the session case needs `/bin/sh`.

9. `platform_routes.rs:264`. The request path is canonicalized before the allow-list decides. On Windows a `\\host\share\…` path makes the daemon contact that host, offering the user's credentials, for a request that is then refused. Refuse paths without a drive prefix first. Not run.

10. `PlatformServicesPanel.tsx:133-146` and `:159-171`, against the calm rules of `DESIGN.md` §2.2. On a healthy Mac the panel shows six rows with six green "Available" badges: show only what is limited or missing, and one quiet line when nothing is. The Home notice is a standing `Alert` that every Windows user with notifications on sees on each visit and cannot dismiss.

11. `PlatformServicesPanel.tsx:128-131`. The Data folder row passes two children to `SettingRow`, whose label then points at a control id that no element has; and the path is `text-foreground` where `DESIGN.md` §2.2 asks for `font-mono text-muted-foreground`.

## Rulings

1. `home_dir()`: confirmed. `crates/flow-daemon/src/fs_browse.rs:51-52` reads `HOME`, then `USERPROFILE`, from the environment itself. The check at `platform_integration.rs:458-471` passes only because that read has no `cfg`, not because it goes through the platform. Shape: `fn home_dir(&self) -> Option<PathBuf> { None }` (D-038), the native one from a pure rule in `paths.rs` next to `data_home_for`, the fake settable. On Windows read `USERPROFILE` first: a `HOME` set by Git Bash or by the user can name another folder.

2. Who sends `SessionCommand::Notify`: confirmed, nobody. The engine emits no such command, and `SessionDrivers::notify` (`session_driver.rs:276-292`) is called by the test alone, so no desktop notification is ever sent in production. Meanwhile Settings shows "Desktop notifications: Available" on macOS and Home shows no notice there. Proposed ruling: the driver calls `self.platform.notify_attention` itself where it records what needs the user (a gate opened, a question for the user, a quota hold), not through an ask, because an ask starts a pass over any session, ended ones included (fix round 4b). Kinds born outside a driver (triggers, programs) need their own call to the hub. Whoever wires it must respect four things. (a) An open tab already shows the same item (`packages/domain/src/desktopNotifications.ts:52-78`), so send natively only while no tab is subscribed to the attention watch, or the user gets it twice. (b) `notify_attention` blocks for up to 5 s (`platform.rs:1487-1505`), so call it through `spawn_blocking`. (c) `platform_routes.rs:142-146` can never produce `NotificationKind::SessionEnded`, so a user who keeps only that kind gets nothing natively. (d) `start_daemon_with_detector` and `start_daemon_with_clock` (`crates/flow-daemon/src/lib.rs:437-459`) boot over the native platform, so once something sends, an integration test with notifications on posts real notifications on the build machine: boot them over the fake. If this is more than the fix round holds, report Notifications as `Fallback` on every OS until a sender exists, so that Settings and Home say what is true.

3. The accepted note "a plain pause keeps the computer awake until the running step ends" needs a correction. It holds only while nothing wakes the driver (probe: held through `Pausing` when left alone, dropped at the first ask). Fix round 4 makes it true.

4. A ruling is needed on what "while sessions run" covers. The old poll in `triggers_service` held the guard for every session with status `Running` in an open store. The driver's share is held only during a pass, so a session parked on a plan limit (`session_driver.rs:506-520`), one waiting between rounds (`:525-554`) and one without a launch snapshot hold nothing. For a YOLO session left overnight this means the computer sleeps at the first plan limit and the session goes on only when someone wakes it. Whether a parked session kept the status `Running` under the old poll was not checked.

5. Checked and found sound. The boundary on the new routes: `POST /api/platform/open` and `PATCH /api/platform/preferences` answer 403 without an Origin, with a foreign Origin, with `Origin: null` and with a foreign Host (probe). Traversal: a link out of a project, a file reached through it, a `..` escape and a relative path answer 403; `file:`, `0.0.0.0`, a decimal IP, a look-alike host such as `127.0.0.1.evil.example`, user parts and an upper-case scheme are refused (probe). No shell: every opener and notifier gets its text as one argument that cannot be read as an option (a full path or an http address for the openers, after `--` for the notifiers); nothing uses `cmd`. The guard count: two holders share one guard, toggling off drops it at once, toggling on takes one again, an unsupported computer holds none (probe); a share is returned on drop, so a failed or panicking pass cannot leak one, and the OS guard ends with the daemon on all three systems. Storage: the only write is `keep_awake_while_running` through the one settings writer, unknown keys kept (existing test); both GET routes read only and start no process.

6. Windows by reading, since `flow-daemon` cannot be cross-compiled here: the diff adds no Windows-only block to `flow-daemon`, and none of the 22 existing `cfg(windows)` / `cfg(not(unix))` blocks in `flow-daemon` and `flow-tauri` names a symbol the diff changed. `folder_probe.rs` now branches with `cfg!(windows)`, so both sides compile on every OS, and its Unix answers are unchanged (`!readonly()` is the old `mode & 0o222` test). The Job Object change is a split of `attach` into `attach_parts` with the same calls for a spawned child. `explorer.exe` instead of `cmd /c start` is the right call; what remains unverified there is in fix round 2 and 3 and follow-up 1.

## Orchestrator ruling (2026-12-27)
PASS, with a fix round on `fix/020-review` (from feature/EPC-020-PLATFORM), split in two: daemon (FIX-020-D) and UI (FIX-020-U).
- **FIX-020-D:**
  - Fix 1: the open route opens folders only, never a macOS bundle (a folder ending in `.app` and the like). A file is refused.
  - Fix 2: the opener gets the canonical path, with Windows' `\\?\` prefix stripped.
  - Fix 3: loopback URLs are parsed with `http::Uri`: localhost or a loopback IP, a numeric port, and no control characters, whitespace or `"`.
  - Fix 4 with Ruling 4, one rule: a session holds its keep-awake share while work is in flight (`running` or `checking` not empty), or while its status says it's still going (Running, including parked on a plan limit or waiting between rounds). A Paused, NeedsYou or ended session holds nothing, and an ended session never takes a guard again.
  - Ruling 1: `home_dir()` as a default method (D-038), fs_browse goes through it.
  - Ruling 2: the driver calls notify_attention where it records what needs the user, under the four constraints (a)-(d) in Ruling 2: native only while no tab is subscribed, through spawn_blocking, SessionEnded reachable, and the hub built once.
  - Follow-ups taken now:
    - F1: preview_manager's opener goes through PlatformServices.
    - F2: `adopt` refuses pid <= 1, and kill never signals -1.
    - F5: find_on_path skips relative and empty PATH entries.
    - F7: the fake hub is gated behind cfg(test) or a test feature.
    - F8: only the session case is cfg(unix); the rest of platform_integration runs everywhere.
    - F9: UNC and drive-less paths are refused before canonicalize.
- **FIX-020-U:**
  - Fix 5: the older keep-awake switch in SettingsGeneralPanel is removed, and its Home test case moved.
  - Fix 6: the host_tools list is dropped, since each capability row carries the guidance.
  - F10: the panel shows only what is limited or missing, with one quiet line when all is well.
  - F11: the Data folder row uses one child, and the path is font-mono text-muted-foreground.
- **Left for Line C:** F3 (a guard that exits at once still says held), F4 (is_writable_dir has no caller), F6 (the macro's open recursion).

## Fix round result (2026-12-27)
fix/020-review at ad730702 (FIX-020-D 3ba06ef3, FIX-020-U 0338ab01). Fast gate exit 0 (tsc, vitest 2478/2478, clippy and tests for contracts, daemon selection, harnesses). Cross-target clippy for Windows and Linux passes. Orchestrator spot-check of the open route: a local full path only, canonicalized, a folder and not a bundle, under the data folder or a known workspace, with the canonical path (no verbatim prefix) handed to the opener. Accepted without a second Fable pass, since the review was PASS. Line C: a deleted parked session keeps its keep-awake share until the next wake; a folder name holding a comma given to explorer.exe on Windows.

## Full gate (2026-12-27)
Green on the pre-fix tip 2f868f3f: tsc, oxlint, vitest, design tokens, definitions, rustfmt, specta, workspace clippy, workspace cargo test. The fixes were fast-gated separately. Landing on dev waits for the INSTALL-01..03 review, since this epic carries INSTALL-01/02.

## INSTALL merge (2026-12-27)
feature/EPC-019-INSTALL 8a1b4e22 (with the INSTALL fix round) merged at 76fa8175. The data folder comes from `platform_data_dir` everywhere; update and uninstall go only through install.rs; the stop wait is taken before the browser opens; `default_data_dir` is a thin wrapper used by Tauri. Accepted: the marker's "default folder" check ignores `FLOW_DATA_DIR` (a folder named there counts as typed by hand, like `--data-dir`). Cross-OS clippy green; fast gate exit 0. Epic merge bd7f5c1d; full gate on the dev merge next.
