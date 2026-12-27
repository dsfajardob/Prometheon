# Install Prometheon with a coding agent

This guide is for a coding agent (Claude Code, Codex, OpenCode, pi or another one) that installs Prometheon for the person it works with. The README has a short prompt to paste that points here.

## Rules for the agent

1. **Ask first, every time,** before you:
   - sign in to anything, or start a CLI's sign-in;
   - download more than 200 MB, such as a Rust or Node toolchain or a desktop bundle you are not sure about;
   - run `sudo`, an administrator shell, or anything that asks for a password.
   A yes counts only for the step you asked about.
2. **Never store credentials.** Don't write API keys, tokens or passwords to any file, environment setting, shell profile or Prometheon setting, and don't echo them. Prometheon needs none: each CLI uses the sign-in its owner already made in a terminal.
3. Don't run paid CLIs (`claude`, `codex`, `agy`…) to test the install. `prometheon doctor` checks them without starting a session.
4. Never pass `--remove-data` unless the person asks for it in so many words.
5. Prometheon installs for one user and never needs `sudo` or administrator rights. If a step seems to need them, stop and ask.

## 1. Get a release

A release archive holds `flow-daemon` (`flow-daemon.exe` on Windows) and `ui/` side by side. Its name is `prometheon-<os>-<arch>.tar.gz` on macOS and Linux, and `prometheon-windows-x64.zip` on Windows. Use one the person already downloaded, or ask before downloading it from the project's Releases page.

Building from source is the fallback. It needs Rust, Node 26, pnpm and Git 2.38 or newer, so ask before installing any toolchain that is missing. Follow `RELEASING.md` steps 2 to 4 to build and pack the archive.

## 2. Install

From the repository or from the folder that holds `install.sh` or `install.ps1`:

```sh
sh scripts/install.sh --from-archive ./prometheon-macos-arm64.tar.gz      # macOS, Linux: ~/.local
```

```powershell
.\scripts\install.ps1 -FromArchive .\prometheon-windows-x64.zip          # Windows: %LOCALAPPDATA%\Prometheon
```

- The installer never downloads anything.
- Running it again installs the same files over the old ones.
- If it says the `bin` folder is not on PATH, tell the person the line it suggests. Don't edit their shell profile without asking.

The desktop app (`.dmg`, `.msi` or `.exe`, `.deb`, `.AppImage`) is the other way to install. Those bundles are unsigned, so macOS asks the person to allow the app once in System Settings > Privacy & Security.

## 3. Check

```sh
prometheon doctor --json
```

- Read `overall` and each check's `remediation`.
- Git 2.38 or newer is required.
- A CLI that is not installed or not signed in is information, not an error. Signing in is the person's step (rule 1).
- `prometheon where` shows the binary, the web UI and the data folder.

## 4. Start

```sh
prometheon start                 # http://127.0.0.1:8421, opens the browser
prometheon start --port 8500     # when 8421 is taken; --no-open keeps the browser closed
prometheon stop
```

## Update and remove

- `prometheon update <archive>` replaces the binary and the UI from a downloaded archive. It never downloads.
- `prometheon uninstall` lists what it removes and asks first. It keeps the data folder and every workspace's `.prometheon/` folder.
- `sh scripts/install.sh --uninstall` and `install.ps1 -Uninstall` run that same command.
