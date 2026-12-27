# Releasing Prometheon

The checklist for cutting a release.

- A release is an annotated tag `vX.Y.Z` on a commit that already passed CI, plus the files built from that commit.
- Bundles are unsigned. Signing is optional and not part of this list.
- History is never rewritten: no force-push, no amended or rebased commits, and no tag that is moved or deleted once pushed. A bad release is fixed by a new patch release.

## 1. Version

- [ ] Set the same `X.Y.Z` in:
  - `Cargo.toml` (`[workspace.package] version`)
  - `crates/flow-tauri/tauri.conf.json` (`version`)
  - `package.json` and `packages/canvas/package.json`
- [ ] Run `cargo check` once without `--locked`, so `Cargo.lock` records the new version of each workspace crate, and commit `Cargo.lock` with the bump. Every later build uses `--locked` and stops while the lock file is behind.
- [ ] Land that change through the normal branch flow (task, feature, epic, then `main`).

## 2. CI is green on the release commit

- [ ] `ci-quality` (`make check`) passes on macOS, Linux and Windows.
- [ ] `ci-install` passes on macOS, Linux and Windows. It builds and checks, in this order:
  - that `Cargo.toml`, `tauri.conf.json` and both `package.json` files name one version (on every run, so this is proven before the tag exists);
  - the web UI;
  - the release daemon and the archive;
  - the clean-home install;
  - the Tauri bundle (on `main` and on tags only).
- The Windows leg of `ci-install` has not been seen green yet. Until it has, check the Windows install by hand (step 4) before tagging.

## 3. Build the web UI first

On each OS, from a clean checkout of the release commit:

```sh
pnpm install --frozen-lockfile
pnpm run build                                   # writes packages/canvas/dist
```

Run this before `cargo tauri build`: the bundle packs `packages/canvas/dist` as `dist/`, and `build.rs` lets an empty folder through.

## 4. Daemon and release archive

```sh
cargo build --release --locked -p flow-daemon
node scripts/test-clean-install.mjs --pack prometheon-macos-arm64.tar.gz        # or -linux-x86_64.tar.gz
node scripts/test-clean-install.mjs --pack prometheon-windows-x64.zip           # on Windows
```

- [ ] The archive holds `flow-daemon` (`flow-daemon.exe` on Windows) and `ui/` at its top level, with no folder above them. `install.sh`, `install.ps1` and `prometheon update` all expect that layout.
- [ ] `node scripts/test-clean-install.mjs --archive <archive>` passes. It checks:
  - an empty HOME and data folder, and a PATH built from nothing: system programs and a fake `claude`, with no folder of yours, no real CLI and no Node or pnpm;
  - installing twice;
  - `doctor --json` with no CLI (exits 1, its only error is the missing CLI) and with the fake `claude` (exits 0), and `where`;
  - `/api/health` and the SPA fallback, with the daemon on a port the OS picks;
  - `stop`;
  - an uninstall that keeps the data.
- [ ] Update an install of the previous release with `prometheon update <archive>`, before the tag: a release that is out cannot be taken back. Its data folder and workspaces must be untouched. Skip this for the first release.

## 5. Desktop bundles

```sh
cargo install tauri-cli --version "=2.13.1" --locked   # once per machine; matches tauri 2.13.1 in Cargo.lock
cd crates/flow-tauri && cargo tauri build          # macOS: app, dmg · Windows: msi, nsis · Linux: deb, appimage
```

- [ ] Each bundle holds `dist/index.html`. For example, `Prometheon.app/Contents/Resources/dist/index.html`, or check `dpkg-deb -c` on the `.deb`.
- [ ] Open the app once on each OS with `FLOW_DATA_DIR` set to an empty folder, so a newer build never upgrades your own data. It starts its own daemon on a free port and shows the Home screen.
- [ ] Open the Diagnostics page (Settings > About > Diagnostics). It shows no errors on a machine with Git 2.38 or newer.

## 6. Tag

- [ ] `git tag -a vX.Y.Z -m "Prometheon X.Y.Z"` on the release commit of `main`, then `git push origin vX.Y.Z`.
- [ ] `ci-install` runs on the tag and checks that the tag names the version of step 1. Wait for that run to pass before step 7.

## 7. Publish

- [ ] Attach the archives, `scripts/install.sh`, `scripts/install.ps1` and the bundles.
- [ ] Attach a `SHA256SUMS` file made with `shasum -a 256 *` (or `Get-FileHash` on Windows).
- [ ] Release notes say that bundles are unsigned, and:
  - how to allow the app on macOS (System Settings > Privacy & Security);
  - that on Windows the installer and the app are unsigned too, so SmartScreen may warn, and that `install.ps1` runs with `powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\install.ps1 -FromArchive <archive>`, which bypasses the policy for that one process only.
