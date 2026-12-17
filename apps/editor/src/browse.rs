//! The content browsers' items: backgrounds (`BKTH`), their camera views (`CATH`), actors
//! (`TMTH`) and props (`PRTH`), generic materials (`MTTH`), with the pictures of the `.3th`
//! thumbnail files, and the library's sounds by class (`SFTH`, `SMTH`, `SVTH`, named), as
//! the Studio's browsers show them (`SRC/STUDIO/BRWD.CPP`: `BRWB`, `BRWC`, `BRWP`, `BRWM`).

use std::cell::RefCell;
use std::collections::HashMap;

use mm_content::{EntryKind, Library, Tfc, Thumbnail};
use mm_core::{ChunkTag, Tag};
use mm_gui::Image;
use mm_image::{Mbmp, Palette};
use mm_movie::file::SoundType;

const BKGD: ChunkTag = ChunkTag::new(b"BKGD");
const TMPL: ChunkTag = ChunkTag::new(b"TMPL");
const CAM: ChunkTag = ChunkTag::new(b"CAM ");
const MTRL: ChunkTag = ChunkTag::new(b"MTRL");
const MSND: ChunkTag = ChunkTag::new(b"MSND");

/// A generic material (`mtrl.3th`), for the costume tool.
pub struct MaterialItem {
    pub tag: Tag,
    pub image: Option<Image>,
}

/// A library sound (`sound.3th`): its name and class.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SoundItem {
    pub tag: Tag,
    pub name: String,
    /// Effect (`SFTH`), music (`SMTH`) or speech (`SVTH`).
    pub class: SoundType,
}

/// A background of the browser.
pub struct BackgroundItem {
    pub tag: Tag,
    pub name: String,
    pub image: Option<Image>,
}

/// A camera view of a background (`CATH`, a child of its `BKTH`).
pub struct CameraItem {
    /// The camera index (the `CAM` chid).
    pub index: usize,
    pub image: Option<Image>,
}

/// An actor or prop of the browser.
pub struct TemplateItem {
    pub tag: Tag,
    pub name: String,
    pub prop: bool,
    pub image: Option<Image>,
}

/// What is known of a sound's length.
#[derive(Clone, Copy)]
enum Length {
    /// Read: milliseconds, or that its data doesn't say.
    Read(Option<f64>),
    /// It couldn't be read (a disc or drive gone for a moment, perhaps): not tried again
    /// before this clock time.
    Failed { until: f64 },
}

/// How long (seconds) after a sound couldn't be read it is tried again, at the earliest.
const RETRY_S: f64 = 5.0;

/// The browsable content of a library.
#[derive(Default)]
pub struct Catalog {
    pub backgrounds: Vec<BackgroundItem>,
    pub templates: Vec<TemplateItem>,
    pub materials: Vec<MaterialItem>,
    /// Library sounds by name, within each class.
    pub sounds: Vec<SoundItem>,
    /// The library sounds' lengths, read when first shown. Kept here
    /// because the catalog is made again whenever the content changes (another library, an
    /// edition, a pack, a movie's expansions), so a length never outlives its sound.
    lengths: RefCell<HashMap<Tag, Length>>,
    /// Camera thumbnails by background, made when first asked for.
    cameras: HashMap<Tag, Vec<CameraItem>>,
}

/// The picture of a thumbnail (its `GOKD`'s first `MBMP`), in the studio palette.
pub fn thumbnail_image(lib: &Library, th: &Thumbnail) -> Option<Image> {
    let id = th.image?;
    let file = lib.file(th.sid, &th.file_name).ok()?;
    let data = file.data_of(id.tag, id.number).ok()?;
    let img = Mbmp::parse(&data).ok()?.to_image();
    let rgba = img.to_rgba_image(&Palette::studio());
    Image::from_rgba(rgba.width, rgba.height, rgba.rgba)
}

