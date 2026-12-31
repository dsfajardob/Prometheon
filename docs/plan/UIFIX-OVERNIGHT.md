# UIFIX overnight run (2026-12-30 18:15 → 2026-12-31 ~09:30)

User request (2026-12-30): every UI button works (e.g. the session header "…" between Delivered and Chat
did nothing); fix visual bugs (the delete-project popup opened far away); make failures obvious (what
happened, why); visible sub-agent activity; a closable, useful graph-node Inspect side bar; all of it in
every theme; behavior tests for real runs (tools, MCP, landing pages, Blender, sprites) that no quality
gate runs until the user says so; improve the product where possible, with Fable research of similar
products, a spec and challenge rounds before implementing. Hourly status tables.

Later request (2026-12-31 00:15; spec `AGENTS-TALK-SPEC.md` R21-R29): agents talking in a chat with
their faces; "talking" chips on the Graph; Graph nodes that are informative again; nodes as cards that
turn over to show more; each CLI page improved from its "/" commands; a Multi-agent switch in the node
side panel (worded per CLI: `/swarm` for Antigravity, "use several agents" for Claude Code) with a
monitor for the sub-agents at work. All code lands on `dev`, never `main`.

## Where it stands (2026-12-31 morning)
- `dev` = `epic/UIFIX-overnight` = c7ef0599: 54 merges since the plan commit 692296f4 (52 packages, two
  in two parts), plus UIFIX-LAST (merging) and this docs commit (`task/UIFIX-DOCS`). `main` untouched at
  5078c724. Nothing pushed.
- To see it: restart `make dev` (it rebuilds the daemon; most fixes are in the daemon).
- Plans, specs and reviews (not in git): `.worktrees/_orchestration/uifix/` — IMPROVEMENTS-SPEC + CHALLENGE
  (R1-R20), WAVE2/3/5-PLAN, AGENTS-TALK-SPEC + its challenge (R21-R29), ENGINE, ENGINE2, WAVE4 and FINAL
  reviews. FINAL-REVIEW (read on fd6e4935): safe to leave on `dev`, no blocker; its one major (M1, a
  Multi-agent switch drawn on checkers that did nothing) is closed by MULTISEE.
- Behavior tests: `~/Documents/behavior_tests` (real CLIs, isolated instance), findings in
  `reports/night-20261230/FINDINGS.md` (bugs 1-46). No gate runs them until the user says so.
- Schema: no step landed tonight (the reserved 68/69 were not needed); `dev` is at workspace 67, app 3.

