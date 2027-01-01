#![cfg(feature = "player")]

use std::{
    fs::{self, File, FileTimes},
    ops::ControlFlow,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

use soundskip::{
    acoustic::{Policy, Withheld},
    cache::{Cache, Limits},
    media,
    player::{self, AcousticCache, CacheEvent, Completeness, Context, Error, Event, FileOptions},
};

fn noise(count: usize) -> Vec<i16> {
    let mut state = 123_u64;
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

fn source() -> (tempfile::TempDir, PathBuf, PathBuf, Cache) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("source.wav");
    wav(&path, &noise(12 * 8000));
    let cache_path = directory.path().join("features");
    let cache = Cache::open(&cache_path, Limits::default()).unwrap();
    (directory, path, cache_path, cache)
}

fn entries(directory: &Path) -> Vec<PathBuf> {
    fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "cache")
        })
        .collect()
}

#[derive(Default)]
struct Events {
    hits: usize,
    misses: usize,
    opened: usize,
    snapshot_bytes: u64,
}

impl Events {
    fn observe(&mut self, event: Event) -> ControlFlow<()> {
        match event {
            Event::Cache(CacheEvent::Hit) => self.hits += 1,
            Event::Cache(CacheEvent::Miss) => self.misses += 1,
            Event::Cache(CacheEvent::Snapshot { input_bytes }) => self.snapshot_bytes = input_bytes,
            Event::Opened(_) => self.opened += 1,
            _ => (),
        }
        ControlFlow::Continue(())
    }
}

fn mark(
    cache: &mut AcousticCache<'_>,
    path: &Path,
    options: &FileOptions,
    events: &mut Events,
) -> Result<soundskip::acoustic::AnchorDocument, Error> {
    cache.mark_file(
        path,
        32_019,
        64_043,
        true,
        options,
        &mut Context {
            cancellation: None,
            progress: Some(&mut |event| events.observe(event)),
        },
    )
}

#[test]
fn mark_and_resolve_reuse_validated_stream_without_decoding() {
    let (_directory, path, cache_path, mut disk) = source();
    let options = FileOptions::default();
    let expected = player::mark_acoustic_file(
        &path,
        32_019,
        64_043,
        true,
        &options,
        &mut Context::default(),
    )
    .unwrap();
    let mut cache = AcousticCache::new(&mut disk);
    let mut first = Events::default();
    let document = mark(&mut cache, &path, &options, &mut first).unwrap();
    assert_eq!(document.to_json().unwrap(), expected.to_json().unwrap());
    assert_eq!((first.misses, first.hits, first.opened), (1, 0, 1));
    assert_eq!(first.snapshot_bytes, fs::metadata(&path).unwrap().len());
    let mut second = Events::default();
    assert_eq!(
        mark(&mut cache, &path, &options, &mut second)
            .unwrap()
            .to_json()
            .unwrap(),
        expected.to_json().unwrap()
    );
    assert_eq!((second.misses, second.hits, second.opened), (0, 1, 0));
    let result = cache
        .resolve_file(
            &path,
            document,
            Policy::default(),
            &options,
            &mut Context::default(),
        )
        .unwrap();
    assert!(result.decode.is_none());
    assert!(result.resolution.interval.is_some());
    assert_eq!(result.resolution.total_samples, 96_000);
    assert_eq!(entries(&cache_path).len(), 1);
    drop(disk);
    let mut disk = Cache::open(&cache_path, Limits::default()).unwrap();
    let mut cache = AcousticCache::new(&mut disk);
    let mut reopened = Events::default();
    mark(&mut cache, &path, &options, &mut reopened).unwrap();
    assert_eq!((reopened.hits, reopened.opened), (1, 0));
}

#[test]
fn resolve_miss_returns_real_decode_summary() {
    let (_directory, path, _cache_path, mut disk) = source();
    let options = FileOptions::default();
    let document = player::mark_acoustic_file(
        &path,
        32_019,
        64_043,
        true,
        &options,
        &mut Context::default(),
    )
    .unwrap();
    let mut cache = AcousticCache::new(&mut disk);
    let result = cache
        .resolve_file(
            &path,
            document,
            Policy::default(),
            &options,
            &mut Context::default(),
        )
        .unwrap();
    let decode = result.decode.unwrap();
    assert_eq!(decode.end, media::EndStatus::DeclaredDurationReached);
    assert_eq!(
        decode.progress.output_samples,
        result.resolution.total_samples
    );
}

