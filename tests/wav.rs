mod common;

use common::{audio, fixture, samples, write_wav};
use soundskip::{PcmAudio, mark, resolve};

#[test]
fn wav_roundtrip_preserves_exact_pcm() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("reference.wav");
    write_wav(&path, &samples(1_000, 2_000));
    let loaded = PcmAudio::read_wav(&path).unwrap();
    assert_eq!(mark(&loaded, "demo", 2_000, 4_000).unwrap(), fixture());
    assert_eq!(
        resolve(&loaded, "demo", &fixture()).unwrap(),
        resolve(&audio(1_000, 2_000), "demo", &fixture()).unwrap()
    );
}

#[test]
fn rejects_audio_that_would_need_conversion() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unsupported.wav");
    for (channels, sample_rate, bits_per_sample, sample_format) in [
        (2, 8_000, 16, hound::SampleFormat::Int),
        (1, 16_000, 16, hound::SampleFormat::Int),
        (1, 8_000, 8, hound::SampleFormat::Int),
        (1, 8_000, 24, hound::SampleFormat::Int),
        (1, 8_000, 32, hound::SampleFormat::Float),
    ] {
        let spec = hound::WavSpec {
            channels,
            sample_rate,
            bits_per_sample,
            sample_format,
        };
        let mut writer = hound::WavWriter::create(&path, spec).unwrap();
        for _ in 0..16 {
            if sample_format == hound::SampleFormat::Float {
                writer.write_sample(0.25_f32).unwrap();
            } else {
                writer.write_sample(123_i32).unwrap();
            }
        }
        writer.finalize().unwrap();
        assert!(PcmAudio::read_wav(&path).is_err(), "{spec:?}");
    }
}

#[test]
fn rejects_missing_malformed_and_truncated_wav_files() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bad.wav");
    assert!(PcmAudio::read_wav(&path).is_err());
    std::fs::write(&path, b"not a WAV").unwrap();
    assert!(PcmAudio::read_wav(&path).is_err());
    write_wav(&path, &samples(1_000, 2_000));
    let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
    file.set_len(file.metadata().unwrap().len() - 1).unwrap();
    assert!(PcmAudio::read_wav(&path).is_err());
}
