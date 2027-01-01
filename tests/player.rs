#![cfg(feature = "player")]

use std::{ops::ControlFlow, path::Path, sync::atomic::AtomicBool};

use soundskip::{
    acoustic::{GapEvidence, Policy, Withheld},
    client::{self, Client, Response, ServerUrl},
    media,
    player::{self, Api, Clock, Completeness, Context, EpisodeKey, Error, Event, FileOptions},
};

fn key() -> EpisodeKey {
    EpisodeKey::new("a".repeat(64)).unwrap()
}

fn noise(seed: u64, count: usize) -> Vec<i16> {
    let mut state = seed;
    let mut smooth = 0.0;
    let mut previous = 0.0;
    (0..count)
        .map(|i| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let white = state as i32 as f64 / i32::MAX as f64;
            let t = i as f64 / 8000.0;
            let pole = 0.25 + 0.65 * (t * 1.73).sin().powi(2);
            smooth = pole * smooth + (1.0 - pole) * white;
            let high = white - previous;
            previous = white;
            ((0.55 * smooth + 0.2 * (t * 2.91).sin().powi(2) * high) * 18000.0) as i16
        })
        .collect()
}

fn wav(path: &Path, samples: &[i16]) {
    let mut writer = hound::WavWriter::create(
        path,
        hound::WavSpec {
            channels: 1,
            sample_rate: 8000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )
    .unwrap();
    for &sample in samples {
        writer.write_sample(sample).unwrap();
    }
    writer.finalize().unwrap();
}

fn response(manifest: &soundskip::Manifest) -> Response {
    Response {
        status: 200,
        headers: vec![("Content-Type".into(), "application/json".into())],
        body: serde_json::to_vec(manifest).unwrap(),
    }
}

#[test]
fn identify_lookup_and_complete_normalized_v1_workflow() {
    let identity =
        player::identify(player::PodcastKind::Guid, "public-podcast", "episode-one").unwrap();
    let key = identity.episode_key;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("source.wav");
    let samples = noise(123, 12 * 8000);
    wav(&path, &samples);
    let options = FileOptions::default();
    let document =
        player::mark_normalized_file(&path, &key, 4000, 8000, &options, &mut Context::default())
            .unwrap();
    assert_eq!(document.version, 1);
    assert_eq!(document.segments[0].algorithm, soundskip::ALGORITHM);
    assert_eq!(
        document,
        soundskip::mark_pcm_v1(
            &soundskip::PcmAudio::from_samples(&samples),
            key.as_str(),
            4000,
            8000
        )
        .unwrap()
    );
    let mut calls = 0;
    let transport = |request: &client::Request, _: &mut client::RequestContext<'_>| {
        calls += 1;
        assert_eq!(request.method(), client::Method::Get);
        assert!(request.body().is_empty());
        assert!(request.authorization().is_none());
        Ok(response(&document))
    };
    let mut api = Api::new(Client::new(
        ServerUrl::new("https://metadata.invalid").unwrap(),
        transport,
    ));
    let mut decoded = 0;
    let mut observer = |event| {
        if let Event::Decoded(progress) = event {
            decoded = progress.output_samples;
        }
        ControlFlow::Continue(())
    };
    let result = api
        .find_segments(
            &path,
            &key,
            &options,
            &mut Context {
                cancellation: None,
                progress: Some(&mut observer),
            },
        )
        .unwrap()
        .unwrap();
    assert_eq!(result.clock, Clock::DecodedPcm8000Hz);
    assert_eq!(result.resolution.segments[0].start_ms, 4000);
    assert_eq!(result.resolution.segments[0].end_ms, 8000);
    assert_eq!(decoded, samples.len() as u64);
    assert_eq!(
        result.decode.unwrap().end,
        media::EndStatus::DeclaredDurationReached
    );
    drop(api);
    assert_eq!(calls, 1);
}

