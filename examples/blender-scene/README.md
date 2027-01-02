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

![The picture Blender rendered in the run](shots/render.jpg)

On 2027-01-01 with Claude Code 2.1.352 (Claude Opus 5.5), Antigravity 1.6.7 and Blender 5.3.1:
1 min 25 s in all, 35k tokens (Claude Code 17k, Antigravity 18k), one round.

- **Find Blender:** about a second; found 5.3.1 through `BLENDER`.
- **Model, render and look:** 84 s. The Modeller wrote a low-poly desk with a lamp, a mug, books,
  a notepad and a plant (57 s, 16.9k tokens); Blender rendered 36 objects in 0.3 s; the Critic
  approved it in round 1 with its `I see:` line (24 s, 17.7k tokens).

`scene.py`, `render.png` and `scene.blend` landed on `main` as one commit. An earlier run failed
its check on the render's files, which the app commits itself; that bug is fixed.
