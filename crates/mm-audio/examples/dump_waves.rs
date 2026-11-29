//! Write every WAVE chunk of chunky files as `<dir>/<n>.wav` and its decoding as
//! `<dir>/<n>.f32` (mono f32le): `dump_waves DIR FILES...` (for checking the decoder
//! against another one, e.g. ffmpeg).
fn main() {
    let mut a = std::env::args().skip(1);
    let dir = std::path::PathBuf::from(a.next().expect("DIR"));
    let mut n = 0;
    for p in a {
        let Ok(f) = mm_chunky::ChunkyFile::open(&p) else {
            continue;
        };
        for c in f.chunks_with_tag(mm_core::ChunkTag::new(b"WAVE")) {
            let Ok(d) = f.data(c) else { continue };
            std::fs::write(dir.join(format!("{n}.wav")), &d).unwrap();
            if let Ok(pcm) = mm_audio::wave::decode(&d) {
                let b: Vec<u8> = pcm.samples.iter().flat_map(|s| s.to_le_bytes()).collect();
                std::fs::write(dir.join(format!("{n}.f32")), b).unwrap();
            }
            n += 1;
        }
    }
    println!("{n} waves");
}