#[test]
fn not_found_never_opens_file_and_errors_never_retry() {
    let mut calls = 0;
    let transport = |_: &client::Request, _: &mut client::RequestContext<'_>| {
        calls += 1;
        Ok(Response {
            status: 404,
            headers: vec![],
            body: vec![],
        })
    };
    let mut api = Api::new(Client::new(
        ServerUrl::new("https://metadata.invalid").unwrap(),
        transport,
    ));
    assert!(
        api.find_segments(
            "does-not-exist",
            &key(),
            &FileOptions::default(),
            &mut Context::default()
        )
        .unwrap()
        .is_none()
    );
    drop(api);
    assert_eq!(calls, 1);

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("source.wav");
    let samples = noise(123, 12 * 8000);
    wav(&path, &samples);
    let document = player::mark_normalized_file(
        &path,
        &key(),
        4000,
        8000,
        &FileOptions::default(),
        &mut Context::default(),
    )
    .unwrap();
    let mut repeated = samples.clone();
    repeated.extend_from_slice(&samples);
    wav(&path, &repeated);
    let mut calls = 0;
    let transport = |_: &client::Request, _: &mut client::RequestContext<'_>| {
        calls += 1;
        Ok(response(&document))
    };
    let mut api = Api::new(Client::new(
        ServerUrl::new("https://metadata.invalid").unwrap(),
        transport,
    ));
    assert!(matches!(
        api.find_segments(
            &path,
            &key(),
            &FileOptions::default(),
            &mut Context::default()
        ),
        Err(Error::Exact(soundskip::Error::AmbiguousAnchor { .. }))
    ));
    drop(api);
    assert_eq!(calls, 1);
}

#[test]
fn cancellation_limits_and_late_truncation_prevent_results() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("source.wav");
    wav(&path, &noise(123, 12 * 8000));
    let options = FileOptions::default();
    let document =
        player::mark_normalized_file(&path, &key(), 4000, 8000, &options, &mut Context::default())
            .unwrap();
    let flag = AtomicBool::new(true);
    assert!(matches!(
        player::resolve_file(
            &path,
            &key(),
            &document,
            &options,
            &mut Context {
                cancellation: Some(&flag),
                progress: None
            }
        ),
        Err(Error::Cancelled)
    ));
    let mut stop = |_| ControlFlow::Break(());
    assert!(matches!(
        player::resolve_file(
            &path,
            &key(),
            &document,
            &options,
            &mut Context {
                cancellation: None,
                progress: Some(&mut stop)
            }
        ),
        Err(Error::Cancelled)
    ));
    let mut late_stop = |event| match event {
        Event::Decoded(progress) if progress.output_samples > 88_000 => ControlFlow::Break(()),
        _ => ControlFlow::Continue(()),
    };
    assert!(matches!(
        player::resolve_file(
            &path,
            &key(),
            &document,
            &options,
            &mut Context {
                cancellation: None,
                progress: Some(&mut late_stop)
            }
        ),
        Err(Error::Cancelled)
    ));
    let token_options = options.clone();
    let token = token_options.decode.cancellation.clone();
    let mut cancel_at_final_progress = |event| {
        if matches!(event, Event::Exact(_)) {
            token.cancel();
        }
        ControlFlow::Continue(())
    };
    assert!(matches!(
        player::resolve_file(
            &path,
            &key(),
            &document,
            &token_options,
            &mut Context {
                cancellation: None,
                progress: Some(&mut cancel_at_final_progress)
            }
        ),
        Err(Error::Cancelled)
    ));
    let options = FileOptions::default();
    let mut limited = options.clone();
    limited.decode.max_output_samples = 1000;
    assert!(matches!(
        player::resolve_file(&path, &key(), &document, &limited, &mut Context::default()),
        Err(Error::Media(media::MediaError::Limit(_)))
    ));
    let profile =
        player::mark_acoustic_file(&path, 32019, 64043, true, &options, &mut Context::default())
            .unwrap();
    let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
    file.set_len(file.metadata().unwrap().len() - 8000).unwrap();
    assert!(
        player::resolve_acoustic_file(
            &path,
            profile,
            Policy::default(),
            &options,
            &mut Context::default()
        )
        .is_err()
    );
    assert!(
        player::mark_acoustic_file(&path, 32019, 64043, true, &options, &mut Context::default())
            .is_err()
    );
    assert!(
        player::resolve_file(&path, &key(), &document, &options, &mut Context::default()).is_err()
    );
    assert!(
        player::mark_normalized_file(&path, &key(), 4000, 8000, &options, &mut Context::default())
            .is_err()
    );
}

