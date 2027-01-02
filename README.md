<p align="center">
  <img src="packages/canvas/public/favicon.svg" width="72" height="72" alt="Prometheon logo">
</p>

<h1 align="center">Prometheon</h1>

<p align="center">
  <b>Your coding agents, working as one team on your project, with you in charge.</b><br>
  For macOS, Windows and Linux, as a desktop app or in your browser.
</p>

<p align="center">
  <img src="docs/images/home.png" alt="Prometheon Home: three sessions running, two waiting for you" width="900">
</p>

## What it does

<img src="docs/images/icons/bot.svg" width="18" alt=""> **A team made of the agents you already use.** Claude Code, Codex, Antigravity, Pi, OpenCode and Hermes work side by side on the same project, each on the part it is best at.

<img src="docs/images/icons/workflow.svg" width="18" alt=""> **Flows of steps.** Work moves through steps you can see: plan, build, review, release notes. Start from a ready-made flow or draw your own.

<img src="docs/images/icons/message-square-text.svg" width="18" alt=""> **Agents that talk, and ask you.** Agents ask each other while they work. When something is unclear, they ask you, and you answer with one click.

<img src="docs/images/icons/rotate-cw.svg" width="18" alt=""> **Cards that turn over.** Each step is a card. Turn it over to see what it did and what it handed on.

<img src="docs/images/icons/kanban.svg" width="18" alt=""> **Board.** Big jobs are split into cards and built a few at a time, so you can see what is done, in progress or blocked.

<img src="docs/images/icons/gauge.svg" width="18" alt=""> **Usage.** See the time and tokens each session takes, and how much of your plan is left.

<img src="docs/images/icons/image.svg" width="18" alt=""> **Assets.** Every file the agents made, in one place.

<img src="docs/images/icons/palette.svg" width="18" alt=""> **Themes.** Light or dark, plus theme packs with a character of their own: some come with the app, more can be installed.

<img src="docs/images/icons/shield-check.svg" width="18" alt=""> **Uses the subscriptions you already have.** Prometheon runs the CLIs you are already signed in to. It never asks for or stores an API key, and nothing runs in Docker.

<img src="docs/images/icons/folder-git-2.svg" width="18" alt=""> **Your code stays in your folder.** Agents work in your project folder, on their own branch. Nothing reaches your branches until you deliver it.

## A look inside

| | |
| --- | --- |
| <img src="docs/images/session-graph.png" alt="A session's steps as cards, with two developers talking"> | <img src="docs/images/talk.png" alt="The Talk list: one agent asks another, then both report"> |
| **Steps as cards.** Two developers build side by side and talk; the finished Plan card is turned over. | **Talk.** What the agents asked each other, and what they answered. |
| <img src="docs/images/question.png" alt="An agent asks which gift card amounts to offer"> | <img src="docs/images/board.png" alt="The Board with cards in Backlog, In progress, Done and Blocked"> |
| **It asks you.** Pick an answer, write your own, or let the agent decide. | **Board.** Each card is built and checked on its own. |

<p align="center">
  <img src="docs/images/flow-editor.png" alt="The flow editor: Plan, Build with two agents, Review" width="900"><br>
  <b>Flow editor.</b> Drag agents into steps and choose who may talk to whom.
</p>

<p align="center">
  <img src="docs/images/themes.png" alt="Four looks: Bored light, Kiln dark, Bitfire dark, Faceplate light" width="900"><br>
  <b>Pick your look.</b> Four theme packs: Bored, Kiln, Bitfire and Faceplate.
</p>

## Install

<img src="docs/images/icons/download.svg" width="18" alt=""> **Install with a coding agent.** Paste this prompt into Claude Code, Codex or any other coding agent:

```text
Install Prometheon on this computer by following INSTALL-WITH-AN-AGENT.md in the Prometheon
repository you are in; if you are not in one, ask me for its address and never search for it.
Install it for my user only from a release archive (scripts/install.sh or scripts/install.ps1)
after checking it against the release's SHA256SUMS; if it is already installed, use `prometheon
update` and ask me before stopping it. Run `prometheon doctor --json` and explain
anything that is not ok, and don't fix it without asking me: with no CLI installed it reports an
error, which is expected. Then start it with `prometheon start` in the background (it keeps
running) and tell me the address. Ask me first before any sign-in, any download of something you
will run, installing any other software, and any sudo or administrator command; the commands doctor
suggests are for me to approve. Never store or print API keys, tokens or passwords. Don't run paid
CLIs to test it, never pass --remove-data, and never pass --yes unless I said yes to its list.
```

The agent follows [INSTALL-WITH-AN-AGENT.md](INSTALL-WITH-AN-AGENT.md).

<img src="docs/images/icons/terminal.svg" width="18" alt=""> **Or by hand.** Download the archive for your computer from the Releases page, then:

```sh
sh scripts/install.sh --from-archive ./prometheon-macos-arm64.tar.gz    # macOS, Linux
prometheon start                                                         # opens http://127.0.0.1:8421
```

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\install.ps1 -FromArchive .\prometheon-windows-x64.zip
prometheon start
```

You need Git 2.38 or newer and at least one of the CLIs above, installed and signed in. `prometheon doctor` tells you what is missing.

## First steps

<img src="docs/images/icons/play.svg" width="18" alt="">

1. **Open a project folder.** Any folder on your computer; a Git repository works best.
2. **Pick a flow.** A ready-made one, or ask the Builder to design a team for you.
3. **Start a session.** Say what should be done, in your own words.
4. **Answer when it needs you.** Questions and reviews wait on Home under *Needs you*.
5. **Deliver.** When you like the result, deliver it to your branch as one commit, or open a pull request.

New here? **Try an example** (on Home and on the Flows page) makes a small project and starts a
session on it. The seven examples are in [examples/](examples/README.md).

## Learn more

<img src="docs/images/icons/book-open.svg" width="18" alt="">

- [TECHNICAL.md](TECHNICAL.md): how Prometheon is built, and how to build it yourself
- [docs/THEMES.md](docs/THEMES.md): make a theme pack
- [docs/PLUGINS.md](docs/PLUGINS.md): add a plugin
- [docs/LANGUAGES.md](docs/LANGUAGES.md): translate the app
- [docs/KNOWN_ISSUES.md](docs/KNOWN_ISSUES.md): what does not work yet

Licensed under the [Apache License 2.0](LICENSE). Icons from [Lucide](https://lucide.dev) (ISC).
Contributions are welcome: see [CONTRIBUTING.md](CONTRIBUTING.md) and the [Code of Conduct](CODE_OF_CONDUCT.md).