/// Read a sound of the library, once: `f` gets what its `MSND` says and its data (`None`:
/// a sound without any). An error if it, or its data, can't be read.
pub fn library_sound<T>(
    lib: &Library,
    tag: &Tag,
    f: impl FnOnce(&mm_movie::SoundInfo, Option<&[u8]>) -> T,
) -> Result<T, String> {
    let r = lib
        .resolve(tag)
        .map_err(|e| e.to_string())?
        .ok_or("it is not in the content")?;
    let c = r.chunk().ok_or("it is not in the content")?;
    let (info, data) = mm_movie::SoundInfo::read(&r.file, c).map_err(|e| e.to_string())?;
    if info.data.is_some() && data.is_none() {
        return Err("its data can't be read".into());
    }
    Ok(f(&info, data.as_deref()))
}

fn entry_name(lib: &Library, tag: &Tag) -> Option<String> {
    lib.entries()
        .iter()
        .find(|e| e.tag == *tag)
        .map(|e| e.name.trim().to_string())
        .filter(|n| !n.is_empty())
}

/// Browser names drop the content's suffixes ("MY-Street Background" → "MY-Street").
fn short_name(name: &str) -> String {
    name.trim_end_matches(" Background").trim().to_string()
}

impl Catalog {
    pub fn new(lib: &Library) -> Catalog {
        let mut c = Catalog::default();
        for th in lib.thumbnails() {
            let Tfc::Content { ctg, cno } = th.tfc else {
                continue;
            };
            let tag = Tag {
                sid: th.sid,
                ctg,
                cno,
            };
            if ctg == BKGD && th.id.tag == ChunkTag::new(b"BKTH") {
                let Some(name) = entry_name(lib, &tag) else {
                    continue;
                };
                c.backgrounds.push(BackgroundItem {
                    tag,
                    name: short_name(&name),
                    image: thumbnail_image(lib, th),
                });
            } else if ctg == TMPL
                && matches!(&th.id.tag.to_bytes(), b"TMTH" | b"PRTH")
                && let Some(e) = lib.entries().iter().find(|e| e.tag == tag)
                && matches!(e.kind, EntryKind::Actor | EntryKind::Prop)
            {
                c.templates.push(TemplateItem {
                    tag,
                    name: e.name.trim().to_string(),
                    prop: e.kind == EntryKind::Prop,
                    image: thumbnail_image(lib, th),
                });
            } else if ctg == MTRL && th.id.tag == ChunkTag::new(b"MTTH") {
                c.materials.push(MaterialItem {
                    tag,
                    image: thumbnail_image(lib, th),
                });
            } else if ctg == MSND {
                let class = match &th.id.tag.to_bytes() {
                    b"SFTH" => SoundType::Effect,
                    b"SMTH" => SoundType::Music,
                    b"SVTH" => SoundType::Speech,
                    _ => continue,
                };
                let name = th.name.trim();
                let name = if name.is_empty() {
                    entry_name(lib, &tag).unwrap_or_else(|| format!("sound {cno}"))
                } else {
                    name.to_string()
                };
                c.sounds.push(SoundItem { tag, name, class });
            }
        }
        if c.sounds.is_empty() {
            // No `sound.3th`: the sounds by their chunk names, classed by their type.
            for e in lib.entries_of(EntryKind::Sound) {
                let class = lib
                    .resolve(&e.tag)
                    .ok()
                    .flatten()
                    .and_then(|r| mm_movie::SoundInfo::from_chunk(&r.file, r.chunk()?).ok())
                    .map_or(SoundType::Effect, |i| i.sty);
                c.sounds.push(SoundItem {
                    tag: e.tag,
                    name: e.name.trim().to_string(),
                    class,
                });
            }
        }
        c.sounds.sort_by_key(|s| s.name.to_lowercase());
        // Content without thumbnails (a library without `.3th` files) is listed by name.
        if c.backgrounds.is_empty() {
            for e in lib.entries_of(EntryKind::Background) {
                c.backgrounds.push(BackgroundItem {
                    tag: e.tag,
                    name: short_name(&e.name),
                    image: None,
                });
            }
        }
        if c.templates.is_empty() {
            for e in lib.entries() {
                if matches!(e.kind, EntryKind::Actor | EntryKind::Prop) {
                    c.templates.push(TemplateItem {
                        tag: e.tag,
                        name: e.name.trim().to_string(),
                        prop: e.kind == EntryKind::Prop,
                        image: None,
                    });
                }
            }
        }
        // Actors first, then props, as the Studio's two browsers.
        c.templates.sort_by_key(|t| t.prop);
        c
    }

