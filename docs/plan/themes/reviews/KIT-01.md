# EPC-025 wave 1, review: KIT-01

Reviewed 2026-12-27 against `docs/plan/LINE-C-THEMES-BUILD.md` (§F.3, §F.5, §F.6), `docs/plan/LINE-C-THEMES.md` (§4.5, §6.5, §6.7, §6.9), `docs/plan/themes/TASK-RULES.md` and the six proposals in `theme-proposals/` (`docs/screens.md`, `html/*.html`, `screens/*.jpg`). The diff is `dev...task/KIT-01` (merge base `3889021d`). Nothing was run in a worktree or in the main checkout and no server was started; the gate stays the orchestrator's. Probes ran on copies in the scratch folder. The pictures of `run13` and `run14` were read, and compared pixel by pixel.

| Task | Tip | Verdict |
|---|---|---|
| KIT-01 | `2466ba9a` | **BLOCK**, nine findings to fix (1 to 9), five small ones for the same pass (10 to 14) |

Scope and size: 6 files, +1263, all owned. The code is sound work: the clock, the path and id stand-ins and the two-run result are better than the brief asked. It is blocked because six of the ten screens are not in the state the proposals draw, one is another screen, and a wrong picture can be saved without a word. Part of that is the brief's own wording (§F.3 says "05 a live session (Turn)"), which the implementer followed and logged in `GAPS.md`.

## The ten screens, definitive

All six proposals draw the same ten screens in the same states: their `docs/screens.md` name them alike, and the text of their sixty live pages was compared screen by screen (twenty state markers, all present in all six). The only difference between proposals is where the data-folder line is drawn.

| Nº, file name | App screen and state to capture | Proposals | At `2466ba9a` |
|---|---|---|---|
| 01 `home` | Home. Exactly four sessions, all running; **nothing waits** ("Nothing is waiting on you", the sleeping robot, "All sessions (4)"). | 6 of 6 | Right screen, wrong state: 2 wait, 6 sessions (finding 6) |
| 02 `agents` | Agents, the global library, Cards view, filter All; Host CLIs 5 of 6 with Hermes not installed. | 6 of 6 | Right |
| 03 `harness` | The Antigravity harness screen after **Run** on `/usage`: four windows in two groups, `agy usage`, exit code 0. | 6 of 6 | Right |
| 04 `flow` | The flow editor on "Trading desk", idle and valid: Start, three steps of one agent each, End, **and the "next round" line** from Place order back to Analyse ("5 nodes, 4 edges", Repeat: until stopped). Node cards large enough to read. | 6 of 6 | Right screen; no next-round line, cards too small (finding 2) |
| 05 `live` | **The flow editor on "Deploy check" while it runs**, started with the editor's Run: status Running, Cancel shown, the agent node running and selected, the run drawer open on **Logs & Telemetry** with Runtime Telemetry and the Live terminal holding at least four lines. | 6 of 6 | **Another screen**: a session's Turn view (finding 1) |
| 06 `graph` | A session's Graph view: one turn **running**, the next **pending**, and the **agent inspector open** on the running agent (Run tab: live activity, tokens, reasoning, answer so far, one tool call). | 6 of 6 | Right screen; inspector closed, no pending turn (finding 3) |
| 07 `question` | A session's Turn view on the turn that waits: the question card with **four answers** (two choices, the first marked Default, then "Something else" and "You decide"), the turn's facts, the record-output form. The asking turn expects Text and is not the first. | 6 of 6 | Right screen; six answers, a Cards turn (finding 5) |
| 08 `board` | A session's Board view, six columns. Cards as the brief says (four columns filled); the pictures show two cards in Backlog only. | 6 of 6 for the screen | Right. Keep the brief's board: the checklists of §F.5 name the green columns and the blocked reason |
| 09 `summary` | The same session's Summary view **with the Chat drawer open**: one message from the person, one reply. | 6 of 6 | Right screen; chat closed (finding 4) |
| 10 `settings` | Settings, section Orchestrator: "Who answers the chat", five choices at Default, "What it may do", "What it may never do". | 6 of 6 | Right |
| The data-folder line | One line above the content with Dismiss. On 04, 05 and 10; not on 01 to 03. | 6 of 6 (ink and ink_2 also on 06 to 09) | Never shown (finding 7) |

