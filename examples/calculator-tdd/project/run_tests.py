"""Runs the unittest suite of the folder it is started in and prints what a Code node reads:
one value per line (passed, failed, total, failures). Always exits 0: failing tests are a
result, not an error."""

import io
import json
import os
import sys
import unittest

here = os.getcwd()
sys.path[0] = here
sys.dont_write_bytecode = True

suite = unittest.defaultTestLoader.discover(here, pattern="test*.py", top_level_dir=here)
result = unittest.TextTestRunner(stream=io.StringIO(), verbosity=0).run(suite)
problems = result.failures + result.errors
reasons = []
for test, trace in problems:
    lines = trace.strip().splitlines()
    reasons.append(f"{test.id()}: {lines[-1] if lines else 'failed'}")

print(f"Ran {result.testsRun} tests in {here}")
print(json.dumps({"passed": result.testsRun - len(problems)}))
print(json.dumps({"failed": len(problems)}))
print(json.dumps({"total": result.testsRun}))
print(json.dumps({"failures": "\n".join(reasons)[:1500]}))
