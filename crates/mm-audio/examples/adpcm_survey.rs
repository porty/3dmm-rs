//! Measure the MS ADPCM encoder on real sounds: `adpcm_survey WORKDIR FILES...` takes
//! every `WAVE` chunk of the chunky files, converts it as the sound import does (11 025 Hz
//! 8-bit mono), encodes it with `mm_audio::adpcm` and, when `ffmpeg` is on the path, with
//! ffmpeg's `adpcm_ms` (256-byte blocks), and prints the SNR of each decoded result
//! against the 8-bit source. Sounds that are already 11 025 Hz MS ADPCM (retail imports)
//! are also re-encoded from their decoding, and the block headers compared.
use std::process::Command;

use mm_audio::{adpcm, resample, wave};

fn snr(a: &[i16], b: &[f32]) -> f64 {
    let (mut s, mut n) = (0f64, 0f64);
    for (x, y) in a.iter().zip(b) {
        let x = f64::from(*x) / 32768.0;
        s += x * x;
        n += (x - f64::from(*y)).powi(2);
    }
    10.0 * (s / n.max(1e-30)).log10()
}

fn pcm8_wave(b: &[u8]) -> Vec<u8> {
    let mut w = b"RIFF".to_vec();
    w.extend((36 + b.len() as u32).to_le_bytes());
    w.extend(b"WAVEfmt ");
    w.extend(16u32.to_le_bytes());
    w.extend(1u16.to_le_bytes());
    w.extend(1u16.to_le_bytes());
    w.extend(11025u32.to_le_bytes());
    w.extend(11025u32.to_le_bytes());
    w.extend(1u16.to_le_bytes());
    w.extend(8u16.to_le_bytes());
    w.extend(b"data");
    w.extend((b.len() as u32).to_le_bytes());
    w.extend(b);
    w
}

fn main() {
    let mut a = std::env::args().skip(1);
    let dir = std::path::PathBuf::from(a.next().expect("WORKDIR"));
    std::fs::create_dir_all(&dir).unwrap();
    let layout = adpcm::Layout::mono(11_025);
    let ffmpeg = Command::new("ffmpeg").arg("-version").output().is_ok();
    let mut seen = std::collections::HashSet::new();
    let (mut ours_sum, mut retail_sum, mut ff_sum, mut count, mut ff_count) = (0.0, 0.0, 0.0, 0, 0);
    let (mut same_pred, mut same_delta, mut blocks) = (0, 0, 0);
    for p in a {
        let Ok(f) = mm_chunky::ChunkyFile::open(&p) else {
            continue;
        };
        for c in f.chunks_with_tag(mm_core::ChunkTag::new(b"WAVE")) {
            let Ok(d) = f.data(c) else { continue };
            if !seen.insert(d.to_vec()) {
                continue;
            }
            let Ok(pcm) = wave::decode(&d) else { continue };
            let samples = if pcm.rate == 11_025 {
                pcm.samples.clone()
            } else {
                let k = resample::Kernel::new(pcm.rate, 11_025);
                let step = f64::from(pcm.rate) / 11_025.0;
                let n = pcm.samples.len() as u64 * 11_025 / u64::from(pcm.rate);
                (0..n)
                    .map(|i| k.sample(&pcm.samples, i as f64 * step, false))
                    .collect()
            };
            let bytes: Vec<u8> = samples
                .iter()
                .map(|&v| ((v * 128.0).round() + 128.0).clamp(0.0, 255.0) as u8)
                .collect();
            let src: Vec<i16> = bytes.iter().map(|&b| adpcm::widen_u8(b)).collect();
            if src.len() < 2 {
                continue;
            }
            let retail = adpcm::wave(&src, layout, adpcm::Rounding::TowardZero).unwrap();
            let qr = snr(&src, &wave::decode(&retail).unwrap().samples);
            let ours = adpcm::wave(&src, layout, adpcm::Rounding::Nearest).unwrap();
            let q = snr(&src, &wave::decode(&ours).unwrap().samples);
            ours_sum += q;
            retail_sum += qr;
            count += 1;
            let mut line = format!(
                "{} {}: {} samples, ours {q:.2} dB (truncating as msadpcm.acm {qr:.2} dB)",
                count,
                wave::parse(&d).unwrap().format.describe(),
                src.len()
            );
            if ffmpeg {
                let i = dir.join("in.wav");
                let o = dir.join("ff.wav");
                std::fs::write(&i, pcm8_wave(&bytes)).unwrap();
                let ok = Command::new("ffmpeg")
                    .args(["-v", "error", "-y", "-i"])
                    .arg(&i)
                    .args(["-c:a", "adpcm_ms", "-block_size", "256"])
                    .arg(&o)
                    .status()
                    .is_ok_and(|s| s.success());
                if ok
                    && let Ok(fd) = std::fs::read(&o)
                    && let Ok(fp) = wave::decode(&fd)
                {
                    let qf = snr(&src, &fp.samples);
                    ff_sum += qf;
                    ff_count += 1;
                    line += &format!(", ffmpeg {qf:.2} dB");
                }
            }
            // A retail import: re-encode its decoding and compare the block headers.
            let w = wave::parse(&d).unwrap();
            if w.format.tag == 2 && w.format.rate == 11_025 && w.format.block_align == 256 {
                let data = &retail[90..];
                for (r, o) in w.data.chunks(256).zip(data.chunks(256)) {
                    if r.len() < 7 || o.len() < 7 {
                        continue;
                    }
                    blocks += 1;
                    same_pred += usize::from(r[0] == o[0]);
                    same_delta += usize::from(r[..3] == o[..3]);
                }
            }
            println!("{line}");
        }
    }
    println!(
        "{count} sounds: mean SNR ours {:.2} dB, truncating {:.2} dB{}",
        ours_sum / f64::from(count.max(1)),
        retail_sum / f64::from(count.max(1)),
        if ff_count > 0 {
            format!(
                ", ffmpeg adpcm_ms {:.2} dB ({ff_count})",
                ff_sum / f64::from(ff_count)
            )
        } else {
            String::new()
        }
    );
    if blocks > 0 {
        println!(
            "retail imports re-encoded: {blocks} blocks, same predictor {same_pred}, same predictor and delta {same_delta}"
        );
    }
}
