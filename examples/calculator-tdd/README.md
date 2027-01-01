# Calculator, test first

An agent writes failing tests for a new operator, a program runs them, and another agent writes
the code until every test passes. The agents never run the tests: the project's own
`run_tests.py` does, in a Code node, and the loop stops on the numbers it prints.

When the session ends, its work lands on the branch you started from as one commit.

## What you need

`python3` and Claude Code. Nothing to install, no network. About 3 minutes; it stops within 10.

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

Bounds: each agent 150 s, each test run 30 s, at most 5 rounds, and no new round after 4 minutes
of the loop. The worst case is 150 + 30 + (240 + 180) s = 10 minutes.

## What a real run did
