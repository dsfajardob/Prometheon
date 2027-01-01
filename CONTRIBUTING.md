# Contributing to Prometheon

Thank you for helping. This page explains how to propose a change and which rules every change
has to follow. Everyone taking part agrees to the [Code of Conduct](CODE_OF_CONDUCT.md).

## Before you start

- **Bugs and ideas:** open an issue. For a bug, say what you did, what you expected and what
  happened, with the app version, your OS and the CLI involved. Leave out tokens, keys and
  private paths.
- **Security problems:** do not open a public issue. Use the private reporting channel on the
  repository page.
- **Larger changes:** open an issue first, so the approach can be agreed before you write code.

Read [TECHNICAL.md](TECHNICAL.md) for how the app is built and run, and [AGENTS.md](AGENTS.md)
for the architecture rules. UI work follows [DESIGN.md](DESIGN.md).

## Branches

- `dev` is where work lands. Open your pull request against `dev`.
- `main` only receives releases. Do not target it.
- Keep one topic per branch and per pull request. Work in a separate checkout or
  `git worktree`, not in a checkout you use for something else.

## The rules every change follows

- **No credentials in the app.** No API key fields, secret stores, token files or `.env` key
  loaders. CLIs run as the local user with their own sign-in. A key-shaped value in an agent
  or flow file is refused by design.
- **No Docker.** Isolation comes from Git worktrees and process groups on the host.
- **User text is never a CLI option.** Prompts go after `--`, inside `--flag=value` or on
  stdin. A new CLI flag is checked against that CLI's own help first.
- **Fake CLIs only in tests.** Automated tests never call a real or paid CLI. Use the scripts
  in `tests/fixtures/`.
- **Strict types.** Rust engine and contract crates forbid `unsafe`, `unwrap` and `expect`;
  TypeScript runs with `strict` and no `any`. Wire types come from Rust through Specta. Do not
  write them by hand.
- **A GET never changes state** and never starts a process.
- **Work lives in the user's project.** What flow agents produce and record goes under the
  project's `.prometheon/` folder, never in the app's data folder.

## Checks

Every change must pass the gate before it merges:

```bash
scripts/orchestration/gate.sh <your checkout or worktree>          # TypeScript, lint, tests, design and secret checks
scripts/orchestration/gate.sh <your checkout or worktree> --rust   # add this when you touch crates/ or bindings.ts
```

Also:

- After changing a wire type, run `pnpm run types:export`.
- After changing a shipped definition, run `node scripts/sync-definitions.mjs`. For a flow,
  also run `node scripts/export-compiled-flows.mjs`.
- After changing English UI text, run `node scripts/export-english-catalog.mjs`.
- Add tests for behaviour you add or fix. Skip tests that only repeat what the type system
  already guarantees.

## Pull requests

- Say what changed and why, how you tested it, and what you could not test.
- For a UI change, add a screenshot in a light and a dark look, at 1440x900.
- Write commit messages in plain words that describe the change.
- Keep unrelated formatting or refactors out of the pull request.

## Extensions

Plugins, theme packs and language packs live in their own repositories and never change the
core. See [docs/PLUGINS.md](docs/PLUGINS.md), [docs/THEMES.md](docs/THEMES.md) and
[docs/LANGUAGES.md](docs/LANGUAGES.md).

## License

By contributing, you agree that your contributions are licensed under the
[Apache License 2.0](LICENSE), the same license as the project.
