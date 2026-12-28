# EPC-025, review of CONTRACT-03 (theme contract v1.1)

Reviewed 2026-12-27. The diff is `git diff 4029a671 fd006b61`: one commit on `task/CONTRACT-03` over the merged v1, 4 files, +734 −167. Read against the seven designs in `../theme-proposals/` (the home, harness, flow and graph pictures and pages of kiln, faceplate and galley, and the flow or graph pictures of ink, ink_2 and bitfire, were opened again), against today's canvas on `epic/EPC-025-themes` (`flows/graphSkin.ts`, `FlowCanvas.tsx`, `flows/FlowEdgeRenderers.tsx`, `session/SessionGraphView.tsx`, `styles.css`) and against `docs/plan/themes/GAPS.md`. In the worktree only the generator's check forms ran; the tree stayed clean. Everything else ran on copies in `/private/tmp/claude-501/s/168256980452/scratchpad/rev-contract01/`. The gate and the vitest file were not run here.

| Task | Tip | Verdict |
|---|---|---|
| CONTRACT-03 | `fd006b61` | **BLOCK**, two findings, both a few sentences of the JSON: the step order line, and the marks of the hero's second line |

The edit does what its summary says, adds without renaming or removing, and closes the four follow-ups of the CONTRACT-01 fix check. Five of the author's six calls are sound. The sixth is sound for the previews and wrong for one line: the rule that keeps the step order line the host's takes the cables, the hand-drawn line and the pencil arrows out of the main flow picture of three designs. A second new rule sets a number of the hero's second line at the size of the first. Neither needs the user. Of the two fold-ins asked about, one should go in with the fix and one should stay out.

## What holds

- **Additions only.** No name of v1 and no entry of a list is gone. Sixteen values changed: twelve texts, the three heading minimums (16 to 14, wider) and the number of scanned files. The states of v1 keep their order; `first` and `last` lie under them and `critical` over `attention`.
- **Counts as claimed.** 176 variables, 106 parts, 38 slots, 13 effects, 134 icon names, 15 anchors, 59 pairs, 25 advisories, 86 exports.
- **Today's values pass all 59 pairs in both modes.** Computed on the `:root` and `.dark` values of `packages/canvas/src/styles.css` on the epic branch, with `canvas-foreground` and `canvas-muted-foreground` read as `foreground` and `muted-foreground` (the gap log has the base token for the merge). The closest is `status-warning` on `background` in light, 3.08:1.
- **The advisories on today's values.** Nine of the 25 would be reported: in light ANSI 10, 11, 12 and 13 (2.26, 2.84, 2.47, 2.94), `status-warning` on `canvas` (2.88) and `edge-default` on `canvas` (1.92); in dark ANSI 5 and 8 (2.93, 2.64) and `edge-default` (2.18).
- **The follow-ups of the fix check are closed.** 1: the three fields say `left_out`, the descriptor reads "unless it has a default or says left_out", and the test names the four fields that stay required. 2: `label` on `board-column-title`, the part `session-tile-title`, `note_text` on `step-title`; faceplate 01-home and 08-board can set their tape, and the 23 px face lies inside `text.note`. 3: `picture_extremes` with a trim of 0.005 is the measure I used; it holds kiln's dark smoke at 0.52, and the note now says "about half". 4: the hero parts, `attention` on `nav-item`, the edge kinds and states.
- **Against the designs.**
  - The ember line "next round, until stopped" of kiln, faceplate, galley, ink and bitfire 04-flow has a kind now, `next-round`, and its label takes tape (faceplate), a note face (galley, ink) or a box (bitfire).
  - kiln 01-home: the green numeral is `hero-numeral` by status. galley 01-home: the green underline under "running." is a mark on `hero-word` with `when: running`. faceplate's 190, 58 and 30 px lie under the ceiling of 200 (but see finding 2).
  - galley 05-live and 06-graph: the ring around the running step, now that `step-title`, `step-frame` and `node-card` take a mark.
  - galley 03-harness: rules between the columns and none before the first (`first` and `last` on `meter`).
  - faceplate 03-harness: the needle and its hub, the scale 0 to 100, the red zone under 15 % (`meter.low-zone` 0.15 with `meter-zone`) and the reset date in handwriting on tape (`meter-note`). The green band is follow-up 1.
  - faceplate 04-flow: a socket takes the color of its cable (`port.lit: edge`). kiln: glass on `dialog`.
  - bored: the nine kinds cover the paints of `graphSkin.ts`. Its widths (1.5 to 2.25), dashes (`3 4`, `6 4`, `5 4`, `4 3`, `4 4`) and opacities (0.5, 0.72) lie inside the bounds, and "dash 6 3 and march 325" is right: the keyframes move 18 px in 0.65 s, two repeats of 9.
