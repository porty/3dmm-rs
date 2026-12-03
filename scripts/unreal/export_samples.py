"""Export Unreal Engine sample assets as FBX and glTF for checking 3dmm-rs's importers
against real Unreal output. Run by scripts/unreal/export_samples.sh, headless:

    UnrealEditor-Cmd PROJECT.uproject -run=pythonscript -script=export_samples.py -RenderOffScreen ...

with the environment variable MM_UE_OUT naming the output directory. It exports:

* the UE5 mannequins (SKM_Manny_Simple, SKM_Quinn_Simple), FBX and glTF;
* animation sequences (MM_Idle, MF_Unarmed_Walk_Fwd, MF_Unarmed_Jog_Fwd), FBX (one
  file per sequence, as Unreal exports them) and glTF;
* LevelPrototyping static meshes (SM_ChamferCube, SM_Ramp, SM_Cylinder), FBX and glTF;
* a small level built here (floor, walls, a crate and its UCX_ collision, two cameras,
  a point light), FBX (File > Export All) and glTF.

The outputs are Epic's content under the Unreal Engine EULA: they stay in target/ and
are never committed.
"""

import json
import os
import struct

import unreal

OUT = os.environ["MM_UE_OUT"]
os.makedirs(OUT, exist_ok=True)


def log(msg):
    unreal.log("MMEXPORT " + msg)


def load(path):
    a = unreal.EditorAssetLibrary.load_asset(path)
    if a is None:
        log("missing " + path)
    return a


def fbx_options():
    o = unreal.FbxExportOption()
    o.fbx_export_compatibility = unreal.FbxExportCompatibility.FBX_2020
    o.ascii = False
    o.force_front_x_axis = False
    o.vertex_color = True
    o.level_of_detail = True
    o.collision = True
    o.export_morph_targets = True
    o.export_preview_mesh = False
    o.map_skeletal_motion_to_root = False
    o.export_local_time = True
    # Material baking renders the mesh, which a headless editor cannot.
    try:
        o.bake_material_inputs = unreal.FbxMaterialBakeMode.DISABLED
    except Exception:  # noqa: BLE001 (older engines lack it)
        pass
    return o


def export_fbx(obj, exporter, name, options=None, selected=False):
    task = unreal.AssetExportTask()
    task.object = obj
    task.filename = os.path.join(OUT, name)
    task.exporter = exporter
    task.automated = True
    task.prompt = False
    task.replace_identical = True
    task.selected = selected
    task.options = options or fbx_options()
    ok = unreal.Exporter.run_asset_export_task(task)
    for e in task.errors or []:
        log("error " + str(e))
    log(("wrote " if ok else "FAILED ") + name)


def export_gltf(obj, name, actors=None):
    o = unreal.GLTFExportOptions()
    o.export_uniform_scale = 0.01  # cm to m, the exporter's default
    try:
        o.bake_material_inputs = unreal.GLTFMaterialBakeMode.DISABLED
    except Exception:  # noqa: BLE001 (older enum names)
        pass
    path = os.path.join(OUT, name)
    try:
        if actors is None:
            r = unreal.GLTFExporter.export_to_gltf(obj, path, o, set())
        else:
            r = unreal.GLTFExporter.export_to_gltf(obj, path, o, set(actors))
        log(("wrote " if r else "FAILED ") + name + " " + str(r))
    except Exception as e:  # noqa: BLE001
        log("FAILED " + name + " " + repr(e))


# --- Skeletal mesh and animation sequences ---------------------------------------------

for mesh_name in ["SKM_Manny_Simple", "SKM_Quinn_Simple"]:
    mesh = load("/Game/Characters/Mannequins/Meshes/" + mesh_name)
    if mesh:
        export_fbx(mesh, unreal.SkeletalMeshExporterFBX(), mesh_name + ".fbx")
        export_gltf(mesh, mesh_name + ".glb")

