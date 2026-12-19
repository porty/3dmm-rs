//! Sounds (editor milestone M5): scene sounds (`SCEN::FAddSndCore`, `RemSndCore`,
//! `SetSndVlmCore`), actor sounds (`ACTR::FSetSndCore`, `FDeleteSndCore`,
//! `FSetVlmSnd`, through the port in `mm_movie::play::actor`), and importing WAVE, MP3
//! and MIDI files as user sounds (`MVIE::FCopySndFileToMvie`, `MSND::FCopyWave`,
//! `MSND::FCopyMidi`).
//!
//! A sound is named by its `MSND` tag: a library sound by its product's sid, a user
//! sound (stored in the movie) by `sid` 0 and the `MSND`'s chunk number. A user sound is
//! a child of `MVIE`, and of every scene whose events use it, at the chid those events
//! store (`MVIE::FChidFromUserSndCno`); saving adopts it there (`SCEN::FWrite`).

use std::sync::Arc;

use mm_chunky::{ChunkData, ChunkId, ChunkyDoc};
use mm_core::{ChunkNumber, Error, Result, SID_USE_CRF, Tag};
use mm_movie::encode::{self, Format};
use mm_movie::file::{SceneEvent, SceneEventKind, SceneSound, SoundType, tags};
use mm_movie::play::actor::{ActorPlay, EditLookup, SoundFacts};
use mm_movie::sound::{SoundInfo, SoundKind, midi_stream_duration, wave_info};

use mm_audio::mp3::Mp3File;
use mm_audio::wave::Pcm;

use crate::actor::{ActorEnv, EditSink, no_actor, play_at, store};
use crate::doc::{MovieDoc, SceneDoc, UserSound};
use crate::history::{Command, Cursor, Edit, Effect};
use crate::sources::LibrarySounds;

/// `kvlmFull`: full volume.
pub const VOLUME_FULL: i32 = 0x10000;

/// The rate of the sounds the Studio imports (`knSamplesPerSec`: "11M8", 11 025 Hz
/// 8-bit mono).
pub const IMPORT_RATE: u32 = 11_025;

/// A sound imported since the movie was loaded: its `MSND` and `WAVE` are written when
/// the movie is saved, at the chunk numbers chosen at import.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportedSound {
    /// Chid under `MVIE` (`_ChidMvieNewSnd`).
    pub(crate) chid: u32,
    pub(crate) msnd: ChunkId,
    /// The data chunk: `WAVE`, or `MIDS` for a MIDI import; `None` for a deleted
    /// sound pasted with a scene (an `MSND` with no child).
    pub(crate) wave: Option<ChunkId>,
    pub(crate) info: SoundInfo,
    /// The data chunk's data (a RIFF WAVE file, or a midi stream); empty without one.
    pub(crate) data: Arc<[u8]>,
}

impl ImportedSound {
    /// `MSND::FWriteWave` (or `FWriteMidi`) + `FAdoptChild(kctgMvie, ..., chid)`.
    pub(crate) fn write(&self, doc: &mut ChunkyDoc, mvie: ChunkId, fmt: Format) -> Result<()> {
        doc.insert(
            self.msnd,
            ChunkData::Raw(encode::sound_header(&self.info, fmt).to_vec()),
        )?;
        if let Some(wave) = self.wave {
            doc.insert(wave, ChunkData::Raw(self.data.to_vec()))?;
            doc.adopt_child(self.msnd, wave, 0)?;
        }
        doc.set_name(self.msnd, &self.info.name)?;
        doc.adopt_child(mvie, self.msnd, self.chid)?;
        Ok(())
    }

    /// The `WAVE` or `MIDS` data.
    pub fn data(&self) -> &[u8] {
        &self.data
    }
}

/// Lowest sample rate an imported sound may have (Hz). Lower rates are not real audio
/// and would make the 11 025 Hz conversion absurdly long.
pub const MIN_IMPORT_RATE: u32 = 1_000;
/// Highest sample rate an imported sound may have (Hz).
pub const MAX_IMPORT_RATE: u32 = 192_000;
/// Longest sound that can be imported, in seconds (10 minutes: about 6.6 MB at
/// 11 025 Hz 8-bit, far more than the Studio's recorder makes).
pub const MAX_IMPORT_SECONDS: u32 = 600;

/// Longest MIDI file that can be imported, in seconds (half an hour).
pub const MAX_MIDI_IMPORT_SECONDS: u32 = 1800;