- **Generator.** In the worktree `--check` 0, `--scan-icons --check` 0 (134 names from 136 identifiers in 138 files and 3 drawn by the host), `--format --check` 0, unknown option 2. On a scratch tree: the regenerated TypeScript is byte-identical, `--format` is idempotent, a stale generated file exits 1, a key written twice exits 1 with its own message. `tsc` 7.1.1-rc with the repo's base config exits 0 on the generated file: 86 exports, no `any`, one `as const`.
- **Test.** 101 more lines. They tie the state order, the critical zone inside the low zone, `first` with `last`, the edge kinds with the kinds of `edge-label`, the advisories apart from the pairs, each hero voice to its two lines, and `touches` to the spec's nine names and `raw_css`. Nothing tests `host_edges` beyond the kind it names.

## Blocking findings

1. **The step order line takes no path form and no state from a theme.** `graph.host_edges` says a theme sets nothing for it: it is drawn "in the idle paint of the kind it follows, with the path, the dash and the arrowhead color the host gives it". This is the line both canvases draw most. In the flow editor it joins Start, each step and End whenever not every data wire is shown, which is the default (`showAllDataWires` is false), and it carries the output label of each step. In the session graph it is the line between the steps.
   - Fails on: faceplate 04-flow. The grey cables from Start through Analyse, Check risk and Place order to End, with "Text", "Verdict" and "Data" at their sockets, are this line. Under the rule they are stepped lines and only the ember cable of the next round hangs. faceplate 06-graph: the cable into the running step is green.
   - Fails on: kiln 04-flow and 06-graph. The arrows between the steps are drawn by hand, and the one into the running step glows green. Its `DESIGN.md` names the look in its first line: "one glowing hand-drawn line for live work".
   - Fails on: galley 04-flow and 06-graph. Pencil arrows between the step names, green into the running step.
   - No design colors an arrowhead apart from its line: kiln, galley, ink and bitfire 04-flow draw the one into End like the rest, and faceplate's cables have none. The host's are `edge-internal`, and `status-success` into End, so every theme would show a green arrowhead at End.
   - Why now: the rule is new in this edit, GRAPH-02 (wave 9) builds from it, and changing it later rewrites a rule where the contract only promises to add names. It also traces back to me: gap 17 of the first review asked for kinds "or a line that says these stay the host's", for bored's numbers, and I did not then look at this line in the pictures.
   - Fix: make it a kind, `step-order`. `router-on` and `router-back` are lines the host draws only in the readable view and they became kinds; this one is drawn far more often. Base carries today's numbers (`edge-default` at 1.75, a step path with the corner 8, today's arrowheads, and the chip of `labels.spine` as the `edge-label` of that kind), so bored does not move. Say which states the host gives the line: hover in the flow editor; ran, running, failed, and selected for the lines into and out of the picked step, in the session graph. An arrowhead color left out means the color of the line. The anchors can follow `step-order` with the host's dash.
   - The other way, keeping `follows: handoff` and letting the path form and the states of `handoff` apply, frees the designs too. But bored's line into a running step would start to march, and the line's own label chip and arrowheads keep no place.

