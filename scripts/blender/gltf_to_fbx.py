"""Import glTF files into Blender and export each as FBX with Unreal's settings (the
ones scripts/blender/unreal_fixtures.py uses): Forward X, Up Z, Apply Unit, no leaf
bones, custom properties kept, textures embedded. Like Unreal, it writes the mesh to
one file and each animation to a file of its own:

    blender -b --factory-startup --python scripts/blender/gltf_to_fbx.py -- IN.glb OUT.fbx [IN OUT ...]

writes OUT.fbx (no animation) and OUT.anims/NNN.fbx, one per animation in order, its
stack named after the animation; import them with `mmactor import OUT.fbx --anim ...`.
It also writes OUT.blender.glb, Blender's own glTF export of the same scene, which the
FBX must import the same as.

Why not one file with "All Actions": Blender 4.4+ keeps a glTF animation that moves
several objects as one action with a slot per object, and the FBX exporter's All
Actions mode gives each object the first slot its curves fit, so with several animated
objects (3D Movie Maker's body parts are objects, not bones) every object gets the
first one's motion. Here each object is given its own slot before baking.

Used by the FBX retail round trip (crates/mm-gltf/tests/round_trip.rs, MM_BLENDER):
shipped templates exported by `mmactor export --template`, brought through Blender as
an artist would, and imported back from FBX.
"""

import os
import shutil
import sys
import tempfile

import bpy


def floats_for_int_vectors():
    """Blender's FBX exporter writes a 3-element custom property as a vector of doubles
    and asserts if its elements are integers (3dmm_rest is [xa, ya, za]); store such
    properties as floats, which the importer reads back the same."""
    for coll in (bpy.data.objects, bpy.data.materials, bpy.data.meshes, bpy.data.armatures):
        for idb in coll:
            holders = [idb]
            if isinstance(idb, bpy.types.Armature):
                holders += list(idb.bones)
            if isinstance(idb, bpy.types.Object) and idb.pose:
                holders += list(idb.pose.bones)
            for h in holders:
                for k in list(h.keys()):
                    v = h[k]
                    lst = getattr(v, "to_list", lambda: None)()
                    if lst and len(lst) == 3 and all(isinstance(x, int) for x in lst):
                        h[k] = [float(x) for x in lst]


def texture_mappings():
    """Blender's FBX exporter writes a texture's Mapping node inputs as they are, and FBX
    (like Blender's FBX importer) reads them as the inverse, "Texture", mapping. The glTF
    importer makes "Point" mappings (uv' = T + R(phi) S uv): turn each into the
    "Texture" one that maps the same, uv' = S'^-1 R(-phi') (uv - T'), with S' = 1/S,
    phi' = -phi and T' = -S^-1 R(-phi) T (exact with a uniform scale or no rotation,
    which is all KHR_texture_transform from 3D Movie Maker holds)."""
    import math

    for mat in bpy.data.materials:
        if not mat.node_tree:
            continue
        for node in mat.node_tree.nodes:
            if node.type != "MAPPING" or node.vector_type != "POINT":
                continue
            loc = node.inputs["Location"].default_value
            rot = node.inputs["Rotation"].default_value
            sc = node.inputs["Scale"].default_value
            sx, sy = sc[0] or 1.0, sc[1] or 1.0
            phi = rot[2]
            c, s = math.cos(-phi), math.sin(-phi)
            tx, ty = loc[0], loc[1]
            # R(-phi) T, then S^-1, negated.
            rx, ry = c * tx - s * ty, s * tx + c * ty
            node.vector_type = "TEXTURE"
            node.inputs["Location"].default_value = (-rx / sx, -ry / sy, loc[2])
            node.inputs["Rotation"].default_value = (rot[0], rot[1], -phi)
            node.inputs["Scale"].default_value = (1.0 / sx, 1.0 / sy, sc[2])


COMMON = dict(
    global_scale=1.0,
    apply_unit_scale=True,
    apply_scale_options="FBX_SCALE_NONE",
    axis_forward="X",
    axis_up="Z",
    add_leaf_bones=False,
    use_custom_props=True,
    mesh_smooth_type="FACE",
    path_mode="COPY",
    embed_textures=True,
    use_metadata=False,
)


def export(dst, **kw):
    # Through a temporary directory: the file records no local path of ours.
    work = tempfile.mkdtemp(prefix="fbx-rt-")
    out = os.path.join(work, os.path.basename(dst))
    bpy.ops.export_scene.fbx(filepath=out, **COMMON, **kw)
    shutil.move(out, dst)
    shutil.rmtree(work, ignore_errors=True)


def animations():
    """Animation names in the glTF's order (the importer makes an NLA track per
    animation on each object it moves, in reverse)."""
    names = []
    for ob in bpy.data.objects:
        ad = ob.animation_data
        if ad:
            for tr in reversed(ad.nla_tracks):
                for st in tr.strips:
                    if st.action and st.action.name not in names:
                        names.append(st.action.name)
    return names


args = sys.argv[sys.argv.index("--") + 1:]
for src, dst in zip(args[0::2], args[1::2]):
    dst = os.path.abspath(dst)
    bpy.ops.wm.read_factory_settings(use_empty=True)
    scene = bpy.context.scene
    scene.render.fps = 24
    bpy.ops.import_scene.gltf(filepath=os.path.abspath(src))
    floats_for_int_vectors()
    bpy.ops.export_scene.gltf(
        filepath=os.path.splitext(dst)[0] + ".blender.glb",
        export_format="GLB",
        export_extras=True,
        export_animation_mode="ACTIONS",
        export_force_sampling=True,
    )
    texture_mappings()
    names = animations()
    animated = [ob for ob in bpy.data.objects if ob.animation_data]
    for ob in animated:
        ob.animation_data.use_nla = False
        ob.animation_data.action = None
    export(dst, bake_anim=False)
    anim_dir = os.path.splitext(dst)[0] + ".anims"
    shutil.rmtree(anim_dir, ignore_errors=True)
    os.makedirs(anim_dir)
    for k, name in enumerate(names):
        act = bpy.data.actions[name]
        for ob in animated:
            slot = next((sl for sl in act.slots if sl.identifier == "OB" + ob.name), None)
            if slot is None:
                ob.animation_data.action = None
                continue
            ob.animation_data.action = act
            ob.animation_data.action_slot = slot
        start, end = act.frame_range
        scene.frame_start, scene.frame_end = int(round(start)), int(round(end))
        scene.name = name  # the stack's name
        export(
            os.path.join(anim_dir, "%03d.fbx" % k),
            bake_anim=True,
            bake_anim_use_all_bones=True,
            bake_anim_use_nla_strips=False,
            bake_anim_use_all_actions=False,
            bake_anim_force_startend_keying=True,
            bake_anim_simplify_factor=0.0,
        )
    print("wrote", dst, "and", len(names), "animations")