#[test]
fn local_acoustic_default_withholds_unknown_inside() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.wav");
    let listener = dir.path().join("listener.wav");
    let mut samples = noise(123, 12 * 8000);
    wav(&source, &samples);
    let options = FileOptions::default();
    let document = player::mark_acoustic_file(
        &source,
        32019,
        64043,
        true,
        &options,
        &mut Context::default(),
    )
    .unwrap();
    let known = player::resolve_acoustic_file(
        &source,
        document.clone(),
        Policy::default(),
        &options,
        &mut Context::default(),
    )
    .unwrap();
    assert_eq!(known.resolution.gap, GapEvidence::KnownMarkedAudio);
    assert!(known.resolution.interval.is_some());
    samples[32019..64043].copy_from_slice(&noise(567, 32024));
    wav(&listener, &samples);
    let unknown = player::resolve_acoustic_file(
        &listener,
        document,
        Policy::default(),
        &options,
        &mut Context::default(),
    )
    .unwrap();
    assert_eq!(unknown.resolution.withheld, Some(Withheld::UnknownGap));
    assert!(unknown.resolution.interval.is_none());
}

fn ffmpeg(input: &Path, output: &Path, args: &[&str]) {
    let executable = std::env::var_os("SOUNDSKIP_FFMPEG").unwrap_or_else(|| "ffmpeg".into());
    let result = std::process::Command::new(executable)
        .args(["-v", "error", "-nostdin", "-y", "-i"])
        .arg(input)
        .args(args)
        .arg(output)
        .output()
        .expect("install FFmpeg for generated nonmusic tests");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
#[ignore = "requires local FFmpeg; synthetic nonmusic audio only"]
fn aac_m4a_reencoding_runs_actual_decoder_and_conservative_acoustic_workflow() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.wav");
    wav(&source, &noise(123, 12 * 8000));
    let options = FileOptions::default();
    let document = player::mark_acoustic_file(
        &source,
        32019,
        64043,
        true,
        &options,
        &mut Context::default(),
    )
    .unwrap();
    let exact = player::mark_normalized_file(
        &source,
        &key(),
        4000,
        8000,
        &options,
        &mut Context::default(),
    )
    .unwrap();
    for (extension, sample_rate, channels, bitrate, priming) in [
        ("aac", "8000", "1", "32k", 1024),
        ("m4a", "8000", "1", "32k", 1024),
        ("m4a", "48000", "2", "128k", 171),
    ] {
        let encoded = dir
            .path()
            .join(format!("listener-{sample_rate}.{extension}"));
        ffmpeg(
            &source,
            &encoded,
            &[
                "-c:a",
                "aac",
                "-ar",
                sample_rate,
                "-ac",
                channels,
                "-b:a",
                bitrate,
            ],
        );
        let mut trusted = options.clone();
        trusted.completeness = Completeness::CallerVerifiedComplete;
        if extension == "aac" {
            assert!(matches!(
                player::resolve_acoustic_file(
                    &encoded,
                    document.clone(),
                    Policy::default(),
                    &options,
                    &mut Context::default()
                ),
                Err(Error::UnverifiedCompletion)
            ));
        }
        let result = player::resolve_acoustic_file(
            &encoded,
            document.clone(),
            Policy::default(),
            &trusted,
            &mut Context::default(),
        )
        .unwrap();
        assert_eq!(
            result.decode.source.sample_rate,
            sample_rate.parse::<u32>().unwrap()
        );
        assert_eq!(
            result.decode.source.channels,
            channels.parse::<u32>().unwrap()
        );
        assert_eq!(
            result.resolution.gap,
            GapEvidence::KnownMarkedAudio,
            "{extension}: {result:?}"
        );
        let interval = result.resolution.interval.unwrap();
        assert!(
            interval.start_sample.abs_diff(32019 + priming) <= 64,
            "{extension}: {interval:?}"
        );
        assert!(
            interval.end_sample.abs_diff(64043 + priming) <= 64,
            "{extension}: {interval:?}"
        );
        assert!(matches!(
            player::resolve_file(&encoded, &key(), &exact, &trusted, &mut Context::default()),
            Err(Error::Exact(soundskip::Error::MissingAnchor { .. }))
        ));
        let encoded_exact = player::mark_normalized_file(
            &encoded,
            &key(),
            4000,
            8000,
            &trusted,
            &mut Context::default(),
        )
        .unwrap();
        assert!(
            player::resolve_file(
                &encoded,
                &key(),
                &encoded_exact,
                &trusted,
                &mut Context::default()
            )
            .is_ok()
        );
        let file = std::fs::OpenOptions::new()
            .write(true)
            .open(&encoded)
            .unwrap();
        file.set_len(file.metadata().unwrap().len() / 2).unwrap();
        assert!(
            player::resolve_acoustic_file(
                &encoded,
                document.clone(),
                Policy::default(),
                &options,
                &mut Context::default()
            )
            .is_err()
        );
    }
    let mp3 = dir.path().join("listener.mp3");
    ffmpeg(
        &source,
        &mp3,
        &[
            "-ar",
            "44100",
            "-c:a",
            "libmp3lame",
            "-b:a",
            "128k",
            "-write_xing",
            "0",
        ],
    );
    let audio = soundskip::mp3::Mp3Audio::read_mp3(&mp3).unwrap();
    let document = soundskip::mp3::mark_frames(&audio, key().as_str(), 160, 300).unwrap();
    assert!(matches!(
        player::resolve_file(&mp3, &key(), &document, &options, &mut Context::default()),
        Err(Error::UnverifiedCompletion)
    ));
    let mut trusted = options;
    trusted.completeness = Completeness::CallerVerifiedComplete;
    let result =
        player::resolve_file(&mp3, &key(), &document, &trusted, &mut Context::default()).unwrap();
    assert_eq!(result.clock, Clock::EncodedMp3Frames);
    assert_eq!(
        result.resolution,
        soundskip::mp3::resolve(&audio, key().as_str(), &document).unwrap()
    );
}