#[test]
fn whole_content_not_name_length_or_timestamp_establishes_identity() {
    let (_directory, path, cache_path, mut disk) = source();
    let options = FileOptions::default();
    let mut cache = AcousticCache::new(&mut disk);
    mark(&mut cache, &path, &options, &mut Events::default()).unwrap();
    let old_metadata = fs::metadata(&path).unwrap();
    let mut changed = fs::read(&path).unwrap();
    *changed.last_mut().unwrap() ^= 1;
    fs::write(&path, changed).unwrap();
    File::open(&path)
        .unwrap()
        .set_times(FileTimes::new().set_modified(old_metadata.modified().unwrap()))
        .unwrap();
    let mut events = Events::default();
    mark(&mut cache, &path, &options, &mut events).unwrap();
    assert_eq!((events.misses, events.hits, events.opened), (1, 0, 1));
    assert_eq!(entries(&cache_path).len(), 2);
    let renamed = path.with_file_name("renamed.wav");
    fs::rename(&path, &renamed).unwrap();
    let mut events = Events::default();
    mark(&mut cache, &renamed, &options, &mut events).unwrap();
    assert_eq!((events.hits, events.opened), (1, 0));
    fs::remove_file(&renamed).unwrap();
    assert!(matches!(
        mark(&mut cache, &renamed, &options, &mut Events::default()),
        Err(Error::Io(_))
    ));
}

#[test]
fn decode_configuration_and_completeness_are_separate_profiles() {
    let (_directory, path, cache_path, mut disk) = source();
    let options = FileOptions::default();
    let mut cache = AcousticCache::new(&mut disk);
    mark(&mut cache, &path, &options, &mut Events::default()).unwrap();
    let mut profiles = Vec::new();
    let mut block = options.clone();
    block.decode.block_samples = 1600;
    profiles.push(block);
    let mut input = options.clone();
    input.decode.max_input_bytes += 1;
    profiles.push(input);
    let mut output = options.clone();
    output.decode.max_output_samples += 1;
    profiles.push(output);
    let mut completion = options.clone();
    completion.completeness = Completeness::CallerVerifiedComplete;
    profiles.push(completion);
    for profile in profiles {
        let mut events = Events::default();
        mark(&mut cache, &path, &profile, &mut events).unwrap();
        assert_eq!((events.misses, events.hits, events.opened), (1, 0, 1));
    }
    let other_hint = path.with_extension("wave");
    fs::copy(&path, &other_hint).unwrap();
    let mut events = Events::default();
    mark(&mut cache, &other_hint, &options, &mut events).unwrap();
    assert_eq!((events.misses, events.hits, events.opened), (1, 0, 1));
    assert_eq!(entries(&cache_path).len(), 6);
}

#[test]
fn mutation_or_path_replacement_after_snapshot_cannot_poison_cache() {
    for replace_path in [false, true] {
        let (_directory, path, _cache_path, mut disk) = source();
        let options = FileOptions::default();
        let original = fs::read(&path).unwrap();
        let expected = player::mark_acoustic_file(
            &path,
            32_019,
            64_043,
            true,
            &options,
            &mut Context::default(),
        )
        .unwrap();
        let mut changed = false;
        let mut mutate = |event| {
            if matches!(event, Event::Cache(CacheEvent::Miss)) {
                if replace_path {
                    fs::rename(&path, path.with_extension("old")).unwrap();
                }
                fs::write(&path, vec![0; original.len()]).unwrap();
                changed = true;
            }
            ControlFlow::Continue(())
        };
        let mut cache = AcousticCache::new(&mut disk);
        let actual = cache
            .mark_file(
                &path,
                32_019,
                64_043,
                true,
                &options,
                &mut Context {
                    cancellation: None,
                    progress: Some(&mut mutate),
                },
            )
            .unwrap();
        assert!(changed);
        assert_eq!(actual.to_json().unwrap(), expected.to_json().unwrap());
        fs::write(&path, &original).unwrap();
        let mut events = Events::default();
        assert_eq!(
            mark(&mut cache, &path, &options, &mut events)
                .unwrap()
                .to_json()
                .unwrap(),
            expected.to_json().unwrap()
        );
        assert_eq!((events.hits, events.opened), (1, 0));
    }
}

#[test]
fn changing_file_size_during_capture_never_publishes() {
    let (_directory, path, cache_path, mut disk) = source();
    let options = FileOptions::default();
    let mut resized = false;
    let mut change_size = |event| {
        if !resized
            && matches!(
                event,
                Event::Cache(CacheEvent::Snapshot { input_bytes }) if input_bytes > 0
            )
        {
            File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_len(1)
                .unwrap();
            resized = true;
        }
        ControlFlow::Continue(())
    };
    let mut cache = AcousticCache::new(&mut disk);
    assert!(matches!(
        cache.mark_file(
            &path,
            32_019,
            64_043,
            true,
            &options,
            &mut Context {
                cancellation: None,
                progress: Some(&mut change_size),
            },
        ),
        Err(Error::Media(media::MediaError::Decode(_)))
    ));
    assert!(resized);
    assert!(entries(&cache_path).is_empty());
    assert!(!cache_path.join(".partial").exists());
}

