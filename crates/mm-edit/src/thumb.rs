//! Scene thumbnails as retail draws them (`SCEN::_UpdateThumbnail`, feature `render`).
//!
//! Retail draws the movie view at the scene's first frame into an 8-bit offscreen of the
//! stage size (544 × 306) in the screen palette (the studio palette with the
//! background's `GLCR` over it), then `GNV::CopyPixels` it into a 144 × 81 offscreen
//! whose colour table is the studio palette (`MVIE::PglclrThumbPalette`). That is a GDI
//! `StretchBlt` in `COLORONCOLOR` mode between two DIBs with different colour tables:
//! rows and columns are dropped, and each kept pixel is matched to the nearest studio
//! colour. The result becomes an `MBMP` with index 250 transparent (`kbTransparent`).
//!
//! Here the frame is drawn by [`FrameRenderer`] (faithful 8-bit, text boxes
//! approximated), sampled at the centre of each thumbnail pixel, and matched to the
//! studio palette (exact colours first, then the nearest by squared RGB distance).

use std::sync::Arc;

use mm_core::{Error, Result};
use mm_image::mbmp::{EncodeOptions, Mbmp};
use mm_image::{IndexedImage, Palette, RgbaImage};
use mm_movie::play::{Player, PlayerOptions};
use mm_movie::render::{FrameRenderer, RenderSettings};
use mm_movie::{FrameState, Movie};

use crate::{MovieDoc, SaveOptions, Thumb};

/// Thumbnail width (`kdxpThumbnail`).
pub const THUMB_WIDTH: u32 = 144;
/// Thumbnail height (`kdypThumbnail`).
pub const THUMB_HEIGHT: u32 = 81;
/// `(width, height)`.
pub const THUM_SIZE: (u32, u32) = (THUMB_WIDTH, THUMB_HEIGHT);
/// The transparent index of thumbnails (`kbTransparent`).
pub const THUMB_TRANSPARENT: u8 = 250;

/// The source pixel `COLORONCOLOR` keeps for destination pixel `d` when shrinking `src`
/// pixels to `dst`: the one under the destination pixel's centre.
pub fn shrink_source(d: u32, src: u32, dst: u32) -> u32 {
    let s = (u64::from(d) * 2 + 1) * u64::from(src) / (u64::from(dst) * 2);
    (s as u32).min(src.saturating_sub(1))
}

/// Match colours to a palette the way GDI's colour conversion does: an exact colour to
/// its first index, anything else to the nearest entry (squared RGB distance, first
/// index on ties).
pub struct ColorMatcher {
    colors: [[u8; 3]; 256],
    cache: std::collections::HashMap<[u8; 3], u8>,
}

impl ColorMatcher {
    pub fn new(palette: &Palette) -> Self {
        let mut cache = std::collections::HashMap::new();
        for (i, c) in palette.colors.iter().enumerate().rev() {
            cache.insert(*c, i as u8);
        }
        ColorMatcher {
            colors: palette.colors,
            cache,
        }
    }

    /// The palette index for `rgb`.
    pub fn index(&mut self, rgb: [u8; 3]) -> u8 {
        if let Some(i) = self.cache.get(&rgb) {
            return *i;
        }
        let d = |c: &[u8; 3]| {
            (0..3)
                .map(|k| {
                    let v = i32::from(c[k]) - i32::from(rgb[k]);
                    v * v
                })
                .sum::<i32>()
        };
        let best = (0..256usize)
            .min_by_key(|&i| (d(&self.colors[i]), i))
            .unwrap_or(0) as u8;
        self.cache.insert(rgb, best);
        best
    }
}

/// Reduce a stage picture to the 144 × 81 thumbnail pixels in the studio palette.
pub fn reduce(stage: &RgbaImage) -> IndexedImage {
    let mut m = ColorMatcher::new(&Palette::studio());
    let (sw, sh) = (stage.width.max(1), stage.height.max(1));
    let mut pixels = Vec::with_capacity((THUMB_WIDTH * THUMB_HEIGHT) as usize);
    for y in 0..THUMB_HEIGHT {
        let sy = shrink_source(y, sh, THUMB_HEIGHT);
        for x in 0..THUMB_WIDTH {
            let sx = shrink_source(x, sw, THUMB_WIDTH);
            let i = ((sy * stage.width + sx) * 4) as usize;
            let px = stage
                .rgba
                .get(i..i + 3)
                .map_or([0; 3], |p| [p[0], p[1], p[2]]);
            pixels.push(m.index(px));
        }
    }
    IndexedImage::from_pixels(THUMB_WIDTH, THUMB_HEIGHT, pixels)
        .expect("thumbnail size is fixed")
        .with_color_key(THUMB_TRANSPARENT)
}

