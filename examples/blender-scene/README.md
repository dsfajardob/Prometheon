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

1. **Find Blender.** `find_blender.py` prints `found`, `version` and `how`; with no Blender the
   session stops here, before any agent runs.
2. **Model, render and look.** The Modeller (Claude Code) rewrites `scene.py` within the rules in
   its head; `render.py` checks its imports and renders it headless, with render settings of its
   own, to `render.png` and `scene.blend`; the Art Critic (Antigravity) opens the picture and
   answers `approved` or `rejected` with what to change. Up to three rounds.

Bounds: 30 s to find Blender; a round is 180 s to model, 90 s to render and 120 s to look, and
no round starts after 5 minutes: at most 12 minutes.

## What a real run did
