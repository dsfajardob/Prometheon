# Two agents talk it through

Antigravity rewrites a buzzword-stuffed README in plain words; Claude Code, the editor, alone
knows the house rules and answers turn by turn until it agrees, at most four turns. Then a
program in the project counts what is left, so the last word is not an agent's.

## What you need

`python3`, Antigravity and Claude Code. No network besides the CLIs' own. About 5 minutes.

## Try it

- **In the app:** **Try an example**, then pick "Two agents talk it through".
- **By hand:** copy `project/` somewhere outside the Prometheon repository, then

  ```sh
  git init && git add -A && git commit -m Start
  ```

  Open the copy as a project; start **Example: two agents talk it through**, brief
  `Rewrite the README in plain words.`

## What each step does

1. **Talk it through.** The Writer (Antigravity) rewrites `README.md`; the Editor (Claude Code)
   runs `count_words.py`, the house rules as a program, and answers `AGREED` or a short list of
   what to change. They take turns, Writer first; `AGREED` ends the talk early. Watch it in the
   session's **Talk** view.
2. **Count the words.** `count_words.py` prints `words`, `buzzwords`, `buzzwords_found`,
   `commands_kept`, `has_try_it` and `problems` (how many rules are broken) as the step's value.

The rules: none of the listed buzzwords, at most 120 words outside code blocks, the three
commands to the letter and a heading `Try it`. Only `README.md` changes; it lands on the branch
you started from as one commit when the session ends.

Bounds: each Writer turn has 240 s and each Editor turn 180 s, four turns at most, and the count
30 s: at most 14.5 minutes.

## What a real run did

![The session's Graph after the run](shots/real-run.jpg)

On 2027-01-01 with Antigravity 1.6.7 (its default model) and Claude Code 2.1.352 (Claude Opus
5.5): 1 min 52 s in all, 73k tokens (Antigravity 56k, Claude Code 17k).

- **Talk it through:** the Writer rewrote the README (53 s, 31k tokens); the Editor found one rule
  broken, no `Try it` heading (11 s, 13k); the Writer renamed the heading (38 s, 25k); the Editor
  ran the check again and answered `AGREED` (8 s, 4k).
- **Count the words:** 64 words, no buzzword, 3 commands kept, `problems` 0.

The talk used all four turns: the Editor agreed on its last one. Antigravity left its edits
uncommitted, so the app committed them; only `README.md` landed on `main`, as one commit.