2. **A number in the hero's second line takes the size of the first line's number.** `voice.hero.rule` has every catalog text of the hero mark its number and its state word, and the host wraps each in `hero-numeral` and `hero-word` "with the status of the line". A part has one size.
   - Fails on: faceplate 01-home. "4" is 190 px, "running" 58 px, and the second line "0 waiting on you" is set whole at 30 px (`home.hero.waitingCount`). With the rule its 0 is drawn at 190 px, and "waiting" at 58 px if it counts as the state word.
   - Fails on: bitfire 01-home. "4" at 158 px over a sentence at 39.5 px; once a session waits, the number of that sentence is drawn at 158 px.
   - kiln is safe only if it sets the size on `hero-value` and nothing but the color on `hero-numeral`.
   - Fix: the marks belong to the first line, and a text of the second line is set whole in `hero-line`. No design sets a number or a word of the second line apart. One sentence in `voice.hero.rule` and in the two notes under `marks`, before PACK-04 and ALTS-02 write the markup.

## The author's six calls

- **`dim` is a black veil: sound.** A veil in the color of the surface would be `opacity` again, so black is the only second knob that adds anything. It is worth having: at full opacity the ember band of kiln's dark smoke passes with `dim` 0.41 (muted text 4.56:1), which keeps the embers' color where an opacity of 0.52 greys them into the surface. The note is honest that it harms dark text. `drawn` and `picture_extremes.as_drawn` say the same order of layers.
- **`router-on` and `router-back` as two kinds: sound.** Today they differ in color, dash and opacity (`edge-internal`, `4 3`, full; `status-warning`, `4 4`, 0.5), and neither equals `internal` (solid) or `loop` (0.72, `5 4`, 1.75 wide). bored needs both. See follow-up 2 for what nine kinds cost a theme.
- **The session graph and the previews keep the host's numbers: sound, except for the order line.** The 1 px lines of the small flow pictures, the widths of a project's flow and the talk and next-round lines of the session graph can stay the host's. The order line cannot (finding 1). The lines into and out of the picked step (`session.slice`) have no state under the rule either; with the fix they are `selected`.
- **The ANSI exemptions: sound.** Black on a dark terminal, white and bright white on a light one are the three that are meant to sink. Bright black (ANSI 8) is what many programs use for dimmed text, so it is rightly reported (bored dark: 2.64:1).
- **Mark pressure defaults to 0: sound.** ink and ink_2 draw an even line; galley and bitfire set it. An even line is also the cheap one to draw. The edge path `sketch` defaults to 0.5 since v1 and cannot move now; say in both notes that the two differ.
- **`layout` counts any slot: sound.** It can only report more than a pack changes, the rule stays one sentence, and the spec fixes the nine names. The notice's word for it has to cover alternatives, voices and margin notes; that is host text.

## The two fold-ins

- **`meter-numeral` as `markable` with `display_max` 128: yes, with the fix.** galley 03-harness sets its four numerals at 128 px (the page says `font-size: 128px`, `docs/screens.md` says "Numerals at 128 px, the lowest ringed in ember"), and the ring goes around the numeral. A mark on `meter` rings the whole column with its label, bar and reset note. A flag and a higher ceiling both widen. The ring then follows `attention`, which is a fair reading of "the lowest".
- **`frame.sketch` pressure and grain: no.** No design draws such a frame. ink's frames are a border picture of an even line, ink_2's a 2 px stroke with round caps, galley has "no boxes", and bitfire's pixel brush is a mark used "once per screen", which `mark.sketch` covers. Add it when a pack asks.

## Follow-ups for a later contract edit

