# Blender 5.3.1
#
# The scene, as a Blender Python script. render.py builds it in an empty file and renders it.
#
# The rules (keep them in this head):
# - Import only bpy, bmesh, mathutils, math, random and colorsys.
# - Build from primitives and simple mesh edits: 8 to 40 objects, each named for what it is,
#   flat colours through mat().
# - One camera and at least one light.
# - No render settings, no render call, no saving, no file or network access, no add-on.
# - Do not reset Blender or load a file: build into the empty scene you are given.
# - No match statements and no f-string with the same quotes nested inside it: the launcher
#   reads this file with an older Python first.
# - Call random.seed(7) when random is used.

import bpy
from mathutils import Vector


def mat(name, rgb):
    """A Principled material of colour `rgb` (three values from 0 to 1)."""
    material = bpy.data.materials.new(name)
    material.use_nodes = True
    shader = next(n for n in material.node_tree.nodes if n.type == "BSDF_PRINCIPLED")
    shader.inputs["Base Color"].default_value = (*rgb, 1.0)
    return material


def look_at(obj, point):
    """Turns `obj` (a camera or a light) to face `point`."""
    direction = Vector(point) - obj.location
    obj.rotation_euler = direction.to_track_quat("-Z", "Y").to_euler()


bpy.ops.mesh.primitive_plane_add(size=12, location=(0, 0, 0))
floor = bpy.context.object
floor.name = "Floor"
floor.data.materials.append(mat("Floor", (0.55, 0.5, 0.45)))

bpy.ops.mesh.primitive_cube_add(size=1.5, location=(0, 0, 0.75))
box = bpy.context.object
box.name = "Box"
box.data.materials.append(mat("Grey", (0.5, 0.5, 0.5)))

bpy.ops.object.camera_add(location=(6, -6, 4.5))
camera = bpy.context.object
camera.name = "Camera"
look_at(camera, (0, 0, 0.75))
bpy.context.scene.camera = camera

bpy.ops.object.light_add(type="SUN", location=(3, -2, 6))
sun = bpy.context.object
sun.name = "Sun"
sun.data.energy = 3.0
look_at(sun, (0, 0, 0))
