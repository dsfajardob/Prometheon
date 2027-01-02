"""Finds Blender, in one order: the Code node's input `blender` when it is filled in, the
variable BLENDER, `blender` on PATH, then the usual places. A filled-in input or a set BLENDER
is the answer, right or wrong: nothing after it is tried.

Run as a program it asks the Blender it found for its version (60 s, stdin closed) and prints
`found`, `version` and `how`, one JSON value per line; never the path, which may hold a home
folder. `--places` prints where it looks, as JSON, and looks at nothing."""

import glob
import json
import os
import re
import shutil
import subprocess
import sys

sys.dont_write_bytecode = True

ENV = "BLENDER"
COMMAND = "blender"
PLACES = [
    "/Applications/Blender.app/Contents/MacOS/Blender",
    "/usr/bin/blender",
    "/snap/bin/blender",
    "C:\\Program Files\\Blender Foundation\\Blender *\\blender.exe",
]
NOT_FOUND = "Blender was not found. Install it from blender.org, or set BLENDER to its path."


def _natural(text):
    return [int(part) if part.isdigit() else part for part in re.split(r"(\d+)", text)]


def _expand(place):
    """The file `place` names: `~/` is the home folder, a `*` one folder name (the highest)."""
    place = os.path.expanduser(place)
    if "*" not in place:
        return place if os.path.isfile(place) else None
    found = sorted(glob.glob(place), key=_natural)
    return found[-1] if found else None


def find():
    """(path, how) of the Blender to run, or (None, None) when there is none."""
    given = os.environ.get("PROMETHEON_IN_BLENDER", "").strip()
    if given:
        return given, "input"
    named = os.environ.get(ENV, "").strip()
    if named:
        return named, ENV
    on_path = shutil.which(COMMAND)
    if on_path:
        return on_path, "PATH"
    for place in PLACES:
        path = _expand(place)
        if path:
            return path, "usual place"
    return None, None


def version(path):
    """The version Blender `path` says it is ("5.3.1"), or None when it does not answer: a
    Blender that takes longer than 60 seconds to say it is said so."""
    try:
        run = subprocess.run([path, "--version"], stdin=subprocess.DEVNULL, capture_output=True,
                             text=True, timeout=60)
    except subprocess.TimeoutExpired:
        print(f"Blender took longer than 60 seconds to tell its version ({path.rsplit('/', 1)[-1]}).")
        return None
    except (OSError, subprocess.SubprocessError):
        return None
    match = re.search(r"Blender\s+(\d+(?:\.\d+)+)", run.stdout)
    return match.group(1) if match else None


def main(argv):
    if "--places" in argv:
        print(json.dumps({"env": ENV, "command": COMMAND, "paths": PLACES}))
        return 0
    path, how = find()
    found = version(path) if path else None
    if not found:
        print(NOT_FOUND)
        return 1
    print(json.dumps({"found": 1}))
    print(json.dumps({"version": found}))
    print(json.dumps({"how": how}))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
