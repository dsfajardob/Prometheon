# A page with generated pictures

A one-page site for a made-up café: Claude Code asks you which look you want, Antigravity paints
three pictures in that look, and Claude Code builds the page around them. A program checks that
every picture is really on the page, and the page goes back to the builder until it is.

## What you need

`python3`, Antigravity (its image generator makes the pictures) and Claude Code. About 7
minutes, plus your answer.

## Try it

- **In the app:** **Try an example**, then pick "A page with generated pictures".
- **By hand:** copy `project/` somewhere outside the Prometheon repository, run
  `git init && git add -A && git commit -m Start` in the copy and open it as a project; start
  **Example: a page with generated pictures**, brief `Build the page brief.md describes.`

## What each step does

1. **Choose the look.** The Art Director (Claude Code) asks you one question with three choices,
   then answers the look as data: `look`, `palette`, `tagline` and what each picture shows.
2. **Paint the pictures.** The Painter (Antigravity) makes the three pictures of `brief.md` and
   copies them into `assets/`; the step's value is those files.
3. **Build the page.** The Page Builder (Claude Code) writes `index.html` and `styles.css`;
   `check_page.py` prints `pictures`, `on_page`, `missing_count`, `unused_count` and `problems`.
   Up to two rounds, until every picture is on the page and nothing it names is missing.

The page and the pictures land on your branch as one commit when the session ends. The
pictures are plain files: on the page and in the change, not in the session's Assets view.

Bounds: the Director has 180 s for each of its two runs (asking, then answering), the Painter
480 s, and the loop two rounds of 240 s to build and 30 s to check (its 10 minutes, checked when
a round ends, cannot bind within two rounds): at most 23 minutes. The question waits for you as
long as you like.

## What a real run did

![The session's Graph after the run](shots/real-run.jpg)

On 2027-01-01 with Claude Code 2.1.352 (Claude Opus 5.5) and Antigravity 1.6.7: 2 min 41 s in
all, 65k tokens (Claude Code 24k, Antigravity 42k).

- **Choose the look:** the Director asked which look, got "Warm and cosy", and ran again with the
  answer (15 s, 12.7k tokens in its two runs).
- **Paint the pictures:** 1 min 47 s, 42k tokens. Antigravity's image generator made three
  pictures (`hero.jpg`, `place.jpg`, `drink.jpg`), one sub-agent each.
- **Build the page:** 33 s, 11k tokens. `index.html` and `styles.css`; the check found 3 of 3
  pictures on the page and nothing missing, so one round was enough.

The asking run shows as stopped in the run list: it stops once it has asked, by design.
