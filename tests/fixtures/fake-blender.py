"""A stand-in for Blender in the gate tests (examples_run_integration.rs), never the real one.

`--version` answers `Blender 9.9.9`. A render refuses to go on without `--background`,
`--factory-startup` and `--python <...>/blender_job.py`; it logs its arguments as one JSON line
to FAKE_BLENDER_LOG, writes a small real PNG to `--out` and a few bytes to `--blend` (nothing
with `--check`), and prints the job's `PROMETHEON_RENDER` line, `objects` being how often
`primitive_` stands in the scene file. As the real one, every render writes other bytes: the
picture's one pixel and the scene file carry a number of this render alone, so a later round's
render changes both files. FAKE_BLENDER_SLEEP (seconds) makes it sleep first."""

import json
import os
import struct
import sys
import time
import zlib

sys.dont_write_bytecode = True



def png(rgb):
    """A real 1x1 PNG whose one pixel is `rgb`."""

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    header = struct.pack(">IIBBBBB", 1, 1, 8, 2, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(b"\x00" + rgb)) + chunk(b"IEND", b"")


argv = sys.argv[1:]
if argv == ["--version"]:
    print("Blender 9.9.9\n\tbuild date: fake")
    sys.exit(0)
time.sleep(float(os.environ.get("FAKE_BLENDER_SLEEP", "0")))
python = argv[argv.index("--python") + 1] if "--python" in argv else ""
if "--background" not in argv or "--factory-startup" not in argv or not python.endswith("blender_job.py"):
    print("fake blender: refused to run without --background, --factory-startup and the job")
    sys.exit(2)
log = os.environ.get("FAKE_BLENDER_LOG")
if log:
    with open(log, "a", encoding="utf-8") as handle:
        handle.write(json.dumps(argv) + "\n")
job = argv[argv.index("--") + 1:]


def arg(name):
    return job[job.index(name) + 1]


with open(arg("--scene"), encoding="utf-8") as handle:
    objects = handle.read().count("primitive_")
if "--check" not in job:
    # This render's own number: no two renders write the same bytes.
    stamp = time.time_ns() ^ (os.getpid() << 20)
    with open(arg("--out"), "wb") as handle:
        handle.write(png(stamp.to_bytes(8, "big")[-3:]))
    with open(arg("--blend"), "wb") as handle:
        handle.write(b"BLENDER-v400fake " + str(stamp).encode())
result = {"rendered": 1, "objects": objects, "seconds": 0.1, "engine": "FAKE", "notes": ""}
print("Blender quit")
print("PROMETHEON_RENDER " + json.dumps(result))