Recommended, not required: take 07, 08 and 09 from one session, as the pictures do ("Needs you: 1" in the header and the "1 question waits" line on all three).

### Seeded content against the pictures

| Item | The pictures (all six) | The seed | Ruling |
|---|---|---|---|
| Projects | Site, Hop | Hop, Site | Fine |
| Home sessions | Sound effects, "Level two art, with a much longer title that may need to be cut", Hop physics, Title screen art, in this order; turns 1 of 1, 1 of 2, 1 of 1, 1 of 2 | The same four in reverse order; another long title; "Level two" at turn 2 of 2 | Use the pictures' title and seed in reverse so the order matches. The turn difference is the brief's ("at different turns") |
| Other sessions | none on Home | "Site launch", "Launch headline" (in `GAPS.md`) | Needed for 07 to 09, but must not exist when 01 is taken |
| Flows | Ask first, Code it, Paint and write (Home); Trading desk (04); Deploy check (05) | The same five | Fine |
| Trading desk | Analyse, Check risk, Place order; idea Text, verdict Verdict, fill Data; a next-round line | The same steps and outputs; no next-round line | Finding 2 |
| Deploy check | One step Build, agent Deploy Checker (Engineer), report Any, running | The same flow, never run | Finding 1 |
| Question | 2 choices + 2 app rows = 4 answers | 4 choices + 2 app rows = 6 | Finding 5 |
| Board | 2 cards, Backlog only | 5 cards in Backlog, In progress, Done, Blocked | Brief wins |
| Quotas | 49, 73, 100, 100 percent left | 81, 46, 46, 12 | Brief wins. Only two colors show (short take 1) |
| Clock | "Dec 24, 2026 at 11:10 AM", "< 1 min" | The same instant | Matches |
| Last 30 days | all zero | 5 runs, a few cents | Unavoidable with real runs |
| Agents | 15 | 34 (26 shipped, 8 seeded), plus five version warnings | The app's real data (§F.6, difference 3) |

## Findings to fix