/// The `WAVE` chunk the Studio's import would store for a sound file
/// (`MSND::FCopyWave`): the sound converted to 11 025 Hz 8-bit mono and compressed to
/// MS ADPCM (256-byte blocks of 500 samples, the format of every retail import), or the
/// file itself when the compressed file would be larger and the file is in a format
/// 3D Movie Maker plays (PCM 8 or 16-bit, MS ADPCM; mono or stereo).
///
/// The conversion to 11 025 Hz 8-bit is AudioMan's in retail (closed source); here it
/// is the `mm-audio` decoder and its band-limited resampler, stereo mixed down,
/// rounded. The 8-bit samples are encoded by [`mm_audio::adpcm`] (msadpcm.acm's block
/// rules, nibbles rounded to the nearest step). Anything the decoder reads can be
/// imported: PCM 8/16/24/32-bit, IEEE float, MS and IMA ADPCM, GSM 6.10 and MP3, at
/// [`MIN_IMPORT_RATE`]..=[`MAX_IMPORT_RATE`] Hz, mono or stereo (mixed down), up to
/// [`MAX_IMPORT_SECONDS`] long. So can `.mp3` files, told by what is in them
/// ([`mm_audio::mp3::Mp3File`]). Fails with a message for anything else; the limits are
/// checked before anything the size of the sound is allocated.
pub fn convert_wave(file: &[u8]) -> Result<Vec<u8>> {
    convert(file, true)
}

/// [`convert_wave`] storing 11 025 Hz 8-bit mono PCM instead of MS ADPCM (twice the
/// size; retail plays it as well), compared with the original the same way.
pub fn convert_wave_pcm(file: &[u8]) -> Result<Vec<u8>> {
    convert(file, false)
}

/// A check of a sound's sample rate and length against the import's limits.
fn check_limits(rate: u32, samples: u64) -> Result<()> {
    if !(MIN_IMPORT_RATE..=MAX_IMPORT_RATE).contains(&rate) {
        return Err(Error::invalid(format!(
            "the sound's sample rate ({rate} Hz) is outside \
             {MIN_IMPORT_RATE}..={MAX_IMPORT_RATE} Hz"
        )));
    }
    if samples > u64::from(MAX_IMPORT_SECONDS) * u64::from(rate) {
        return Err(too_long());
    }
    Ok(())
}

fn too_long() -> Error {
    Error::too_large(format!(
        "the sound is longer than {} minutes",
        MAX_IMPORT_SECONDS / 60
    ))
}

fn convert(file: &[u8], adpcm: bool) -> Result<Vec<u8>> {
    let (pcm, plays) = match Mp3File::parse(file) {
        Some(m) => {
            let bad = |e| Error::invalid(format!("can't import this MP3: {e}"));
            let m = m.map_err(bad)?;
            let (rate, samples) = m.length();
            check_limits(rate, samples)?;
            (m.decode().map_err(bad)?, false)
        }
        None => decode_wave(file)?,
    };
    to_stored(pcm, plays.then_some(file), adpcm)
}

/// Decode a WAVE file, and whether 3D Movie Maker plays it as it is.
fn decode_wave(file: &[u8]) -> Result<(Pcm, bool)> {
    use mm_audio::wave::{self, WaveError, format};
    let bad = |e: WaveError| match e {
        WaveError::Unsupported(t) => Error::unsupported(format!(
            "can't import a WAVE in format 0x{t:04x} ({}): it can be PCM, IEEE float, MS or \
             IMA ADPCM, GSM 6.10 or MP3",
            wave::format_name(t)
        )),
        WaveError::NotRiff => Error::invalid("not a WAVE, MP3 or MIDI file, or a damaged one"),
        e => Error::invalid(format!("not a sound file that can be imported: {e}")),
    };
    let w = wave::parse(file).map_err(bad)?;
    let f = &w.format;
    // An MP3 has a rate of its own, and GSM 6.10 and MP3 tell their length.
    let (rate, packed) = match wave::packed_length(&w) {
        Some((rate, n)) => (rate, Some(n)),
        None => (f.rate, None),
    };
    check_limits(rate, 0)?;
    // Before decoding: the most frames the data can hold (at least 4 bits a sample, as
    // ADPCM; headers make this a slight overestimate, hence the slack).
    let ch = u64::from(f.channels.max(1));
    let bits = u64::from(f.bits.max(4));
    let est = packed.unwrap_or(w.data.len() as u64 * 8 / bits / ch);
    let max_frames = u64::from(MAX_IMPORT_SECONDS) * u64::from(rate);
    if est > max_frames + max_frames / 8 + 4096 {
        return Err(too_long());
    }
    let pcm = wave::decode_parsed(&w).map_err(bad)?;
    if pcm.samples.is_empty() {
        return Err(Error::invalid("the sound file has no samples"));
    }
    check_limits(rate, pcm.samples.len() as u64)?;
    let plays = match f.tag {
        format::PCM => matches!(f.bits, 8 | 16),
        format::MS_ADPCM => true,
        _ => false,
    } && matches!(f.channels, 1 | 2);
    Ok((pcm, plays))
}

