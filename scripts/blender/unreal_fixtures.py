"""Blender scenes made the way Unreal Engine content is made, exported as FBX with the
settings Unreal users use and as glTF, for the importer's cross-format tests.

    blender -b --factory-startup --python scripts/blender/unreal_fixtures.py -- OUTDIR

Writes into OUTDIR (crates/mm-gltf/tests/fixtures):

* ue_robot.fbx / ue_robot.glb: a rigged robot (UE mannequin bone names, a `root` bone),
  scene units of 1 cm (unit scale 0.01), boxes skinned to the bones (one with blended
  weights), three solid materials and an embedded checker texture, actions "Wave" (an arm,
  in place) and "Walk" (legs swinging, the `root` bone carrying 100 cm of root motion).
* ue_room.fbx / ue_room.glb: an 8 m room in cm (floor with a checker texture, a back
  wall, a red crate with its `UCX_Crate` collision hull), two cameras ("Front",
  "Corner"), a sun light.

FBX: Blender's FBX exporter as for Unreal: Forward X, Up Z, scale 1.0, Apply Unit (the
scene's 0.01 unit scale makes the file cm, UnitScaleFactor 1), "Add Leaf Bones" off,
armature node type Null, all actions baked, textures embedded, custom properties on.
glTF: the glTF exporter's defaults (+Y up), every action, cameras and lights.

See docs/import.md, "Unreal Engine".
"""

import math
import os
import shutil
import sys
import tempfile

import bpy
import bmesh
from mathutils import Euler, Matrix, Vector

argv = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
OUT = os.path.abspath(argv[0] if argv else ".")
os.makedirs(OUT, exist_ok=True)
# Export into a scratch folder first: the FBX records its textures' absolute paths
# (FileName), which should name no real folder of this machine. The textures are
# embedded, so the importer never needs those paths.
WORK = tempfile.mkdtemp(prefix="ue-fixtures-", dir="/tmp" if os.path.isdir("/tmp") else None)


def publish(name):
    shutil.move(os.path.join(WORK, name), os.path.join(OUT, name))


def reset():
    bpy.ops.wm.read_factory_settings(use_empty=True)
    s = bpy.context.scene
    s.unit_settings.system = "METRIC"
    s.unit_settings.scale_length = 0.01  # 1 Blender unit = 1 cm, as in Unreal
    s.render.fps = 24
    s.render.resolution_x = 1920
    s.render.resolution_y = 1080
    return s


def material(name, rgba, image=None):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    bsdf = m.node_tree.nodes["Principled BSDF"]
    bsdf.inputs["Base Color"].default_value = rgba
    bsdf.inputs["Roughness"].default_value = 0.8
    if image is not None:
        t = m.node_tree.nodes.new("ShaderNodeTexImage")
        t.image = image
        t.interpolation = "Closest"
        m.node_tree.links.new(t.outputs["Color"], bsdf.inputs["Base Color"])
    return m


def checker(name, a, b, n=8):
    img = bpy.data.images.new(name, n, n, alpha=False)
    px = []
    for y in range(n):
        for x in range(n):
            c = a if (x + y) % 2 == 0 else b
            px.extend([c[0], c[1], c[2], 1.0])
    img.pixels = px
    path = os.path.join(bpy.app.tempdir or "/tmp", name + ".png")
    img.filepath_raw = path
    img.file_format = "PNG"
    img.save()
    img.pack()
    # A path that is not this machine's: the FBX records it (FileName), packed data is
    # what gets embedded.
    img.filepath = "//textures/" + name + ".png"
    return img


