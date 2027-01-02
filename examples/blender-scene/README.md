# A 3D scene, rendered by Blender

Say what you want to see: Claude Code writes the Blender script, Blender renders it with no
window, and Antigravity looks at the picture and says what to change. Three rounds at most:
after the third, the last picture lands whatever the critic said, with its words in the Turn view.

## What you need

Blender, `python3`, Claude Code and Antigravity. Blender runs as its own short process, with
factory settings: not your open Blender, no add-on, no network. About 6 minutes.

## Try it

- **In the app:** **Try an example**, then pick "A 3D scene, rendered by Blender".
- **By hand:** copy `project/` somewhere outside the Prometheon repository, run
  `git init && git add -A && git commit -m Start` in the copy and open it as a project; start
  **Example: a 3D scene, rendered by Blender**, brief
  `A cosy low-poly desk with a lamp, a mug and a plant.`

Blender is looked for in `BLENDER`, then `blender` on PATH, then its usual places
(`python3 find_blender.py --places`). Somewhere else? Set `BLENDER` before you start Prometheon.

## What each step does

1. **Find Blender.** `find_blender.py` prints `found`, `version` and `how`. With no Blender the
   session stops here, before any agent runs, and the step's log ends with `Blender was not
   found. Install it from blender.org, or set BLENDER to its path.`
2. **Model, render and look.** The Modeller (Claude Code) rewrites `scene.py` within the rules in
   its head; `render.py` checks its imports and renders it headless, with render settings of its
   own, to `render.png` and `scene.blend`; the Art Critic (Antigravity) opens the picture and
   answers `approved` or `rejected` with what to change. Up to three rounds.

Bounds: 30 s to find Blender; a round gives 240 s to model, 90 s to render (Blender itself is
stopped at 60 s) and 180 s to look, at most 3 rounds. The loop's time is checked when a round
ends: past 15 minutes it stops there and keeps the round before it, picture included. At most
30 + (900 + 510) s = 24 minutes.

## What a real run did

![The session's Graph after the run](shots/real-run.jpg)

On 2027-01-01 with Claude Code 2.1.352 (Claude Opus 5.5), Antigravity 1.6.7 and Blender 5.3.1:
2 min 34 s, 62k tokens (Claude Code 22k, Antigravity 39k). **It did not finish.**

- **Find Blender:** about a second; found 5.3.1 through `BLENDER`.
- **Model, render and look:** the Modeller wrote a low-poly desk with a lamp, a mug, books and a
  plant (62 s, 17.5k tokens); Blender rendered 35 objects in 0.3 s; the Critic approved it in
  round 1 (33 s, 19.4k tokens).

Then the step failed its check with "Uncommitted changes are left in the working folder": the
app counts the render's picture and Blender file, which it commits itself, as work the agents
left behind. Asked to repair, the Modeller changed nothing (16 s, 4.9k), the Critic approved
again (35 s, 20k) and the check failed again, so nothing landed on `main`. This is a bug in the
app, not in the example.