/// The `WAVE` to store for a decoded sound within the limits, whose file 3D Movie Maker
/// plays if given.
fn to_stored(pcm: Pcm, original: Option<&[u8]>, adpcm: bool) -> Result<Vec<u8>> {
    use mm_audio::adpcm::{Layout, Rounding};
    // The converted length, in u64 (no overflow: at most 600 s at 192 kHz times 11 025).
    let n = (pcm.samples.len() as u64 * u64::from(IMPORT_RATE) / u64::from(pcm.rate)).max(1);
    // `if (cbCompressedFile > cbOriginalFile)` use the original; cbCompressedFile is
    // the RIFF length (the file less 8 bytes).
    let layout = Layout::mono(IMPORT_RATE);
    let riff_len = if adpcm {
        layout.file_len(n) - 8
    } else {
        36 + n + (n & 1)
    };
    if let Some(file) = original.filter(|f| riff_len > f.len() as u64) {
        return Ok(file.to_vec());
    }
    let n = usize::try_from(n).map_err(|_| too_long())?;
    let samples = if pcm.rate == IMPORT_RATE {
        pcm.samples
    } else {
        let k = mm_audio::resample::Kernel::new(pcm.rate, IMPORT_RATE);
        let step = f64::from(pcm.rate) / f64::from(IMPORT_RATE);
        (0..n)
            .map(|i| k.sample(&pcm.samples, i as f64 * step, false))
            .collect()
    };
    let bytes: Vec<u8> = samples
        .iter()
        .map(|&v| ((v * 128.0).round() + 128.0).clamp(0.0, 255.0) as u8)
        .collect();
    if !adpcm {
        return pcm8_wave(&bytes, IMPORT_RATE);
    }
    // The ACM widens 8-bit samples to 16 before encoding.
    let wide: Vec<i16> = bytes
        .iter()
        .map(|&b| mm_audio::adpcm::widen_u8(b))
        .collect();
    mm_audio::adpcm::wave(&wide, layout, Rounding::Nearest)
        .ok_or_else(|| Error::too_large("the sound is too long for a WAVE file"))
}

/// The `MIDS` chunk the Studio's import stores for a standard MIDI file
/// (`MSND::FCopyMidi`, `MIDS::PmidsReadNative`: tracks merged, tempo applied, system
/// exclusive and meta events dropped; see [`mm_audio::mids::from_smf`]), up to
/// [`MAX_MIDI_IMPORT_SECONDS`] long.
pub fn convert_midi(file: &[u8]) -> Result<Vec<u8>> {
    use mm_audio::mids::{self, SmfError};
    let m = mids::from_smf(file).map_err(|e| match e {
        SmfError::TooLarge => Error::too_large(e.to_string()),
        _ => Error::invalid(e.to_string()),
    })?;
    if mids::parse(&m).duration_ms > u64::from(MAX_MIDI_IMPORT_SECONDS) * 1000 {
        return Err(Error::too_large(format!(
            "the song is longer than {} minutes",
            MAX_MIDI_IMPORT_SECONDS / 60
        )));
    }
    Ok(m)
}

/// Whether a file is a standard MIDI file (imported as music, whatever type is asked).
pub fn is_midi(file: &[u8]) -> bool {
    file.starts_with(b"MThd")
}

/// A RIFF WAVE of 8-bit mono PCM samples.
fn pcm8_wave(samples: &[u8], rate: u32) -> Result<Vec<u8>> {
    let len = u32::try_from(samples.len())
        .ok()
        .filter(|&n| n < u32::MAX - 64)
        .ok_or_else(|| Error::too_large("the sound is too long for a WAVE file"))?;
    let pad = len & 1;
    let mut w = Vec::with_capacity(44 + samples.len() + 1);
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + len + pad).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes()); // WAVE_FORMAT_PCM
    w.extend_from_slice(&1u16.to_le_bytes()); // mono
    w.extend_from_slice(&rate.to_le_bytes());
    w.extend_from_slice(&rate.to_le_bytes()); // nAvgBytesPerSec
    w.extend_from_slice(&1u16.to_le_bytes()); // nBlockAlign
    w.extend_from_slice(&8u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&len.to_le_bytes());
    w.extend_from_slice(samples);
    if pad == 1 {
        w.push(0);
    }
    Ok(w)
}

/// Find a library sound (`MSND`) by name (case-insensitive) or chunk number (decimal
/// or `0x`).
pub fn find_sound(lib: &mm_content::Library, name_or_cno: &str) -> Result<Tag> {
    use mm_content::EntryKind;
    if let Some(e) = lib.find_by_name(name_or_cno, &[EntryKind::Sound]).first() {
        return Ok(e.tag);
    }
    let cno: ChunkNumber = name_or_cno
        .parse()
        .map_err(|_| Error::not_found(format!("no sound \"{name_or_cno}\" in the content")))?;
    Ok(lib
        .find_by_cno(EntryKind::Sound, cno)
        .ok_or_else(|| Error::not_found(format!("no sound {cno} in the content")))?
        .tag)
}

/// What the sound tools read about a sound: library sounds from the content, user
/// sounds from the movie.
struct Sounds<'a> {
    library: Option<LibrarySounds<'a>>,
    user: &'a [UserSound],
}