## Branches
- `wip/2026-12-30-snapshot` = `epic/UIFIX-overnight` base (c9b1dcc3): `dev` 8d71cb00 plus a snapshot of
  195 uncommitted files found in the main checkout at session start (made with a temporary index; `dev`,
  its index and the working tree were not touched; the user's RTK edits to AGENTS.md/CLAUDE.md excluded).
- Tasks branched from the epic and merged back `--no-ff` after the orchestrator's check; `dev`
  fast-forwarded from the epic after each merge, so the two are equal. Left: `task/UIFIX-LAST` (merging),
  `task/UIFIX-DOCS` (this commit).

## Overrides (RULES.md asks for a written reason)
- `GATE_ALLOW_LARGE=1` on the tasks' fast gates: each task is one user-reported problem across several
  screens and is larger than the D-040 cap; the epic gets the full gate and one review before `dev`.

## Packages merged, by wave
`#n` = behavior finding, `R` = spec item, `M`/`m` = review finding, `U` = decision below.

**Intake (the user's own list)**
| Package | What the user sees | Merge |
|---|---|---|
| INSPECT | Inspect drawers close (button, Escape) and are laid out in sections; 11 drawers fixed | 539b6746 |
| ENGINE | after an agent's question is answered, the rerun lands on the session branch; agents that never started are not Failed | 0d9ffac9 |
| ERRORS | a failure banner: what happened, why, what to do, Try again; the reason on every surface | 0c05852e |
| OVERLAYS | menus and popups open where clicked, stack and close on Escape; one remove-project dialog with Undo; dead buttons wired | e58e281a |
| SUBAGENTS | sub-agents seen while they run and after: badges, lanes on the Graph, Turn, Watch, Inspect | 83a3905e |

**Wave 1 (IMPROVEMENTS-SPEC)**
| Package | What the user sees | Merge |
|---|---|---|
| LIVE | one live line per running session on Home (R4) | d1080ab2 |
| NAV | places have addresses (Back, reload, links); G N/D/S/B keys (R7, R8) | 360d1c9a |
| START | a short New session form, a Home line, a startup warning that is remembered (R5, R20) | 6036ec1e |
| WORDS | Timeline and Replay in people's words; diff colours for TS, CSS, HTML, JSON, Rust, Go (R9, R13) | e5f755e5 |
| CALM | tiles that say nothing are not drawn; Home is its lists; the calendar moves to Dashboard (R2, R10) | 5a528ba9 |

**Wave 2 (WAVE2-PLAN)**
| Package | What the user sees | Merge |
|---|---|---|
| QUOTA | the quota popover says when a window fills at the last hour's pace (R16) | 569522cb |
| OUTCOME | Summary opens with how the session ended, its folders and branch, one filled action (R6, #22) | de107396 |
| ANSWER | agents' questions answered on Home; digits pick choices; Look opens the blocked card (R3, R11) | 0d6528d7 |
| PREVIEW | a preview opens once its server answers, or says in words that it never did (R14) | 555db47e |
| DIET | a lighter session header: questions chip, delivery row only when it matters, figures in a hover card (R1, #22) | 3dd9f32c |
| TURN | the running Turn view shows the agents at work; no competing actions while a question waits; failed step first (#11 #12 #20 #30 #31) | 7cc733f1 |

**Fixes from the real-CLI findings and the engine reviews**
| Package | What the user sees | Merge |
|---|---|---|
| ENGINE2 | a node's CLI change is honoured; no phantom Needs you; readable checkpoints only; a failed run's tokens counted; Delivered shown right (#1 #2 #3 #14 #19); catalog regenerated in 34b74785 | b6a8403d |
| REDTESTS | the inherited red daemon tests are green | c49d2aaa |
| THEMECORE | from the 16-look sweep: pack dark tokens on the Graph, readable numbers, no clipped titles, a shorter hero | c383101a |
| HARNESS | OpenCode runs (no `--tools`); Antigravity denials fail in words; review loops stop on "approved"; a non-zero exit fails the node (#24 #26-#29) | fac67982 |
| RESTART | folder edits work after a daemon restart; a read-only store refusal is said in words | 8e9c7496 |
| ENGINE3 | ENGINE2 review fixes: effort kept, moved sessions run on their CLI, the fold never brings a removed file back | 3fa5e0bd |

**Wave 3 (WAVE3-PLAN)**
| Package | What the user sees | Merge |
|---|---|---|
| WATCH (2 parts) | a waiting agent always has a Watch tile; Starting, then Working; Open session from the Watch inspector (R20) | c9a97adf, 98ce51a6 |
| PALETTE | the command palette lists the open session's views first (R17) | dfc4081a |
| COHERE (2 parts) | one vocabulary (Finished, Needs you, Waits for you, Try again), one dot-colour rule, one Try again under a banner (R15) | 1e8daeda, 0772e5b7 |
| ASSETS | a stray file beside an accepted asset is a warning; handed-in assets reach the catalog at once (#15 #16 #17 #23) | 82a2d627 |
| POLISH | no silent Add; Inspect lists every try; Assets keep file names and crisp pixel art; the failed step opens first (#21 #25) | 73d48d51 |
| FOLD2 | the fold keeps a removed file removed and never blames a conflict on the wrong node | 1923dc13 |
| FILTER | state chips on a project's Sessions tab, only when they can do something (R18) | 48295e4d |

**Wave 4 (AGENTS-TALK-SPEC, the 00:15 request)**
| Package | What the user sees | Merge |
|---|---|---|
| CONTRACT | the wire for the Multi-agent switch; AgentFace and TalkingLine shells | 56d8044b |
| AGY | Antigravity runs in a worktree finish: no `--settings` replacing the user's rules, git left to the app (#27) | b6da4f7c |
| PAGES | CLI pages say what answers here and what lives inside the CLI, from tonight's probes; several agents at once per CLI (R26); tests in 98aa2125 | 77d21a69 |
| TALK | one Talk list with faces in the Turn view; questions name the agent that asked; consults appear at once (R21-R23) | b65feb30 |
| FAILREC | a failed card keeps its CLI's words and log lines; a retry that passes keeps no old failure; a silent CLI reads as a timeout | 64779d27 |
| NODES | the Multi-agent switch in the node panel and New session rows; editor nodes show CLI, Step, output, run again (R24c R27 R28) | 4af6d955 |
| ENGINE4 | a repair that amends its checkpoint lands; a done card passes; Needs you lists only what waits; agents that never ran read Skipped (#19 #31-#33) | 1dce244a |
| CARDSA | Graph rows with faces, CLI, model, time, tokens; talking chips; output pills on the spine; step cards that turn over (R22-R25, #34) | 8d27f1d3 |

**Wave 4 review fixes (WAVE4-REVIEW)**
| Package | What the user sees | Merge |
|---|---|---|
| CONSULT | a consulted peer answers as its node in the flow (#39) | c8235035 |
| FIX5 | the app commits Antigravity's work so its Code steps pass; a card with no commit passes only on every checker's approval, with a note; a repair keeps earlier steps' work (#41, M1-M3) | 3e026abb |
| GRAPH2 | a usable Graph under a failure banner; a refit when the step panel opens; each agent's own time and tokens (#34 #40 #42) | e375506c |
| FLAKE | a background sweep no longer closes a store under its run (no false internal error) | 1054d88d |
| POLISH2 | editor frames and cards do not overlap; failure advice names the permission; the notification prompt covers nothing; runs name their CLI; absolute asset paths inside the folder accepted (#35-#38) | a8dae53a |

**Wave 5 (WAVE5-PLAN) and after FINAL-REVIEW**
| Package | What the user sees | Merge |
|---|---|---|
| CONSULT2 | a consulted peer gets its node's prompt only, never its agent's task template | 22de649a |
| TALK2 | every agent that ran speaks its closing words in Talk; hand-offs shown; Run and Round instead of Invocation and Iteration (U4, U5) | 28fd36e8 |
| SWEEP5 | every Graph button acts or says why not; a short card's back fits; a running step shows its agent, not Waits for you (#20, m6) | 6e22cd91 |
| FIGURES | each agent's own time and latest-try tokens from the daemon; cost counts every try on the CLI and model that ran it (#42) | 86653135 |
| MULTI | the Multi-agent switch asks Claude Code, Codex, Antigravity and OpenCode to split a node's work between their own sub-agents; the line is the prompt's last part (R24d, R27) | 4b160731 |
| FIX6 | a Blocked card gives its own reason; Inspect shows the git note sent to Antigravity; checkers and gates are never told to split; a missing tool bridge says where it belongs (#18, U3) | b16a95e8 |
| SWEEP6 | a failed session opens on its failed step; one Undo and one Fit in the flow editor; flat agent cards; disabled buttons say why; the Graph HUD stays inside its canvas (#46) | fd6e4935 |
| MINORS | Usage keeps an agent whose only run answered a consult; the Graph drops an earlier attempt's rounds; Talk reads closing words once and stops when closed (FINAL-REVIEW 4, 5 (Graph half), 7) | 551adef4 |
| MULTISEE | the switch proven end to end with fake CLIs; workers only; "Working with N helpers"; CLI pages say which CLIs have no way; step names in full on editor nodes (#44, FINAL-REVIEW M1) | f667b5a5 |
| FIX7 | a step whose agent did not write a file it was asked for says so, as a warning (#28) | c7ef0599 |
| UIFIX-LAST | merging | — |

## Real-CLI rounds (FINDINGS.md)
Before round 1, epic-0d9ffac9 confirmed #4 #5 #7 #8 fixed (#10 looks fixed).

| Round (binary, UTC) | Scenario | CLI | Result |
|---|---|---|---|
| 1 (epic-82a2d627, 05:10-05:55) | landing-static | opencode | PASS 2.9 min (#26 fixed) |
| 1 | landing-static | agy | FAIL, with a clear reason and no false success (#27 in part) |
| 1 | landing-static, override to Codex | codex | PASS 2.2 min on the Codex model (#1 fixed) |
| 1 | mcp-tools (ask, answer, rerun) | claude | PASS 0.3 min (#5 holds) |
| 1 | sprite-animation, original brief | claude | PASS 1.5 min (#15, #17 fixed) |
| 1 | landing-team | mixed | FAIL 6 min: new #33 (#29 fixed) |
| 1 | threejs-site, conflicting brief | claude | NeedsYou after 21 min, C2 Blocked (#32); #23 looks fixed; cancelled: #22's cancelled wording fixed |
| 1 | landing-static (cap test) | claude | PASS 0.3 min |
| 2 (epic-8d27f1d3, 07:19-07:50) | landing-static | agy | PASS 2.75 min (#27 fixed) |
| 2 | mcp-tools | claude | PASS 0.27 min, 17/17 |
| 2 | landing-team | mixed (agy coder, codex reviewer) | FAIL twice: new #41 (#33 changed) |
| 2 | threejs-site (product team) | claude | PASS 11.85 min (#19 #31 #32 fixed) |
| 2 | team-talk (`ask_agent`) | claude | Completed; the consult ran and showed live; new #39 |
| 3 (epic-4b160731, 10:26-10:45) | landing-team | mixed (agy coder, codex reviewer) | PASS 3.65 min, one try (#41 fixed) |
| 3 | team-talk | claude | PASS, the consult answered as its node (#39 fixed) |
| 3 | multi-agent (`multi_agent: true`) | agy | PASS 1.14 min: the prompt's last part is the Antigravity line, 2 sub-agents started |
| 3 | landing-static (regression) | agy | PASS 2.33 min |

Seen on screen in rounds 2-3 (kiln, bitfire, base dark): Talk with faces, closing words and the hand-off
line; Graph rows with CLI, model, time, tokens and "Can talk"; talking chips caught live; the card turning
over in all three looks (#40, #42 fixed in round 3); the CLI page's "Answers here"; the sub-agent chip and
the drawer's Helpers; "Runs" and "Round 1" on screen.

**Fixed in code, not confirmed by a real-CLI round:** everything merged after 4b160731 (FIX6, SWEEP6, MINORS,
MULTISEE, FIX7, UIFIX-LAST), and #18 #20 #21 #22 (round limit) #25 #30 #35-#38 #44 #46.

**Bugs still open**
- #28 the shipped fix planner still gets read and search tools only and cannot write `docs/fix-plan.md`
  (round 3); since FIX7 the step says so as a warning.
- #34 bitfire under a failure banner: still there in round 2; GRAPH2 and SWEEP5 fixed it in code; not retested.
- #45 Antigravity's handed-in answer is its progress messages joined (decision below).
- #3 (rest) readable "Checkpoint" commits reach `main` as the user on delivery (decision below).
- #43 the session page stopped following a run once (not reproduced, not seen in round 3).
- #16 `{agent}` in an asset path becomes the agent id; #24 `question_policy: always` only invites asking (both low).
- #23 (rest) a locked spec that QA wants changed (U14).

## Decisions (the person's answers, 2026-12-31 ~08:30, asked interactively)
| # | Question | Answer | Where |
|---|---|---|---|
| U1 | Antigravity Multi-agent through `/swarm` | One paid run made: works headless (92 s, 4 members incl. a checker and a monitor agy adds itself), but the answer is still joined and the app's git note comes before `/swarm`; keep the wording way (`behavior_tests/reports/night-20261230/AGY-SWARM.md`) | done |
| U2 | Flow editor nodes and Library agent cards turn over | Yes | UIFIX-FLIPED 16a2580c |
| U3 | Multi-agent on a checker | Checkers too; gate deciders never | UIFIX-MULTICHK d4023c8b |
| F7 | A file an agent was asked for and did not write | A warning, the step passes (unchanged) | — |
| #45 | Antigravity's answer | Its final message only (contract: `HarnessStreamEvent::MessageEnded`); progress stays in the log | UIFIX-AGYMSG add6b5b6 |
| #3 | "Checkpoint: … left uncommitted" commits reaching the person's branch | Squash on delivery: one commit, session title + steps; take-back and Bring target in read the squash's recorded tip | UIFIX-DELIVER 195645dc |
| TA | Try again after a failed agent | Keeps its files, byte for byte; the tooltip says so only then | UIFIX-ENGINE5 af3c7067 |
| TA2 | The same inside a loop | Accepted as built: the loop starts again at round 1 with the builder's saved files (reviewers carry nothing); resuming mid-round is a later engine item | UIFIX-LOOPRETRY 94557ade |
| U8 | "Conversation · N turns" | Build it: speakers take turns, AGREED (first line) ends it | UIFIX-CONVO 6c706a06 |
| U13 | Pull requests through the person's own `gh`; "Open in editor" | Both: a PR only from a pushed branch that is not the remote default; a file opens as text or is revealed, never run | UIFIX-DELIVER 195645dc |
| U14 | A locked spec QA keeps rejecting | Ask after the second identical rejection: Accept the work / Unlock the spec | UIFIX-ENGINE5 af3c7067 |
| TOK | Faceplate light status words | Separate status text tokens (theme contract 1.3); faceplate, bored, kiln, galley packs | UIFIX-TOKENS 76464ced |
| RTK | The main checkout's uncommitted edits (AGENTS.md, CLAUDE.md, git-excluded RTK.md) | Leave them | — |
| U4–U7, U9–U12 | As taken tonight (Talk closing words, Run/Round words, `/nano-banana` line, strip under the Graph, theme pictures, state chips, vocabulary, Try again with a note) | Unchanged | — |

Found 2026-12-31: a driven session read "Paused" between two steps (the real cause of the
`declared_file_warning_integration` flake); it now reads Running (bbbff350).

## Leftovers
- FINAL-REVIEW minors not fixed: (2) a card can still pass with no work anywhere, now with a trace (waive
  only when the card's branch differs from its target); (3) the "No new commit" note can land on a later,
  unrelated move of the card; (6) Home and Usage price a session slightly differently after a retry or a
  fallback (by design); (8) a checker is known only by a `Verdict` output, so a checker with another
  output kind gets the Multi-agent line when the project-wide switch is on.
- Usage time rule: `crates/flow-engine/src/usage_rules.rs:289-309` keys tries by agent, node, card and
  round, so an earlier attempt's later rounds still count in the agent's time and tokens in Usage (money
  is right; MINORS fixed the Graph's own rule only).
- Replay guard edge case (FINAL-REVIEW minor 1): `first_bases` keeps a unit's first start for the whole
  round (`session_driver/run_lifecycle.rs:759-762`, `git_merge.rs:639-646`); if a card merges meanwhile and
  the unit's next run resets to its own earlier commit, the merged card's files leave the tip's tree
  (history keeps them). Fix: reset the entry when a run starts at a tip that is not the unit's last head.
- The Talk and Graph items MULTISEE reported outside its own files: UIFIX-LAST (merging).
- Spanish pack (`../languages/es`): synced at 04:13 (6694 keys); keys added after that need a second sync.
- Later, by the plans: R1's next-step rule, R12's note, R15's action codes (a contract change), R19 (first
  run on a real task), R29's rest, the dropped CLI flags (`--subagents` for Codex,
  `--disable-slash-commands` for Antigravity), `consult_targets` always empty.

## Root cause found at intake (user's failed session)
Run 1: the PM asked two questions; an empty checkpoint `…/ask_1` was put on the session branch. Run 2
(after the answers) started from `main`, so its commits did not descend from the session branch and the
integration refused them ("The run's work does not follow prometheon/session-…"); QA never ran but showed
Failed; the session ended Failed with no reason on screen. Fixed by ENGINE (0d9ffac9), confirmed by the
real-CLI mcp-tools runs (#5).
