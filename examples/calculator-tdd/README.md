# Calculator, test first

An agent writes failing tests for a new operator, a program runs them, and another agent writes
the code until every test passes. The agents never run the tests: the project's own
`run_tests.py` does, in a Code node, and the loop stops on the numbers it prints.

When the session ends, its work lands on the branch you started from as one commit.

## What you need

`python3` and Claude Code. Nothing to install, no network. About 3 minutes; it stops within 17.

## Try it

- **In the app:** **Try an example**, then pick "Calculator, test first".
- **By hand:** copy `project/` somewhere outside the Prometheon repository and run
  `git init && git add -A && git commit -m Start` in the copy. Open the copy as a project and
  start a session with the template **Example: calculator, test first** and the brief
  `Add division.`

## What each step does

1. **Write the tests.** Claude Code writes `test_division.py` (8 / 2 is 4, dividing by zero is
   refused) and leaves `calc.py` alone.
2. **See them fail.** `run_tests.py` runs the suite and prints `passed`, `failed`, `total` and
   `failures`: the new tests fail, since there is no division yet.
3. **Make them pass.** A loop: Claude Code implements `/` in `calc.py` from the last test run,
   `run_tests.py` runs again, and the loop stops once `total > 0 and failed == 0`.

Bounds: each agent has 180 s and each test run (a Code node) 30 s. The loop has at most 5
rounds, and its time is checked when a round ends: past 10 minutes it stops there and keeps the
round before it. The worst case is 180 + 30 + (600 + 210) s = 17 minutes.

## What a real run did

![The session's Graph after the run](shots/real-run.jpg)

On 2027-01-01 with Claude Code 2.1.352 (Claude Opus 5.5): 43 s in all, 21k tokens.

- **Write the tests:** 29 s, 15.5k tokens. `test_division.py` with 7 new tests.
- **See them fail:** 7 of the new tests failed ("unknown operator: /").
- **Make them pass:** 13 s, 5.5k tokens. The next run passed 11 of 11, so the loop stopped after
  its first round.

Two commits on the session's branch, landed on `main` as one commit. Nothing went differently
from what this page describes.