def add_box(bm, center, size, mat_index, uv_layer):
    """A box into `bm`; returns its vertices. UVs: each face the whole 0-1 square."""
    cx, cy, cz = center
    sx, sy, sz = (v / 2 for v in size)
    verts = [bm.verts.new((cx + x * sx, cy + y * sy, cz + z * sz))
             for x in (-1, 1) for y in (-1, 1) for z in (-1, 1)]
    idx = lambda x, y, z: ((x > 0) * 4 + (y > 0) * 2 + (z > 0))
    faces = [
        [(-1, -1, -1), (-1, -1, 1), (-1, 1, 1), (-1, 1, -1)],  # -X
        [(1, -1, -1), (1, 1, -1), (1, 1, 1), (1, -1, 1)],  # +X
        [(-1, -1, -1), (1, -1, -1), (1, -1, 1), (-1, -1, 1)],  # -Y (front)
        [(-1, 1, -1), (-1, 1, 1), (1, 1, 1), (1, 1, -1)],  # +Y
        [(-1, -1, -1), (-1, 1, -1), (1, 1, -1), (1, -1, -1)],  # -Z
        [(-1, -1, 1), (1, -1, 1), (1, 1, 1), (-1, 1, 1)],  # +Z
    ]
    for f in faces:
        face = bm.faces.new([verts[idx(*c)] for c in f])
        face.material_index = mat_index
        for loop, uv in zip(face.loops, [(0, 0), (1, 0), (1, 1), (0, 1)]):
            loop[uv_layer].uv = uv
    return verts


def export_fbx(path, **kw):
    bpy.ops.export_scene.fbx(
        filepath=path,
        global_scale=1.0,
        apply_unit_scale=True,
        apply_scale_options="FBX_SCALE_NONE",
        axis_forward="X",
        axis_up="Z",
        add_leaf_bones=False,
        armature_nodetype="NULL",
        use_custom_props=True,
        mesh_smooth_type="FACE",
        bake_anim=True,
        bake_anim_use_all_bones=True,
        bake_anim_use_nla_strips=False,
        bake_anim_use_all_actions=True,
        bake_anim_force_startend_keying=True,
        bake_anim_simplify_factor=1.0,  # Blender's default: fewer, linear keys
        path_mode="COPY",
        embed_textures=True,
        use_metadata=False,
        **kw,
    )


def export_glb(path, **kw):
    bpy.ops.export_scene.gltf(
        filepath=path,
        export_format="GLB",
        export_yup=True,
        export_animations=True,
        export_animation_mode="ACTIONS",
        export_force_sampling=True,
        export_optimize_animation_size=False,
        export_extras=True,
        **kw,
    )


# --- (a) the robot ------------------------------------------------------------------

BONES = [
    # name, head, tail, parent (cm, Blender Z up, the robot faces -Y)
    ("root", (0, 0, 0), (0, 0, 20), None),
    ("pelvis", (0, 0, 95), (0, 0, 108), "root"),
    ("spine_01", (0, 0, 108), (0, 0, 145), "pelvis"),
    ("head", (0, 0, 147), (0, 0, 175), "spine_01"),
    ("upperarm_l", (22, 0, 140), (22, 0, 100), "spine_01"),
    ("upperarm_r", (-22, 0, 140), (-22, 0, 100), "spine_01"),
    ("thigh_l", (10, 0, 94), (10, 0, 4), "pelvis"),
    ("thigh_r", (-10, 0, 94), (-10, 0, 4), "pelvis"),
]

BOXES = [
    # center, size, bone(s), material
    ((0, 0, 101), (34, 20, 14), {"pelvis": 1.0}, 1),
    ((0, 0, 126), (36, 22, 36), {"spine_01": 1.0}, 1),
    ((0, 0, 161), (24, 24, 26), {"head": 1.0}, 2),
    ((0, -13, 160), (5, 4, 5), {"head": 1.0}, 0),  # the nose: the front is -Y
    ((22, 0, 121), (8, 8, 40), {"upperarm_l": 1.0}, 0),
    ((-22, 0, 121), (8, 8, 40), {"upperarm_r": 1.0}, 0),
    ((10, 0, 48), (12, 12, 88), {"thigh_l": 1.0}, 3),
    ((-10, 0, 48), (12, 12, 88), {"thigh_r": 1.0}, 3),
]


