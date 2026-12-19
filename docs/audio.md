# Audio

`mm-audio` plays a movie's sound in pure Rust: it decodes the WAVE sounds, synthesizes the
MIDI music with a SoundFont, and mixes them the way 3D Movie Maker did, deterministically,
from any position. The movie player plays it live (`cpal`), `mmmovie video` puts it in the
video, `mmmovie audio` writes it as a WAVE file. Without its `cpal` feature the crate
builds for `wasm32-unknown-unknown`.

The sound *rules* of a movie (which sound plays when, on which channel, what stops it) are
`mm_movie::Player`'s: see [Movie playback](playback.md#sounds). This page covers what is
below them: the formats, Kauai's sound devices, and how they are reproduced.

References are to `Microsoft-3D-Movie-Maker`: `SRC/ENGINE/MSND.CPP`, `MOVIE.CPP`, and
`kauai/SRC/SNDM.CPP`, `SNDAM.CPP` (wave device, AudioMan), `MIDIDEV2.CPP` (MIDI stream
device), `MIDI.CPP` (Kauai MIDI streams), `APPB.CPP` (`_FInitSound`). AudioMan, the
mixer library, was never released, so wave formats were inferred from the data.

## Formats found

Every sound of the content library and of the 24 distinct sample movies (McZee's Cut
`test-movies`, the CD's `SAMPLES`):

| Where | Sounds | Format |
|-------|--------|--------|
| `snds.3cn` (714 MSND) | 412 waves, 937 s | MS ADPCM (`wFormatTag` 2), 22050 Hz mono, 512-byte blocks of 1012 samples |
| | 299 | Kauai MIDI streams (`MIDS`) |
| | 3 | "no sound" (an MSND without data) |
| movies (user sounds, 41 distinct) | 39, 120 s | MS ADPCM, 11025 Hz mono, 256-byte blocks of 500 samples |
| | 2, 6 s | PCM 8-bit, 22050 Hz mono |

No IMA ADPCM, GSM 6.10 or stereo sound occurs there. Movies of the 3DMM community, made on
many versions of Windows, have [GSM 6.10 and MP3](#gsm-610-and-mp3) too. `mm_audio::wave`
decodes PCM 8/16/24/32-bit, IEEE float, MS ADPCM, IMA ADPCM, GSM 6.10 and MP3, mono or
stereo; any other format is [reported](#sounds-that-cant-be-played) and the sound skipped. MS ADPCM is decoded as the Windows codec does it (the prediction is *divided* by
256, truncating toward zero, not shifted): on all 447 waves of the content and samples the
output is bit-identical to ffmpeg's decoder (one sound differs by its last sample, which
ffmpeg plays past the `fact` length). Decoded lengths agree with the lengths the timing
model uses (`mm_movie::sound::wave_info`) within 1.5 samples on every sound.

A MIDS chunk is `(delta ms as a MIDI variable-length number, MIDI message)` with running
status; tempo was applied when it was compiled. `mm_audio::mids::parse` reads it as
`MSTP::FGetEvent` does: system exclusive and meta events are skipped, an end-of-track meta
event or malformed data ends the stream, and the stream's length, which is also its loop
period, is the time of its last event (`MDWS::_FInit`). `mids::to_smf` writes a standard
MIDI file (one tick = 1 ms) for other synthesizers.

## GSM 6.10 and MP3

Of about 1,400 community movies, 255 have GSM 6.10 sounds (`wFormatTag` 0x31; 3,408, nearly
all at 22 050 Hz) and 90 have MP3 sounds (0x55; 602, 8 to 48 kHz, mostly 32 kbit/s mono).
Two sounds in format 0x22 and one in 0x32 are the only ones left unsupported.

**GSM 6.10** (`mm_audio::gsm`) is our own decoder, written from ETSI GSM 06.10. The Windows
packing puts two 260-bit frames in a 65-byte block, 320 samples. The decoder is defined
exactly, in saturating 16-bit integers, and the output is bit-identical to libgsm, the
reference implementation, on all 3,050 distinct sounds. It is also identical to
ffmpeg's own `gsm_ms` decoder except in 106 of them, where the filter overflows: ffmpeg wraps
round, from one end of the range to the other, where the standard saturates. (With
`--audio-engine ffmpeg`, `mmmovie video` leaves these sounds to ffmpeg's decoder.) `fact` is
believed when it ends within the last block, as for ADPCM. Of a block cut short, the first
frame is decoded if it is whole. The blocks are always 65 bytes and mono, whatever the
header says; only its sample rate is used.

**MP3** is decoded by [`symphonia-bundle-mp3`](https://github.com/pdeljanov/Symphonia)
(pure Rust, MPL-2.0 like the symphonia crates Rune uses), only its frame decoder; it and the
GSM decoder add 88 KB to the web player (34 KB compressed). `nanomp3`, a port of minimp3,
was the other candidate, but in about 30 of the 536 distinct sounds it differs from ffmpeg
by more than −90 dB (−15 dB at worst), where symphonia agrees with ffmpeg. Finding the
frames is ours (`mm_movie::mp3`), because the movie's timing needs the same length as the
decoder:

- ID3 tags and junk are skipped; a frame counts when another follows it or the data ends.
- The sound is as long as its frames, at the frames' own rate. `fact` is not used: it counts
  the samples put into the encoder, whose delay comes before them, so cutting there would
  lose the end of the sound; it is also plainly wrong in some movies. The delay (about
  1,100 samples, 50 ms at 22 050 Hz) is kept: what the Windows codec did with it isn't known.
- Two thirds of the sounds end in a frame cut short. What is missing is padding: its side
  information says that the sound is all there. It is decoded then, and left out
  otherwise. The same goes for a sound of one frame.
- A frame goes on from the data of those before it. After a gap (junk between two frames;
  none found) the decoder starts afresh, so that it doesn't take the wrong data.
- The rate and channels in the WAVE header are not used, and not checked either.
- A frame that can't be decoded is silent for its length, and the rest of the sound plays.
- Free-format streams (no bit rate in the headers; none found) are not known, and frames of
  another sample rate than the first's are left out.
- MP3 can be a hundredth of the size of what it holds, so no more than 2²⁷ samples are taken
  from one sound (46 minutes at 48 kHz), and the waves of a movie may have 3·2²⁶ samples
  (768 MB) in all. A wave that would go past that, which is known before decoding it, is
  reported and left out; shorter ones after it may still fit, and music doesn't count.

Both are also known in a `WAVE_FORMAT_EXTENSIBLE` header. One that can't be decoded has no
length, so nothing waits for it; but MP3 frames none of which can be decoded keep theirs. Those
are damaged, not silent: they don't play, with a warning, and can't be imported.

Against ffmpeg, all 536 distinct MP3 sounds have the same length to the sample; the
difference is below −106 dB in all but one, which starts in the middle of a stream, where
the two begin differently (−41 dB).

Both are decoded whole when a movie is opened, as the others are. The most GSM in one movie
(85 minutes) takes 1.3 to 1.7 s on a desktop computer, 1.7 to 2.2 s as wasm, and 430 MB as
samples; the most MP3 (52 minutes) about 0.5 s, 0.75 to 1 s and 263 MB. A usual movie takes a few hundredths of a
second.

## Sounds that can't be played

When a movie opens, the player and the editor warn about its sounds that can't be played: how
many, the first three by name with the reason (the rest on *Show all*), and that the rest of
the movie plays. The reasons (`mm_audio::unplayable`) are a format without a decoder, by name
(`wave::format_name`: TrueSpeech for 0x22, MSN Audio for 0x32; else the number), damaged data,
and the limit on the waves of one movie. `mmmovie` uses the same names in its messages.

All of it is found when the movie is opened without decoding more than a first block or frame, in sounds that a scene uses (in
the editor, all the movie stores; the limit counts those its scenes play); each sound counts
once. Damaged are a header that makes no sense, data without a whole block or frame of sound
in it, and MIDI without an event that can be read. A sound whose data has no length is empty,
not damaged. The player's status line doesn't repeat them. The row is above the
picture, not on it, takes no keyboard focus, and doesn't show in full screen. Dismissed, it
stays away until a movie is opened again, also when the player loads the movie anew for
another edition.

## `.mp3` files

The import of sounds takes `.mp3` files too (`mm_audio::mp3::Mp3File`). What a file is, its
content tells, not its name: an MP3 starts with an ID3v2 tag, or with frames that follow each
other (3, or all there are; 8 after up to 1,441 bytes of junk, the rest of a cut frame). A
file that can hold a whole MP3, such as an archive (zip, tar, `ar`, cpio and others), an MP4
or a 3D Movie Maker movie, isn't taken for one.

- Tags are left out before looking for frames: ID3v2 and APE at the start; ID3v1 (and its
  extension), ID3v2, APE and Lyrics3 at the end. A cover picture of any size is no trouble.
- A first frame with the encoder's information (`Xing`, `Info`, `VBRI`) has no sound.
- The delay and padding LAME or ffmpeg wrote there are cut off, and the decoder's own 529
  samples, as ffmpeg does; the padding only if all frames are there. Without it nothing is.
  Both at zero means that the encoder didn't fill them in: nothing is cut off either (ffmpeg
  still takes off the 529 samples, which could be sound).
- The length is known from the frames' headers, before anything is decoded.

Sounds in a movie's WAVEs keep all of that, as described above. Of 81 files LAME made from one
signal (9 sample rates, mono, stereo and joint stereo, constant, average and variable bit
rate), all have ffmpeg's length, and its samples to 0.000002.

## Encoding: the sound import

The Studio's import (`MSND::FCopyWave`, `FCopyMidi`; `mm_edit::sound`) stores user sounds
in two forms, which `mm-audio` now writes too.

**MS ADPCM** (`mm_audio::adpcm`). Retail converts the file to 11 025 Hz 8-bit mono and asks
the ACM for MS ADPCM at that rate: the fmt chunk of every one of the 39 imports in the
samples is 50 bytes (`cbSize` 32), mono, 11 025 Hz, `nAvgBytesPerSec` 5644, 256-byte blocks
of 500 samples, the 7 standard coefficient pairs, then `fact` (the source's sample count)
and `data` with no pad byte. A last partial block holds an even number of samples (an odd
last one is dropped; `fact` still counts it). `msadpcm.acm`'s encoder, as the stored blocks
show it:

- the 8-bit source is widened to `(b − 128) << 8` (every block header sample is a
  multiple of 256);
- the prediction is `(s1·c1 + s2·c2) >> 8` (shifted: with the decoder's division 60 469 of
  1.3 million nibbles would be impossible from an 8-bit source; with the shift none is),
  and the nibble is `(x − p) / delta` truncated toward zero (rounding makes 212 656
  impossible);
- each block starts from `adpcmEncode4Bit_FirstDelta`: the absolute errors of the first
  three predictions summed over 12, at least 16 (2 654 of the 2 655 stored deltas);
- the predictor is chosen by trial-encoding the block with all seven, smallest sum of
  `err² >> 7` first (this picks the stored one in 97 % of blocks even from a source
  reconstructed from the decoding; the rest are near ties).

The encoder does all of this, but rounds nibbles to the nearest step by default
(`Rounding::Nearest`; `Rounding::TowardZero` is retail's), which loses much less in the same
format. On the 453 distinct waves of `snds.3cn` and the samples, converted to 11 025 Hz
8-bit as the import does (`examples/adpcm_survey.rs`), the mean SNR against that source
is 23.7 dB, against 19.2 dB truncating and 21.6 dB for ffmpeg's `adpcm_ms` (256-byte
blocks). The original PCM of a retail import can't be recovered, so no byte comparison with
retail's output is possible; re-encoding the decoded imports picks the same predictor in
83 % of blocks.

**MIDS from a standard MIDI file** (`mids::from_smf`, `MIDS::PmidsReadNative`). The header
and every chunk must fit the file; chunks other than `MTrk` are skipped; format 0 reads only
its first track with an event, format 1 merges its tracks by tick (the earliest event, the
earlier track on a tie), format 2 or a single track plays them in turn. Ticks become ms at
120 bpm (`RAT(500, division)`) until a tempo event from any track changes it
(`RAT(tempo, 1000·division)`, `LwMulDiv` truncating, a fault when the quotient overflows 32
bits, which we refuse); SMPTE division uses `1000 / (fps · ticks per frame)` (29 is 30) and
ignores tempo. Each track is read as `MSTP::FGetEvent` does (variable-length numbers
without a byte limit, running status sticking after system exclusive and meta events, end of
track or anything malformed ending the track), and each event is written with its status
byte and its delta in ms: system exclusive and meta events are dropped, system common
messages kept. Files over 8 MiB or 4 million events are refused, as is a file with no event
(retail would store an empty stream). Every one of the 299 library songs, written out by
`to_smf` and read back, is the same stream byte for byte.

**In retail** (milestone M9, [retail-testing.md](retail-testing.md)): movies with an
imported WAVE stored as MS ADPCM and as 8-bit PCM, on the scene and on an actor, play in
retail 3D Movie Maker under Wine with the tone heard where it should be, and an imported
MIDI file sent exactly its notes (60 62 64 65 67 69 71 72) to the MIDI device. Wine's
`msadpcm` decoder is Wine's own, so this shows the files are accepted and decode, not
how Microsoft's codec would round them.

## Mixer semantics

What the engine does, and what `mm-audio` does:

| Engine | Here |
|--------|------|
| Wave device: AudioMan mixer at 22050 Hz **mono** 16-bit (`APPB::_FInitSound(kwav22M16)`), 12 voices | Waves mixed in mono (stereo sounds mixed down), both output channels the same, at the output rate (44.1/48 kHz). No voice limit. |
| Per-sound volume `vlm`, 0x10000 = full, linear (`LuVolScale`, `AMQUE::_Queue`). `LuVolScale` is an unsigned multiply saturating at full scale: a `vlm` above 0x10000 plays at full volume, and so does a negative one (cast to unsigned) | Linear, `cue.volume = vlm / 65536`, 1.0 for a `vlm` above full or negative (`mm_movie::play::sound::vlm_gain`); `Timeline::new` clamps any cue volume to 0–1. |
| Mixing in 16-bit with saturation, then the mixer's volume (`SetMixerVolume`: the master volume, which the end fade lowers) | Summed in `f32`, saturated at full scale, then scaled by the master volume; the MIDI device's output (its own volume) is added and the sum saturated again. |
| Sample-accurate seamless loops (`AllocLoopFilter`) | Loops wrap at the decoded length, the resampler reading across the seam. |
| Start offset (`SetTimePos(dtsStart)`) | `cue.offset_ms`. |
| Channels (`sqn`), replacement, queueing, "no sound", stops at scene changes and at the end, MIDI no-restart | Already in `mm_movie::Player`'s cues and stops (`MSQ`, `MSND::Play`, `SNDM`). |
| MIDI device: one stream at a time. `MSMIX` keeps the streams started sorted by priority (all movie MIDI has priority 1) then by sound id, plays the first; the others keep their own clock. When the playing one ends or stops, the next resumes where its clock is, programs and controllers caught up but no notes restruck (`_FGetKeyEvents`) | The same: `Timeline::midi` lists which MIDI cue is heard when (the newest one still playing) and at which stream position; switching streams resets the old one (`MISI::_Reset`: notes released, controllers reset, pitch wheel centred) and catches the new one up. |
| A MIDI stream loops by resubmitting its buffer: period = its last event's time | The same. A zero-length stream is not played (`MSMIX::FPlay`). |
| MIDI volume is the device volume (`midiOutSetVolume`), the sound's `vlm` times the master volume | Applied to the synthesizer's (stereo) output. |
| End of the movie: if anything plays, the master volume (both devices) drops by 1/12 every quarter second (`kdtimVlmFade`, `kdtsVlmFade` = 3 s), then everything stops | `Timeline::master_gain`: the same steps (the first at the fade's start), silence after the end. |
| A user pause or "wait for a click": sounds keep playing | The mixer is a function of movie time; pauses are part of it. |

Every wave sample is a pure function of its time: each voice is resampled at its exact
position (16-tap Blackman-windowed sinc, 512 phases, cutoff 0.95 × the lower Nyquist
rate), so rendering any range gives the same samples whatever was rendered before, and
the output is the same on every platform (filter table from the pure-Rust `libm`, `f32`
in a fixed summation order; the golden test hash is the same in debug, release, on i686
and on wasm32). MIDI goes through a synthesizer, which
has state: rendering is continuous from where it starts, and starting elsewhere (a seek)
starts a fresh synthesizer and catches the stream up like `MSMIX` resuming a stream, so
notes held across the seek point are not heard until struck again. The output from a
given start is therefore always the same, whatever was rendered before
(`Synthesizer::reset` alone would keep the chorus' modulation phase). In real time the
fresh synthesizer is a spare made beforehand on the UI thread (see
[Real-time playback](#real-time-playback)). Events are applied at `rustysynth`'s
64-sample blocks (1.5 ms at 44.1 kHz).

## MIDI

3DMM played its MIDI through the Windows MIDI mapper (General MIDI, usually the sound
card's or Microsoft's GS wavetable synthesizer). `mm-audio` uses
[`rustysynth`](https://github.com/sinshu/rustysynth) (MIT, pure Rust, builds for wasm;
it has two small `unsafe` slice casts in its file reader) with a General MIDI SoundFont, reverb and chorus on. Its level
(`synth::MIDI_GAIN`) matches `mmmovie`'s FluidSynth path (`-g 0.6`); the Windows
synthesizer's level relative to the waves is not known. A SoundFont is checked before `rustysynth` reads it (`soundfont::validate`): `rustysynth`
allocates every chunk at its declared size first, so a corrupt length would abort the
process on a failed allocation; every length is checked against the file, the preset,
instrument and bag indices against their tables, and the `pdta` tables are capped at
65 536 records each (their indices are 16-bit) and about 64 MB of parsed objects in all
(a 4-byte bag record becomes a ~200-byte zone and region, generators or not;
GeneralUser GS needs 3.5 MB). After parsing, every sample a preset can play must have a
sample rate of 1 Hz to 384 kHz and lie in the sample data (`soundfont::check_regions`).

A font that loads could still make `rustysynth`'s oscillator read past its sample data
(fuzzing found a 16.8 MHz sample rate doing it): a looping voice steps
`sample rate / output rate × 2^(pitch change / 12)` samples per output sample and wraps
back once per sample, so a step longer than its loop walks out of the samples, an index
panic, and on wasm an abort that nothing can catch. So before a movie's music plays, the
mixer checks the font against the music at the output rate (`soundfont::check_playable`,
mirroring the oscillator): for every region a key of the music can strike, the largest
pitch change (scale tuning, tuning, LFO and envelope modulation, the modulation wheel,
and the channel's pitch wheel and tuning as far as the music's registered-parameter
data entries can set them, `soundfont::MidiReach`) must not step past its loop.
GeneralUser GS passes for every song of the library at 44.1 and 48 kHz (the songs set
bend ranges of 2 and 4).

Music that does not pass is played with a guard (`soundfont::NoteGuard`). The check
above takes the worst of all its songs, channels and presets together, and fan-made
songs set bend ranges and tunings of up to 127 semitones somewhere. The guard follows each
channel's bank, program, bend range, tuning and wheel as the synthesizer does, and works
out the pitch changes each note's own regions can take: a note that steps too far at its
channel's present pitch is left out, and a message moving the pitch further than a note
struck on its channel can go silences that channel first (All Sound Off). So no voice
ever renders a step it can't take, and everything else sounds as it would without the
guard. Notes left out are counted (`Mixer::midi_left_out`) and reported. Where panics
unwind, the mixer still catches one as a last resort, and it silences MIDI if the
synthesizer's output goes infinite or NaN (extreme filter, envelope or modulation
values): `Mixer::midi_failed`, which `mmmovie` and the player's status line report.
`rustysynth` reads SF2 only: SF3
(Vorbis-compressed) fonts are skipped by the search, and still usable with the FluidSynth
engine.

### Finding a SoundFont

In order: an explicit path (`--soundfont FILE` for `mmmovie` and `movie-player`, or the
player's "SoundFont…" button, which is remembered as `soundfont = FILE` in the settings
file), `$MM_SOUNDFONT`, then the first General MIDI-looking `.sf2`
(FluidR3_GM, GeneralUser, …) in `/usr/share/soundfonts`, `/usr/share/sounds/sf2`,
`/usr/local/share/soundfonts`, `/opt/homebrew/share/soundfonts`, `/Library/Audio/Sounds/Banks`,
`~/.local/share/soundfonts`, `~/Library/Audio/Sounds/Banks`, `%APPDATA%\3dmm-rs`,
`C:\soundfonts`, and `soundfonts/` next to the executable, or next to the `.app` bundle and
in its `Contents/Resources/soundfonts` on macOS (`mm_audio::soundfont::search_dirs`).
If there is none, MIDI is skipped and the reason is shown (player status line, `mmmovie`
message); the waves still play. Nothing is downloaded automatically.

### Licensing

No SoundFont is in the repository. Options considered:

- **GeneralUser GS** v2.0.3 (S. Christian Collins, 31 MB). Its licence (v2.0, "License of
  the complete work"): free use for music creation, and "Please feel free to use it in
  your software projects, and to modify the SoundFont bank or its packaging to suit your
  needs." Websites featuring it should "not link directly to my download files. Either
  link to my website, or provide your own local copy instead." The licence also says that
  some samples came from banks freely available online and the author can't be 100% sure
  where all of them originated, though none came from commercial packages; this is the
  one caveat, noted for anyone redistributing it commercially.
- **FluidR3_GM** (MIT): packaged by most Linux distributions (`soundfont-fluid`,
  `fluid-soundfont-gm`) and Homebrew; found automatically once installed. 141 MB
  uncompressed, too big to bundle.
- **TimGM6mb** (6 MB): GPL-2.0, so fine to install locally but not to bundle with an
  MIT-licensed release without care.

`scripts/get-soundfont.sh [DIR]` (and `scripts/get-soundfont.ps1 [DIR]` for PowerShell on
Windows) downloads GeneralUser GS v2.0.3 from the author's GitHub repository at a pinned
commit and checks a pinned SHA-256, into `~/.local/share/soundfonts` (`%APPDATA%\3dmm-rs`
on Windows) by default. Opt-in only. Both scripts are in the portable zips.

### The bundled SoundFont

The release zips bundle **GeneralUser GS** as `soundfonts/GeneralUser-GS.sf2`, with its
licence next to it as `soundfonts/GeneralUser-GS-LICENSE.txt`, so music plays with no
setup. On macOS they are inside the movie player's and movie editor's bundles instead
(`Contents/Resources/soundfonts`), because a quarantined app runs from a random path
where nothing next to it is found; the command-line tools look in the bundles beside
them. The licence allows it (use in software projects, repackaging), and the release is
our own hosted copy, as the author asks. `THIRD-PARTY-NOTICES.txt` and `PORTABLE.txt`
name it and its author. The release workflow downloads the font and its `LICENSE.txt`
from the author's repository at commit `97049183643d5fc5a9322a69c5b09efb667c6c3a` and
checks both SHA-256s (`9575028c…` for the `.sf2`, `7b32efef…` for the licence) before
`cargo xtask dist --soundfont … --soundfont-license …` adds them. Local `xtask dist` builds
without `--soundfont` leave it out, and `PORTABLE.txt` then explains how to get one. The
web apps serve their own copy from GitHub Pages ([web.md](web.md)).

## Real-time playback

`mm_audio::realtime` splits playback in two: a `Controller` on the UI thread and a
`Renderer` in the audio callback, joined by two preallocated lock-free rings (`rtrb`:
commands one way, objects to free the other) and atomics for the position, volume, mute,
latency and drift correction. The callback never locks, waits, allocates or frees
(`tests/realtime_alloc.rs` checks it with a counting allocator across a mixer swap, a
seek, a speed change and MIDI stream changes): a replaced mixer, or the MIDI synthesizer
a seek replaced, goes back to the UI thread to be freed, and the UI thread makes the
spare synthesizer the next seek will switch to. If the return ring is full, the commands
that would add to it wait for a later callback.

- **Clock.** The UI's movie clock is the master. Every tick the player calls
  `Controller::update(position, playing, speed)`. Navigation (scrubber, frame steps,
  scene jumps, rewind, ending a click pause) calls `Controller::seek()` first, so the
  new position is sent however close it is, and the audio starts afresh there (nothing
  rendered ahead is reused, MIDI restarts and catches up), as it would from a fresh start,
  even onto the very next frame. Otherwise commands go out only on a change, or when the
  audio is more than 150 ms (+ latency) away from the picture, and then the audio jumps
  there (also afresh). The drift is measured only from a callback that played the last
  command (its stamp carries the command's number), so a UI tick while the callback is
  applying a jump does not jump again. Commands are time-stamped (the system's monotonic clock; a capture's
  own clock): the renderer applies one at its next callback advanced by the time that
  passed since, and leads by the output latency (cpal's playback time stamp minus its
  callback time stamp; half the buffer only if a backend reports no delay), so what is heard lines up with what is shown. On `wasm32-unknown-unknown`
  there is no clock in `std`; commands are then applied as they arrive.
- **Drift.** The controller compares the last callback's time-stamped position with the
  picture (smoothed over UI ticks). A steady difference of more than 4 ms (the sound
  card's clock against the system's) is corrected by reading the mix up to 0.5 % faster
  or slower until it is gone, not by a jump.
- **Speed.** At ½×, 2× and 4× the mix is read at `speed` frames per output frame (linear
  interpolation): the sound stays in sync with the picture and plays slower or faster,
  pitch included, like a tape. The mute button (M) silences it. At 1× the output is the
  mixer's, sample for sample (back on whole frames once a drift correction ends).
- **Pause** outputs silence and keeps the position; **seek** and frame steps move it.
- **Volume** (slider) and **mute** ramp over one callback.
- "Wait for sound" pauses come from the timing model, which uses the sounds' true lengths
  (header lengths, which agree with the decoded ones).
- `AudioOut` backends: `CpalOut` (feature `cpal`: WASAPI, CoreAudio, ALSA/PulseAudio,
  WebAudio on wasm; the web player opens it after the first user gesture, see
  [web.md](web.md#sound)) and `CaptureOut`, a virtual device pumped by the caller's clock.
  `CpalOut` renders straight into `f32` device buffers and converts other formats
  through a buffer allocated when the stream is built. When the device goes away
  (`CpalOut::lost`: cpal reports the device or host unavailable or the stream
  invalidated; xruns, a busy device and other backend errors leave the stream playing),
  its callbacks stop for 5 s, or the default output changes (`default_change_check`, run
  every 2 s on a worker thread, except on CoreAudio and WASAPI, where cpal follows the
  default itself), the player drops the stream and opens the default device again, on a
  worker thread (opening can block), retrying after 0.5 s, 1 s, 2 s … up to 30 s
  (`output::Backoff`). A device that opens but fails again before it has played for a
  second counts as a failed try, so a flapping device backs off too. The movie's mixer
  is remade at the new device's rate and the sound resumes at the current position. While
  there is no output, the controller drops its commands (the renderer is gone), and
  while the renderer is away its backlog keeps only the newest load, position and speed.
  `movie-player --audio-capture OUT.wav` uses the latter: it records exactly what the
  player would play, also in headless runs, whose clock is virtual.

## Verification

- `cargo test -p mm-audio`: decoders (unit tests, proptest on malformed WAVE and MIDS),
  MIDI arbitration, the fade steps, the real-time path against the offline mix (odd
  callback sizes, mono and 4-channel devices, pause, seek, small seeks while playing,
  time-stamp compensation, drift slewing, 2×, mute), MIDI after a seek independent of
  what was rendered before, an allocation-free callback, and a golden hash
  of the mix of synthetic cues (two rates, overlap, offset, loop, volume, saturation,
  fade) plus "any range renders the same".
- With `MM_CONTENT_DIR` and `MM_MOVIES_DIR` (and optionally `MM_SOUNDFONT`),
  `tests/content.rs` decodes every sound of the library and the movies and mixes a part of
  every movie, and takes every library song through SMF and back byte for byte.
- Encoding: unit tests and proptest (any samples encode, decode to the predicted length;
  any bytes as an SMF are safe), fuzz targets `smf_import` and `adpcm_encode` (a minute
  each, clean), `examples/adpcm_survey.rs` for the quality against ffmpeg.
- Headless player (`movie-player Venus31.3mm --audio-capture out.wav --snap x.png --at 30`):
  the 30 s captured are bit-identical to `mmmovie audio` (waves and MIDI, offset 0). After
  `--seek-time 100`, the waves are bit-identical to the offline mix at 100 s.
- GSM 6.10 and MP3: `tests/packed.rs`, with a synthetic tone and noise; the GSM output's hash
  is that of libgsm's. The `wave_decode` fuzz target also checks that the length is the one
  the timing uses. `.mp3` files: `tests/mp3_files.rs` (length, alignment and samples against
  what ffmpeg gave), and the `mp3_file` fuzz target.
- Against `mmmovie video --audio-engine ffmpeg` (ffmpeg's resampler and mixer), waves only:
  same length to the sample, envelope lag 0 ms, same level; on Venus31, Hospital, The Book,
  Space and Jungle the sample correlation is 0.9997–0.99997 and the difference −32 dB
  (Venus31, whose explosions saturate) to −42 dB (resampler differences); 50 ms-envelope
  correlation ≥ 0.9999. With MIDI
  (FluidSynth vs `rustysynth`, same GeneralUser GS font), 50 ms-envelope correlation 0.99
  (Venus31, Space), same overall level; the MIDI-only City Tour 0.76 (two different
  synthesizers), first note 0.3 ms apart.
- Onsets: wave cues starting in silence become audible a median 0.3–10 ms after their cue
  (the sounds' own attacks), never before.
- The real device: `cargo run -p mm-audio --features cpal --example play -- MOVIE 4`
  (PipeWire/ALSA here: 48 kHz, ~37 ms latency, audio within ~25 ms of the clock).

## Open issues

- The Windows MIDI synthesizer's sound and level relative to the waves are unknown; any GM
  SoundFont is an approximation.
- AudioMan's resampler and voice limit (12) are not reproduced; its 22 kHz output is
  replaced by the device rate.
- At non-1× speeds MIDI is resampled with the rest (pitch shifts); a tempo-only mode would
  need the synthesizer driven at speed.