1. **faceplate's gauge has a green band.** 03-harness draws a band from about 40 % to 100 % (`#1F8A4E`, 6 px) beside the red one under 15 %. `meter-zone` has the kinds `low` and `critical`. A kind for the good stretch and a number for where it starts. Before ALTS-02 (wave 11).
2. **Nine kinds, and a kind left out keeps base.** A theme with a path form of its own writes it nine times. No design draws a loop's Router or a line inside a loop, so those kinds are the ones a pack will forget: cables beside stepped lines. One entry that holds for every kind and lies under the kinds. Before GRAPH-02 (wave 9).
3. **The branch taken when no condition holds.** Today it is `status-warning` and dashed like a conditional (`FlowEdgeRenderers.tsx`, `color.warn`). `conditional` has one paint. A kind, or a line that says the host draws it as `loop`. Before the bored pack.
4. **A backdrop's `opacity` and `dim` are one number for both modes.** kiln's smoke passes to 0.82 in light and to 0.52 in dark. `per_mode` on both. Before THEME-01 (wave 14).
5. **Advisories.** `edge-hover` on `canvas` is missing (today 5.86:1 and 6.47:1). An edge is measured as its token, not at its `opacity`, which may be 0.25. Before ENGINE-06 (wave 5).
6. **galley's sizes over two ceilings, which I passed too quickly in the first review.** Page titles are 124 px on 02-agents and 03-harness (`page-title`: 96). Step names are 64 px on 04-flow and 104 px on 05-live and 06-graph (`step-title`: 54). A part has one size, so galley picks one page title size anyway, and the header of a Step is the host's (D-098). Record both as limits for the galley pack, or raise `page-title` with the numeral.
7. **Privacy.** `screens/03-harness-light.jpg` of galley and of faceplate show the local folder path with the account name as well (their dark pictures were not opened); the first review named kiln, bitfire and ink_2. None of these may become a pack preview as it is.

## Not checked

- The gate and `themeContract.test.ts` were not run here.
- ink 06-graph and bitfire 06-graph were not opened for a state on the order line; ink_2 06-graph draws plain stepped lines with none.
- Whether the session graph can tell which stretch of the order line ran is the host's to answer in GRAPH-02.
- The new parts were checked against the pictures named above, not against every screen of every design.

## Fix check (6c16df1b)

Checked 2026-12-27. The delta is `git diff fd006b61 6c16df1b`: two commits, 4 files, +201 −55. Same method as above: in the worktree only the generator's check forms ran and the tree stayed clean; the gate and the vitest file were not run here.

| Task | Tip | Verdict |
|---|---|---|
| CONTRACT-03 | `6c16df1b` | **BLOCK**, one number: `step-title` at 104 px goes against D-098 and Q2. Both findings are fixed and every other change holds |

The contract now holds 176 variables, 106 parts, 39 slots, 13 effects, 11 edge kinds, 59 pairs, 26 advisories and 88 exports. Against the merged v1 nothing is renamed or removed.

### The two findings

1. **The step order line: fixed.** `step-order` is a kind with a path form, a paint and states like any other, and `edge-label` takes it, so the line's own label chip has a place. `graph.step_order` names the states the host gives it (idle and hover in the flow editor; idle, ran, running, failed and selected in the session graph) and today's numbers, which agree with `graphSkin.ts`: `edge-default` at 1.75 px, a step path with the corner 8, arrowheads in `edge-internal` and in `status-success` into End, the lines of the picked step in `edge-active` at 2.25 px. An arrowhead is a shape in the color of its line, or an object with `color` and `end_color`, and a theme that names a shape drops base's colors with it; so base keeps today's arrowheads and no theme inherits a green one at End. The anchors follow `step-order` with the host's dash. faceplate's cables on 04-flow and its lit cable on 06-graph, kiln's glowing line and galley's pencil arrows can be written.
   - One descriptor of the merged v1 changed shape for this: `edge.paint.arrow` went from a choice to a one-of whose first form is that choice. A pack that names a shape reads as before, the exported `ThemeEdgeArrow` is unchanged, and the generator is the only reader of that descriptor on the epic branch.
2. **The hero's second line: fixed.** `marked_lines` is `["first"]`, the rule and the notes of `hero-numeral`, `hero-word` and `hero-line` say that a text of the second line is set whole, and the test ties the list to the lines. faceplate's "0 waiting on you" keeps its 30 px.

### The fold-in and the follow-ups taken

