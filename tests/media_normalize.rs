#![cfg(feature = "media")]

use std::{
    io::{self, Cursor, Read},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use soundskip::media::{
    self, CancellationToken, Clock, Control, DecodeEvent, DecodeOptions, EndStatus, MediaError,
};

fn wav(
    rate: u32,
    channels: u16,
    bits: u16,
    float: bool,
    mask: Option<u32>,
    data: &[u8],
) -> Vec<u8> {
    let mut fmt = Vec::new();
    fmt.extend_from_slice(
        &(if mask.is_some() {
            0xfffe_u16
        } else if float {
            3
        } else {
            1
        })
        .to_le_bytes(),
    );
    fmt.extend_from_slice(&channels.to_le_bytes());
    fmt.extend_from_slice(&rate.to_le_bytes());
    let align = channels * (bits / 8);
    fmt.extend_from_slice(&(rate * u32::from(align)).to_le_bytes());
    fmt.extend_from_slice(&align.to_le_bytes());
    fmt.extend_from_slice(&bits.to_le_bytes());
    if let Some(mask) = mask {
        fmt.extend_from_slice(&22_u16.to_le_bytes());
        fmt.extend_from_slice(&bits.to_le_bytes());
        fmt.extend_from_slice(&mask.to_le_bytes());
        fmt.extend_from_slice(&(if float { 3_u32 } else { 1 }).to_le_bytes());
        fmt.extend_from_slice(&[0, 0, 16, 0, 128, 0, 0, 170, 0, 56, 155, 113]);
    }
    let mut out = b"RIFF".to_vec();
    out.extend_from_slice(&(20 + fmt.len() as u32 + data.len() as u32).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&(fmt.len() as u32).to_le_bytes());
    out.extend(fmt);
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(data);
    out
}

fn decode(bytes: Vec<u8>, block_samples: usize) -> (Vec<i16>, media::DecodeSummary) {
    let mut samples = Vec::new();
    let mut last_progress = media::DecodeProgress::default();
    let options = DecodeOptions {
        block_samples,
        ..Default::default()
    };
    let summary = media::decode_reader(Cursor::new(bytes), Some("wav"), &options, |event| {
        match event {
            DecodeEvent::Samples(block) => {
                assert_eq!(block.start_sample, samples.len() as u64);
                assert!(!block.samples.is_empty() && block.samples.len() <= block_samples);
                samples.extend_from_slice(block.samples);
            }
            DecodeEvent::Progress(progress) => {
                assert!(progress.input_bytes_read >= last_progress.input_bytes_read);
                assert!(progress.decoded_frames >= last_progress.decoded_frames);
                assert!(progress.output_samples >= last_progress.output_samples);
                last_progress = progress;
            }
            DecodeEvent::Opened(info) => assert_eq!(info.clock, Clock::DecodedPcm),
        }
        Control::Continue
    })
    .unwrap();
    assert_eq!(summary.progress.output_samples, samples.len() as u64);
    assert_eq!(summary.progress, last_progress);
    (samples, summary)
}

#[test]
fn converts_pcm_formats_without_gain_or_channel_overflow() {
    for (bits, float, frame) in [
        (8, false, vec![160, 96]),
        (
            16,
            false,
            [8192_i16.to_le_bytes(), (-8192_i16).to_le_bytes()].concat(),
        ),
        (24, false, vec![0, 0, 32, 0, 0, 224]),
        (
            32,
            false,
            [536870912_i32.to_le_bytes(), (-536870912_i32).to_le_bytes()].concat(),
        ),
        (
            32,
            true,
            [0.25_f32.to_le_bytes(), (-0.25_f32).to_le_bytes()].concat(),
        ),
        (
            64,
            true,
            [0.25_f64.to_le_bytes(), (-0.25_f64).to_le_bytes()].concat(),
        ),
    ] {
        let (samples, summary) = decode(wav(8000, 2, bits, float, None, &frame.repeat(803)), 37);
        assert!(
            samples.iter().all(|sample| *sample == 0),
            "bits={bits} float={float}"
        );
        assert_eq!(samples.len(), 803);
        assert_eq!(summary.source.channels, 2);
        assert_eq!(summary.end, EndStatus::DeclaredDurationReached);
    }
    let frame = [i16::MAX.to_le_bytes(), i16::MAX.to_le_bytes()].concat();
    assert_eq!(
        decode(wav(8000, 2, 16, false, None, &frame.repeat(10)), 3).0,
        vec![i16::MAX; 10]
    );
    let frame = [12000_i16.to_le_bytes(), 0_i16.to_le_bytes()].concat();
    assert_eq!(
        decode(wav(8000, 2, 16, false, None, &frame.repeat(10)), 3).0,
        vec![6000; 10]
    );
}

#[test]
fn mixes_surround_by_channel_mask_without_lfe() {
    let frame: Vec<u8> = [1000_i16, 2000, 3000, 32000, 5000, 6000]
        .into_iter()
        .flat_map(i16::to_le_bytes)
        .collect();
    let (samples, summary) = decode(wav(8000, 6, 16, false, Some(0x3f), &frame.repeat(100)), 7);
    assert_eq!(summary.source.channel_mask, 0x3f);
    assert_eq!(samples, vec![3400; 100]);
}

#[test]
fn normalizes_rates_with_exact_counts_and_packet_independent_blocks() {
    for rate in [1000, 8000, 11025, 16000, 22050, 44100, 48000, 96000, 192000] {
        let frames = rate as usize / 10 + 7;
        let data: Vec<u8> = (0..frames)
            .flat_map(|i| {
                let value = if i == frames / 2 { 24000_i16 } else { 0 };
                value.to_le_bytes()
            })
            .collect();
        let bytes = wav(rate, 1, 16, false, None, &data);
        let (a, summary) = decode(bytes.clone(), 1);
        let (b, _) = decode(bytes, 997);
        assert_eq!(a, b, "rate={rate}");
        assert_eq!(
            a.len() as u64,
            (frames as u64 * 8000).div_ceil(u64::from(rate))
        );
        assert_eq!(summary.progress.decoded_frames, frames as u64);
        let peak = a
            .iter()
            .enumerate()
            .max_by_key(|(_, sample)| sample.abs())
            .unwrap()
            .0;
        let expected = frames / 2 * 8000 / rate as usize;
        assert!(
            peak.abs_diff(expected) <= 1,
            "rate={rate}, peak={peak}, expected={expected}"
        );
    }
}

#[test]
fn anti_alias_filter_rejects_above_nyquist_and_preserves_passband() {
    fn rms(frequency: f64) -> f64 {
        let data: Vec<u8> = (0..48000)
            .flat_map(|i| {
                let value = (16000.0
                    * (std::f64::consts::TAU * frequency * f64::from(i) / 48000.0).sin())
                    as i16;
                value.to_le_bytes()
            })
            .collect();
        let (samples, _) = decode(wav(48000, 1, 16, false, None, &data), 800);
        let middle = &samples[100..7900];
        (middle
            .iter()
            .map(|sample| f64::from(*sample).powi(2))
            .sum::<f64>()
            / middle.len() as f64)
            .sqrt()
    }
    let pass = rms(1000.0);
    let stop = rms(7000.0);
    assert!((11200.0..11400.0).contains(&pass), "pass={pass}");
    assert!(stop < 5.0, "stop={stop}");
}

struct ShortReader {
    bytes: Cursor<Vec<u8>>,
    read: Arc<AtomicUsize>,
}

impl Read for ShortReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let len = buf.len().min(31);
        let n = self.bytes.read(&mut buf[..len])?;
        self.read.fetch_add(n, Ordering::Relaxed);
        Ok(n)
    }
}