    /// The library sounds of a class, in name order.
    pub fn sounds_of(&self, class: SoundType) -> impl Iterator<Item = &SoundItem> {
        self.sounds.iter().filter(move |s| s.class == class)
    }

    /// The name of a library sound.
    pub fn sound_name(&self, tag: &Tag) -> Option<&str> {
        self.sounds
            .iter()
            .find(|s| s.tag == *tag)
            .map(|s| s.name.as_str())
    }

    /// The length of a library sound of `lib` (the library this catalog is of) in
    /// milliseconds, from its headers; kept, so drawing a list doesn't read it again. One
    /// that can't be read is tried again, but not at every drawing (`now`: the clock, in
    /// seconds).
    pub fn sound_ms(&self, lib: &Library, tag: &Tag, now: f64) -> Option<f64> {
        self.length(tag, now, || library_sound(lib, tag, |i, _| i.duration_ms))
    }

    fn length(
        &self,
        tag: &Tag,
        now: f64,
        read: impl FnOnce() -> Result<Option<f64>, String>,
    ) -> Option<f64> {
        match self.lengths.borrow().get(tag) {
            Some(Length::Read(ms)) => return *ms,
            Some(Length::Failed { until }) if now < *until => return None,
            _ => {}
        }
        let (length, ms) = match read() {
            Ok(ms) => (Length::Read(ms), ms),
            Err(_) => (
                Length::Failed {
                    until: now + RETRY_S,
                },
                None,
            ),
        };
        self.lengths.borrow_mut().insert(*tag, length);
        ms
    }

    /// The background browser item showing `tag`.
    pub fn background(&self, tag: &Tag) -> Option<&BackgroundItem> {
        self.backgrounds.iter().find(|b| b.tag == *tag)
    }

    /// The camera views of a background, with their thumbnails (`count` views when it
    /// has no `CATH` thumbnails).
    pub fn cameras(&mut self, lib: &Library, bkgd: &Tag, count: usize) -> &[CameraItem] {
        self.cameras.entry(*bkgd).or_insert_with(|| {
            let mut v: Vec<CameraItem> = lib
                .thumbnails()
                .iter()
                .filter(|th| th.parent_content == Some(*bkgd))
                .filter_map(|th| match th.tfc {
                    Tfc::Child { ctg, chid } if ctg == CAM => Some(CameraItem {
                        index: chid as usize,
                        image: thumbnail_image(lib, th),
                    }),
                    _ => None,
                })
                .filter(|c| c.index < count)
                .collect();
            v.sort_by_key(|c| c.index);
            v.dedup_by_key(|c| c.index);
            for i in 0..count {
                if !v.iter().any(|c| c.index == i) {
                    v.push(CameraItem {
                        index: i,
                        image: None,
                    });
                }
            }
            v.sort_by_key(|c| c.index);
            v
        })
    }

    /// The camera thumbnails already made for a background.
    pub fn cameras_of(&self, bkgd: &Tag) -> &[CameraItem] {
        self.cameras.get(bkgd).map_or(&[], Vec::as_slice)
    }

