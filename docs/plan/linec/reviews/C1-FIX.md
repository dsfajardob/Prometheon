# Line C review: C1-FIX

Reviewed 2026-12-28 against my review of C1 (`docs/plan/linec/reviews/C1.md`, findings 1 to 7 and N1), the C1 row of `docs/plan/LINE-C-SPLIT.md` and `docs/LANGUAGES.md`. The diff is `a31e4e8b..task/C1-FIX`: one commit, tip `2f17c7c8`, +697 −150, of which about 330 lines are outside tests. It merges cleanly onto the epic tip `e132860f` and against `task/C2`, `task/C3` and `task/C4`.

Nothing in the main checkout or the worktree was changed except this file. Cargo ran in `.worktrees/C1-FIX` with `CARGO_TARGET_DIR=target/wt-C1-FIX` and `CARGO_BUILD_JOBS=4`, with the 5-minute load under 6. The probes used the branch's own binary, on folders in `scratchpad/rev-C1-FIX/`. Every daemon was started by hand on port 0, with its own `--data-dir`, `HOME` and a `PATH` that holds no CLI.

| Task | Tip | Verdict |
|---|---|---|
| C1-FIX | `2f17c7c8` | **PASS**. The seven findings of C1 are fixed, and so is N1. No blocking finding. One new finding (1, a regression for a linked `languages` folder) and three nits |

## The C1 findings, as fixed

| C1 # | Fix | Result |
|---|---|---|
| 1 (link race, FIFO) | A file is opened with `O_NOFOLLOW`, `O_NONBLOCK` and `O_CLOEXEC`, then checked with `fstat` on the handle: a regular file, with its cap read from the handle (`pack_store.rs:107-134`, `:261-313`). A folder is opened with `O_DIRECTORY` and `O_NOFOLLOW`, and its files with `openat` (`:177-199`). | **Fixed.** The C1 harness, rerun with 1,500 checks per race (table below), read nothing outside the pack and never hung. |
| 2 (leftovers) | Aside folders are named `.replaced-<uuid>-<id>`. `PackStore::writing()` takes the lock and puts things back (`:376-415`). It runs at daemon start (`lib.rs:532`) and before each install and removal, never on a read. | **Fixed.** The panic tests stop after each step. In 30 rounds of SIGKILL in the middle of installs and removals, 22 left a staging folder and 1 a replaced one. After each restart, nothing was left and every pack was usable. |
| 3 (`compatible` for a pack that does not read) | `installed_manifest` reads `schema_version` loosely first (`languages_routes.rs:303-352`), and `stand_in` keeps it. | **Fixed** for another format (test). Any other manifest that does not read is still `compatible` with `unusable_reason`. §4 now says `unusable_reason` means it cannot be chosen, which settles C2's side. |
| 4 (`replaces_version` unchecked) | It is taken from the validated manifest (`:412-417`). | **Fixed** (test). A manifest that fails its checks is replaced without `replace`, as documented. |
| 5 (`dir` joins any id) | `pack_id()` guards `dir`, `open`, `install` and `remove` (`pack_store.rs:84-86`, `:357-363`, `:445-450`). | **Fixed** (test with `../fr`, `.staging-x`, an empty id and `a/b`). |
| 6 (linked `--english`) | `read_reference_file` follows a link (`:153-155`). | **Fixed** (test). |
| 7 (two ways of measuring 3 MiB) | A file and an inline pack are both measured in their compact form, and a file is read up to 3 MiB + 16 KiB (`languages_routes.rs:206-222`). | **Fixed** (test). |
| N1 (docs) | §3, §4 and §5 now name 200, 413 and the 404/409/422 split, along with "whole or absent", "`unusable_reason` cannot be chosen" and what `--english` changes. | **Done.** |

## The attacks

The races ran `flow-daemon language check` 1,500 times each, against a Python loop swapping with `os.replace` and `rename`. In C1 the same harness read through the link 18 times.

