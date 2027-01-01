# Calculator, test first

A tiny example project for the template **Calculator: add division test-first**. `calc.py` is a
naive command-line calculator that knows `+`, `-` and `*`:

```sh
python3 calc.py 3 + 4      # 7
python3 calc.py 3 '*' 4    # 12 (quote the * so the shell does not expand it)
python3 run_tests.py       # passed, failed, total and failures, one per line
```

It needs only `python3`: no setup, no pip, no network.

## Try the template

1. Copy this folder somewhere outside the Prometheon repository, then in the copy:

   ```sh
   git init && git add -A && git commit -m start
   ```

2. Open the copy in Prometheon as a project.
3. Start a session with the template **Calculator: add division test-first**.

Step 1 writes tests for `/`, division by zero included, and leaves `calc.py` alone. Step 2 runs
`run_tests.py` and shows them failing. Step 3 is a loop: an agent implements division in
`calc.py` from what the last test run printed, the tests run again, and the loop ends when no
test fails (at most 8 rounds or 10 minutes). The work lands on the session's branch.