def robot():
    s = reset()
    face = checker("robot_face", (1.0, 0.85, 0.2), (0.1, 0.1, 0.1))
    mats = [
        material("Skin", (0.8, 0.55, 0.4, 1)),
        material("Shirt", (0.1, 0.25, 0.8, 1)),
        material("Face", (1, 1, 1, 1), face),
        material("Trousers", (0.15, 0.5, 0.15, 1)),
    ]

    arm_data = bpy.data.armatures.new("RobotSkeleton")
    arm = bpy.data.objects.new("Robot", arm_data)
    s.collection.objects.link(arm)
    bpy.context.view_layer.objects.active = arm
    bpy.ops.object.mode_set(mode="EDIT")
    for name, head, tail, parent in BONES:
        b = arm_data.edit_bones.new(name)
        b.head, b.tail, b.roll = head, tail, 0.0
        if parent:
            b.parent = arm_data.edit_bones[parent]
            b.use_connect = False
    bpy.ops.object.mode_set(mode="OBJECT")

    me = bpy.data.meshes.new("RobotMesh")
    bm = bmesh.new()
    uv = bm.loops.layers.uv.new("UVMap")
    deform = bm.verts.layers.deform.verify()
    groups = {name: i for i, (name, *_rest) in enumerate(BONES)}
    for center, size, weights, mi in BOXES:
        for v in add_box(bm, center, size, mi, uv):
            for bone, w in weights.items():
                v[deform][groups[bone]] = w
    # The torso's lower corners are shared with the pelvis: blended weights.
    for v in bm.verts:
        if abs(v.co.z - 108) < 0.01 and v[deform].get(groups["spine_01"]):
            v[deform][groups["spine_01"]] = 0.6
            v[deform][groups["pelvis"]] = 0.4
    bm.to_mesh(me)
    bm.free()
    for m in mats:
        me.materials.append(m)
    body = bpy.data.objects.new("RobotMesh", me)
    s.collection.objects.link(body)
    for name, *_rest in BONES:
        body.vertex_groups.new(name=name)
    body.parent = arm
    mod = body.modifiers.new("Armature", "ARMATURE")
    mod.object = arm

    arm.animation_data_create()
    pb = arm.pose.bones
    for b in pb:
        b.rotation_mode = "XYZ"

    def action(name, keys):
        a = bpy.data.actions.new(name)
        a.use_fake_user = True
        arm.animation_data.action = a
        for frame, pose in keys:
            for b in pb:
                b.location = (0, 0, 0)
                b.rotation_euler = (0, 0, 0)
            for bone, (loc, rot) in pose.items():
                pb[bone].location = loc
                pb[bone].rotation_euler = rot
            for b in pb:
                b.keyframe_insert("location", frame=frame)
                b.keyframe_insert("rotation_euler", frame=frame)
        for fc in action_fcurves(a):
            for k in fc.keyframe_points:
                k.interpolation = "LINEAR"
        a.use_frame_range = True
        a.frame_start, a.frame_end = keys[0][0], keys[-1][0]
        return a

    z = (0, 0, 0)
    wave = action("Wave", [
        (1, {"upperarm_r": (z, (0, 0, 0))}),
        (7, {"upperarm_r": (z, (0, 0, -2.2))}),
        (13, {"upperarm_r": (z, (0.5, 0, -2.6))}),
        (19, {"upperarm_r": (z, (0, 0, -2.2))}),
        (25, {"upperarm_r": (z, (0, 0, 0))}),
    ])
    walk = action("Walk", [
        # The root bone points up (+Z): its local +Y is world +Z, local +Z world -Y,
        # so a location of (0, 0, d) moves the robot d cm forward (-Y).
        (1, {"root": ((0, 0, 0), z), "thigh_l": (z, (0.5, 0, 0)), "thigh_r": (z, (-0.5, 0, 0))}),
        (7, {"root": ((0, 0, 25), z), "thigh_l": (z, (0, 0, 0)), "thigh_r": (z, (0, 0, 0)),
             "pelvis": ((0, 0, 0), (0, 0, 0.1))}),
        (13, {"root": ((0, 0, 50), z), "thigh_l": (z, (-0.5, 0, 0)), "thigh_r": (z, (0.5, 0, 0))}),
        (19, {"root": ((0, 0, 75), z), "thigh_l": (z, (0, 0, 0)), "thigh_r": (z, (0, 0, 0)),
              "pelvis": ((0, 0, 0), (0, 0, -0.1))}),
        (25, {"root": ((0, 0, 100), z), "thigh_l": (z, (0.5, 0, 0)), "thigh_r": (z, (-0.5, 0, 0))}),
    ])
    arm.animation_data.action = None
    for b in pb:
        b.location = (0, 0, 0)
        b.rotation_euler = (0, 0, 0)
    s.frame_start, s.frame_end = 1, 25
    # Unreal reads custom properties; ours names the template.
    arm["3dmm_name"] = "UE Robot"

    export_fbx(os.path.join(WORK, "ue_robot.fbx"), object_types={"ARMATURE", "MESH"})
    export_glb(os.path.join(WORK, "ue_robot.glb"))
    publish("ue_robot.fbx")
    publish("ue_robot.glb")