impl EditLookup for Sounds<'_> {
    fn sound(&self, tag: &Tag) -> Option<SoundFacts> {
        if tag.sid == SID_USE_CRF {
            let s = self.user.iter().find(|s| s.id.number == tag.cno)?;
            return Some(SoundFacts {
                volume: s.info.default_volume,
                sty: s.info.sty,
                no_sound: s.info.data.is_none(),
            });
        }
        self.library.as_ref()?.sound(tag)
    }
}

impl MovieDoc {
    /// The user sound `MSND` `cno`, if the movie has it.
    pub fn user_sound(&self, cno: ChunkNumber) -> Option<&UserSound> {
        self.sounds.iter().find(|s| s.id.number == cno)
    }

    /// The movie's own sounds that can't be played, used or not.
    pub fn unplayable_sounds(&self) -> Vec<mm_audio::unplayable::Unplayable> {
        let reason = |s: &UserSound| {
            mm_audio::unplayable::check_with(&s.info, |id| match self.imported_sound(s.id.number) {
                Some(i) => Some(std::borrow::Cow::Borrowed(i.data())),
                None => self.chunks.data(id).ok(),
            })
        };
        let mut seen = std::collections::HashSet::new();
        (self.sounds.iter())
            .filter(|s| s.info.data.is_some_and(|id| seen.insert(id)))
            .filter_map(|s| {
                Some(mm_audio::unplayable::Unplayable {
                    reason: reason(s)?,
                    name: s.info.name.clone(),
                })
            })
            .collect()
    }

    /// `MVIE::FCopySndFileToMvie`: store `file` as a new user sound named `name` (the
    /// Studio uses the file name, or the name typed when recording) and return its tag.
    /// A standard MIDI file (`MThd`) becomes music ([`convert_midi`], `MSND::FCopyMidi`;
    /// `sty` is not used, as retail passes it only to the WAVE import); anything else is
    /// a WAVE (or MP3) of type `sty` (effect or speech), converted as [`convert_wave`] does, or
    /// as [`convert_wave_pcm`] does with `pcm`. The `MSND` gets the lowest free chunk
    /// number, its data chunk (`WAVE` or `MIDS`, chid 0) too, and the `MSND` the lowest
    /// free `MSND` chid under `MVIE` (`_ChidMvieNewSnd`); they are written when the
    /// movie is saved.
    pub fn import_sound(
        &mut self,
        name: &str,
        sty: SoundType,
        file: &[u8],
        pcm: bool,
    ) -> Result<Tag> {
        let midi = is_midi(file);
        if !midi && !matches!(sty, SoundType::Effect | SoundType::Speech) {
            return Err(Error::invalid(format!(
                "an imported sound is an effect or speech, not {}",
                sty.name()
            )));
        }
        if name.is_empty() {
            return Err(Error::invalid("a sound needs a name"));
        }
        mm_core::stn::encode_stn(name)?;
        let (data, data_tag, sty): (Arc<[u8]>, _, _) = if midi {
            (convert_midi(file)?.into(), tags::MIDS, SoundType::Music)
        } else if pcm {
            (convert_wave_pcm(file)?.into(), tags::WAVE, sty)
        } else {
            (convert_wave(file)?.into(), tags::WAVE, sty)
        };
        let (kind, duration) = if midi {
            (SoundKind::Midi, midi_stream_duration(&data)?)
        } else {
            wave_info(&data)?
        };
        let info = SoundInfo {
            name: name.to_string(),
            sty,
            default_volume: VOLUME_FULL,
            invalid: false,
            data: None,
            kind: Some(kind),
            duration_ms: Some(duration),
        };
        self.add_user_sound(info, Some((data_tag, data)))
    }

    /// Store a sound as a new user sound of the movie: the `MSND` gets the lowest free
    /// chunk number, its data chunk (`data_tag`, chid 0) too, and the lowest free `MSND`
    /// chid under `MVIE` (`_ChidMvieNewSnd`); they are written when the movie is saved.
    /// `info.data` is set to the data chunk. Without `data` (a deleted sound) the `MSND`
    /// has no child.
    pub(crate) fn add_user_sound(
        &mut self,
        mut info: SoundInfo,
        data: Option<(mm_core::ChunkTag, Arc<[u8]>)>,
    ) -> Result<Tag> {
        let free = |tag: mm_core::ChunkTag, taken: &dyn Fn(ChunkId) -> bool| {
            (0..=u32::MAX)
                .map(|n| ChunkId::new(tag, ChunkNumber(n)))
                .find(|id| !self.chunks.contains(*id) && !taken(*id))
                .ok_or_else(|| Error::too_large(format!("no free {tag} number")))
        };
        let msnd = free(tags::MSND, &|id| self.imports.iter().any(|s| s.msnd == id))?;
        let (wave, data) = match data {
            Some((tag, data)) => (
                Some(free(tag, &|id| {
                    self.imports.iter().any(|s| s.wave == Some(id))
                })?),
                data,
            ),
            None => (None, Arc::from(&[][..])),
        };
        info.data = wave;
        let used: Vec<u32> = self.sounds.iter().map(|s| s.chid).collect();
        let mvie_msnd_chids: Vec<u32> = self
            .chunks
            .get(self.mvie)
            .map(|c| {
                c.kids
                    .iter()
                    .filter(|k| k.id.tag == tags::MSND)
                    .map(|k| k.chid.0)
                    .collect()
            })
            .unwrap_or_default();
        let chid = (0..=u32::MAX)
            .find(|c| !used.contains(c) && !mvie_msnd_chids.contains(c))
            .ok_or_else(|| Error::too_large("no free MSND chid"))?;
        self.sounds.push(UserSound {
            chid,
            id: msnd,
            info: info.clone(),
        });
        self.imports.push(ImportedSound {
            chid,
            msnd,
            wave,
            info,
            data,
        });
        self.dirty = true;
        Ok(Tag {
            sid: SID_USE_CRF,
            ctg: tags::MSND,
            cno: msnd.number,
        })
    }

