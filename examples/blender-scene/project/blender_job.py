"""Runs inside Blender (started by render.py, never by hand): builds scene.py in an empty file,
makes sure it has a camera and a light, renders it with settings of its own and saves the file.

    blender --background --factory-startup --python-exit-code 1 --python blender_job.py -- \
        --scene scene.py --out render.png --blend scene.blend [--check]

Its last line is `PROMETHEON_RENDER {json}`: rendered (1 or 0), objects, seconds, engine and
notes. `--check` builds and renders into a temporary folder and saves nothing."""

import json
import os
import sys
import tempfile
import time
import traceback

import bpy
from mathutils import Vector

ENGINES = ["BLENDER_EEVEE", "BLENDER_EEVEE_NEXT", "BLENDER_WORKBENCH"]


def arguments():
    argv = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
    found = {"scene": "scene.py", "out": "render.png", "blend": "scene.blend", "check": False}
    while argv:
        name = argv.pop(0).lstrip("-")
        found[name] = True if name == "check" else argv.pop(0)
    return found


def build(path, notes):
    """Runs the scene script; False when it raised (its last lines go into `notes`)."""
    with open(path, encoding="utf-8") as handle:
        source = handle.read()
    try:
        exec(compile(source, os.path.basename(path), "exec"), {"__name__": "__main__"})
        return True
    except Exception:
        lines = traceback.format_exc().strip().splitlines()
        notes.append("scene.py failed: " + " / ".join(line.strip() for line in lines[-3:]))
        return False


def make_safe(scene, notes):
    """A camera set on the scene and a light, added or chosen and said so, and a soft sky."""
    meshes = [o for o in scene.objects if o.type == "MESH"]
    cameras = [o for o in scene.objects if o.type == "CAMERA"]
    if not cameras:
        middle = sum((o.matrix_world.translation for o in meshes), Vector()) / max(len(meshes), 1)
        data = bpy.data.cameras.new("Camera")
        camera = bpy.data.objects.new("Camera", data)
        scene.collection.objects.link(camera)
        camera.location = middle + Vector((7.0, -7.0, 5.0))
        camera.rotation_euler = (middle - camera.location).to_track_quat("-Z", "Y").to_euler()
        scene.camera = camera
        notes.append("The scene had no camera: one was added, looking at the middle.")
    elif scene.camera is None:
        scene.camera = cameras[0]
        notes.append(f"No camera was set on the scene: {cameras[0].name} was used.")
    if scene.world is None:
        scene.world = bpy.data.worlds.new("Sky")
        scene.world.use_nodes = True
        sky = next(n for n in scene.world.node_tree.nodes if n.type == "BACKGROUND")
        sky.inputs[0].default_value = (0.36, 0.4, 0.46, 1.0)
    if not any(o.type == "LIGHT" for o in scene.objects):
        sun = bpy.data.objects.new("Sun", bpy.data.lights.new("Sun", type="SUN"))
        scene.collection.objects.link(sun)
        sun.rotation_euler = (0.8, 0.2, 0.6)
        notes.append("The scene had no light: a sun was added.")
    return len(meshes)


def settle(scene, engine, samples):
    """Sets the render settings; False when this Blender does not know `engine`."""
    try:
        scene.render.engine = engine
    except TypeError:
        return False
    scene.render.resolution_x, scene.render.resolution_y = 640, 400
    scene.render.resolution_percentage = 100
    scene.render.film_transparent = False
    scene.render.image_settings.file_format = "PNG"
    scene.render.image_settings.color_mode = "RGB"
    if engine == "CYCLES":
        scene.cycles.device = "CPU"
        scene.cycles.samples = samples
    elif hasattr(scene, "eevee") and hasattr(scene.eevee, "taa_render_samples"):
        scene.eevee.taa_render_samples = samples
    return True


def render(scene, out, notes):
    """The engine that rendered `out`, or None when none did."""
    first = next((e for e in ENGINES if settle(scene, e, 16)), None)
    for engine, samples in [(first, 16), ("CYCLES", 24)]:
        if engine is None or not settle(scene, engine, samples):
            continue
        scene.render.filepath = out
        try:
            bpy.ops.render.render(write_still=True)
        except Exception as err:
            notes.append(f"{engine} did not render: {err}")
            continue
        if os.path.isfile(out):
            return engine
        notes.append(f"{engine} wrote no picture.")
    return None


def run(args, result, notes):
    """Builds, checks, renders and saves into `result`."""
    bpy.ops.wm.read_factory_settings(use_empty=True)
    if not build(os.path.abspath(args["scene"]), notes):
        return
    # The scene script may have made or switched the scene: take the one it left.
    scene = bpy.context.scene
    result["objects"] = len(scene.objects)
    if make_safe(scene, notes) == 0:
        notes.append("The scene has no mesh: there is nothing to render.")
        return
    if args["check"]:
        with tempfile.TemporaryDirectory() as folder:
            engine = render(scene, os.path.join(folder, "check.png"), notes)
    else:
        engine = render(scene, os.path.abspath(args["out"]), notes)
    if engine:
        result.update(rendered=1, engine=engine)
        if not args["check"]:
            bpy.ops.wm.save_as_mainfile(filepath=os.path.abspath(args["blend"]), compress=True)


def main():
    started = time.monotonic()
    notes = []
    result = {"rendered": 0, "objects": 0, "engine": "", "notes": ""}
    try:
        run(arguments(), result, notes)
    except Exception as err:  # the result line is printed whatever went wrong
        result["rendered"] = 0
        notes.append(f"The render job failed: {err}")
    result["seconds"] = round(time.monotonic() - started, 1)
    result["notes"] = " ".join(notes)
    print("PROMETHEON_RENDER " + json.dumps(result), flush=True)


main()