1. **05 is not the screen any proposal draws** (`theme-screens.driver.mjs:205`). All six show the flow editor with "Deploy check" running and the run drawer on its terminal. §F.5 depends on it: kiln's "green halo on the running node" and "the terminal solid black in both modes", ink's "green where the flow has run", faceplate's lit cable. The seed already holds the flow. Today's app has every part (`toolbar-run`, `toolbar-run-status`, `toolbar-cancel`, `node-inspector-drawer`, `inspector-tab-logs`, `inspector-telemetry-panel`, `inspector-xterm-logs`). The run needs a held fake run with the live log, and the brief's line must change (see the last section).
2. **04 lacks the loop, and its cards cannot be read** (`seed.mjs:74-79`, `:54-63`). The flow has `repeat` but no connection with `interaction: 'NextRound'`, so the editor says "3 edges" and draws no "next round" line. Every checklist of §F.5 names that line (`graph.loop.route: under`). Add one `Forward` / `NextRound` connection from the last agent to the first for a flow with `repeat`, as `definitions/flows/tpl_build_then_release_notes.json` does. Also: Start sits 450 px before the first step, so Fit gives 53 %; the step frames are 143 px wide and their text about 5 px tall, half that on the sheet. Lay the flow out so that Fit gives 85 % or more, on 04 and on 05.
3. **06 has no inspector** (`:206`). The proposals' sixth screen is "see the turns and inspect one agent". Click Inspect on the running agent and wait for the inspector. Use the session whose first turn runs and whose second is pending ("Title screen art"), and give the live log a reasoning block so the Reasoning part is not empty.
4. **09 has no chat** (`:209`). Half of the screen in all six. Open Chat and hold one exchange made before the pictures, answered by the fake CLI.
5. **07 shows six answers** (`content.json:345-350`). The app adds "Something else" and "You decide" to the agent's choices, and the four answers of the pictures and of the brief are two choices plus those two. Galley sets them in two columns, faceplate as four keys, bitfire numbers them 1 to 4. Seed two choices. Ask on a Text turn after a finished one, or the Cards editor that no picture has takes a third of the page.
6. **01 is taken with two things waiting** (`seed.mjs:122-136`). The question and the blocked card put two rows in "Needs you", so the state all six draw (four running, nothing waiting, the robot asleep, galley's headline sentence) is never on screen. Seed in two steps: the four running sessions, then 01 in both modes, then the rest.
7. **The data-folder line shows a real path when the out folder is inside a Git repository, and is missing otherwise.** The daemon names the nearest repository above its data folder (`crates/flow-daemon/src/env_policy.rs:184`) and the line is on every page (`FlowWorkbench.tsx:1421`). `page-clock.mjs:40` maps only `<out>/work`. Probe on a copy: with the out folder under a checkout in a home folder, the mapped answer still reads "inside the Git repository at /Users/&lt;account&gt;/…/prometheon". The main checkout has an untracked `captures/` and the model driver wrote under `.worktrees/_orchestration/captures/`, so this is the likely place for the next run. Runs 13 and 14 are clean only because the scratch folder is in no repository, and for the same reason they lack the line that all six draw on 04, 05 and 10.
   - In the driver: before every picture, stop if any text on the page holds the home folder or the account name (`os.homedir()`, `os.userInfo().username`).
   - In `capture.sh` (the orchestrator's file): `git init -q "$W"` before the daemon starts. The nearest repository is then `<work>` itself, which is already mapped to `/Users/capture/work`, and the line exists. The driver dismisses it (`startup-warning-dismiss`) for 01 to 03 and 06 to 09 and reloads before 04 and 10, since a dismissal lasts until the page loads again.
8. **A wrong or unsettled picture is saved without a word.**
   - `settle()` gives up after 8 s and the picture is taken anyway (`:131-143`); nothing is recorded.
   - The seed's own `settle` returns the text "not reached: …" (`seed.mjs:152`); the caller logs it and goes on (`:135`).
   - `openSession` swallows the tab wait (`:185`, `.catch(() => null)`).
   - Two waits never wait: `waitFor('home', byId(…))` and `waitFor('harness screen', byId(…))` (`:188`, `:195`) pass a function, and the protocol returns `{}` by value for a function, which is true at once (checked with Node's inspector).
   - 05, 07, 08, 09 and 10 wait for no landmark of their own, and a request older than 4 s counts as a long poll (`:87`), so a slow first load of a lazy panel is not waited for.
   - The driver exits 0 whatever failed (`:267`), and a failed screen leaves the picture of an earlier run in the folder.
   - Fix: each screen waits for its own landmark with the counts `content.json` knows (five cards in their columns, four answers, four meters, the drawer and its lines). Each of the cases above is a failed screen with no file. The pack folder's pictures are removed at the start. Any failed screen makes the exit code 1.
9. **The look is checked once and not enforced** (`:235-236`). `data-theme-pack` is read once per mode, right after the shell appears, although the runtime applies a pack after boot (§6.7), and a mismatch is only a line in `problems`: the pictures still go to `<out>/<pack>/`. With keep-or-revert (§4.5: 15 s, then the previous look) or a pack that is not usable (§6.7: the built-in look, the setting kept), every later picture shows the built-in look under the pack's name. Wait for the attribute after each reload, read it again before every picture, and stop the run on a mismatch. The "Keep" answer waits for APPEARANCE-02's test id, as `GAPS.md` says.

## Small ones, same pass

10. **The notice hash is read from the wrong place** (`:169`). The driver sends `preview.notice_hash ?? preview.notice?.hash`. The pack shapes that CONTRACT-02 reuses put it at `notice.notice_hash` (`crates/flow-contracts/src/languages.rs:280`, `docs/LANGUAGES.md:238`), so the first install would be refused. Read `preview.notice?.notice_hash` first. Line `:170` prints `done.id`, `.version`, `.author`, which an installed pack carries under `manifest`; §6.9 wants the author printed.
11. **The safety rules are assumed, not checked.**
    - Identity: when Home shows no label within 8 s the driver only notes it and takes the pictures (`:234`). Ask `POST /api/git/identity/read` once after the seed and stop unless the global identity is the stand-in; keep the Home check as the second line.
    - Fake CLIs: `capture.sh` puts node's folder on the daemon's `PATH` behind `<work>/bin`. On this machine that folder holds the real `claude`, `codex` and `opencode`; they are shadowed, which was confirmed in the runs (`fake-cli.log`, the binary path on 03). Hermes has no fake, so a real one there would be found and probed. After `harnesses/refresh`, stop unless every detected binary lies under `<work>/bin`.
    - The seed's own `git init` and `git commit` read the user's global Git config (`seed.mjs:14-16`). The identity is set per repository, so the commits are the stand-in's (checked), but a global signing key, hooks path or template would reach them. Run them with `GIT_CONFIG_GLOBAL=<work>/gitconfig` and `GIT_CONFIG_NOSYSTEM=1`.
12. **"The same pictures" holds to a few pixels, and there is no tool to say so.** 30 of the 40 files of `run13` and `run14` are identical byte for byte. Ten differ in 1 to 72 pixels by at most 4 of 255: the dot grid of the two canvases (04, 06), three sidebar icons (06 and 09 dark) and three pixels of 07 light. The "must match" tasks of §F.6 and bored's acceptance need a stated tolerance and one shared tool; KIT-01 and GRAPH-01 each wrote a private `pngdiff.mjs` in the scratch folder. Add `node scripts/theme-compare.mjs --same <a> <b>` (or a sibling script) that lists the files that differ, the pixel count and the largest difference, and let §F.6 name the tolerance (proposed: 4 of 255 on at most 100 pixels).
13. **The twin is as tall as the app's content, not as the proposal** (`:244-250`, `theme-compare.mjs:130-132`). For a proposal taller than 900 px the sheet shows only the twin, and Home's twin is 3493 px against kiln's 1135. Chrome fixed to the window (kiln's dock, bitfire's command line, the foot of ink's sidebar) then sits far below the shared height, on 7 of kiln's 10 screens. Take the twin at the proposal picture's height when a proposal folder is given (an environment variable), else as now.
14. **The sheet prints absolute paths** (`theme-compare.mjs:152`), so the page a reviewer signs shows the account name twice. Print them relative to the sheet. `manifest.json` and `console.txt` hold the out folder in full as well; write paths relative to it.

## Short takes, none blocking

1. Quota colors: the meter is red at 5 % left or less and amber under 20 %. 81, 46, 46 and 12 show green three times and amber once. Make one window 4 % so the gauges, rings and numerals show all three.
2. 02 shows five "has not been checked with this app" lines that no picture has, because the fake versions are not the checked ones. An accepted difference, or let the fake answer `--version` with the checked version.
3. `Date()` called without `new` throws under the fixed clock (`page-clock.mjs:73-76`). Nothing in the app calls it today.
4. A time the page sends back inside the first 15 minutes maps to the capture's start (`:80-87`), so a `before=now` cursor would cut what was made later. No such request is made on the ten screens; say so in the header.
5. Run times are steadied by four field names (`:33`), and ids by lowercase hex only; ULIDs (`ses_…`, `prj_…`) are not covered and are not on screen today. Text drawn by the terminal is out of reach of the id stand-ins, so the live log must stay free of ids when 05 shows it. A new field shows as a difference between two runs, which finding 12 makes visible.
6. A run that crosses midnight UTC puts part of the seed on the next day, and Home's daily chart changes. Run it again.
7. The difference number does not notice a wrong screen: 05 scores 7 to 8 against kiln and ink_2 in dark, like any other pair. It is a hint for where to look inside a right pair, as the brief says, and nothing more.
8. `THEME_DIRS` splits on `:`; use `path.delimiter`. `favicon.ico` 404 makes every run say "problems: 1"; leave it out of the count.
9. The driver has lines of 200 to 330 characters holding page code in strings. Splitting the page helpers into the fixture folder would make the next edits safer.

## What held

- **Clock and stand-ins.** The page clock is fixed at the proposals' own instant. Times within 15 minutes of the start collapse to it, later ones keep their offset to the minute, epoch seconds, ISO texts and dates are all moved (probe on a copy). The id stand-ins match commit hashes, invocation ids and run branch names and nothing in `definitions/` or the English catalog.
- **Animations, fonts, pointer.** Infinite animations are cancelled and finite ones finished in two passes, fonts and pictures are awaited, the pointer rests in a corner, the caret is hidden, timezone and locale are fixed.
- **Ports and processes.** Only the three ports `capture.sh` gives; the runs used `3967 5967 9367`. No literal of 3000, 5173, 8421 or 5421. No fake CLI process was left behind and the ports were free after both runs; a held run ends with the daemon that started it.
- **Data.** No name, address or path of a person in the six files; `/Users/capture/work` stands for the capture's folder. The fixture copies no proposal picture and the sheet links them, as `TASK-RULES.md` asks.
- **Routes** (§6.5, §6.9, §6.7): a missing `GET /api/themes` gives the built-in look, said in the log, the manifest and `console.txt`, with the pictures under `builtin/`. The preview body is the source itself, an `unchanged` preview is skipped, the install sends `source`, `confirmed_notice_hash` and `replace`, a pack is applied with the settings PATCH on `appearance.theme_pack`, and `data-theme-pack` is what the page is asked. Only the two reads of finding 10 are off.
- **The sheet.** Runs against kiln, ink_2 and galley on a copy: 20 pairs each, none missing, pictures of 810 to 1232 px handled. It never decides anything and exits 2 on bad usage.

## The 422 that GRAPH-01 reported

Not a defect of `2466ba9a`. The import schema does require `category`, `fallback_models`, `fallback_when_judging`, `capabilities` and `budgets` (`crates/flow-contracts/src/projects_agents.rs:865-888`), and the committed seed sends all five (`seed.mjs:113-117`; `max_turns` and `max_consults` are optional). Run 14's data folder holds the eight `agt_theme_*.json` with those fields, and its logs hold no 422.

GRAPH-01 copied the fixture out of the KIT-01 worktree at 18:31, while it was being written: `seed.mjs` was last changed there at 18:33 and committed at 18:54. In the copy (`GRAPH-01/kit/theme-screens/` in the scratch folder) `content.json` has no `category` per agent, `seed.mjs` was patched by hand at 18:36 to add the fields, and the page clock is an older one (80 lines differ). So GRAPH-01's before and after pictures were not taken with the kit as committed. That belongs in GRAPH-01's review; its pictures should be retaken with the merged kit.

## For the orchestrator

- **Brief, §F.3:** "05 a live session (Turn)" becomes "05 a flow running in the editor with the run drawer on Logs & Telemetry"; 06 gains "with the agent inspector open"; 09 gains "with the chat open"; "four answers" means two choices plus the app's two; 01 is taken while nothing waits.
- **`capture.sh`:** the one line of finding 7.
- **`GAPS.md`:** the driver also relies on `home-running-*`, `home-continue-session-*`, `session-tab-*`, `open-created-flow-*`, `provider-pill-*`, `harness-command-run-*`, `usage-window-meter` and `home-commit-identity-label`, and will rely on the run drawer, inspector and chat ids. The ALTS and NAV tasks that redraw Home and the navigation must keep them.
- **Effects:** kiln's checklist needs pictures at `full` and at `reduced`. The driver has no way to set `appearance.effects`; add `THEME_EFFECTS` when CONTRACT-02 lands, and record it in the manifest.
- **Privacy note in `TASK-RULES.md`:** it names `03-harness` of three proposals. The live pages `html/03-harness.html` of all six hold the same folder path, and `05-live` of ink and ink_2 (pictures and pages) shows the account name in the toolbar.

## Fix check (0e1f6de9)

Checked 2026-12-27: the delta `git diff 2466ba9a 0e1f6de9` (7 files, +758 −253, all owned; `screens.mjs` is new), the forty pictures of `runA` and of `runB`, the sheet `sheet/kiln.html`, and dev's `capture.sh` at `ead9c5a3`. Nothing was run in a worktree or in the main checkout and no server was started. Probes ran on copies in the scratch folder.

| Task | Tip | Verdict |
|---|---|---|
| KIT-01 | `0e1f6de9` | **BLOCK**, one finding to fix (F1), three small ones for the same pass (F2 to F4) |

The fourteen findings of the first round are closed, and the ten screens are now the ones the proposals draw. One defect of the kit shows only now that 05 has a terminal on screen: the kit's own id stand-ins recolor it. The fix is one filter, and the next check needs only 05.

### The pictures against the proposals

| Nº | What `runA` and `runB` show, dark and light | Against the table above |
|---|---|---|
| 01 | Home, "Nothing is waiting on you", Running now 4, in the pictures' order and with their long title | Right |
| 02 | Agents, Cards, All; Host CLIs 5/6 with Hermes "Not installed" | Right |
| 03 | Antigravity after Run on `/usage`: four meters in two groups (green, amber, red), `agy usage`, exit code 0 | Right |
| 04 | "Trading desk", Idle, Valid, "5 nodes · 4 edges", the "Next round: Place order to Analyse" chip, a "next round" line on the canvas, Repeat until stopped, the data-folder line. Fit gives 79 % | Right. 79 % is what fits beside the palette with three steps, and the cards read; accepted in place of 85 % |
| 05 | "Deploy check", Running with Cancel, the agent node selected, the drawer on Logs & Telemetry with Runtime Telemetry and a Live terminal of five lines, the data-folder line | Right screen and state. **The terminal's text has a made-up color** (F1) |
| 06 | "Title screen art", Graph: Paint running, Write pending, the inspector open on Pixel Painter (Run tab: live activity, tokens, reasoning, answer so far, one tool call) | Right |
| 07 | "Launch headline", turn 2 "Write" (Text) waiting after a finished turn: two choices, the first marked Default, then "Something else" and "You decide" | Right |
| 08 | "Site launch", Board: Backlog 1, In progress 2, Done 1, Blocked 1 with its reason | Right |
| 09 | The same session's Summary with Chat open: one message, one reply | Right |
| 10 | Settings, Orchestrator, with the data-folder line | Right |

**Four answers on 07 is what the designs draw.** The six pages `html/07-question.html` each hold exactly "eu-west-1" marked Default, "us-east-1", "Something else" and "You decide"; bitfire numbers them 1 to 4. Six was the state of the first round: four choices plus the app's two.

The data-folder line reads "inside the Git repository at /Users/capture/work" on 04, 05 and 10 and is dismissed on the other seven.

### To fix

F1. **The id stand-ins recolor the terminal on 05** (`page-clock.mjs:147`, the walker of `STEADY_IDS`).
   - xterm writes its palette into a `<style>` element inside the terminal, so inside the page body, and a color given as `rgb(…)` is written there with eight hex digits: the foreground of the built-in look is `#f1f3f7ff` (`@xterm/xterm` 5.5: `toColor(r, g, b, 255)`, `_screenElement.appendChild(_themeStyleElement)`).
   - The walker takes every text node under the body, the text of that `<style>` included, and eight hex digits with a letter and a digit read as an id.
   - The terminal's foreground therefore becomes the first stand-in, `#f788b4d2`: a pink at 82 %. Measured on 05: `rgb(205,114,151)` on dark and `rgb(245,155,191)` on light. That stand-in over the two backgrounds gives 206,114,152 and 246,155,191. It is the same stand-in as the id on 06 (`inv_f788b4d2…`). The lines are stored as `Stdout`, which the app draws in the palette's foreground.
   - The other entries of that style (the red of error lines, the cyan of the app's own lines, the selection) take the next stand-ins.
   - 05 is where kiln's "terminal solid black in both modes", the sixteen terminal colors of §B.5 and GRAPH-07 are judged, and on light the text can hardly be read. The defect is as old as `2466ba9a`; no terminal was on screen then. Two runs agree because the stand-ins are numbered in page order.
   - Fix: the walker skips text inside `style`, `script`, `noscript` and `template`. Then retake 05 and confirm the text is the palette's foreground, `rgb(241,243,247)` on dark and `rgb(17,19,24)` on light (`XtermLogViewer.tsx:29-56`).

Small ones, same pass:

F2. **04's landmark does not prove the "next round" line** (`screens.mjs:55`). It waits for four or more `.react-flow__edge`. The canvas also draws the line into End as an edge (`VISUAL_END_EDGE_ID`, `FlowCanvas.tsx`), so four are there without the loop. Read from the code, not run. Wait for the line itself: the edge the seed names (`edge-next-round`, `seed.mjs:92`) or `timeline-next-round-connector`.

F3. **A look that was asked for and is not shown still ends with exit 0** (`theme-screens.driver.mjs:124`, `:141`). `THEME_PACK` on a core without theme routes files the pictures under `builtin/`. `THEME_EFFECTS` that the core does not keep files them under `<pack>/` and removes the pictures that were there. Both leave a note, but the exit status is what `capture.sh` and the gate act on. Make both a failed run.

F4. **`problems` are written as they come** (`:166-168`, `:409`) into `console.txt` and `manifest.json`, and `capture.sh` prints the first lines. An exception's stack, or a failing address of the dev server, can run through the home folder (Vite serves a workspace package from `/@fs/<absolute path>`). Pass them through the list the privacy check already has and write the label in place of the value.

### What was checked and held

- **Waits.** `waitFor` takes an expression and tests `Boolean(…) === true`; `settle` throws after 10 s; the seed's `settle` throws after 60 s; the tab wait of `openSession` throws. Every screen has its landmark with the counts of `content.json`, and the landmark is tested again after the page settles. A failed screen leaves no file, the pictures of an earlier run are removed once the look is known, any failure makes the exit code 1, and `capture.sh` passes it on.
- **Look and privacy before every picture**, the twin included; a mismatch stops the run.
- **Privacy guard.** Home folder, account name, checkout path, real Git name and email; a hit names what it was and never the value. The matchers were probed with made-up values, nine cases right. The seven files, both manifests, both `console.txt`, the logs and the sheet's JSON hold no account name and no real Git identity, and the only `/Users/` path in them is the stand-in `/Users/capture/work`.
- **Identity.** `POST /api/git/identity/read` stops the run unless the global identity is the stand-in; a missing or other label on Home stops it too; the seed's own Git runs with the stand-in config and no system config.
- **Fake CLIs.** The seed stops unless every CLI the app found lies under `<work>/bin`, Hermes shows as not installed and exactly five are found. Hermes is a failing stub in the seed and, before boot, in `capture.sh`. The `drive.log` of both runs names the five fakes it found, and 03 shows the binary at `/Users/capture/work/bin/agy`.
- **Routes.** `notice.notice_hash` first; the installed pack is read from `manifest`.
- **`--same`.** Run again here on `runA` and `runB`: 35 identical, 5 within the tolerance (at most 8 pixels, at most 2 of 255), exit 0. With `--levels 0 --pixels 0` it exits 1; a file on one side only, or no picture at all, exits 1; bad usage exits 2.
- **Twin.** Both runs were taken with `THEME_PROPOSAL` on kiln: the twins are 1135, 979, 1061, 900, 927, 953, 1012, 900, 985 and 900 px, kiln's own heights.
- **`THEME_EFFECTS`.** Only `full` or `reduced` (else exit 2); the folder and the manifest carry it when the core keeps it.
- **The next-round connection** has the shape of the shipped one (`text` to `prompt`, `Forward`, `NextRound`).
- Not run: the gate (the orchestrator's), any server or browser, and a pack through the theme routes, which do not exist yet.

Notes, none blocking:

1. The sheet links each proposal picture by a relative path from the scratch folder, which runs through the home folder: the account name is in `kiln.html` twenty times as markup, never as text on the page. Keep sheets in the scratch folder; never commit or publish one.
2. `--same` on a folder that does not exist ends in a Node stack with exit 1, not in the usage line.
3. A run that stops before the look is known leaves an earlier run's pictures in the pack folder. `console.txt` says FAILED and the exit code is 1.

### For the orchestrator

- The next check is small: F1's filter, 05 of one run in both modes, and `--same` over two runs.
- §F.6 should name the tolerance (4 of 255 on at most 100 pixels) and `theme-compare.mjs --same` as the one tool.
- The names `appearance.effects` and `data-effects` are the driver's guess; the spec has neither. Fix them in the driver when CONTRACT-02 names them.
- The inspector on 06 asks `/api/invocations/<id>/prompt-parts` of a running invocation and gets 404, four times a run. That is the app's, for the gap log.
- The driver also relies on three `localStorage` keys (`prometheon.theme.v1`, `prometheon.notifications.asked.v1`, `prometheon.flowWorkspaces.v1`) and on the test ids in `screens.mjs`. If one is renamed, the screen fails with its name in the message.

## Final check (dc261416)

Checked 2026-12-27: the delta `git diff 0e1f6de9 dc261416` (3 files, +42 −22: the driver, `page-clock.mjs`, `screens.mjs`), the retakes `run45a` and `run45b` (04 and 05), and three captures taken here with dev's `capture.sh` (no `CAPTURE_PORTS`, the task worktree as the checkout, the scratch folder as the out folder): all ten screens at this tip, the previous tip on 04 and 05, and one run that asks for a pack this core cannot show. Ports were free and no process was left after each.

| Task | Tip | Verdict |
|---|---|---|
| KIT-01 | `dc261416` | **PASS** |

Scope: 7 files against dev, +1788, all owned. The gate stays the orchestrator's.

| Finding | Result |
|---|---|
| F1, the id stand-ins recolor the terminal | **Closed.** The walker rejects text inside `style`, `script`, `noscript` and `template` (`page-clock.mjs:150-152`). On 05 the terminal's text is `rgb(241,243,247)` on dark and `rgb(17,19,24)` on light, the palette's foreground, in both retakes and in the full run. Taken in the same setup, the previous tip and this one differ on 05 only inside the terminal's text (19,361 pixels within x 1043 to 1410, y 546 to 810, plus one stray pixel in one of the four files), and on 04 by three pixels in light and none in dark. |
| F2, 04's landmark | **Closed.** 04 now waits for the edge `edge-next-round` with its class and its "next round" label, and for `timeline-next-round-connector` (`screens.mjs:56-59`). |
| F3, a look that is not shown | **Closed, tried.** `THEME_PACK=kiln` on this core: "STOPPED … cannot be shown", `result: FAILED` in `console.txt`, exit 1 from the driver and from `capture.sh`; the forty pictures and the manifest of the run before stayed as they were. `THEME_DIRS` and `THEME_EFFECTS` stop the same way, before the folder is known (read, not run). |
| F4, `problems` unmasked | **Closed.** Problems, failed screens and the stop reason pass through the privacy list, longest value first, and carry the label in place of the value. Probe on made-up values: a `/@fs/` address, a stack, a name with its email, and an ordinary address left alone, four of four. |
| 60 s limits | A daemon call aborts after 60 s; a browser call that gets no answer fails after 60 s. |

**All ten screens at this tip:** 40 of 40 pictures, exit 0, four "problems" (the app's 404 on `prompt-parts`, as before). Against the retakes: the same on 04 and 05 (3 identical, 5 within the tolerance). Against `runA` of the fix check: 36 the same (29 identical, 7 within the tolerance); only the four pictures of 05 differ, as they must.

Notes, none blocking:

1. **05 sat half a pixel lower in `runA` and `runB`** than in every run since: the editor's offset is `136.244px` there and `135.744px` in `run45a`, `run45b` and the three runs here, the previous tip included. So this fix did not move it, and the cause was not found. The manifest records the offset for this case: if 05 alone fails `--same` by tens of thousands of pixels, compare `viewport` in the two manifests first. Take a before and an after in one sitting. A later hardening could do the one-pixel resize before the editor's Fit, or fit twice.
2. A crash of the driver itself prints a Node stack, with the checkout path, into `work/drive.log`, and `capture.sh` shows its last lines. That stays in the scratch folder.
3. Notes 1 to 3 and the orchestrator's items of the fix check stand: sheets stay in the scratch folder, §F.6 names the tolerance and `--same`, `appearance.effects` and `data-effects` wait for CONTRACT-02.