- **`meter-numeral`: in.** `markable`, 128 px. The build plan says the same number (§A.6, "quota as 128 px numerals").
- **`all` in `graph.edges`: sound.** A field is read from the kind, then from `all`, then from base. A theme writes its cable or its arrowhead once, and a kind it never names is drawn like the rest. The note is honest about the sharp edge: a state of base still lies over a theme's idle paint, so a theme says in the running block of `all` what its running edge is.
- **Backdrop `opacity` and `dim` per mode: sound.** One number or `{ light, dark }`, as the descriptor now says for every `per_mode` field. kiln can keep 0.82 in light.
- **The good stretch of a gauge: sound.** faceplate's band from about 40 % fits `meter.good-zone` (0.2 to 1, where 1 means none), and a value under `meter.low-zone` is refused.
- **`conditional-default`: sound.** Its numbers agree with `FlowEdgeRenderers.tsx`: `status-warning`, dash `6 4`, 1.75 px, 2.25 px when selected in the same color.
- **Advisories: sound.** `edge-hover` on `canvas` is in (today 5.86:1 and 6.47:1), and an edge is measured at its opacity over the canvas. On today's values that adds, in light, the loop at 0.72 (2.13:1), the way back to a Router at 0.5 (1.68:1) and the default branch (2.88:1); in dark none (the lowest is 3.50:1). The talk line at 0.72 is 3.18:1 in light.
- **`page-title` at 128 px and heading steps to 48 px: sound.** galley sets its page titles at 124 px (02-agents, 03-harness) and its panel titles at 48 px ("Deployer" on 05-live, "Key Planner" on 06-graph, "Chat" on 09-summary). Neither part is drawn inside the canvas.
- **The two sketch pressures** say in both notes that their defaults differ.

### Blocking

1. **`step-title` at 104 px.** The build plan holds this part to the header of a Step. Its token table reads "`step-title` (clamped to the 54 px Step header)", its galley row "`step-title` on the display scale (inside the 54 px header band)", §G "Galley's word-sized steps, faceplate's modules and kiln's nodes keep the standard node size", and Q2, which is the user's, answers "Not in this epic" to a theme changing the size of nodes and steps (D-098). A 104 px title does not fit a 54 px band, so the ceiling either lies or moves the Step's geometry, and saved positions with it.
   - My follow-up 6 gave galley's 64 and 104 px as a limit to record and named `page-title` as the one to raise; the round raised both.
   - Fix: 54 again in the part, in the "Widened" sentence of `changes`, and in the test (the pair `['step-title', 104]` and its comment), then regenerate. galley's step names are then drawn at 54 px where its pictures show 64 px (04-flow) and 104 px (05-live, 06-graph). That is the limit Q2 chose; the gap log should carry it for the galley pack.
   - Nothing else of this delta needs a second look.

### The two galley texts without a part

- **The 60 px "%" beside the 128 px numerals (03-harness): the pack can do without, and a part is the right end.** Without one "49%" is set whole at 128 px. It fits: about 240 px of a 338 px column at 1440. Add `meter-unit` (text, display) before ALTS-03 builds `Meter`, since the host has to split the formatted number there, and the sign moves by language. It can ride with the fix above or with the next edit; it does not hold v1.1.
- **The 64 px brief under "What was asked" (09-summary): no part now.** That text is `session.brief`, the person's own words at any length; the picture shows one short sentence. A display size there needs a host rule first (set large only while it fits a few lines), which makes it an alternative of the Summary view and not a flag. galley shows the brief at the host's size until then. Log it for the sweep of the session views.

### `ThemeTouch`

The generated file exports `ThemeTouch` and `THEME_TOUCHES`, and `packages/contracts/src/index.ts` re-exports this file and `bindings` with `export *`. Of the 88 names only `ThemeTouch` is also in the bindings of `task/CONTRACT-02` (`a07d3532`); none is in the bindings of the epic branch. Renaming the Rust side to `ThemePackTouch` is the right side to rename: this file's names are the public interface (D-097). Its ten variants equal the contract's names.

### Checks

`--check` 0, `--scan-icons --check` 0, `--format --check` 0, unknown option 2. On a scratch tree: the regenerated TypeScript is byte-identical, `--format` is idempotent, a stale generated file exits 1. `tsc` 7.1.1-rc exits 0 on the generated file: 88 exports, no `any`. The 59 pairs are the same list as at `fd006b61` and today's values pass all of them in both modes. No field with `only_with` lacks a default or a `left_out` but the four that stay required; no default lies outside its bounds.
