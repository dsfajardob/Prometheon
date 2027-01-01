"""Renders scene.py with Blender, with no window, and prints what came of it: rendered (1 or 0),
objects, seconds, file, engine and notes, one JSON value per line.

    python3 render.py              # render.png and scene.blend, in this folder
    python3 render.py --check      # builds and renders, writes nothing: prints ok and notes
    python3 render.py --timeout 30 # Blender's own limit, in seconds (120 by default)

It first reads scene.py: a syntax error or an import outside the rules is a result, and Blender
is not started. That is a seat belt, not a sandbox: scene.py is code, run with your rights."""

import ast
import json
import os
import subprocess
import sys
import time

sys.dont_write_bytecode = True
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import find_blender  # noqa: E402

ALLOWED = {"bpy", "bmesh", "mathutils", "math", "random", "colorsys"}
SCENE, OUT, BLEND = "scene.py", "render.png", "scene.blend"
MARK = "PROMETHEON_RENDER "


def report(check, rendered, notes, objects=0, seconds=0.0, engine=""):
    if check:
        values = {"ok": rendered, "notes": notes}
    else:
        values = {"rendered": rendered, "objects": objects, "seconds": seconds,
                  "file": OUT if rendered else "", "engine": engine, "notes": notes}
    for name, value in values.items():
        print(json.dumps({name: value}))


def refused(path):
    """Why scene.py must not be run, or None."""
    try:
        with open(path, encoding="utf-8") as handle:
            tree = ast.parse(handle.read(), SCENE)
    except OSError:
        return f"There is no {SCENE}."
    except SyntaxError as err:
        return f"{SCENE} line {err.lineno}: {err.msg}."
    for node in ast.walk(tree):
        names = []
        if isinstance(node, ast.Import):
            names = [alias.name for alias in node.names]
        elif isinstance(node, ast.ImportFrom):
            names = [node.module or "."] if node.level == 0 else ["."]
        for name in names:
            if name.split(".")[0] not in ALLOWED:
                return f"{SCENE} line {node.lineno}: imports {name}; only {', '.join(sorted(ALLOWED))}."
    return None


def main(argv):
    check = "--check" in argv
    limit = int(argv[argv.index("--timeout") + 1]) if "--timeout" in argv else 120
    blender, _ = find_blender.find()
    if not blender or not find_blender.version(blender):
        print(find_blender.NOT_FOUND)
        return 1
    reason = refused(SCENE)
    if reason:
        report(check, 0, reason)
        return 0
    job = os.path.join(os.path.dirname(os.path.abspath(__file__)), "blender_job.py")
    command = [blender, "--background", "--factory-startup", "--python-exit-code", "1",
               "--python", job, "--", "--scene", SCENE, "--out", OUT, "--blend", BLEND]
    started = time.time()
    try:
        run = subprocess.run(command + (["--check"] if check else []), stdin=subprocess.DEVNULL,
                             capture_output=True, text=True, timeout=limit)
    except subprocess.TimeoutExpired:
        report(check, 0, f"Blender took longer than {limit} seconds and was stopped.")
        return 0
    lines = (run.stdout + run.stderr).splitlines()
    line = next((l for l in reversed(lines) if l.startswith(MARK)), None)
    if line is None:
        report(check, 0, "Blender stopped without a result: " + " / ".join(lines[-15:]))
        return 0
    result = json.loads(line[len(MARK):])
    rendered = result.get("rendered", 0)
    notes = result.get("notes", "")
    if rendered and not check and not is_new_png(OUT, started):
        rendered, notes = 0, (notes + f" Blender wrote no new {OUT}.").strip()
    if os.path.exists(BLEND + "1"):
        os.remove(BLEND + "1")
    report(check, rendered, notes, result.get("objects", 0), result.get("seconds", 0.0),
           result.get("engine", ""))
    return 0


def is_new_png(path, since):
    try:
        with open(path, "rb") as handle:
            head = handle.read(8)
        return head == b"\x89PNG\r\n\x1a\n" and os.path.getmtime(path) >= since - 1
    except OSError:
        return False


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