    /// [`MovieDoc::import_sound`] with MS ADPCM for a WAVE.
    pub fn import_wave(&mut self, name: &str, sty: SoundType, file: &[u8]) -> Result<Tag> {
        self.import_sound(name, sty, file, false)
    }

    /// The data (`WAVE` or `MIDS`) of an imported sound not saved yet.
    pub fn imported_sound(&self, msnd: ChunkNumber) -> Option<&ImportedSound> {
        self.imports.iter().find(|s| s.msnd.number == msnd)
    }

    fn lookup<'a>(&'a self, env: Option<&'a ActorEnv<'_>>) -> Sounds<'a> {
        Sounds {
            library: env.map(|e| e.sounds(self)),
            user: &self.sounds,
        }
    }

    /// The sound facts of `tag` (`MSND::FReadMsnd`), or an error naming it.
    fn sound_facts(&self, env: Option<&ActorEnv<'_>>, tag: &Tag) -> Result<SoundFacts> {
        if tag.ctg != tags::MSND {
            return Err(Error::invalid(format!("{tag:?} is not a sound (MSND)")));
        }
        if tag.sid != SID_USE_CRF && env.is_none() {
            return Err(Error::invalid(
                "library sounds need the content: pass --content DIR or set MM_CONTENT_DIR",
            ));
        }
        self.lookup(env).sound(tag).ok_or_else(|| {
            Error::not_found(if tag.sid == SID_USE_CRF {
                format!("the movie has no sound MSND {}", tag.cno.0)
            } else {
                format!("no sound {tag:?} in the content")
            })
        })
    }

    /// Run a sound operation in scene `scene` at `frame`. Returns the sound's tag for
    /// [`SoundOp::Import`] and [`SoundOp::Add`].
    pub fn sound_op(
        &mut self,
        env: Option<&ActorEnv<'_>>,
        scene: usize,
        frame: i32,
        op: &SoundOp,
    ) -> Result<Option<Tag>> {
        if let SoundOp::Import {
            name,
            sty,
            file,
            pcm,
        } = op
        {
            return self.import_sound(name, *sty, file, *pcm).map(Some);
        }
        {
            let s = self.open_scene(scene)?;
            if frame < s.first_frame || frame > s.last_frame {
                return Err(Error::invalid(format!(
                    "frame {frame} is outside the scene ({}..={})",
                    s.first_frame, s.last_frame
                )));
            }
        }
        match op {
            SoundOp::Import { .. } => unreachable!("handled above"),
            SoundOp::Add {
                target,
                sound,
                looping,
                queue,
                volume,
                sty,
            } => {
                if let Some(env) = env {
                    self.check_source(env.library(), sound.sid)?;
                }
                let facts = self.sound_facts(env, sound)?;
                if let Some(v) = volume {
                    check_volume(*v)?;
                }
                let chid = self.scene(scene).expect("opened").user_sound_chid(sound);
                match *target {
                    SoundTarget::Scene => {
                        // Loop and queue together: retail asserts against it in debug
                        // builds; the ship build queues after the sound of the type at
                        // the frame (which keeps its looping), or, with none, adds a
                        // looping sound. Done the same here, as for actors.
                        // MVIE::FAddBkgdSnd: vlmNil and styNil come from the MSND.
                        let volume = volume.unwrap_or(facts.volume);
                        let sty = sty.unwrap_or(facts.sty);
                        check_scene_sty(sty)?;
                        // Retail plays a sound by its MSND's type (MIDI or wave), not
                        // the event's: the event's type can't cross between them.
                        if (sty == SoundType::Music) != (facts.sty == SoundType::Music) {
                            return Err(Error::invalid(format!(
                                "a {} sound can't be added as {}: music is MIDI and \
                                 speech and effects are waves",
                                facts.sty.name(),
                                sty.name()
                            )));
                        }
                        let s = self.open_scene(scene)?;
                        s.add_sound(frame, *sound, chid, *looping, *queue, volume, sty);
                    }
                    SoundTarget::Actor { arid, motion_match } => {
                        let env =
                            env.ok_or_else(|| Error::invalid("actor sounds need the content"))?;
                        let user = self.sounds.clone();
                        let lookup = Sounds {
                            library: Some(env.sounds(self)),
                            user: &user,
                        };
                        self.edit_actor(env, scene, frame, arid, |ap, sink| {
                            ap.set_sound(
                                *sound,
                                *looping,
                                *queue,
                                motion_match,
                                *volume,
                                *sty,
                                chid,
                                &lookup,
                                sink,
                            )
                        })?;
                    }
                }
                self.ensure_source_in(env.map(|e| e.library()), sound.sid)?;
                Ok(Some(*sound))
            }
            SoundOp::Remove { target, sty } => {
                let found = match *target {
                    SoundTarget::Scene => self.open_scene(scene)?.remove_sound(frame, *sty),
                    SoundTarget::Actor { arid, motion_match } => {
                        let env =
                            env.ok_or_else(|| Error::invalid("actor sounds need the content"))?;
                        let mut found = false;
                        self.edit_actor(env, scene, frame, arid, |ap, _| {
                            found = ap.delete_sound(*sty, motion_match)?;
                            Ok(())
                        })?;
                        found
                    }
                };
                if !found {
                    return Err(no_sound(target, *sty, frame));
                }
                Ok(None)
            }
            SoundOp::Volume {
                target,
                sty,
                volume,
            } => {
                check_volume(*volume)?;
                let found = match *target {
                    SoundTarget::Scene => self
                        .open_scene(scene)?
                        .set_sound_volume(frame, *sty, *volume),
                    SoundTarget::Actor { arid, motion_match } => {
                        let env =
                            env.ok_or_else(|| Error::invalid("actor sounds need the content"))?;
                        let here = self.actor_sounds_at(env, scene, frame, arid)?;
                        if !here
                            .iter()
                            .any(|h| h.sty == *sty && h.motion_match == motion_match)
                        {
                            return Err(no_sound(target, *sty, frame));
                        }
                        self.edit_actor(env, scene, frame, arid, |ap, _| {
                            ap.set_sound_volume(*sty, motion_match, *volume).map(|_| ())
                        })?;
                        true
                    }
                };
                if !found {
                    return Err(no_sound(target, *sty, frame));
                }
                Ok(None)
            }
        }
    }

    /// Run `f` on actor `arid` of scene `scene` played to `frame`, and write it back.
    fn edit_actor(
        &mut self,
        env: &ActorEnv<'_>,
        scene: usize,
        frame: i32,
        arid: i32,
        f: impl FnOnce(&mut ActorPlay, &mut EditSink) -> Result<()>,
    ) -> Result<()> {
        let mut sink = EditSink::default();
        let s = self.open_scene(scene)?;
        let i = s.actor_index(arid).ok_or_else(|| no_actor(scene, arid))?;
        let snapshot = &*self;
        let s = snapshot.scene(scene).expect("opened above");
        let mut ap = play_at(env, snapshot, &s.actors[i], i, frame, &mut sink)?;
        f(&mut ap, &mut sink)?;
        let s = self.open_scene(scene)?;
        store(&mut ap, &mut s.actors[i], &mut sink);
        s.set_dirty();
        Ok(())
    }

    fn actor_sounds_at(
        &mut self,
        env: &ActorEnv<'_>,
        scene: usize,
        frame: i32,
        arid: i32,
    ) -> Result<Vec<SoundHere>> {
        let mut sink = EditSink::default();
        let s = self.open_scene(scene)?;
        let i = s.actor_index(arid).ok_or_else(|| no_actor(scene, arid))?;
        let snapshot = &*self;
        let s = snapshot.scene(scene).expect("opened above");
        let ap = play_at(env, snapshot, &s.actors[i], i, frame, &mut sink)?;
        let mut out = Vec::new();
        for motion_match in [false, true] {
            for sty in [SoundType::Speech, SoundType::Effect] {
                if let Some((sounds, volume, looping)) = ap.sounds_here(sty, motion_match) {
                    out.push(SoundHere {
                        target: SoundTarget::Actor { arid, motion_match },
                        sty,
                        motion_match,
                        sounds: sounds.iter().map(|s| s.tag).collect(),
                        volume,
                        looping,
                    });
                }
            }
        }
        Ok(out)
    }

    /// The sounds the listener (`ESLL`) shows at a frame: the scene's speech, effect and
    /// music (`SCEN::FQuerySnd`), and with the content, each actor's speech and effect
    /// sounds, plain and motion-matched (`ACTR::FQuerySnd`).
    pub fn sounds_at(
        &mut self,
        env: Option<&ActorEnv<'_>>,
        scene: usize,
        frame: i32,
    ) -> Result<Vec<SoundHere>> {
        let s = self.open_scene(scene)?;
        let mut out = Vec::new();
        for sty in [SoundType::Speech, SoundType::Effect, SoundType::Music] {
            if let Some(snd) = s.sound_at(frame, sty) {
                out.push(SoundHere {
                    target: SoundTarget::Scene,
                    sty,
                    motion_match: false,
                    sounds: snd.sounds.iter().map(|(_, t)| *t).collect(),
                    volume: snd.volume,
                    looping: snd.looping,
                });
            }
        }
        if let Some(env) = env {
            for arid in s.arids() {
                out.extend(self.actor_sounds_at(env, scene, frame, arid)?);
            }
        }
        Ok(out)
    }
}