/// The `MBMP` of thumbnail pixels (`MBMP::PmbmpNew(..., kbTransparent)`), as stored in a
/// `THUM` chunk.
pub fn encode_thumbnail(pixels: &IndexedImage) -> Result<Vec<u8>> {
    Ok(Mbmp::from_image(pixels, EncodeOptions::default())?.to_bytes())
}

/// Draws the first frame of scenes of a loaded movie.
pub struct ThumbnailRenderer {
    player: Player,
    renderer: FrameRenderer,
}

impl ThumbnailRenderer {
    pub fn new(movie: Arc<Movie>) -> Result<Self> {
        let settings = RenderSettings::default();
        Ok(ThumbnailRenderer {
            player: Player::new(movie.clone(), PlayerOptions::default()),
            renderer: FrameRenderer::new(movie, settings)?,
        })
    }

    /// The frame state of the scene's first frame.
    pub fn first_frame(&mut self, scene: usize) -> Result<FrameState> {
        let first = self
            .player
            .movie()
            .data
            .scenes
            .get(scene)
            .ok_or_else(|| Error::not_found(format!("scene {scene}")))?
            .first_frame;
        self.player
            .seek(scene, first)
            .filter(|f| f.scene == scene)
            .ok_or_else(|| Error::invalid(format!("scene {scene} has no picture")))
    }

    /// The stage picture of the scene's first frame (544 × 306).
    pub fn stage(&mut self, scene: usize) -> Result<RgbaImage> {
        let f = self.first_frame(scene)?;
        Ok(self.renderer.render(&f))
    }

    /// The scene's thumbnail `MBMP`.
    pub fn thumbnail(&mut self, scene: usize) -> Result<Vec<u8>> {
        encode_thumbnail(&reduce(&self.stage(scene)?))
    }
}

/// A copy of `doc` whose changed scenes have new thumbnails, as retail draws one each
/// time it writes a scene of a changed movie (`SCEN::FWrite` → `_UpdateThumbnail`),
/// and the reasons any changed scene was not redrawn.
///
/// The document is played from its saved form ([`MovieDoc::to_bytes`] →
/// [`Movie::load_bytes`]). A scene keeps the thumbnail it has (and the reason is
/// returned) when it has no background, when the content it shows can't be fully
/// resolved (its background, an actor's template or a material is missing, or playing
/// it warns about anything but sounds), or when its first frame can't be drawn. A scene
/// without any thumbnail is saved with a blank one ([`crate::blank_thumbnail`]).
pub fn redraw_thumbnails(
    doc: &MovieDoc,
    lib: &mm_content::Library,
) -> Result<(MovieDoc, Vec<String>)> {
    let mut out = doc.clone();
    let mut warnings = Vec::new();
    let dirty: Vec<usize> = (0..doc.scene_count())
        .filter(|&i| doc.scene(i).is_some_and(|s| s.is_dirty()))
        .collect();
    if dirty.is_empty() {
        return Ok((out, warnings));
    }
    let bytes = doc.to_bytes(&SaveOptions::default())?;
    let movie = Arc::new(Movie::load_bytes(lib, bytes)?);
    let mut r = ThumbnailRenderer::new(movie.clone())?;
    let keep = |i: usize, why: &str| format!("scene {i}: thumbnail not redrawn: {why}");
    for i in dirty {
        if doc.scene(i).is_some_and(|s| s.background().is_none()) {
            warnings.push(keep(i, "no background"));
            continue;
        }
        let prefix = format!("scene {i}: ");
        let mut missing: Vec<String> = movie
            .warnings
            .iter()
            .filter(|w| w.starts_with(&prefix) && !w[prefix.len()..].starts_with("sound "))
            .map(|w| w[prefix.len()..].to_string())
            .collect();
        if let Some(ls) = movie.scenes.get(i) {
            if ls.background.is_none() && missing.is_empty() {
                missing.push("the background is missing".into());
            }
            if ls.bodies.iter().any(Option::is_none) && missing.is_empty() {
                missing.push("an actor's template is missing".into());
            }
        }
        if !missing.is_empty() {
            warnings.push(keep(
                i,
                &format!("content missing ({})", missing.join("; ")),
            ));
            continue;
        }
        // a fresh player, so that its warnings are this scene's
        r.player = Player::new(movie.clone(), PlayerOptions::default());
        match r.thumbnail(i) {
            Ok(mbmp) => {
                let played: Vec<&str> = r
                    .player
                    .warnings()
                    .iter()
                    .filter(|w| !w.contains(" sound "))
                    .map(String::as_str)
                    .collect();
                if played.is_empty() {
                    out.set_thumbnail(i, Thumb::Fresh(mbmp))?;
                } else {
                    warnings.push(keep(i, &format!("content missing ({})", played.join("; "))));
                }
            }
            Err(e) => warnings.push(keep(i, &e.to_string())),
        }
    }
    Ok((out, warnings))
}
