# A small team on the Board

A PM plans three cards. Three developers build them at the same time, each in its own copy of
the project. QA checks each card. When a card is ready after another one landed, the tests run
again on the two together. Each card you approve lands on your branch as its own commit.

Cards land as they are approved. To keep `main` as it was, choose **New branch** (for example
`converters`) in the New session form before you start.

## What you need

`python3` and Claude Code. Nothing to install, no network. About 8 minutes; it stops within 22.
The test command is written for macOS and Linux.

## Try it

- **In the app:** **Try an example**, then pick "A small team on the Board". It also sets the
  project's check command, so the tests run again before a card lands.
- **By hand:** copy `project/` somewhere outside the Prometheon repository and run
  `git init && git add -A && git commit -m Start` in the copy. Open the copy as a project and
  start a session with the template **Example: a small team on the Board** and the brief
  `Add three converters, one card each: temperature (c, f), weight (kg, lb), volume (l, US gal).
  Each card adds units/<name>.py and tests/test_<name>.py and changes no other file.` With no
  check command set, the first card that lands offers the README's test command: **Use it** turns
  the re-test on for the cards after it.

## What each step does

1. **Plan.** The PM plans one card per converter; you choose the cards to build.
2. **Build.** Up to three cards at once: a developer writes the card's two files and runs the
   tests, QA runs them again and answers approved or rejected (two rounds at most). You approve
   each card; it is tested again with what landed meanwhile, and lands as `K-n: title`.

Bounds: the PM has 180 s; on each card a round gives the developer 300 s and QA 240 s, at most 2
rounds (the loop's 10 minutes, checked when a round ends, cannot bind within 2 rounds). Cards run
together, so the worst case is 180 + 1080 s = 21 minutes, plus the re-tests (seconds) and your
approvals.

## What a real run did

![The session's Board after the run](shots/real-run.jpg)

On 2027-01-01 with Claude Code 2.1.352 (Claude Opus 5.5), on a new branch `converters`: 1 min
19 s in all, 57k tokens.

- **Plan:** 26 s, 13.5k tokens. Three cards (temperature, weight, volume), all three ticked.
- **Build:** the three cards ran at once. Each developer took 18 to 19 s (6.6k to 7.3k tokens) and
  each QA 16 to 22 s (6.8k to 8.7k); QA approved every card in its first round.
- **Re-tests:** K-2 landed first; K-3 was tested again with K-2 and K-1 with K-2 and K-3, and both
  passed.

`converters` ended three commits ahead of `main`, one per card; `main` did not move. On it the
10 tests pass and `python3 convert.py 100 c f` prints 212.
