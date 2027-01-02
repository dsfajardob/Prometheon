"""The house rules of this README, as a program. It reads README.md in the folder it is run in
and prints, one JSON value per line: words, buzzwords, buzzwords_found, commands_kept,
has_try_it and problems (how many rules are broken). Exit 0 also when rules are broken."""

import json
import re
import sys

sys.dont_write_bytecode = True

MAX_WORDS = 120
BUZZWORDS = [
    "synergy", "synergize", "leverage", "seamless", "seamlessly", "robust", "cutting-edge",
    "revolutionary", "revolutionizing", "revolution", "world-class", "paradigm", "holistic",
    "game-changing", "next-generation", "disrupt", "disrupts", "empower", "empowers",
    "best-in-class", "innovative", "frictionless", "scalable", "mission-critical", "supercharge",
    "blazing-fast",
]
COMMANDS = [
    'python3 notes.py add "buy milk"',
    "python3 notes.py list",
    "python3 notes.py done 1",
]

try:
    with open("README.md", encoding="utf-8") as handle:
        text = handle.read()
except OSError:
    text = ""
    print("There is no README.md in this folder.")

# The program's name, Synergy Notes, is not a buzzword, even across a line break.
prose = re.sub(r"Synergy\s+Notes", "Notes", re.sub(r"```.*?```", " ", text, flags=re.S))
words = re.findall(r"[A-Za-z0-9][A-Za-z0-9'-]*", prose)
found = sorted({w.lower() for w in words if w.lower() in BUZZWORDS})
kept = sum(1 for command in COMMANDS if command in text)
try_it = any(re.match(r"#+\s*try it\s*$", line.strip(), re.I) for line in text.splitlines())

problems = []
if found:
    problems.append(f"Buzzwords left: {', '.join(found)}.")
if len(words) > MAX_WORDS:
    problems.append(f"{len(words)} words; at most {MAX_WORDS}, code blocks left out.")
for command in COMMANDS:
    if command not in text:
        problems.append(f"The command `{command}` is missing or changed.")
if not try_it:
    problems.append("There is no heading `Try it`.")
for problem in problems:
    print(problem)

print(json.dumps({"words": len(words)}))
print(json.dumps({"buzzwords": len(found)}))
print(json.dumps({"buzzwords_found": found}))
print(json.dumps({"commands_kept": kept}))
print(json.dumps({"has_try_it": 1 if try_it else 0}))
print(json.dumps({"problems": len(problems)}))
