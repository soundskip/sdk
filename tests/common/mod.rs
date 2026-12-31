#![allow(dead_code)]

use std::path::Path;

use soundskip::{Manifest, PcmAudio};

pub fn anchor(k: i64) -> Vec<i16> {
    (0..8_000)
        .map(|i| ((i * i * k + 7_919 * i + 31 * k) % 60_001 - 30_000) as i16)
        .collect()
}

pub fn samples(prefix_ms: usize, gap_ms: usize) -> Vec<i16> {
    let mut result = vec![123; prefix_ms * 8];
    result.extend(anchor(1));
    result.extend(vec![-456; gap_ms * 8]);
    result.extend(anchor(2));
    result
}

pub fn audio(prefix_ms: usize, gap_ms: usize) -> PcmAudio {
    PcmAudio::from_samples(&samples(prefix_ms, gap_ms))
}

pub fn fixture() -> Manifest {
    Manifest::from_json(include_str!("../../examples/demo.json")).unwrap()
}

pub fn write_wav(path: &Path, samples: &[i16]) {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 8_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::create(path, spec).unwrap();
    for sample in samples {
        writer.write_sample(*sample).unwrap();
    }
    writer.finalize().unwrap();
}
