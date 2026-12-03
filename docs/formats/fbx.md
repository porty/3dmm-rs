# FBX (as the importer reads it)

FBX is Autodesk's interchange format and the one Unreal Engine exports. `mm-gltf` reads it
for `mmactor import` and `mmbkgd import` (`crates/mm-gltf/src/fbx/`). It converts an FBX
into an in-memory glTF 2.0 document and passes that to the glTF importers, so both
formats share one mapping ([import.md](../import.md)). This page describes the file as the
reader sees it: what each part means, what is used and what is left out. There is no
public specification. The semantics below follow the FBX SDK's documented behaviour, and
they were checked against files from Blender 5.2 and Unreal Engine 5.8.4
([import.md, Unreal Engine](../import.md#unreal-engine)).

Code: `tree.rs` (records), `scene.rs` (objects, connections, properties, transforms,
curves), `convert.rs` (the glTF document).

## Records

A file is a tree of named records, each with a list of typed properties and children.

**Binary.** The file starts `Kaydara FBX Binary  \0\x1a\0`, then a `u32` version: 7100–7500
use 32-bit record headers, and 7500 and later use 64-bit ones. UE 5.8 writes 7700 (FBX
SDK 2020.2). A record header holds the end offset, the property count, the property
list's length and the name's length, followed by the name, the properties and the child
records. A null record closes the list. The scalar types are `C` (bool), `Y`, `I`, `L`,
`F`, `D`, `S` (string) and `R` (raw bytes). The arrays are `b`, `i`, `l`, `f`, `d`, each
with an element count, an encoding (0 raw, 1 zlib) and a byte length. Strings hold
`Name\0\x01Class`. Versions before 7100 are refused.

**ASCII.** `; FBX 7.x.x project file` then `Name: props {children}`. Arrays are written
as `*N { a: … }`, and names as `"Class::Name"`. Both forms parse to the same tree
(`tree::parse`), and `tree::write_binary` / `write_ascii` write it back (used by the tests
and fuzz seeds).

**Limits** (`tree::Limits`) are checked before allocating:
- 2 Mi records;
- 64 levels of nesting;
- 64 Mi elements per array;
- 768 MiB decoded in all.

A zlib array inflates into at most its declared size plus one byte, and must decode to
exactly that size, so a zip bomb fails after its first extra byte. Every offset and
length is checked against the file, and anything inconsistent is refused.

## Objects and connections

- **`Objects`** holds `Model` (a node: `Null`, `LimbNode`, `Mesh`, `Camera`, `Light`,
  `LodGroup`), `Geometry` (`Mesh`, `Shape`), `NodeAttribute`, `Material`, `Texture`,
  `Video`, `Deformer` (`Skin`, `Cluster`, `BlendShape`), `Pose` (`BindPose`) and the
  `AnimationStack`, `AnimationLayer`, `AnimationCurveNode` and `AnimationCurve` objects.
  Each object has an `i64` id.
- **`Connections`** link them. `C: "OO", child, parent` connects object to object, and
  `C: "OP", child, parent, "property"` connects an object to a parent's property (a
  texture to `DiffuseColor`, a curve node to `Lcl Rotation`, a curve to `d|X`). Parent 0
  is the scene root.
- **`Properties70`** records are `P: name, type, label, flags, values…`. Missing
  properties take their value from `Definitions` (the property templates per object
  class), then from the FBX SDK default. A `U` in the flags marks a user property:
  Blender's custom properties. These become glTF `extras`, so the `3dmm_*` keys work as
  in glTF.

## Space

`GlobalSettings` gives `UpAxis`/`UpAxisSign`, `FrontAxis`/`FrontAxisSign`,
`CoordAxis`/`CoordAxisSign` and `UnitScaleFactor` (centimetres per unit). The converter
maps up to glTF +Y, front to +Z and coord to +X, and scales to metres:
`M = A · UnitScaleFactor / 100`. Every node's local matrix is conjugated (`M⁻¹ · L · M`),
and geometry and inverse bind matrices are carried through `M`. A mirroring `A` (a
left-handed file) reverses the triangles' winding.

Common cases:
- Unreal writes Z up, −Y front, cm (`UpAxis 2`, `FrontAxis 1` sign −1, `CoordAxis 0`).
- Blender's Unreal-style export ("Forward X, Up Z") writes `UpAxis 2`, `FrontAxis 0`
  sign −1, `CoordAxis 1` sign −1.

## Transforms

A `Model`'s local matrix is the FBX SDK's chain, from `Lcl Translation`, `Lcl Rotation`,
`Lcl Scaling`, `RotationOffset`, `RotationPivot`, `PreRotation`, `PostRotation`,
`ScalingOffset` and `ScalingPivot`:

`T · Roff · Rp · Rpre · R · Rpost⁻¹ · Rp⁻¹ · Soff · Sp · S · Sp⁻¹`

Rotations are Euler angles in degrees. `RotationOrder` 0–5 (`eEulerXYZ` applies X
first) applies to `R`; `PreRotation` and `PostRotation` are always XYZ. `InheritType` 2
(`Rrs`) leaves out the parent's own scale. The other modes compose as full matrices, and
that is what Blender and Unreal write (1).

The geometric transform (`GeometricTranslation`, `GeometricRotation`, `GeometricScaling`)
applies to the node's own geometry only, so it is baked into the vertices.

## Geometry

A `Geometry::Mesh` record holds:
- `Vertices`, the control points;
- `PolygonVertexIndex`, where each polygon's last index is stored as `-(i + 1)`;
- layer elements: `LayerElementNormal`, `LayerElementUV`, `LayerElementMaterial`.

Each layer element has a `MappingInformationType` (`ByPolygonVertex`, `ByControlPoint`
or `ByVertice`, `ByPolygon`, `AllSame`) and a `ReferenceInformationType` (`Direct`,
`IndexToDirect`), and the reader handles every combination. Only the first UV set is used
(with a warning), and V is flipped for glTF. Polygons are triangulated by ear clipping, up
to 64 corners (larger ones are fanned). The clipping starts at the second corner, so a
convex quad splits along 0–2 as Blender's triangulation does. Corners are welded by
(control point, normal, UV, material), and a mesh with several materials becomes one
glTF primitive per material.

Blend shapes (`Shape`, `BlendShape`) and vertex colours are left out. LOD groups
(`LodGroup`, Unreal's `LOD0`…) keep their first child.

## Materials and textures

A `Material` (Phong or Lambert) gives:
- `DiffuseColor` × `DiffuseFactor` as the base colour. Unreal's procedural materials
  have no `DiffuseColor`, so they get the legacy `Diffuse`, 0.8 grey;
- opacity from `Opacity`, else `1 − TransparencyFactor` × the mean of
  `TransparentColor`.

A texture is taken from the `DiffuseColor` or `Diffuse` connection, or else from any
property whose name contains "basecolor". The image is the `Video`'s embedded `Content`.
Failing that, it is the file at `RelativeFilename` or `FileName`, read through the
importer's resolver: first the relative name, then the base name, both confined to the
FBX's own directory. An absolute path or `..` is never followed. PNG and JPEG pass
through; TGA and BMP are re-encoded as PNG. Images are deduplicated by content, up to
1,024 of them.

The texture's `Translation`, `Rotation` and `Scaling` become `KHR_texture_transform`.
FBX stores the transform the way Blender's Mapping node does (scale, then rotate, then
translate, in UV space with V up), with the scale inverted and the rotation negated. In
glTF's V-down space that is `uv' = R(−θ) · S · uv + (tx − sin θ · sv, 1 − ty − cos θ · sv)`,
with `S = 1/Scaling` and `θ = −Rotation.z`. The rotation is read in degrees, as FBX
defines it; Blender writes radians there (its importer reads them back the same way).
`UVSwap` is left out, with a warning. `WrapModeU`/`V` 1 is clamp.

## Skins

A `Deformer::Skin` on a geometry holds one `Deformer::Cluster` per bone, each with:
- the bone (its connected `Model`);
- `Indexes` and `Weights`, per control point;
- `Transform`, the mesh's matrix relative to the bone at bind time;
- `TransformLink`, the bone's world matrix at bind time.

The file's `Transform` is already the inverse bind matrix, i.e. mesh space to bone
space. (The FBX SDK's `GetTransformMatrix` returns `TransformLink · Transform`, the
mesh's world matrix.) When `Transform` is missing, the converter uses
`TransformLink⁻¹ · mesh world`, taking the mesh's world matrix from the `BindPose`, else
the rest pose. Control points no cluster weights follow the mesh's own node (an extra
joint with the identity). The eight largest weights per vertex are kept and normalised
(`JOINTS_0/1`, `WEIGHTS_0/1`).

A skinned mesh at the top level beside its skeleton, as Blender writes it, is moved under
the skeleton's top `Null` (the armature). The template then has one root, and is named
after it.

## Cameras and lights

An FBX camera looks down its local +X with +Y up, and a light shines down its local −Y.
The converter adds a child node turning each to glTF's −Z, named after the model, so the
room importer names views by the camera's node.

The vertical field of view depends on `ApertureMode`:

| `ApertureMode` | Field of view |
|---|---|
| 0 | `FieldOfViewX` and `FieldOfViewY` |
| 1 | `FieldOfView` across the width |
| 2 | `FieldOfView` up the height |
| 3 | `FocalLength` against `FilmWidth` and `FilmHeight` (inches) |

`GateFit` then fits the film gate to the picture's aspect (`AspectWidth`/`AspectHeight`,
else `FilmAspectRatio`). Unreal's files (`SceneInfo`'s `Original|ApplicationName` is
"Unreal Engine") use mode 3 with the focal length computed for the camera's *horizontal*
field of view against the film's height. The converter reads them that way: a 60°
Unreal camera at 16:9 becomes 60° across and 36° up, as in Unreal's glTF.

Lights:
- `LightType` 0 is point, 1 directional, 2 spot (`OuterAngle`, `InnerAngle`);
- area lights become point lights, and volume lights are left out;
- `Intensity` / 100 gives the brightness.

## Animation

An `AnimationStack` is one animation (an action). Its `AnimationLayer`s hold
`AnimationCurveNode`s (`T`, `R`, `S`) connected to a model's `Lcl Translation`,
`Lcl Rotation` or `Lcl Scaling`, and each curve node holds up to three
`AnimationCurve`s (`d|X`, `d|Y`, `d|Z`). An axis without a curve keeps the node's `d|…`
default or the model's rest value. Only the first layer that animates a property is
used, with a warning, because layers are not blended.

**Curves.** `KeyTime` is in ticks of 1/46,186,158,000 s, and `KeyValueFloat` holds the
values. `KeyAttrFlags`, `KeyAttrDataFloat` and `KeyAttrRefCount` are run-length encoded:
each flag/data entry covers that many consecutive keys. A key's interpolation comes from
its flags:
- `0x2` is constant (with `0x100`, it holds the next key's value);
- `0x4` is linear;
- `0x8` is cubic, a Bézier in time and value. The data's first two floats are the right
  slope and the next key's left slope. The third float packs two 16-bit weights (/9999),
  used when `0x0100_0000` or `0x0200_0000` marks them weighted; otherwise the weights
  are ⅓ (Hermite).

Unreal writes keys every 1/30 s with `0x2108`: cubic, auto tangents, time-independent,
with zero slopes in the data.

**Sampling.** Each stack is sampled at the importer's cel rate (6 a second) from
`LocalStart` to `LocalStop`. If those are missing, the `Reference` span is used, else
the keys' span. The resulting local matrices become glTF TRS keys (LINEAR), whose times
fall exactly on the importer's samples.

**Names.**
- **Object prefixes.** Blender names stacks `Object|Action`; the prefix is dropped.
- **Merging.** Stacks that share a name after that are merged into one animation, the
  first to animate a property winning. Blender's "All Actions" export writes one stack
  per object and action, each animating only its object.
- **"Unreal Take".** Unreal names every exported sequence's stack "Unreal Take". A file
  whose only stack has that name takes the file's name: the CLI passes file names
  (`mm_gltf::fbx::Named`).

**Other files.** Animation files (`import_with_animations`, `mmactor import --anim`)
hold the skeleton and one or more stacks. Their curves are matched to the mesh file's
models by name (the part after any `namespace:`), and models with no match are counted
in a warning.

## Converter budgets

Besides the record limits above, the converter checks these before allocating:

| Item | Maximum |
|---|---|
| Models | 65,536 |
| Polygon corners | 8 Mi |
| Welded vertices | 4 Mi |
| Animations, after merging | 256 |
| Stacks in a file | 16,384 |
| Keys | 4 Mi |
| Samples per animation | 3,601 (a warning cuts longer ones) |
| Sampled transforms (animated models × samples, all stacks) | 2 Mi |
| Images | 1,024 |

The glTF importer's own budgets apply after that ([import.md](../import.md#mapping)).