#[test]
fn corrupt_entry_is_a_clean_miss_and_gets_repaired_once() {
    let (_directory, path, cache_path, mut disk) = source();
    let options = FileOptions::default();
    let mut cache = AcousticCache::new(&mut disk);
    let expected = mark(&mut cache, &path, &options, &mut Events::default()).unwrap();
    let entry = entries(&cache_path).pop().unwrap();
    let mut damaged = fs::read(&entry).unwrap();
    *damaged.last_mut().unwrap() ^= 1;
    fs::write(&entry, damaged).unwrap();
    let mut events = Events::default();
    let actual = mark(&mut cache, &path, &options, &mut events).unwrap();
    assert_eq!(actual.to_json().unwrap(), expected.to_json().unwrap());
    assert_eq!((events.misses, events.hits, events.opened), (1, 0, 1));
    let mut events = Events::default();
    mark(&mut cache, &path, &options, &mut events).unwrap();
    assert_eq!((events.hits, events.opened), (1, 0));
}

#[test]
fn cached_whole_stream_keeps_late_ambiguity_and_inside_policy() {
    let (_directory, path, _cache_path, mut disk) = source();
    let options = FileOptions::default();
    let samples = noise(12 * 8000);
    let mut cache = AcousticCache::new(&mut disk);
    let document = mark(&mut cache, &path, &options, &mut Events::default()).unwrap();
    let outside_only = cache
        .mark_file(
            &path,
            32_019,
            64_043,
            false,
            &options,
            &mut Context::default(),
        )
        .unwrap();
    let withheld = cache
        .resolve_file(
            &path,
            outside_only,
            Policy::default(),
            &options,
            &mut Context::default(),
        )
        .unwrap();
    assert_eq!(withheld.resolution.withheld, Some(Withheld::UnknownGap));
    let repeated: Vec<_> = samples.iter().chain(&samples).copied().collect();
    wav(&path, &repeated);
    mark(&mut cache, &path, &options, &mut Events::default()).unwrap();
    let result = cache
        .resolve_file(
            &path,
            document,
            Policy::default(),
            &options,
            &mut Context::default(),
        )
        .unwrap();
    assert!(result.decode.is_none());
    assert_eq!(result.resolution.total_samples, repeated.len() as u64);
    assert!(result.resolution.interval.is_none());
    assert_eq!(
        result.resolution.withheld,
        Some(Withheld::MissingOrAmbiguousBoundary)
    );
}

#[test]
fn cancellation_during_snapshot_replay_and_decode_is_final() {
    for stage in ["snapshot", "replay", "decode", "hit"] {
        let (_directory, path, cache_path, mut disk) = source();
        let options = FileOptions::default();
        let mut cache = AcousticCache::new(&mut disk);
        if stage == "replay" || stage == "hit" {
            mark(&mut cache, &path, &options, &mut Events::default()).unwrap();
        }
        let mut opened = 0;
        let mut stop = |event| {
            if matches!(event, Event::Opened(_)) {
                opened += 1;
            }
            match (stage, event) {
                ("snapshot", Event::Cache(CacheEvent::Snapshot { input_bytes }))
                    if input_bytes > 0 =>
                {
                    ControlFlow::Break(())
                }
                ("replay", Event::Cache(CacheEvent::Replay { .. }))
                | ("hit", Event::Cache(CacheEvent::Hit)) => ControlFlow::Break(()),
                ("decode", Event::Decoded(progress)) if progress.output_samples >= 88_000 => {
                    ControlFlow::Break(())
                }
                _ => ControlFlow::Continue(()),
            }
        };
        assert!(matches!(
            cache.mark_file(
                &path,
                32_019,
                64_043,
                true,
                &options,
                &mut Context {
                    cancellation: None,
                    progress: Some(&mut stop),
                },
            ),
            Err(Error::Cancelled)
        ));
        assert_eq!(opened, usize::from(stage == "decode"));
        assert!(!cache_path.join(".partial").exists());
        assert_eq!(
            entries(&cache_path).len(),
            usize::from(stage == "replay" || stage == "hit")
        );
        let mut events = Events::default();
        mark(&mut cache, &path, &options, &mut events).unwrap();
    }
}