fn check_volume(v: i32) -> Result<()> {
    if !(0..=VOLUME_FULL).contains(&v) {
        return Err(Error::invalid(format!(
            "volume {v} is outside 0..={VOLUME_FULL} (0x10000 is full)"
        )));
    }
    Ok(())
}

/// `AssertIn(sty, 0, styLim)`: the scene's channels are speech, effects and music.
fn check_scene_sty(sty: SoundType) -> Result<()> {
    match sty {
        SoundType::Effect | SoundType::Speech | SoundType::Music => Ok(()),
        s => Err(Error::invalid(format!(
            "a scene sound can't be of type {}",
            s.name()
        ))),
    }
}

fn no_sound(target: &SoundTarget, sty: SoundType, frame: i32) -> Error {
    let who = match target {
        SoundTarget::Scene => "the scene".to_string(),
        SoundTarget::Actor {
            arid,
            motion_match: false,
        } => format!("actor {arid}"),
        SoundTarget::Actor {
            arid,
            motion_match: true,
        } => format!("actor {arid} (motion-matched)"),
    };
    Error::not_found(format!(
        "{who} has no {} sound at frame {frame}",
        sty.name()
    ))
}

impl SceneDoc {
    /// `MVIE::FChidFromUserSndCno` for the sound `tag`: the chid this scene's events
    /// already use for it, or the lowest chid none of them uses (`_ChidScenNewSnd`).
    /// 0 for a library sound.
    pub fn user_sound_chid(&self, tag: &Tag) -> u32 {
        if tag.sid != SID_USE_CRF {
            return 0;
        }
        let used = self.user_sounds();
        if let Some((chid, _)) = used.iter().find(|(_, cno)| *cno == tag.cno) {
            return *chid;
        }
        (0..=u32::MAX)
            .find(|c| !used.iter().any(|(u, _)| u == c))
            .unwrap_or(0)
    }

