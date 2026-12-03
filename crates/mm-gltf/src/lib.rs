//! 3D Movie Maker actors and props to and from glTF 2.0, and content packs.
//!
//! * [`import`] — a glTF 2.0 file (`.glb`, or `.gltf` with its resources) as an actor or
//!   prop template ([`mm_model::NewTemplate`]): nodes with meshes become body parts,
//!   animations become actions sampled at the cel rate, materials become palette ramps or
//!   quantised textures, `KHR_materials_variants` become costumes.
//! * [`fbx`] — FBX (Unreal Engine's and Blender's export format, binary or ASCII) read
//!   into the same glTF document the importers take, so [`import()`] and
//!   [`import_room()`] accept `.fbx` too (told by the bytes).
//! * [`export`] — the inverse: a whole template (hierarchy, actions, costumes) as `.glb`.
//! * [`pack`] — content packs: a product directory with a `.3cn` content file, a `.3th`
//!   thumbnail file and a `products.tsv` registration, laid out like a retail add-on, that
//!   our library loads (`MM_EXTRA_CONTENT`, `--content`) and retail 3D Movie Maker can be
//!   pointed at with a `.reg` snippet.
//!
//! See `docs/import.md`.

#![forbid(unsafe_code)]

pub mod export;
pub mod fbx;
pub mod glb;
pub mod import;
pub mod pack;
pub mod quant;
pub mod render;
pub mod room;
pub mod xf;

pub use export::export_template;
pub use import::{ImportOptions, Imported, Kind, import};
pub use pack::Pack;
pub use room::{ImportedRoom, RoomOptions, import_room};

/// 3D Movie Maker plays one cel per frame at 6 frames a second.
pub const CELS_PER_SECOND: f64 = 6.0;

/// 3DMM units per metre in our glTF files (and the importer's default): a retail actor
/// stands 15–19 units tall, a person 1.5–1.9 m.
pub const UNITS_PER_METRE: f64 = 10.0;

/// The `extras` keys (flat, so that Blender shows and keeps them as custom properties).
pub mod keys {
    /// `asset.extras`: 3DMM units per glTF metre.
    pub const UNITS: &str = "3dmm_units_per_meter";
    /// Root node: the template's name.
    pub const NAME: &str = "3dmm_name";
    /// Root node: `"actor"` or `"prop"`.
    pub const KIND: &str = "3dmm_kind";
    /// Root node: rest angles `[xa, ya, za]` (`br_angle`, a turn is 65536).
    pub const REST: &str = "3dmm_rest";
    /// Root node: `grftmpl`.
    pub const TEMPLATE_FLAGS: &str = "3dmm_template_flags";
    /// Body part node: its index (orders the parts; marks a part without a mesh).
    pub const PART: &str = "3dmm_part";
    /// Body part node: its body part set (costumes change a set at a time).
    pub const SET: &str = "3dmm_set";
    /// Child of a part: one of the part's models (`chidModl`), shown while its scale is
    /// not 0.
    pub const MODEL: &str = "3dmm_model";
    /// Child of a part: the accessory model of costume choice N of the part's set.
    pub const COSTUME: &str = "3dmm_costume";
    /// Part without a mesh of its own: the glTF material of each choice of its body part
    /// set (`[choice 0, choice 1, …]`), the material its `CMTL` slots hold.
    pub const COSTUME_MATERIALS: &str = "3dmm_costume_materials";
    /// Material: the `MTRLF` `[brc, ka, kd, ks, bIndexBase, cIndexRange, rPower]`.
    pub const MTRL: &str = "3dmm_mtrl";
    /// Material: the full `TXXF` (rows of a `br_matrix23`) when it rotates.
    pub const TXXF: &str = "3dmm_txxf";
    /// Material: BRender's default material (no `MTRL`).
    pub const DEFAULT_MATERIAL: &str = "3dmm_default_material";
    /// Animation: `grfactn`.
    pub const ACTION_FLAGS: &str = "3dmm_flags";
    /// Animation: `CEL.dwr` of every cel (16.16 integers).
    pub const DWR: &str = "3dmm_dwr";
    /// Animation: the number of cels.
    pub const CELS: &str = "3dmm_cels";
}

/// A name read from a file, as 3D Movie Maker can store it: control characters (NUL
/// among them, which its strings cannot hold) dropped, surrounding space trimmed.
pub(crate) fn clean_name(name: &str) -> String {
    name.chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .to_string()
}

/// The name of the material variant for body part set `set` wearing choice `choice`.
pub fn variant_name(set: usize, choice: usize) -> String {
    format!("set {set} costume {choice}")
}

/// [`variant_name`]'s `(set, choice)`.
pub fn parse_variant_name(name: &str) -> Option<(usize, usize)> {
    let rest = name.trim().strip_prefix("set ")?;
    let (s, c) = rest.split_once(" costume ")?;
    Some((s.trim().parse().ok()?, c.trim().parse().ok()?))
}

#[cfg(test)]
mod tests {
    #[test]
    fn variant_names() {
        assert_eq!(
            super::parse_variant_name(&super::variant_name(3, 12)),
            Some((3, 12))
        );
        assert_eq!(super::parse_variant_name("Red shirt"), None);
    }
}