    /// The background has only its first `n` camera views from now on.
    #[cfg(test)]
    pub fn keep_cameras(&mut self, bkgd: &Tag, n: usize) {
        if let Some(c) = self.cameras.get_mut(bkgd) {
            c.truncate(n);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A length read is kept, also "unknown"; a failed read is tried again, later.
    #[test]
    fn lengths_are_kept_and_failures_tried_again() {
        let c = Catalog::default();
        let tag = |n| Tag {
            sid: 2,
            ctg: ChunkTag::new(b"MSND"),
            cno: mm_core::ChunkNumber(n),
        };
        let reads = std::cell::Cell::new(0);
        let get = |n, now, r: Result<Option<f64>, &str>| {
            c.length(&tag(n), now, || {
                reads.set(reads.get() + 1);
                r.map_err(str::to_string)
            })
        };
        assert_eq!(get(1, 0.0, Err("gone")), None);
        for i in 0..100 {
            assert_eq!(get(1, f64::from(i) * 0.04, Ok(Some(5.0))), None);
        }
        assert_eq!(reads.get(), 1, "not at every drawing");
        assert_eq!(get(1, 6.0, Err("still")), None);
        assert_eq!(get(1, 12.0, Ok(Some(5.0))), Some(5.0));
        assert_eq!(get(1, 99.0, Err("kept")), Some(5.0));
        assert_eq!(reads.get(), 3);
        assert_eq!(get(2, 0.0, Ok(None)), None);
        assert_eq!(get(2, 99.0, Ok(Some(1.0))), None);
        assert_eq!(reads.get(), 4);
    }

    #[test]
    fn names() {
        assert_eq!(short_name("MY-Street Background"), "MY-Street");
        assert_eq!(short_name("Space"), "Space");
    }

    /// Needs MM_CONTENT_DIR; skipped otherwise.
    #[test]
    fn catalog_of_the_content() {
        let Some(lib) = crate::tests::library() else {
            return;
        };
        let mut c = Catalog::new(lib);
        assert!(!c.backgrounds.is_empty() && !c.templates.is_empty());
        assert!(c.backgrounds.iter().all(|b| b.image.is_some()));
        assert!(c.templates.iter().any(|t| t.prop) && c.templates.iter().any(|t| !t.prop));
        let b = c.backgrounds[0].tag;
        let n = mm_edit::BackgroundInfo::from_library(lib, b)
            .unwrap()
            .cameras;
        let cams = c.cameras(lib, &b, n);
        assert_eq!(cams.len(), n);
        assert!(cams.iter().enumerate().all(|(i, c)| c.index == i));
        assert!(cams.iter().any(|c| c.image.is_some()));
        assert!(!c.materials.is_empty() && c.materials.iter().all(|m| m.image.is_some()));
        for class in [SoundType::Effect, SoundType::Music, SoundType::Speech] {
            assert!(c.sounds_of(class).count() > 0, "{class:?}");
        }
        assert!(c.sounds.iter().all(|s| !s.name.is_empty()));
    }

    /// A room imported into a pack (`mmbkgd import`) is in the scene browser with its
    /// thumbnail and a thumbnail per camera view. Needs MM_CONTENT_DIR; skipped otherwise.
    #[test]
    fn imported_room_in_the_browser() {
        let Some(mut lib) = crate::tests::library().cloned() else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let glb = std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../crates/mm-gltf/tests/fixtures/room.glb"),
        )
        .unwrap();
        let room = mm_gltf::import_room(
            &glb,
            None,
            &mm_gltf::RoomOptions {
                name: Some("Test Room".into()),
                ss: 1,
                ..mm_gltf::RoomOptions::default()
            },
        )
        .unwrap();
        let pack_dir = dir.path().join("Rooms");
        let mut pack =
            mm_gltf::Pack::open_or_create(&pack_dir, Some("Room Pack"), Some(347)).unwrap();
        pack.add_background(&room).unwrap();
        pack.save().unwrap();
        lib.add_dir(&pack_dir).unwrap();
        let mut c = Catalog::new(&lib);
        let b = c
            .backgrounds
            .iter()
            .find(|b| b.name == "Test Room")
            .expect("the room is listed");
        assert_eq!(b.tag.sid, 347);
        assert!(b.image.is_some());
        let tag = b.tag;
        let cams = c.cameras(&lib, &tag, 2);
        assert_eq!(cams.len(), 2);
        assert!(cams.iter().all(|c| c.image.is_some()));
    }
}