    /// The frame events of `frame` (`_isevFrmLim` back to the first of the frame).
    fn frame_events(&self, frame: i32) -> std::ops::Range<usize> {
        let lim = self.frame.partition_point(|e| e.frame <= frame);
        let first = self.frame[..lim].partition_point(|e| e.frame < frame);
        first..lim
    }

    /// The index of the sound event of type `sty` at `frame`, searching back from the
    /// last event of the frame as `SCEN::FGetSnd` does.
    fn sound_index(&self, frame: i32, sty: SoundType) -> Option<usize> {
        self.frame_events(frame)
            .rev()
            .find(|&i| matches!(&self.frame[i].kind, SceneEventKind::Sound(s) if s.sty == sty))
    }

    /// `SCEN::FGetSnd`: the sound of type `sty` that starts at `frame`.
    pub fn sound_at(&self, frame: i32, sty: SoundType) -> Option<&SceneSound> {
        match &self.frame[self.sound_index(frame, sty)?].kind {
            SceneEventKind::Sound(s) => Some(s),
            _ => None,
        }
    }

    /// `SCEN::FAddSndCore` with one sound: unless `queue`d after the sound of the same
    /// type already at `frame` (whose volume and looping then apply), a new event goes
    /// after the frame's events (`_FAddSev` at `_isevFrmLim`) and replaces that sound.
    /// `chid` is the user sound's chid under the scene ([`SceneDoc::user_sound_chid`]);
    /// library sounds store 0 (`FAllocPv` with `fmemClear`; a queued library sound's
    /// chid is uninitialised in retail).
    #[allow(clippy::too_many_arguments)]
    pub fn add_sound(
        &mut self,
        frame: i32,
        sound: Tag,
        chid: u32,
        looping: bool,
        queue: bool,
        volume: i32,
        sty: SoundType,
    ) {
        let chid = if sound.sid == SID_USE_CRF { chid } else { 0 };
        let old = self.sound_index(frame, sty);
        match (old, queue) {
            (Some(i), true) => {
                if let SceneEventKind::Sound(s) = &mut self.frame[i].kind {
                    s.sounds.push((chid, sound));
                }
            }
            _ => {
                let lim = self.frame_events(frame).end;
                self.frame.insert(
                    lim,
                    SceneEvent {
                        frame,
                        kind: SceneEventKind::Sound(SceneSound {
                            volume,
                            sty,
                            looping,
                            sounds: vec![(chid, sound)],
                        }),
                    },
                );
                if let Some(i) = old {
                    self.frame.remove(i);
                }
            }
        }
        self.dirty = true;
    }