#[test]
fn progressive_readers_emit_before_eof_and_cancellation_stops_reads() {
    let bytes = wav(48000, 1, 16, false, None, &vec![0; 48000 * 4]);
    let length = bytes.len();
    let read = Arc::new(AtomicUsize::new(0));
    let reader = ShortReader {
        bytes: Cursor::new(bytes),
        read: read.clone(),
    };
    let mut saw_samples = false;
    let error = media::decode_reader(reader, None, &DecodeOptions::default(), |event| {
        if let DecodeEvent::Samples(_) = event {
            saw_samples = true;
            assert!(read.load(Ordering::Relaxed) < length);
            Control::Cancel
        } else {
            Control::Continue
        }
    })
    .unwrap_err();
    assert!(saw_samples);
    assert!(matches!(error, MediaError::Cancelled));
    assert!(read.load(Ordering::Relaxed) < length / 2);
}

#[test]
fn limits_truncation_corruption_and_nonfinite_input_fail_closed() {
    let bytes = wav(8000, 1, 16, false, None, &vec![0; 16000]);
    let mut truncated = bytes.clone();
    truncated.truncate(truncated.len() - 101);
    let result = media::decode_reader(
        Cursor::new(truncated),
        None,
        &DecodeOptions::default(),
        |_| Control::Continue,
    );
    assert!(
        matches!(result, Err(MediaError::Truncated { .. })),
        "{result:?}"
    );
    for (input_limit, output_limit) in [(100, 10000), (100000, 10)] {
        let opts = DecodeOptions {
            max_input_bytes: input_limit,
            max_output_samples: output_limit,
            ..Default::default()
        };
        let result = media::decode_reader(Cursor::new(bytes.clone()), None, &opts, |_| {
            Control::Continue
        });
        assert!(matches!(result, Err(MediaError::Limit(_))), "{result:?}");
    }
    let token = CancellationToken::default();
    token.cancel();
    let options = DecodeOptions {
        cancellation: token,
        ..Default::default()
    };
    assert!(matches!(
        media::decode_reader(Cursor::new(bytes), None, &options, |_| panic!(
            "must not run"
        )),
        Err(MediaError::Cancelled)
    ));
    let bytes = wav(8000, 1, 32, true, None, &f32::NAN.to_le_bytes());
    assert!(matches!(
        media::decode_reader(Cursor::new(bytes), None, &DecodeOptions::default(), |_| {
            Control::Continue
        }),
        Err(MediaError::Decode(_))
    ));
    assert!(
        media::decode_reader(
            Cursor::new(vec![0; 200]),
            None,
            &DecodeOptions::default(),
            |_| Control::Continue
        )
        .is_err()
    );
}

#[test]
fn seekable_custom_reader_matches_nonseekable_wav() {
    let bytes = wav(44100, 1, 16, false, None, &vec![0; 8820]);
    let (expected, _) = decode(bytes.clone(), 800);
    let mut actual = Vec::new();
    media::decode_seekable(
        Cursor::new(bytes.clone()),
        Some(bytes.len() as u64),
        None,
        &DecodeOptions::default(),
        |event| {
            if let DecodeEvent::Samples(block) = event {
                actual.extend_from_slice(block.samples);
            }
            Control::Continue
        },
    )
    .unwrap();
    assert_eq!(actual, expected);
}
