//! FBX (Unreal Engine's and Blender's export format) → the glTF importers.
//!
//! An FBX file is read into a node tree ([`tree`]: binary 7.x with 32- or 64-bit
//! offsets and zlib arrays, or ASCII), its objects and connections are resolved
//! ([`scene`]), and the scene is converted into an in-memory glTF 2.0 document
//! ([`convert`]): metres, +Y up and +Z front (from `GlobalSettings`), node transforms
//! with their pivots and pre/post-rotations, triangulated meshes, skins (clusters as
//! joints with inverse bind matrices), materials and textures, cameras, lights and every
//! animation stack sampled at the cel rate. That document then goes through the glTF
//! actor importer ([`crate::import()`]) or room importer ([`crate::import_room()`]), so
//! both formats share body parts, actions, costumes, palette, budgets, rooms and depth.
//!
//! [`crate::import()`] and [`crate::import_room()`] take FBX directly (they look at the
//! bytes, not the file name); [`import_with_animations`] also takes FBX files holding
//! further animations of the same skeleton, as Unreal exports one animation sequence per
//! file. See `docs/import.md` ("Unreal Engine") and `docs/formats/fbx.md`.

pub mod convert;
pub mod scene;
pub mod tree;

pub use convert::{ConvertOptions, Converted, Named, UNREAL_TAKE, convert, is_unreal_helper};
pub use tree::{Limits, is_fbx};

use mm_core::Result;

use crate::import::{ImportOptions, Imported, Resolver};
use crate::room::{ImportedRoom, RoomOptions};

/// Convert, then import as an actor or prop: `main` with the animations of the files in
/// `animations` (each [`Named`] by its file name, which names a sequence Unreal exported
/// as "Unreal Take").
pub fn import_with_animations(
    main: Named<'_>,
    animations: &[Named<'_>],
    resolve: Option<Resolver<'_>>,
    opts: &ImportOptions,
) -> Result<Imported> {
    if main.data.len() > crate::import::MAX_INPUT
        || animations
            .iter()
            .any(|a| a.data.len() > crate::import::MAX_INPUT)
    {
        return Err(mm_core::Error::too_large("FBX file larger than 512 MiB"));
    }
    let c = convert(
        main,
        animations,
        resolve,
        &ConvertOptions {
            fps: opts.fps,
            keep_helpers: opts.keep_helpers,
            ..ConvertOptions::default()
        },
    )?;
    let mut imp = crate::import::import_gltf(&c.glb, None, opts)?;
    let mut w = c.warnings;
    w.append(&mut imp.warnings);
    imp.warnings = w;
    Ok(imp)
}

/// Convert, then import as a room.
pub(crate) fn import_room(
    data: &[u8],
    resolve: Option<Resolver<'_>>,
    opts: &RoomOptions,
) -> Result<ImportedRoom> {
    if data.len() > crate::import::MAX_INPUT {
        return Err(mm_core::Error::too_large("FBX file larger than 512 MiB"));
    }
    let c = convert(
        Named { name: "", data },
        &[],
        resolve,
        &ConvertOptions {
            keep_helpers: opts.keep_helpers,
            ..ConvertOptions::default()
        },
    )?;
    let mut room = crate::room::import_room_gltf(&c.glb, None, opts)?;
    let mut w = c.warnings;
    w.append(&mut room.warnings);
    room.warnings = w;
    Ok(room)
}