ANIMS = [
    "/Game/Characters/Mannequins/Anims/Unarmed/MM_Idle",
    "/Game/Characters/Mannequins/Anims/Unarmed/Walk/MF_Unarmed_Walk_Fwd",
    "/Game/Characters/Mannequins/Anims/Unarmed/Jog/MF_Unarmed_Jog_Fwd",
]
for path in ANIMS:
    seq = load(path)
    if not seq:
        continue
    name = path.rsplit("/", 1)[1]
    export_fbx(seq, unreal.AnimSequenceExporterFBX(), name + ".fbx")
    # The sequence with its preview mesh: one file a mesh and its motion.
    o = fbx_options()
    o.export_preview_mesh = True
    export_fbx(seq, unreal.AnimSequenceExporterFBX(), name + "_with_mesh.fbx", o)
    export_gltf(seq, name + ".glb")
    # The preview mesh, which the glTF and "with mesh" exports hold, as its glTF names
    # it: NAME.mesh.
    try:
        with open(os.path.join(OUT, name + ".glb"), "rb") as f:
            glb = f.read()
        n = struct.unpack_from("<I", glb, 12)[0]
        mesh = json.loads(glb[20 : 20 + n])["meshes"][0]["name"]
        with open(os.path.join(OUT, name + ".mesh"), "w") as f:
            f.write(mesh)
        log("preview mesh of %s: %s" % (name, mesh))
    except Exception as e:  # noqa: BLE001
        log("FAILED preview mesh of %s: %r" % (name, e))

# --- Static meshes ---------------------------------------------------------------------

STATIC = ["SM_ChamferCube", "SM_Ramp", "SM_Cylinder", "SM_Cube", "SM_Plane"]
static = {}
for n in STATIC:
    m = load("/Game/LevelPrototyping/Meshes/" + n)
    if not m:
        continue
    static[n] = m
    export_fbx(m, unreal.StaticMeshExporterFBX(), n + ".fbx")
    export_gltf(m, n + ".glb")

# --- A level -----------------------------------------------------------------------------

les = unreal.get_editor_subsystem(unreal.LevelEditorSubsystem)
eas = unreal.get_editor_subsystem(unreal.EditorActorSubsystem)
if les.new_level("/Game/MMRoom"):
    world = unreal.get_editor_subsystem(unreal.UnrealEditorSubsystem).get_editor_world()
    spawned = []

    def mesh_actor(mesh, label, loc, scale, rot=(0.0, 0.0, 0.0)):
        a = eas.spawn_actor_from_object(
            static[mesh], unreal.Vector(*loc), unreal.Rotator(*rot)
        )
        a.set_actor_label(label)
        a.set_actor_scale3d(unreal.Vector(*scale))
        spawned.append(a)
        return a

    # SM_Plane and SM_Cube are 100 cm across; a 10 m by 8 m floor, 3 m walls.
    mesh_actor("SM_Plane", "Floor", (0, 0, 0), (10, 8, 1))
    mesh_actor("SM_Cube", "WallBack", (500, 0, 0), (0.2, 8, 3))
    mesh_actor("SM_Cube", "WallLeft", (0, -400, 0), (10, 0.2, 3))
    mesh_actor("SM_ChamferCube", "Crate", (100, 100, 0), (1, 1, 1), (0, 0, 30))
    for label, loc, rot in [
        # Rotator(roll, pitch, yaw)
        ("Front", (-700, 0, 170), (0, -8, 0)),
        ("Corner", (-500, 350, 250), (0, -15, -35)),
    ]:
        c = eas.spawn_actor_from_class(
            unreal.CameraActor, unreal.Vector(*loc), unreal.Rotator(*rot)
        )
        c.set_actor_label(label)
        cc = c.get_component_by_class(unreal.CameraComponent)
        cc.set_editor_property("field_of_view", 60.0)
        cc.set_editor_property("aspect_ratio", 16.0 / 9.0)
        spawned.append(c)
    light = eas.spawn_actor_from_class(
        unreal.PointLight, unreal.Vector(0, 0, 280), unreal.Rotator(0, 0, 0)
    )
    light.set_actor_label("Lamp")
    spawned.append(light)
    log("level actors: " + ", ".join(a.get_actor_label() for a in spawned))

    eas.set_selected_level_actors([])
    export_fbx(world, unreal.LevelExporterFBX(), "MMRoom.fbx")
    export_gltf(world, "MMRoom.glb")
else:
    log("FAILED new_level")

log("done")

# Run as -ExecutePythonScript in the (windowless) editor: leave when done.
if os.environ.get("MM_UE_QUIT"):
    unreal.SystemLibrary.quit_editor()
