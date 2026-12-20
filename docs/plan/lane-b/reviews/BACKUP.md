# Feature Review: `FTR-BACKUP` (`BACKUP-01..04`, EPC-018)

- **Branch:** `feature/EPC-018-BACKUP` -> merged into `lane-b` (`b0dfd0d8`)
- **Tasks:**
  - `BACKUP-01` (`56966c27`, fixed `a4dd1b60`, per-task contract review `FIX` -> re-review `PASS`): additive storage/backup/usage/schedule wire types (`storage.rs`, `export.rs`, `bindings.ts`), HC2 zero secret/env-value fields, pure `validate_backup_manifest` (64-char lowercase BLAKE3 hex + canonical archive paths) and `is_daily_backup_due` (`i128` overflow-safe 24h interval, default off).
  - `BACKUP-02` (`75baabc7`, trim `1377aa07`, fixed `74157a83`, per-task storage review `FIX` -> re-review `PASS`): zero new third-party dependencies (`Cargo.toml`/`Cargo.lock` untouched), single-file BLAKE3-verified `PRMBKP01` archive, `0700`/`0600` private temp staging & final perms, symlink checks on default `backups/` dir/archive/entries, `archive_version` check in `read_verified_archive`, `validate_backup_manifest` before `is_managed`/secret checks, WAL-safe `VACUUM INTO ?1`, pre-migration backup format reuse, fallback snapshot + rollback, stale `-wal`/`-shm` cleanup, 7-category usage scanner skipping symlinks.
  - `BACKUP-03` (`8b7cd83b`, `dd1df361`, gate green on all BACKUP checks): local-boundary routes (`/storage/usage`, `/storage/backup`, `/storage/restore/preview`, `/storage/restore`, `/storage/settings`), strict GET (`get_readonly_integration.rs`), `409 Conflict` active-run guard, default-off daily backup scheduler in `DaemonSettingsFile` with clean shutdown cancellation.
  - `BACKUP-04` (`ed29930b`, trim `e147f0ae`, `oxlint` 0 warnings on all 10 files): EPC-018 epic ruling honored (extended existing `DataStorageSection.tsx`; NO `SettingsDataPage.tsx`, NO `navigationStore.ts` route, NO `AppSidebar.tsx` entry), `tabular-nums` usage tiles, single primary `Back up now` dialog, restore preview/confirm + 409 handling, daily toggle defaulting off, `DESIGN.md` clean.
- **Feature Review:** `FIX` (`4950ffe6-32c7-430a-9625-0e867ae943ca`) -> fixes `59f0e42e`, `56dccc8c` -> re-review **`PASS`** (`a7b17571-787e-4bb5-adf1-bcf4bce72293`).
- **Full Gate (`gate.sh --rust` on `56dccc8c` with `FLOW_PLUGINS_DIR`):** `tsc ok`, `oxlint` 0 warnings on all `BACKUP` files (only pre-existing `Q2` 5 warnings from `dev` `EPC-007`), `vitest 1120/1120`, `design token grep ok`, `definitions bundle ok`, `rustfmt ok`, `specta types ok`, `clippy ok`, `cargo test ok`.

## Blocking Findings Resolved
1. `backup.rs::validate_backup_destination` (`59f0e42e`, `56dccc8c`): validates caller-supplied `destination` before any `create_private_dirs`/`.snap-*` staging; refuses `..`, existing symlinks/directories, `.prometheon/backups` subpath symlinks, non-`/tmp`/`/var` parent symlinks, and paths inside `.prometheon/` outside `.prometheon/backups/`.
2. `DataStorageSection.tsx::TargetSelector` (`59f0e42e`): accepts `disabled?: boolean`, forwarded to `NativeSelect`, set to `backup.busy` / `restore.busy` to prevent cross-project preview/restore races.
3. `backup_routes.rs::run_daily_backup_tick` (`59f0e42e`): updates `last_backup_at_utc_ms` only when `report.failed == 0 || !report.backed_up.is_empty()`.

## Ready for Line A Review (Contracts & Hooks)
- Additive contracts: `storage.rs` (`BACKUP_ARCHIVE_VERSION`, `DAILY_BACKUP_INTERVAL_MS`, `DaemonSettingsFile::daily_backup`, 16 backup/storage types), `export.rs`, `lib.rs`, `bindings.ts`.
- Hook edits: `db.rs` (`snapshot_sqlite_file`, `read_workspace_snapshot_meta`), `error.rs` (`active_runs_conflict`), `lib.rs` (daily backup task + shutdown cancel), `routes.rs`, `settings.rs`, `storage_compat.rs`, `get_readonly_integration.rs`, `storage_compat_integration.rs`, `packages/domain/src/index.ts`, `packages/canvas/src/{main.tsx,FlowWorkbench.tsx,pages/WorkspacePages.tsx,settings/SettingsPage.tsx,settings/builtinSections.ts,settings/DataStorageSection.tsx}`.

## Non-Blocking Follow-Ups
- `backup_routes.rs:281-290`: return `active_runs_conflict` explicitly if `WorkspaceStores::evict` refuses (currently falls through to `409 DIRECTORY_LOCKED`).
- `backup.rs:538`: reject symlinked `store.db` in `validate_for_workspace` even when an archive contains no `store.db` entry.
- `backup.rs:351-360`: single unreadable entry inside `.prometheon/` aborts `GET /api/storage/usage` for all workspaces.
- `backup.rs:457-464`, `storage_compat.rs:303`: add `Drop` guard for temp snapshot removal on cancellation/panic and UUID suffix in `storage_compat::tmp_sqlite`.
- `DataStorageSection.tsx:147`: surface an error/retry hint when `storageClient.getUsage()` fails instead of leaving tiles on `…`.
- `backup_restore_integration.rs`: add explicit symlink destination case to `backup_destination_refuses_...`.