def action_fcurves(a):
    """F-curves of an action (Blender 5: in its layers' strips' channel bags)."""
    if hasattr(a, "fcurves") and len(getattr(a, "fcurves", [])):
        return list(a.fcurves)
    out = []
    for layer in a.layers:
        for strip in layer.strips:
            for bag in strip.channelbags:
                out.extend(bag.fcurves)
    return out


# --- (c) the room ---------------------------------------------------------------------

def mesh_object(name, boxes, mats, col):
    me = bpy.data.meshes.new(name)
    bm = bmesh.new()
    uv = bm.loops.layers.uv.new("UVMap")
    for center, size, mi in boxes:
        add_box(bm, center, size, mi, uv)
    bm.to_mesh(me)
    bm.free()
    for m in mats:
        me.materials.append(m)
    ob = bpy.data.objects.new(name, me)
    col.objects.link(ob)
    return ob


def look(ob, eye, target):
    ob.location = eye
    d = Vector(target) - Vector(eye)
    ob.rotation_mode = "QUATERNION"
    ob.rotation_quaternion = d.to_track_quat("-Z", "Y")


def room():
    s = reset()
    col = s.collection
    tiles = checker("room_floor", (0.8, 0.8, 0.75), (0.35, 0.45, 0.6))
    floor_mat = material("FloorTiles", (1, 1, 1, 1), tiles)
    me = bpy.data.meshes.new("Floor")
    bm = bmesh.new()
    uv = bm.loops.layers.uv.new("UVMap")
    v = [bm.verts.new(p) for p in [(-400, -400, 0), (400, -400, 0), (400, 400, 0), (-400, 400, 0)]]
    f = bm.faces.new(v)
    for loop, c in zip(f.loops, [(0, 0), (4, 0), (4, 4), (0, 4)]):
        loop[uv].uv = c
    bm.to_mesh(me)
    bm.free()
    me.materials.append(floor_mat)
    col.objects.link(bpy.data.objects.new("Floor", me))
    mesh_object("WallBack", [((0, 410, 150), (840, 20, 300), 0)],
                [material("Wall", (0.85, 0.75, 0.55, 1))], col)
    mesh_object("WallLeft", [((-410, 0, 150), (20, 800, 300), 0)],
                [material("WallSide", (0.6, 0.7, 0.55, 1))], col)
    crate = mesh_object("Crate", [((0, 0, 50), (100, 100, 100), 0)],
                        [material("CrateRed", (0.8, 0.1, 0.08, 1))], col)
    # Unreal's collision hull: drawn if it were imported (a grey box around the crate).
    hull = mesh_object("UCX_Crate", [((0, 0, 55), (116, 116, 110), 0)],
                       [material("Collision", (0.5, 0.5, 0.5, 1))], col)

    for name, eye, target in [("Front", (0, -700, 170), (0, 0, 60)),
                              ("Corner", (520, -520, 320), (0, 0, 40))]:
        cam = bpy.data.cameras.new(name)
        cam.lens = 35
        cam.sensor_width = 36
        cam.sensor_fit = "AUTO"
        cam.clip_start, cam.clip_end = 10, 10000
        ob = bpy.data.objects.new(name, cam)
        col.objects.link(ob)
        look(ob, eye, target)
    sun = bpy.data.lights.new("Sun", "SUN")
    ob = bpy.data.objects.new("Sun", sun)
    col.objects.link(ob)
    ob.location = (300, -300, 600)
    ob.rotation_mode = "XYZ"
    ob.rotation_euler = Euler((math.radians(40), 0, math.radians(30)))

    export_fbx(os.path.join(WORK, "ue_room.fbx"),
               object_types={"MESH", "CAMERA", "LIGHT", "EMPTY"})
    export_glb(os.path.join(WORK, "ue_room.glb"), export_cameras=True, export_lights=True)
    publish("ue_room.fbx")
    publish("ue_room.glb")


robot()
room()
shutil.rmtree(WORK, ignore_errors=True)
print("wrote", OUT)