#[cfg(feature = "http")]
#[test]
fn native_loopback_find_segments_then_withdrawal() {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread,
        time::Duration,
    };
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("source.wav");
    wav(&path, &noise(123, 12 * 8000));
    let options = FileOptions::default();
    let document =
        player::mark_normalized_file(&path, &key(), 4000, 8000, &options, &mut Context::default())
            .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let server = ServerUrl::new(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    let handle = thread::spawn(move || {
        for status in [200, 404] {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            socket
                .set_write_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut request = Vec::new();
            let mut buf = [0; 1024];
            while !request.windows(4).any(|b| b == b"\r\n\r\n") {
                let n = socket.read(&mut buf).unwrap();
                assert!(n > 0);
                request.extend_from_slice(&buf[..n]);
                assert!(request.len() < 8192);
            }
            let request = String::from_utf8(request).unwrap();
            assert!(request.starts_with(&format!("GET /v1/episodes/{}/segments HTTP/1.1", key())));
            assert!(!request.to_ascii_lowercase().contains("authorization:"));
            let body = if status == 200 {
                serde_json::to_vec(&document).unwrap()
            } else {
                vec![]
            };
            write!(socket, "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).unwrap();
            socket.write_all(&body).unwrap();
        }
    });
    let mut api = Api::new(Client::new(server, client::http::HttpTransport::new()));
    let result = api
        .find_segments(&path, &key(), &options, &mut Context::default())
        .unwrap()
        .unwrap();
    assert_eq!(result.resolution.segments[0].start_ms, 4000);
    assert!(
        api.find_segments("missing.wav", &key(), &options, &mut Context::default())
            .unwrap()
            .is_none()
    );
    handle.join().unwrap();
}