    /// `SCEN::RemSndCore`: remove the sound of type `sty` at `frame`. Returns whether
    /// there was one.
    pub fn remove_sound(&mut self, frame: i32, sty: SoundType) -> bool {
        let Some(i) = self.sound_index(frame, sty) else {
            return false;
        };
        self.frame.remove(i);
        self.dirty = true;
        true
    }

    /// `SCEN::SetSndVlmCore`: the volume of the sound of type `sty` at `frame`. Returns
    /// whether there is one.
    pub fn set_sound_volume(&mut self, frame: i32, sty: SoundType, volume: i32) -> bool {
        let Some(i) = self.sound_index(frame, sty) else {
            return false;
        };
        if let SceneEventKind::Sound(s) = &mut self.frame[i].kind
            && s.volume != volume
        {
            s.volume = volume;
            self.dirty = true;
        }
        true
    }
}

/// Whose sound: the scene's, or an actor's (motion-matched to the current cel with the
/// Matcher tool).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoundTarget {
    Scene,
    Actor { arid: i32, motion_match: bool },
}

/// A sound at a frame, as the listener shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SoundHere {
    pub target: SoundTarget,
    pub sty: SoundType,
    pub motion_match: bool,
    /// The sound, and those queued after it.
    pub sounds: Vec<Tag>,
    pub volume: i32,
    pub looping: bool,
}

/// What a sound operation does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SoundOp {
    /// The Sounder, Looper and Matcher tools: `SCEN::FAddSnd` (through
    /// `MVIE::FAddBkgdSnd`) or `ACTR::FSetSnd`. `queue` (Ctrl) plays it after the sound
    /// of its type at this frame instead of replacing it. `volume` and `sty` default to
    /// the `MSND`'s.
    Add {
        target: SoundTarget,
        sound: Tag,
        looping: bool,
        queue: bool,
        volume: Option<i32>,
        sty: Option<SoundType>,
    },
    /// The listener's delete: `SCEN::RemSndCore` / `ACTR::FDeleteSndCore`.
    Remove { target: SoundTarget, sty: SoundType },
    /// The listener's volume: `SCEN::SetSndVlmCore` / `ACTR::FSetVlmSnd`.
    Volume {
        target: SoundTarget,
        sty: SoundType,
        volume: i32,
    },
    /// `MVIE::FCopySndFileToMvie`: import a WAVE, MP3 or MIDI file as a user sound
    /// ([`MovieDoc::import_sound`]; `pcm` stores a WAVE or MP3 as 8-bit PCM, not MS ADPCM).
    Import {
        name: String,
        sty: SoundType,
        file: Arc<[u8]>,
        pcm: bool,
    },
}

impl SoundOp {
    /// The menu label.
    pub fn label(&self) -> &'static str {
        match self {
            SoundOp::Add { .. } => "Add Sound",
            SoundOp::Remove { .. } => "Delete Sound",
            SoundOp::Volume { .. } => "Sound Volume",
            SoundOp::Import { .. } => "Import Sound",
        }
    }
}

/// A sound operation as an undoable [`Command`], at a scene and frame. `env` (the
/// content) is needed for library sounds and actor sounds.
pub struct SoundCommand<'e, 'l> {
    pub env: Option<&'e ActorEnv<'l>>,
    pub scene: usize,
    pub frame: i32,
    pub op: SoundOp,
    /// The tag of the sound added or imported by the last run.
    pub tag: Option<Tag>,
}

impl<'e, 'l> SoundCommand<'e, 'l> {
    pub fn new(env: Option<&'e ActorEnv<'l>>, scene: usize, frame: i32, op: SoundOp) -> Self {
        SoundCommand {
            env,
            scene,
            frame,
            op,
            tag: None,
        }
    }
}

impl Command for SoundCommand<'_, '_> {
    fn label(&self) -> String {
        self.op.label().to_string()
    }

    fn apply(&mut self, ed: &mut Edit<'_>) -> Result<Effect> {
        let doc = ed.touch_movie();
        if matches!(self.op, SoundOp::Import { .. }) {
            self.tag = doc.sound_op(self.env, self.scene, self.frame, &self.op)?;
            return Ok(Effect::Movie);
        }
        let doc = ed.touch_scene(self.scene)?;
        self.tag = doc.sound_op(self.env, self.scene, self.frame, &self.op)?;
        *ed.cursor = Cursor {
            scene: Some(self.scene),
            frame: self.frame,
        };
        Ok(match self.op {
            SoundOp::Add {
                target: SoundTarget::Actor { arid, .. },
                ..
            }
            | SoundOp::Remove {
                target: SoundTarget::Actor { arid, .. },
                ..
            }
            | SoundOp::Volume {
                target: SoundTarget::Actor { arid, .. },
                ..
            } => Effect::Actor {
                scene: self.scene,
                arid,
            },
            _ => Effect::Scene(self.scene),
        })
    }
}