#[test]
fn both_cancellation_tokens_apply_to_hits() {
    let (_directory, path, _cache_path, mut disk) = source();
    let options = FileOptions::default();
    let mut cache = AcousticCache::new(&mut disk);
    mark(&mut cache, &path, &options, &mut Events::default()).unwrap();
    let flag = AtomicBool::new(true);
    assert!(matches!(
        cache.mark_file(
            &path,
            32_019,
            64_043,
            true,
            &options,
            &mut Context {
                cancellation: Some(&flag),
                progress: None
            },
        ),
        Err(Error::Cancelled)
    ));
    flag.store(false, Ordering::Relaxed);
    let token = options.decode.cancellation.clone();
    let mut cancel = |event| {
        if matches!(event, Event::Cache(CacheEvent::Replay { .. })) {
            token.cancel();
        }
        ControlFlow::Continue(())
    };
    assert!(matches!(
        cache.mark_file(
            &path,
            32_019,
            64_043,
            true,
            &options,
            &mut Context {
                cancellation: Some(&flag),
                progress: Some(&mut cancel)
            },
        ),
        Err(Error::Cancelled)
    ));
}

#[test]
fn hit_never_bypasses_snapshot_decode_or_configuration_limits() {
    let (_directory, path, cache_path, mut disk) = source();
    let options = FileOptions::default();
    let mut cache = AcousticCache::new(&mut disk);
    mark(&mut cache, &path, &options, &mut Events::default()).unwrap();
    for invalid in ["input", "output", "block", "zero"] {
        let mut limited = options.clone();
        match invalid {
            "input" => limited.decode.max_input_bytes = 1,
            "output" => limited.decode.max_output_samples = 1,
            "block" => limited.decode.block_samples = 0,
            "zero" => limited.decode.max_output_samples = 0,
            _ => unreachable!(),
        }
        assert!(matches!(
            mark(&mut cache, &path, &limited, &mut Events::default()),
            Err(Error::Media(
                media::MediaError::Limit(_) | media::MediaError::InvalidOptions(_)
            ))
        ));
        assert!(!cache_path.join(".partial").exists());
        assert_eq!(entries(&cache_path).len(), 1);
    }
    let mut small = AcousticCache::new(&mut disk).with_snapshot_limit(1024);
    assert!(matches!(
        mark(&mut small, &path, &options, &mut Events::default()),
        Err(Error::Media(media::MediaError::Limit(_)))
    ));
}

#[test]
#[ignore = "requires local FFmpeg; synthetic nonmusic audio only"]
fn permissive_mp3_cache_cannot_satisfy_strict_completion() {
    let (_directory, path, cache_path, mut disk) = source();
    let mp3 = path.with_extension("mp3");
    let output = std::process::Command::new(
        std::env::var_os("SOUNDSKIP_FFMPEG").unwrap_or_else(|| "ffmpeg".into()),
    )
    .args(["-nostdin", "-v", "error", "-y", "-i"])
    .arg(&path)
    .args(["-c:a", "libmp3lame", "-b:a", "64k", "-write_xing", "0"])
    .arg(&mp3)
    .output()
    .unwrap();
    assert!(output.status.success(), "{:?}", output.stderr);
    let mut cache = AcousticCache::new(&mut disk);
    let permissive = FileOptions {
        completeness: Completeness::CallerVerifiedComplete,
        ..FileOptions::default()
    };
    mark(&mut cache, &mp3, &permissive, &mut Events::default()).unwrap();
    let mut hit = Events::default();
    mark(&mut cache, &mp3, &permissive, &mut hit).unwrap();
    assert_eq!((hit.hits, hit.opened), (1, 0));
    let mut strict = Events::default();
    assert!(matches!(
        mark(&mut cache, &mp3, &FileOptions::default(), &mut strict),
        Err(Error::UnverifiedCompletion)
    ));
    assert_eq!((strict.misses, strict.hits, strict.opened), (1, 0, 1));
    assert_eq!(entries(&cache_path).len(), 1);
    assert!(!cache_path.join(".partial").exists());
}

#[test]
fn truncated_decode_and_cache_capacity_fail_without_publishing() {
    let (_directory, path, cache_path, mut disk) = source();
    let options = FileOptions::default();
    let original = fs::read(&path).unwrap();
    fs::write(&path, &original[..original.len() - 100]).unwrap();
    let mut cache = AcousticCache::new(&mut disk);
    assert!(matches!(
        mark(&mut cache, &path, &options, &mut Events::default()),
        Err(Error::Media(media::MediaError::Truncated { .. }))
    ));
    assert!(entries(&cache_path).is_empty());
    assert!(!cache_path.join(".partial").exists());
    drop(disk);
    fs::write(&path, original).unwrap();
    let mut disk = Cache::open(
        &cache_path,
        Limits {
            max_bytes: 80,
            max_entry_bytes: 80,
            max_entries: 1,
        },
    )
    .unwrap();
    let mut cache = AcousticCache::new(&mut disk);
    assert!(matches!(
        mark(&mut cache, &path, &options, &mut Events::default()),
        Err(Error::Cache(soundskip::cache::Error::Capacity))
    ));
    assert!(entries(&cache_path).is_empty());
    assert!(!cache_path.join(".partial").exists());
}