| Attack | Result |
|---|---|
| `catalog.json` swapped between a file and a link to an outside file | 0 read outside. 816 refused as a link, 655 read the real file, 29 refused as "cannot be read: Too many levels of symbolic links" (nit 2). |
| `catalog.json` swapped for a FIFO | 0 hangs. 860 refused as "not a file", 640 read the real file. |
| The picked folder swapped for a link to another pack folder | 0 read outside. The rest: refused as a link, missing, or "Not a directory" (the swap caught mid-way), or read from the folder that was opened. |
| A folder above the picked one swapped for a link | It is followed (89 of 1,500 read the other folder), as documented: links above the folder named are allowed, because `/tmp` on macOS is one. It changes what the path names; it is not a check followed by a different use. Both files still come from the one folder that was opened. |
| An installed pack's folder swapped mid-walk for a link to a pack with a record (daemon, 1,500 `GET …/catalog`) | 0 served from outside. 232 answered 200 from the real folder, 980 got 404 (the folder was away), 288 got 422 `unreadable` (the link refused through `openat`). |
| A hard link to an outside file as `catalog.json` | Read as an ordinary file (probe: the outside key shows in the report), because a hard link is a regular file. Accepted, with the same reasoning as in C1: the content goes through every check and reaches only the user's own data folder and screens. Refusing `st_nlink > 1` would refuse hard-linked checkouts. |
| The data folder itself is a link | Works (daemon: 201, usable). |
| `{data}/languages` is a link | Finding 1. |
| A crash during the restore itself | Converges. Each step of `recover` is an atomic rename or an idempotent `remove_dir_all` on a name it re-derives: a half-deleted `.staging-*`, `.removed-*` or obsolete `.replaced-*` is deleted again, and a restore is a single rename. A crash between a restore and the next deletion leaves the state of "a crash after `placed`", which the next run settles (unit test). Nothing is restored from a half-deleted `.replaced-*`, because the only way its `<id>` goes missing again is a removal, which runs `recover` first. |
| Two daemons on one data folder | The second is refused by the data folder's lock, also through a link that aliases the folder (daemon probe). The in-process mutex and that lock together cover every writer. `language check` writes nothing. |
| Leftovers named to collide with a pack id | Every store name starts with a dot and no id may (`pack_id`), so they cannot collide. `.replaced-<uuid>-<id>` is restored only when its UUID parses and `<id>` is a plain name without a dot. A store name that is a link or a file is neither followed nor deleted (`recover` keeps only real folders, `:395`). A `.replaced-…` whose `<id>` is there (a link or a file, even) is deleted, not restored. A restored folder that is not a valid tag is ignored by `installed_tags`. Anything else would have to be planted in the data folder, which is trusted. |
| GETs write nothing, and do no cleanup | Holds (daemon probe). With a `.staging-*`, a `.removed-*` and a `.replaced-<uuid>-pt-BR` planted while the daemon ran, five GETs (list, one pack, catalog, an absent tag and an unknown tag) and a preview changed no entry under `languages/`: same names, modes, mtimes, inodes and bytes. The first write (here a `DELETE` of an absent tag, answering 404) restored `pt-BR` and deleted the rest, as "before every write" says. |

## Findings

1. **A linked `{data}/languages` makes every pack unusable, with a message that names the wrong folder.** This is a regression from C1. Where: `pack_store.rs:445-450` (`Folder::open(&self.root)` opens with `O_NOFOLLOW`), against `install` (`:458-487`) and `recover` (`:387-415`), which go through the link.
   - **Scenario.** Someone keeps `languages` elsewhere and links it into the data folder. Probe: the install writes the pack into the link's target and answers 201, with `unusable_reason` "es is a link; pick what it points to.". `es` is not a link; `languages` is. `GET …/catalog` answers 422, and a second install writes it all again (201), because the read-back never matches. Under C1 the same setup worked.
   - **Fix (one line).** The store's own folder is the app's, as trusted as the data folder above it, whose links are already followed. Open it with `O_DIRECTORY` only, and keep `O_NOFOLLOW` for `<id>` and the files through `openat`. The other way round, refuse writes into a linked root as clearly as the reads refuse it. The themes line will meet the same thing in `{data}/themes`.
   - **Why this does not block.** It needs a hand-made link inside the app's data folder, nothing is lost, and the pack's state is reported, though under the wrong name.
2. **Nit: a link refused in a race can be worded as "cannot be read".** When the `openat` fails with `ELOOP`, or `ENOTDIR` for a folder on macOS, `not_opened` asks `statat` what is there. If the swap is already back, the answer is "cannot be read: Too many levels of symbolic links" instead of "is a link". It is still refused. Mapping `ELOOP` to `Link` directly would make the wording stable.
3. **Nit: the store's folder is not synced after the renames** (`:470`, `:473-475`, `:500`). After a power loss, unlike a process crash, an install that answered 201 can come back as the old pack: the rename into place is lost, and `recover` deletes the complete staged folder. Syncing the store's folder after the final rename would close it.
4. **Nit: off Unix, a folder is still read by path,** with a check after each read (`:201-229`, documented). The race of C1 finding 1 stays open on Windows, narrowed to the gap between the open and that check. The Windows code was not compiled here.

## Runs

- `cargo test -p flow-daemon --test languages_integration`: 7 passed (the restart test is new).
- `cargo test -p flow-daemon --lib -- pack_store definitions::`: 14 passed (the FIFO and panic-injection tests are new).
- `cargo clippy -p flow-daemon --all-targets -- -D warnings`: clean.
- `git merge-tree`: clean onto `e132860f` and against `task/C2`, `task/C3` and `task/C4`.
- Probes:
  - four races of 1,500 CLI checks each;
  - a hard link;
  - seven probes on isolated daemons: GETs plus a preview with planted leftovers, two daemons, an aliased data folder, a linked data folder, a linked `languages`, an installed-folder swap of 1,500 reads, and 30 SIGKILL rounds.
