# EPC-025 wave 1, review of CONTRACT-01 (theme contract v1)

Reviewed 2026-12-27 against `docs/plan/LINE-C-THEMES-BUILD.md` (§A, §B, §F.3, §G), `docs/plan/LINE-C-THEMES.md` (§3, §4.3, §4.4, §5.1, §6.3 and the user's answers), `docs/plan/themes/GAPS.md` and the seven designs in `../theme-proposals/` (each `DESIGN.md`, `docs/`, `css/`, pages and pictures). The diff is `dev...task/CONTRACT-01` at `a8b23839` (merge base `3889021d`): 5 files, +3500. In the worktree only the generator's `--check` forms ran (they write nothing; the tree stayed clean). The gate stays the orchestrator's. Everything else ran on copies in `/private/tmp/claude-501/s/168256980452/scratchpad/rev-contract01/`.

| Task | Tip | Verdict |
|---|---|---|
| CONTRACT-01 | `a8b23839` | **BLOCK**, six findings, each an edit to the JSON and its test |

The brief is met as written and the generator is sound. What blocks is inside the contract itself: one effect no part can use, guarded surfaces that are not data yet, one value shape that the next wave reads, and a few names and defaults that are cheap today and cost an alias later. None of the six needs the user. After them the file can merge as v1 with the gaps of the second table open; each gap names the wave it must land before, and three need a decision.

## What holds

- **The brief's "done when".** Every slot has a default, names are unique and kebab-case, every effect names an existing flag, every listed protected file exists, `reserved_ids` is `base, default, safe, system, light, dark`, `guarded` is `{ slots: [], fonts: [], part_styles: false }`.
- **Counts.** 169 CSS variables in 15 token groups, 95 parts, 36 slots, 12 effects, 131 icon names, 12 anchors, 29 contrast pairs (the 15 of `themeTokens.test.ts` in the same order, plus 14 part pairs), 16 protected surfaces (11 locked, 5 guarded).
- **Units and bounds.** No length, time or corner value without one unit, no `min >= max`, every default inside its bounds.
- **Token names.** Every name TOKENS-01 defines matches. 49 variables have no CSS yet (logged). `--radius: 0.5rem` is in the stylesheet, has no token and no reader.
- **bored fits.** All 63 `:root` and 62 `.dark` values lie inside the bounds: layered shadows with inset, `--scrim` at 0.32 and 0.68, the font stacks, the terminal at 12 px and 1.35.
- **Assets fit.** The largest proposal font is 99 KB, the largest picture 582 KB, kiln's whole folder 840 KiB, bitfire's sprite 16 frames.
- **ENGINE-01 agrees.** The shadow and gradient shapes and the font-family pattern of `theme_values.rs` equal the contract's. The radial `size` is the one logged extension.

## Blocking findings

1. **Tape cannot be set on any part.** `effects.decoration` needs the flag `decorable`, and its kind `tape` needs `label` as well. The eleven `label` parts are not `decorable`, and `step-title` has neither flag. The test checks each flag alone, so it passes.
   - Fails: faceplate 04-flow, dark and light (the Step names "Analyse", "Check risk", "Place order" and the loop label "next round, until stopped" sit on tape), and the tape labels of 01-home and 08-board. "Masking-tape labels" is in the description line of its `DESIGN.md`.
   - Fix: make `tape` an effect of its own under `label`, or give the label parts `decorable`; give `step-title` the flag; test that every flag of a kind meets the flag of its effect on at least one part.

2. **Guarded surfaces are not data yet (D-099).** Three holes:
   - `stop.model` (`button`, `round`) restyles the emergency stop, which `protected` lists as guarded, but the slot has no `guarded: true` as `question.layout` and `question.art` have. Either the engine lets an alternative onto a guarded surface, or faceplate's round stop (the red button at the foot of the rack on every faceplate screen) does nothing and no data says why. The ALTS-08 row builds `stop.model: round` and names no such condition.
   - The anchor `question.recommended` puts theme `font-note` text and an arrow inside `AnswerGatePanel` (guarded, `guarded.fonts: []`); FX-03 lists that file. ink_2 07-question, dark and light, shows "recommended //" in Caveat inside the question card. The anchor carries no mark.
   - `guarded` lists slots, fonts and part styles, but not which token groups reach a guarded subtree. D-099 says colors and radius. Elevation, type sizes, weights, tracking and density are left to whoever writes the compiler. Only `frame` and `glass` say "never in a protected surface"; mark, marker, pattern, decoration, glow, tilt and animation say nothing.
   - Fix: `guarded.token_groups: ["color", "radius"]` and `guarded.effects: []`; mark `stop.model` and the anchor `guarded: true`; test that every slot and anchor drawn inside a guarded file carries the mark. Which of them opens is Q1.

3. **A font role holds one file.** `value_types.font.fields.asset` is one asset, written as the family `asset-<id>`, with no weight or style per file. ENGINE-02 (wave 3) reads this shape.
   - Fails: ink ships JetBrains Mono 400 and 700 as two files of one family (`ink/css/system.css`); the row titles of 01-home are 700, so the bold of the body face is synthesized on every screen. ink_2 ships the same two files. galley ships Caslon and its italic (`font-casloni.woff2`), "for asides": they become slanted roman.
   - Fix: a list of up to six faces, `{ asset, weight: n or [min, max], style }`, written as one family.

4. **`separator` has no tones.** Plan §A.3 routes ink_2's hazard rule through "`pattern: stripes` on `separator` tone `danger`". The part has only `horizontal` and `vertical`, so the pattern would stripe every separator.
   - Fails: ink_2 10-settings-dark, the rule above "What it may never do".
   - Fix: `tones: ["neutral", "danger"]`.

5. **24 effect fields have neither a default nor `required`.** The descriptor says `default` is "what holds when the value is left out". Here nothing holds, and `base` has no such effect to fall back on.
   - The fields: `frame.slice`, `frame.width`, `frame.sketch.wobble`, `frame.sketch.width`; `pattern.size`, `level`, `angle`; `marker.cover`; `glass.blur`, `saturate`; `glow.radius`, `strength`; `corner-marks.size`, `inset`, `color`; `rule.color`; `lift.translate`, `brightness`, `scale`; edge `step.radius`, `cable.sag`, `cable.per_dx`, `sketch.wobble`, `sketch.pressure`.
   - Fails: kiln 04-flow-dark, the running node. A pack that writes `glow: { color }` gets a radius of 0 or of 16, by the compiler's guess.
   - Fix: a default or `required` on each; say once that a graph, terminal or part-style field left out keeps the value of `base`; test it.

6. **Three names that are wrong today.** Inside a version names are only added, so each costs an alias after the merge.
   - Icon `xcircle`: `iconName()` does not split two capitals, so `XCircle` becomes `xcircle`, not `x-circle`. ink's drawn set (`assets/icons.svg`) calls it `circle-x`, which also needs an alias, as `circle-alert` and `circle-check` have.
   - Status `waiting` (token `status-warning`, shapes `blocked` and `stuck`) has the name of the host shape `waiting`, which the fold puts under `idle`. A pack that styles `status.waiting` styles blocked nodes, not waiting ones. Rename the status (`blocked`, or `needs-you`), and say that the fold is for paint only and the eight shapes stay.
   - A custom token is `^[a-z][a-z0-9-]*$`, 40 bytes, but a reference to one is parsed as `^[a-z][a-z0-9_-]*$`, 64 bytes. Use one pattern.

## Gaps for contract v1.1

Each is something a chosen design shows and the contract cannot say. "Logged" means `GAPS.md` has it; the note says what the log misses.

| # | Gap | Fails on | Needs | Before |
|---|---|---|---|---|
| 7 | **Sizes between body and display** (logged, but dated too late and it is the worst gap). A text step moves 0.85 to 1.25 times its host size and moves every text of that step. `text.size` reaches seven parts and starts at 28 px. Below `font-min.heading` the theme's face is dropped. | bitfire, every screen: Geist Pixel is drawn at 19.75 and 26.34 px, steps of its pixel grid. ink_2 01-home "Running now", 08-board lane titles: Caveat Bold "never under 22 px", so every section and lane heading falls back to sans. galley 01-home: 36, 28 and 22 px. kiln: panel titles at 21 px. | A `heading` flag on `section-heading`, `card-header`, `legend`, `view-heading` and the lane title, and three heading steps (16 to 40 px) that a part style may pick. | PARTS-03 (wave 3), which tags the titles, and TOKENS-02 (wave 4) |
| 8 | **Status colors: D-100 against six designs.** Spec §4.4 refuses a pack whose running, success, warning and error are not distinct. The contract has `contrast_floors.signal: 3` and no pair or rule that uses it. | kiln, bitfire, galley, faceplate, ink and ink_2 each define one green for "running or done" and one red for "waiting or failed" (the color table of each `DESIGN.md`). As specified, ENGINE-06 refuses six of seven packs, the default first. | **The user decides:** two more hues per design, or distinct by group ({running, done} against {waiting, failed}) where the glyph family and an always-shown label tell the states apart. Then the rule as data. | ENGINE-06 (wave 5) |
| 9 | **Text on the canvas has no color of its own.** The pairs `foreground` on `canvas` and `step-title` on `canvas` hold for both modes. | faceplate 04-flow-light: the canvas is a dark panel like its displays (`display` #17181A with `on-display` #ECE9E1) under a light page whose ink is #1D1E1F, about 1.1:1. The pack is refused or loses its dark displays in light mode. | A token `canvas-foreground` (default: `foreground`) and the two pairs moved to it. | TOKENS-03, ENGINE-06 (wave 5) |
| 10 | **No contrast data for the terminal or the status tokens** (avatars are logged). | bitfire: the terminal is the look, and `term-foreground` on `term-background` and the 16 ANSI colors have no pair. Every design: a status color on `card`, `background` and `canvas` has none. | Pairs at the text floor for the terminal and at the signal floor for the statuses. | ENGINE-06 (wave 5) |
| 11 | **The hero is one part, one size, one key.** `hero-value` has no status and no mark; `voice.hero.count` has one key. | kiln 01-home-dark: "4 running" at 84 px with a green numeral, then "Nothing is waiting on you." at 40 px. faceplate: 190, 58 and 30 px. bitfire: 158 and 39.5 px. galley 01-home-light: a green underline under "running." | Parts `hero-numeral` (with status) and `hero-line` (display, markable), and a voice that shows a count and a sentence. | ALTS-02 (wave 11) |
| 12 | **The page column.** Spec §3.4 has `page.align: center, left`; §B.1 and the contract drop it and keep `dialog.placement`. `PageContainer` is a centred `max-w-5xl`. | kiln, faceplate and galley use the full width on every page screen. ink_2 03-harness starts its column 33 px from the sidebar. | `page.align` back, and `page.width: column, wide, full`. | The sweep (wave 10) |
| 13 | **The backdrop at half strength.** `backdrop.opacity` tops out at 0.5. | kiln 01-home-dark draws its smoke at full strength. Measured on the ember band: at 1.0 `foreground` reaches 3.70:1 and muted text 2.12:1; at 0.5, 8.23:1 and 4.70:1. So the cap is right for text on the bare backdrop, and the default theme will not match its pictures. | **A decision:** kiln ships at 0.5 and its pictures are signed again, or the cap rises where the host can show that text sits on a surface part. | THEME-01 (wave 14) |
| 14 | **The accent that moves.** `nav-item` has no `attention` state, and `mark.when` reads only the part's own state. | ink 07-question and 08-board: Home falls back to an ink underline while the ember tile sits at the question. ink_2 06 to 09: the orange is on the session tab. Without the state two accents show. | A host state on `nav-item`, set while something in the view holds the accent. | NAV-03 (wave 9) |
| 15 | **A vector tile outside the canvas, and its size on it.** `assets.vectors.uses` promises "the tile of a pattern", but `effects.pattern` has no vector kind and `backdrop.app` takes a picture only. `graph.background` is dots or a vector, not both, and `gap` tops out at 48. | ink and ink_2, every screen: a 240 px crosshair tile over the 24 px dot grid (`.app` in `css/system.css`). | `pattern.kind: vector` with a size up to 480; the tile size rule of `graph.background`. | ENGINE-05 (wave 6) |
| 16 | **Handwriting has no size, and three notes have no anchor.** `empty` and `edge-label` can take `font: note` but no size, so `font-min.note` swaps them to sans. | ink 01-home-dark "Nothing is waiting on you." in Caveat at 22 px. ink_2 03-harness-dark: "halfway //" beside a quota bar (`quota.lowest` has other words). faceplate: the tape notes "needs you" and "yours only". | A step `text.note` (16 to 28 px); anchors `empty.needs-you`, `empty.outputs`, `quota.halfway`. | TOKENS-03 (wave 5) for the step, FX-03 (wave 15) for the anchors |
| 17 | **bored's graph.** `FlowCanvas.tsx` paints seven dashed edges in five patterns (`3 4`, `6 4`, `5 4`, `4 3`, `4 4`; lines 1966, 2014, 2088, 4389, 4424, 4484, 4510), with their own widths, an opacity of 0.72 that goes to 1 when selected, and a marching dash of 0.65 s. The contract has five kinds and the states idle, ran, running, failed. | bored (THEME-04) must equal today's canvas once the paint comes from the runtime object. | Kinds `next-round` and `internal`, states `hover` and `selected`, a march period, or a line that says these stay the host's. | GRAPH-02 (wave 9). GRAPH-01, in flight, is where today's paints get their names |
| 18 | **Motion.** Two easings, four durations, and `animation` is a name with no period or steps. | kiln names three easings and a ring that turns once in 2.6 s. bitfire moves in steps. | A third easing, `steps(n)` as an easing form, a bounded period per animation. | ENGINE-05 (wave 6) |

## Safety

Sound: the refused property list (no `display`, `visibility`, position, size, `pointer-events`, `content`, `filter`, selector, `!important`, URL), opacity only in `disabled` and never under 0.35, type never under 9 px, shell lengths bounded, the focus ring written after every theme rule, `reduced` turning off blur, glow, drift, sprites and animation. The locked list equals spec §4.3. Open, besides finding 2:

- **Fills the contrast check does not see.** The floor is checked on "the text and fill" a part style sets. An inset shadow may spread 32 px, which covers a whole control of up to 44 px; a decoration layer lies "behind the content"; a gradient has up to eight stops; a pattern has two colors. Each is a fill. State that the check takes the worst of them, before ENGINE-06.
- **A picture under text on a part.** The backdrop is capped at 0.5 for readability; `background.picture.opacity` on any surface part goes to 1. Cap it the same way, or have the pack tool sample the picture.
- **Display size on guarded parts.** `question-title` and `answer-key` are `display` and `protected`. They are dead under D-099; if Q1 opens them, a 200 px title can push the answers off the screen. Give each display part its own ceiling, as `step-title` has 54 px.
- **Flashing.** A sprite may have 2 frames at 24 fps, which is 12 flashes a second on hero art. Bound the loop (for example `fps <= 3 * frames`) and the period of `blink`.
- **The focus ring on a bevelled control.** `corner.bevel` goes to 12 px on any surface part. If it is drawn by clipping, the ring is clipped too. Say that a bevelled control keeps a visible ring.
- **Control height at Compact.** 20 px times 0.2 / 0.3 is 13.3 px, and nothing says `compact <= comfortable`. Add a floor after scaling.
- **Picture dimensions.** A file is capped at 4 MiB but not in pixels; a small AVIF can decode to a very large bitmap. Add a cap per side.
- **Two texts disagree.** Plan Q1 calls the delete impact dialog locked; spec §4.3 and the contract have it guarded. One of them needs a fix.

## The five decisions

- **`--x-` for custom tokens: sound.** It cannot meet `--tw-*`, `--xy-*` or any of the 169 host variables. Add a test that no contract `css` starts with `--x-`. The limit is that custom tokens are colors only, and they are the one way a part value differs by mode: kiln's glow is 14 px in dark and 5 px in light, ink_2's marker is a full block in dark and two thirds in light. Allow number and length custom tokens.
- **Status fold 8 to 5: sound for paint.** It equals `shapeColor` in `StatusBadge.tsx` exactly, and every design draws five states. Conditions: the rename of finding 6, and one line that the eight shapes are the host's and stay.
- **Twelve anchors: sound as a closed list (D-111), three short.** The eight of §B.6 plus four empty states. ink_2's "4 live //" and "streaming //" fit. "recommended //" fits but is guarded (finding 2). Gap 16 lists the missing three.
- **Radial `size`: sound and needed.** Today's `--ambient` is `ellipse 70% 42% at 50% -14%` (46 % and -16 % in dark), so bored cannot be written without it. Refuse `size` with `shape: circle`, which CSS does not take.
- **Control heights follow density: sound.** It is what happens today (`h-6`, `h-7` and `h-8` are multiples of the spacing unit, so 24 px becomes 19.2 px at Compact). It needs the floor named under Safety.

## Generator

- **`--check`.** Clean tree 0; stale generated file 1; missing generated file 1; a new part without regenerating 1; JSON out of its canonical layout 1; a key written twice 1; unknown option 2; invalid JSON throws. `--format` is idempotent and the regenerated TypeScript is byte-identical. `--scan-icons --check` is 0 (131 names from 136 identifiers in 128 files).
- **Types.** 73 exports, each with a written type; `tsc` 7.1.1-rc with the repo's base config (`isolatedDeclarations`, `exactOptionalPropertyTypes`, `noUncheckedIndexedAccess`) exits 0 on the file; no `any`; the one cast is `1 as const`. No export name meets another of `packages/contracts/src`.
- **Take: the duplicate-key message.** It says "run --format", and `--format` drops the first of the two entries without a word. Give the duplicate its own message.
- **Take: the icon list can go stale.** The test runs `--check` but not `--scan-icons --check`. Run the scan at each feature merge until ICONS-01 replaces it.
- **Take: what is not exported.** The narrowing of effects (`only`, `or_state`, `parts`, `states`), `param_of`, `when` and `guarded` of slots, and the flags of kinds. The compiler reads the JSON, so this holds until a UI task needs "is this slot guarded".
- **Take: the test.** Add the three checks of findings 1, 2 and 5, and that every floor of `contrast_floors` is used by a pair.

## Smaller takes, by design

- **kiln.** The inspector of 05-live is glass (a 540 px `aside`), and `drawer` and `dialog` lack the `glass` flag. The current dock item and `segment` glow and lack `glow`. Tracking differs per text style (-0.04 to -0.005 em), which part styles can set.
- **faceplate.** `corner-marks` has no choice of corners (04-flow: two screws at the top). `lift` works in `hover` and `active` only; latched keys need `pressed`. Lamps take their color by tone, sockets light up, a gauge has sub-parts. Phosphor is drawn on a 256 grid and `icons.grid` tops out at 48, so the pack tool must scale.
- **galley.** `mark` is not allowed on `node-card`, `step-frame` or `step-title`, and "green ring: this one is running" is one of its five marks. Column rules need a first and last state. Its hatch runs at -58 degrees; `pattern.angle` is 0, 45, 90, 135.
- **bitfire.** A state drawn as a pattern strip, quota as bars, context keys on a second row under a top bar, dot leaders on more than `kv-row`.
- **ink.** A vector path has no `dash`, `cap` or `join` (`frame-dash-*.svg` uses a 7 6 dash). An effect cannot be switched off in a later block (`frame` has no `none`). `board-column` has no status, so lane titles cannot be green or red (08-board). The sun and moon of the footer toggle are inline SVG in `packages/ui/src/theme.tsx`, not icon names, so no pack can redraw them.
- **ink_2.** No `switch` part (00-system; the host has `role="switch"` in 17 files). A marker with `cover` under 1 is checked against the marker color only, while the top third of the text lies on the paper. The quota bar at 49 % is orange, and `meter.low-zone` tops out at 0.3 with one state.
- **All.** `mark` and `decoration` may be set on the same part (`nav-item`, `card`, `row`, `session-tile`, `board-card`) and the contract does not say what a mark is drawn on once `::before` and `::after` are taken. `part_style.shadow` cannot name an elevation token.

## Not checked

- The gate and the vitest file were not run by this review; the generator was.
- The pictures were read in three passes, one per group of designs (kiln and bitfire; ink, ink_2 and bored; faceplate and galley). Every finding and gap above was checked again against the contract, and those with a file or a number against the source. The smaller takes rest on one pass each.
- No pack was compiled: there is no compiler yet. "Fits" means inside the written bounds.
- One note for the pack tasks: `screens/03-harness-*.jpg` of kiln, bitfire and ink_2 show a local folder path of this machine. Do not copy those pictures into a pack or a public repository as they are.

## Fix check (1859f414)

Checked 2026-12-27. The delta is `git diff a8b23839 1859f414`: 4 files, +1025 −309. In the worktree only the generator's check forms ran; the tree stayed clean. The gate and the vitest file were not run here (the fix round reports its fast gate at 0).

| Task | Tip | Verdict |
|---|---|---|
| CONTRACT-01 | `1859f414` | **PASS**, four follow-ups for the next contract edit, the first before ENGINE-02 |

The contract now holds 175 variables, 96 parts, 37 slots, 13 effects, 15 anchors, 52 contrast pairs and the same 131 icon names.

### The six findings

1. **Tape: fixed.** `tape` is an effect of its own under `label`, `step-title` is a label, and the test asks that the flag of a kind or a field is carried together with the flag of its effect. faceplate 04-flow can now set its Step names and its loop label on tape. Two places of the same design are still out (follow-up 2).
2. **Guarded: fixed.** `guarded` names `token_groups: [color, radius]` and empty lists for slots, anchors, art, fonts and effects. `stop.model`, `question.layout`, `question.art` (the slot and the art slot) and the anchor `question.recommended` carry `guarded: true` and their surface; `question-title` and `answer-key` name `human-decision`. One place says it, and no effect repeats it. The test ties mark and surface both ways. As D-099 stands, faceplate's round stop and ink_2's "recommended //" are inert until Q1; the rows ALTS-08 and FX-03 of the plan should say so.
3. **Font faces: fixed.** Up to six faces, each with a weight or a weight range and a style, written as one family. It fits ink and ink_2 (400 and 700), galley (roman and italic), kiln (one variable file, 200 to 900) and ink_2's Caveat (500 to 700).
4. **`separator` tones: fixed.**
5. **Defaults: fixed.** Each of the 24 fields has a default, is required, or says what leaving it out means, and `defaults` says what holds per section. One new rule contradicts two older lines (follow-up 1).
6. **Names: fixed.** `x-circle` with the aliases `circle-x` and `house`; status `blocked`; one `pack_names` pattern, tested in five places. `iconName` now splits `XCircle`, and still gives `check-circle-2`, `a-arrow-down` and `home`.

### The rulings

- **Status rule: sound.** Color may repeat; glyph or label tells the statuses apart; the eight shapes stay. The new signal pairs (five status colors, the accent and the focus ring on `background`, `card` and `popover`) refuse none of the six designs: the lowest green or red on its own surface is 4.5:1 (ink_2, light). faceplate passes with its text greens and reds (`success-text` #0F5C34 on metal, 5.2:1); its lamp green #2FD07A is 1.3:1 on light metal and stays readable only by the dark rim of the lamp, which is a note for the task that draws the lamp family.
- **`canvas-foreground`: sound.** faceplate 04-flow-light passes with its display colors (about 14:1).
- **`page.width`: sound.** kiln, faceplate and galley take `full`.
- **Heading and note steps: sound.** They fit bitfire's 26.34 and 19.75 px, ink_2's Caveat at 22 px on section and lane titles, galley's 36 px and kiln's 21 px. The ceilings fit faceplate's 190 px hero, galley's 96 px page title and bitfire's 79 px numbers.
- **bored still passes.** All 52 pairs were computed on the `:root` and `.dark` values of `feature/EPC-025-TOKENS`, with `canvas-foreground` as `foreground`: none fails in either mode. The closest is `status-warning` on `background` in light, 3.08:1.
- **Terminal ANSI colors as an advisory, not a refusal: agreed.** On its own terminal background bored's ANSI white is 1.0:1 in light and its ANSI black 1.5:1 in dark, and five more colors in light and two more in dark are under 3:1. Record a list of advisories; it can also hold the status and edge colors on `canvas`, where today's values would fail a refusal pair too (`status-warning` 2.88:1 and `edge-default` 1.92:1 in light).
- **Backdrop cap at 1: safe, but it does not give kiln its full smoke** (follow-up 3).

Also folded in and checked against the designs: number and length custom tokens (kiln's glow of 14 and 5 px), three more anchors, `pattern: vector` with a tile up to 480 px and a canvas overlay (ink's 240 px crosshair over dots), a free pattern angle (galley's hatch), corners for `corner-marks` (faceplate's two screws), `lift` in `pressed`, glass on `drawer`, glow on the current `nav-item` and `segment`, dash, cap and join in vectors, an effect switched off with `false`, a shadow by token, a third easing, `steps(n)`, a period per animation (kiln's 2.6 s ring fits `spin`), the sprite loop bound, the picture side cap, the 18 px floor for scaled controls, `meter.low-zone` up to 0.5, and the `contrast_rules` for fills, pictures, glass and translucent colors.

### Generator

`--check` 0, `--scan-icons --check` 0, `--format --check` 0, unknown option 2. On a scratch tree: stale or missing generated file 1; JSON out of its layout 1; a key written twice 1 with its own message, and neither `--format` nor a plain run writes anything while it is there. The regenerated TypeScript is byte-identical and `--format` is idempotent. `tsc` 7.1.1-rc with the repo's base config exits 0 on the generated file: 80 exports, no `any`, one `as const`.

### Follow-ups for the next contract edit

1. **`only_with` against "left out". Before ENGINE-02 (wave 3).** The descriptor says a field with `only_with` is required unless it has a default. `radial.size` has `only_with: ellipse` and no default, and its note says that left out the gradient reaches the farthest corner. Read by the descriptor, every radial gradient needs a size, since `ellipse` is the default shape. `graph.background.gap` and `size` have the same clash with `defaults.graph`. Give the three a `left_out`, and let the descriptor say "unless it has a default or says left_out".
2. **Tape and handwriting in three more places of faceplate.** 08-board sets the lane titles on tape, and `board-column-title` has `heading` and `markable` but not `label`. 01-home sets the session tile titles on tape, and a tile's title is not a part; galley's tile titles at 28 and 22 px need the same part with `heading`. The tape face is 23 px, and `step-title` takes display steps only, which start at 28 px. Add `label` to `board-column-title`, a part `session-tile-title` (text, label, heading), and `note_text` on `step-title`. Before ALTS-02 (wave 11).
3. **kiln's backdrop against the readability rule. The definition before ENGINE-06 (wave 5), the call before THEME-01 (wave 14).** Measured again on `kiln-bg-dark.jpg`: at opacity 1 `foreground` is 3.70:1 and muted text 2.12:1 on the ember band. The largest opacity that passes the rule as written is 0.46 on the true extremes and 0.52 with 0.5 % of the pixels trimmed (light: 0.74 and 0.82). So the check holds kiln's dark mode at about half, and on the true extremes a little under the old cap. Define "the lightest and the darkest" with a trim, so noise in a picture does not decide. Correct the note that says kiln draws its smoke at full strength. For the pilot, either the picture is tuned (the bright band is its bottom tenth, behind the dock) or about half is accepted.
4. **Still open from the first table, not claimed by this round:** the hero's second line and numeral (gap 11, ALTS-02), the `attention` state of `nav-item` (gap 14, NAV-03) and bored's edge kinds and states (gap 17, GRAPH-02).
