#![cfg(feature = "media")]

use std::{
    fs,
    io::{self, Cursor, Read},
    path::Path,
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use soundskip::media::{self, Clock, Control, DecodeEvent, DecodeOptions, EndStatus, MediaError};

fn ffmpeg(args: &[&str], output: &Path) {
    let executable = std::env::var_os("SOUNDSKIP_FFMPEG").unwrap_or_else(|| "ffmpeg".into());
    let result = Command::new(executable)
        .args(["-v", "error", "-nostdin", "-y"])
        .args(args)
        .arg(output)
        .output()
        .expect("install local FFmpeg to generate nonmusic fixtures");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

fn source(path: &Path) {
    ffmpeg(
        &[
            "-f",
            "lavfi",
            "-i",
            "anoisesrc=color=white:sample_rate=48000:seed=42:duration=1.25",
            "-f",
            "lavfi",
            "-i",
            "anoisesrc=color=white:sample_rate=48000:seed=89:duration=1.25",
            "-filter_complex",
            "[0:a]lowpass=f=1800,volume=0.5[l];[1:a]lowpass=f=1300,volume=0.25[r];[l][r]join=inputs=2:channel_layout=stereo[a]",
            "-map",
            "[a]",
            "-c:a",
            "pcm_s16le",
        ],
        path,
    );
}

fn collect(path: &Path) -> (Vec<i16>, media::DecodeSummary) {
    let mut out = Vec::new();
    let summary = media::decode_file(path, &DecodeOptions::default(), |event| {
        if let DecodeEvent::Samples(block) = event {
            assert_eq!(block.start_sample, out.len() as u64);
            assert!(block.samples.len() <= 800);
            out.extend_from_slice(block.samples);
        }
        Control::Continue
    })
    .unwrap();
    (out, summary)
}

fn correlation(a: &[i16], b: &[i16]) -> f64 {
    assert_eq!(a.len(), b.len());
    let aa: f64 = a.iter().map(|a| f64::from(*a).powi(2)).sum();
    let bb: f64 = b.iter().map(|b| f64::from(*b).powi(2)).sum();
    let ab: f64 = a
        .iter()
        .zip(b)
        .map(|(a, b)| f64::from(*a) * f64::from(*b))
        .sum();
    ab / (aa * bb).sqrt()
}

#[test]
#[ignore = "requires local FFmpeg; generates seeded stereo noise only"]
fn real_stereo_aac_adts_and_m4a_match_decoder_pcm_clock_and_mix() {
    let dir = tempfile::tempdir().unwrap();
    let original = dir.path().join("source.wav");
    source(&original);
    for extension in ["aac", "m4a"] {
        let encoded = dir.path().join(format!("stereo.{extension}"));
        ffmpeg(
            &[
                "-i",
                original.to_str().unwrap(),
                "-c:a",
                "aac",
                "-b:a",
                "128k",
            ],
            &encoded,
        );
        let (actual, summary) = collect(&encoded);
        assert_eq!(
            summary.source.channels, 2,
            "actual stereo must reach the decoder"
        );
        assert_eq!(summary.source.sample_rate, 48000);
        assert_eq!(summary.source.clock, Clock::DecodedPcm);
        assert_eq!(
            summary.progress.decoded_frames, 61440,
            "priming and final padding are retained"
        );
        assert_eq!(actual.len(), 10240);
        assert_eq!(
            summary.end,
            if extension == "m4a" {
                EndStatus::DeclaredDurationReached
            } else {
                EndStatus::UnverifiedEof
            }
        );
        let reference = dir.path().join(format!("reference-{extension}.wav"));
        let raw_packets = dir.path().join("raw-packets.aac");
        let reference_input = if extension == "m4a" {
            // Remuxing removes both edit-list priming and the shortened final packet duration.
            ffmpeg(
                &[
                    "-ignore_editlist",
                    "1",
                    "-i",
                    encoded.to_str().unwrap(),
                    "-c:a",
                    "copy",
                    "-f",
                    "adts",
                ],
                &raw_packets,
            );
            let edit_applied = dir.path().join("edit-applied.wav");
            ffmpeg(
                &["-i", encoded.to_str().unwrap(), "-c:a", "pcm_f32le"],
                &edit_applied,
            );
            let (_, edited) = collect(&edit_applied);
            assert!(edited.progress.decoded_frames < summary.progress.decoded_frames);
            &raw_packets
        } else {
            &encoded
        };
        ffmpeg(
            &["-i", reference_input.to_str().unwrap(), "-c:a", "pcm_f32le"],
            &reference,
        );
        let (expected, reference_summary) = collect(&reference);
        assert_eq!(
            summary.progress.decoded_frames,
            reference_summary.progress.decoded_frames
        );
        assert!(
            correlation(&actual, &expected) > 0.999,
            "{extension}: independent decoder and checked stereo average"
        );
        let byte_len = fs::metadata(&encoded).unwrap().len();
        let mut from_seekable = Vec::new();
        media::decode_seekable(
            Cursor::new(fs::read(&encoded).unwrap()),
            Some(byte_len),
            Some(extension),
            &DecodeOptions::default(),
            |event| {
                if let DecodeEvent::Samples(block) = event {
                    from_seekable.extend_from_slice(block.samples);
                }
                Control::Continue
            },
        )
        .unwrap();
        assert_eq!(from_seekable, actual);
    }
}

struct Progressive {
    cursor: Cursor<Vec<u8>>,
    bytes_read: Arc<AtomicUsize>,
}

impl Read for Progressive {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let len = buf.len().min(113);
        let n = self.cursor.read(&mut buf[..len])?;
        self.bytes_read.fetch_add(n, Ordering::Relaxed);
        Ok(n)
    }
}

#[test]
#[ignore = "requires local FFmpeg; generates seeded stereo noise only"]
fn progressive_adts_mp3_and_faststart_m4a_emit_without_whole_input() {
    let dir = tempfile::tempdir().unwrap();
    let original = dir.path().join("source.wav");
    source(&original);
    for (extension, codec) in [("aac", "aac"), ("mp3", "libmp3lame"), ("m4a", "aac")] {
        let encoded = dir.path().join(format!("stream.{extension}"));
        let mut args = vec![
            "-i",
            original.to_str().unwrap(),
            "-c:a",
            codec,
            "-b:a",
            "128k",
        ];
        if extension == "m4a" {
            args.extend(["-movflags", "+faststart"]);
        }
        ffmpeg(&args, &encoded);
        let bytes = fs::read(&encoded).unwrap();
        let len = bytes.len();
        let counter = Arc::new(AtomicUsize::new(0));
        let reader = Progressive {
            cursor: Cursor::new(bytes),
            bytes_read: counter.clone(),
        };
        let mut saw_early = false;
        let mut actual = Vec::new();
        let summary = media::decode_reader(
            reader,
            Some(extension),
            &DecodeOptions::default(),
            |event| {
                if let DecodeEvent::Samples(block) = event {
                    saw_early |= counter.load(Ordering::Relaxed) < len;
                    actual.extend_from_slice(block.samples);
                }
                Control::Continue
            },
        )
        .unwrap();
        assert!(saw_early, "{extension}: must deliver pre-EOF");
        assert_eq!(summary.source.channels, 2);
        let (expected, _) = collect(&encoded);
        assert_eq!(
            actual, expected,
            "{extension}: seeking capability must not change samples"
        );
    }
}

#[test]
#[ignore = "requires local FFmpeg; generates seeded stereo noise only"]
fn seek_dependent_m4a_truncation_and_unsupported_codec_fail_conservatively() {
    let dir = tempfile::tempdir().unwrap();
    let original = dir.path().join("source.wav");
    source(&original);
    let m4a = dir.path().join("tail-moov.m4a");
    ffmpeg(&["-i", original.to_str().unwrap(), "-c:a", "aac"], &m4a);
    let bytes = fs::read(&m4a).unwrap();
    let result = media::decode_reader(
        Progressive {
            cursor: Cursor::new(bytes),
            bytes_read: Arc::default(),
        },
        Some("m4a"),
        &DecodeOptions::default(),
        |_| Control::Continue,
    );
    assert!(
        result.is_err(),
        "tail-moov requires seekable input; no whole-file fallback"
    );
    let fast = dir.path().join("fast.m4a");
    ffmpeg(
        &[
            "-i",
            original.to_str().unwrap(),
            "-c:a",
            "aac",
            "-movflags",
            "+faststart",
        ],
        &fast,
    );
    let mut bytes = fs::read(&fast).unwrap();
    bytes.truncate(bytes.len() - 300);
    let result = media::decode_seekable(
        Cursor::new(bytes.clone()),
        Some(bytes.len() as u64),
        Some("m4a"),
        &DecodeOptions::default(),
        |_| Control::Continue,
    );
    assert!(
        matches!(
            result,
            Err(MediaError::Truncated { .. }) | Err(MediaError::Decode(_)) | Err(MediaError::Io(_))
        ),
        "{result:?}"
    );
    let adts = dir.path().join("truncated.aac");
    ffmpeg(&["-i", original.to_str().unwrap(), "-c:a", "aac"], &adts);
    let mut bytes = fs::read(&adts).unwrap();
    bytes.pop();
    let result = media::decode_reader(
        Cursor::new(bytes),
        Some("aac"),
        &DecodeOptions::default(),
        |_| Control::Continue,
    );
    if let Ok(summary) = result {
        assert_eq!(summary.end, EndStatus::UnverifiedEof);
    }
    let unsupported = dir.path().join("unsupported.wav");
    ffmpeg(
        &["-i", original.to_str().unwrap(), "-c:a", "adpcm_ima_wav"],
        &unsupported,
    );
    assert!(
        media::decode_file(&unsupported, &DecodeOptions::default(), |_| {
            Control::Continue
        })
        .is_err()
    );
}

#[test]
#[ignore = "requires local FFmpeg; generates seeded stereo noise only"]
fn ordinary_mp3_decodes_without_changing_exact_mp3_anchor_path() {
    let dir = tempfile::tempdir().unwrap();
    let original = dir.path().join("source.wav");
    source(&original);
    let mp3 = dir.path().join("ordinary.mp3");
    ffmpeg(
        &[
            "-i",
            original.to_str().unwrap(),
            "-c:a",
            "libmp3lame",
            "-b:a",
            "128k",
        ],
        &mp3,
    );
    let (samples, summary) = collect(&mp3);
    assert_eq!(summary.source.sample_rate, 48000);
    assert_eq!(summary.source.channels, 2);
    assert!(
        samples.len() > 10000,
        "raw decoded clock retains priming and padding"
    );
    assert!(
        soundskip::mp3::Mp3Audio::read_mp3(&mp3).is_err(),
        "exact MP3 path still rejects seek headers"
    );
    let mut bytes = fs::read(&mp3).unwrap();
    bytes.truncate(bytes.len() - 300);
    let result = media::decode_reader(
        Cursor::new(bytes),
        Some("mp3"),
        &DecodeOptions::default(),
        |_| Control::Continue,
    );
    assert!(
        matches!(result, Err(MediaError::Truncated { .. })),
        "{result:?}"
    );
}
