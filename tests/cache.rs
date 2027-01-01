use std::{
    fs::{self, OpenOptions},
    io::{self, Cursor, Read},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use sha2::{Digest, Sha256};
use soundskip::{
    acoustic::{Fingerprinter, GapEvidence, Marker, Policy, Scanner},
    cache::{Cache, CacheKey, ContentId, DecodeProfile, Error, Limits},
};
use tempfile::TempDir;

fn key(bytes: &[u8], revision: u32) -> CacheKey {
    CacheKey::new(
        ContentId::from_reader(bytes).unwrap(),
        DecodeProfile::new("synthetic-i16le-mono-8000; no conversion", revision).unwrap(),
    )
}

fn cache(temp: &TempDir) -> Cache {
    Cache::open(temp.path().join("private"), Limits::default()).unwrap()
}

fn entries(path: &Path) -> Vec<PathBuf> {
    fs::read_dir(path)
        .unwrap()
        .map(|item| item.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "cache"))
        .collect()
}

fn persist(cache: &mut Cache, key: CacheKey, samples: &[i16]) {
    let mut writer = cache.begin(key).unwrap();
    let mut fp = Fingerprinter::new();
    for block in samples.chunks(997) {
        writer.push(&fp.push(block).unwrap()).unwrap();
    }
    writer.push(&fp.finish()).unwrap();
    writer.finish().unwrap();
}

fn noise(count: usize) -> Vec<i16> {
    let mut state = 123_u64;
    let mut smooth = 0.0;
    let mut previous = 0.0;
    (0..count)
        .map(|i| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let white = (state as i32 as f64) / i32::MAX as f64;
            let t = i as f64 / 8000.0;
            let pole = 0.25 + 0.65 * (t * 1.73).sin().powi(2);
            smooth = pole * smooth + (1.0 - pole) * white;
            let high = white - previous;
            previous = white;
            ((0.55 * smooth + 0.2 * (t * 2.91).sin().powi(2) * high) * 18000.0) as i16
        })
        .collect()
}

#[test]
fn typed_stream_reopens_for_marker_and_scanner_without_pcm() {
    let temp = TempDir::new().unwrap();
    let mut cache = cache(&temp);
    let samples = noise(12 * 8000 + 17);
    let source: Vec<u8> = samples.iter().flat_map(|v| v.to_le_bytes()).collect();
    let identity = key(&source, 1);
    persist(&mut cache, identity, &samples);
    drop(cache);

    let mut cache = self::cache(&temp);
    let mut marker = Marker::new(32019, 64043, true).unwrap();
    assert!(cache.replay(identity, |chunk| marker.push(chunk)).unwrap());
    let doc = marker.finish().unwrap();
    let mut scanner = Scanner::new(doc, Policy::default()).unwrap();
    assert!(cache.replay(identity, |chunk| scanner.push(chunk)).unwrap());
    let result = scanner.finish().unwrap();
    assert_eq!(result.total_samples, samples.len() as u64);
    assert_eq!(result.gap, GapEvidence::KnownMarkedAudio);
    assert!(result.interval.is_some());
    assert!(result.interval.unwrap().start_sample.abs_diff(32019) <= 64);
}

#[test]
fn full_content_and_decode_identity_reject_stale_entries() {
    let temp = TempDir::new().unwrap();
    let mut cache = cache(&temp);
    persist(&mut cache, key(b"source-A", 1), &[0; 2049]);
    for identity in [key(b"source-B", 1), key(b"source-A", 2)] {
        assert!(!cache.replay(identity, |_| panic!("stale hit")).unwrap());
    }
    let other_profile = CacheKey::new(
        ContentId::from_reader(&b"source-A"[..]).unwrap(),
        DecodeProfile::new("different decoder", 1).unwrap(),
    );
    assert!(
        !cache
            .replay(other_profile, |_| panic!("stale hit"))
            .unwrap()
    );
    let mut totals = Vec::new();
    assert!(
        cache
            .replay(key(b"source-A", 1), |chunk| {
                if let Some(total) = chunk.total_samples() {
                    totals.push(total);
                }
                Ok(())
            })
            .unwrap()
    );
    assert_eq!(totals, [2049]);
}

#[test]
fn source_hashing_uses_bounded_reads_and_retries_interrupts() {
    struct Bounded {
        remaining: usize,
        interrupted: bool,
    }
    impl Read for Bounded {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            assert!(buffer.len() <= 65_536);
            if !self.interrupted {
                self.interrupted = true;
                return Err(io::ErrorKind::Interrupted.into());
            }
            let size = self.remaining.min(buffer.len());
            buffer[..size].fill(42);
            self.remaining -= size;
            Ok(size)
        }
    }
    let digest = ContentId::from_reader(Bounded {
        remaining: 1_000_001,
        interrupted: false,
    })
    .unwrap();
    let expected = ContentId::from_reader(Cursor::new(vec![42; 1_000_001])).unwrap();
    assert!(digest == expected);
    assert!(DecodeProfile::new("", 1).is_err());
    assert!(DecodeProfile::new("profile", 0).is_err());
    assert!(DecodeProfile::new(&"x".repeat(1025), 1).is_err());
}

#[test]
fn empty_and_subwindow_sources_preserve_exact_terminal_clock() {
    for count in [0, 1, 511, 512, 513, 2049] {
        let temp = TempDir::new().unwrap();
        let mut cache = cache(&temp);
        persist(&mut cache, key(b"source", 1), &vec![0; count]);
        let mut terminal = None;
        assert!(
            cache
                .replay(key(b"source", 1), |chunk| {
                    terminal = terminal.or(chunk.total_samples());
                    Ok(())
                })
                .unwrap()
        );
        assert_eq!(terminal, Some(count as u64));
    }
}

#[test]
fn incomplete_out_of_order_and_post_terminal_writes_never_publish() {
    let temp = TempDir::new().unwrap();
    let mut cache = cache(&temp);
    let identity = key(b"source", 1);
    let mut fp = Fingerprinter::new();
    let first = fp.push(&[0; 1024]).unwrap();
    let second = fp.push(&[0; 1024]).unwrap();
    let terminal = fp.finish();
    {
        let mut writer = cache.begin(identity).unwrap();
        writer.push(&first).unwrap();
        assert!(matches!(writer.finish(), Err(Error::Stream)));
    }
    {
        let mut writer = cache.begin(identity).unwrap();
        assert!(writer.push(&second).is_err());
        assert!(writer.push(&first).is_err());
        assert!(writer.finish().is_err());
    }
    {
        let mut writer = cache.begin(identity).unwrap();
        writer.push(&first).unwrap();
        writer.push(&second).unwrap();
        writer.push(&terminal).unwrap();
        assert!(writer.push(&terminal).is_err());
        assert!(writer.finish().is_err());
    }
    {
        let mut writer = cache.begin(identity).unwrap();
        writer.push(&first).unwrap();
    }
    assert!(
        !cache
            .replay(identity, |_| panic!("incomplete hit"))
            .unwrap()
    );
    assert!(!temp.path().join("private/.partial").exists());
    assert!(entries(&temp.path().join("private")).is_empty());
}

fn records(entry: &[u8]) -> Vec<Vec<u8>> {
    let mut offset = 40;
    let mut result = Vec::new();
    loop {
        let len = u32::from_le_bytes(entry[offset..offset + 4].try_into().unwrap()) as usize;
        offset += 4;
        if len == 0 {
            return result;
        }
        result.push(entry[offset..offset + len].to_vec());
        offset += len;
    }
}

fn repack(header: &[u8], records: &[Vec<u8>]) -> Vec<u8> {
    let mut result = header[..40].to_vec();
    for record in records {
        result.extend_from_slice(&(record.len() as u32).to_le_bytes());
        result.extend_from_slice(record);
    }
    result.extend_from_slice(&[0; 4]);
    let checksum = Sha256::digest(&result);
    result.extend_from_slice(&checksum);
    result
}

#[test]
fn damaged_or_incompatible_entries_miss_before_any_callback() {
    let temp = TempDir::new().unwrap();
    let mut cache = cache(&temp);
    let identity = key(b"source", 1);
    persist(&mut cache, identity, &[0; 2049]);
    let path = entries(&temp.path().join("private")).pop().unwrap();
    let valid = fs::read(&path).unwrap();
    let original_records = records(&valid);
    let mut bad_entries = Vec::new();
    for cut in [0, 7, 39, 44, valid.len() / 2, valid.len() - 1] {
        bad_entries.push(valid[..cut].to_vec());
    }
    for offset in [0, 8, 48, valid.len() - 1] {
        let mut bad = valid.clone();
        bad[offset] ^= 1;
        bad_entries.push(bad);
    }
    let mut bad = valid.clone();
    bad.extend_from_slice(b"trailing garbage");
    bad_entries.push(bad);
    let mut bad = valid.clone();
    bad[40..44].copy_from_slice(&u32::MAX.to_le_bytes());
    bad_entries.push(bad);
    bad_entries.push(repack(
        &valid,
        &original_records[..original_records.len() - 1],
    ));
    let mut reordered = original_records.clone();
    reordered.swap(0, 1);
    bad_entries.push(repack(&valid, &reordered));
    let mut after_eof = original_records.clone();
    after_eof.push(original_records[0].clone());
    bad_entries.push(repack(&valid, &after_eof));
    for (field, value) in [
        ("algorithm", serde_json::json!("stale-algorithm")),
        ("clock", serde_json::json!("raw-mp3")),
        ("first_frame", serde_json::json!(99)),
        ("features", serde_json::json!([{"bands": [1]}])),
        ("unexpected", serde_json::json!(true)),
    ] {
        let mut changed = original_records.clone();
        let mut chunk: serde_json::Value = serde_json::from_slice(&changed[0]).unwrap();
        chunk[field] = value;
        changed[0] = serde_json::to_vec(&chunk).unwrap();
        bad_entries.push(repack(&valid, &changed));
    }
    let mut bad_total = original_records.clone();
    let mut terminal: serde_json::Value =
        serde_json::from_slice(bad_total.last().unwrap()).unwrap();
    terminal["total_samples"] = serde_json::json!(99_999);
    *bad_total.last_mut().unwrap() = serde_json::to_vec(&terminal).unwrap();
    bad_entries.push(repack(&valid, &bad_total));
    for bad in bad_entries {
        persist(&mut cache, identity, &[0; 2049]);
        fs::write(&path, bad).unwrap();
        assert!(!cache.replay(identity, |_| panic!("corrupt hit")).unwrap());
        assert!(!path.exists());
    }
}

#[test]
fn replay_damage_after_validation_cannot_deliver_terminal_chunk() {
    let temp = TempDir::new().unwrap();
    let mut cache = cache(&temp);
    let identity = key(b"source", 1);
    persist(&mut cache, identity, &[0; 4096]);
    let path = entries(&temp.path().join("private")).pop().unwrap();
    let mut callbacks = 0;
    let mut terminal = false;
    let result = cache.replay(identity, |chunk| {
        callbacks += 1;
        terminal |= chunk.total_samples().is_some();
        OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(45)
            .unwrap();
        Ok(())
    });
    assert!(result.is_err());
    assert_eq!(callbacks, 1);
    assert!(!terminal);
}

#[test]
fn consumer_rejection_stops_replay_and_preserves_valid_entry() {
    let temp = TempDir::new().unwrap();
    let mut cache = cache(&temp);
    let identity = key(b"source", 1);
    persist(&mut cache, identity, &[0; 4096]);
    assert!(matches!(
        cache.replay(identity, |_| Err(soundskip::acoustic::Error::Invalid(
            "reject"
        ))),
        Err(Error::Consumer)
    ));
    assert!(cache.replay(identity, |_| Ok(())).unwrap());
}

#[test]
fn lru_eviction_and_inflight_bytes_obey_budgets() {
    let temp = TempDir::new().unwrap();
    let directory = temp.path().join("private");
    let limits = Limits {
        max_bytes: 10_000,
        max_entry_bytes: 5_000,
        max_entries: 2,
    };
    let mut cache = Cache::open(&directory, limits).unwrap();
    persist(&mut cache, key(b"A", 1), &[]);
    let a = entries(&directory).pop().unwrap();
    OpenOptions::new()
        .read(true)
        .write(true)
        .open(&a)
        .unwrap()
        .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1))
        .unwrap();
    persist(&mut cache, key(b"B", 1), &[]);
    let b = entries(&directory).into_iter().find(|p| p != &a).unwrap();
    OpenOptions::new()
        .read(true)
        .write(true)
        .open(&b)
        .unwrap()
        .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(2))
        .unwrap();
    assert!(cache.replay(key(b"A", 1), |_| Ok(())).unwrap());
    persist(&mut cache, key(b"C", 1), &[]);
    assert!(
        !cache
            .replay(key(b"B", 1), |_| panic!("evicted hit"))
            .unwrap()
    );
    assert!(cache.replay(key(b"A", 1), |_| Ok(())).unwrap());
    assert_eq!(entries(&directory).len(), 2);

    drop(cache);
    let limits = Limits {
        max_bytes: 600,
        max_entry_bytes: 600,
        max_entries: 9,
    };
    let mut cache = Cache::open(&directory, limits).unwrap();
    persist(&mut cache, key(b"D", 1), &[]);
    let mut writer = cache.begin(key(b"E", 1)).unwrap();
    let mut fp = Fingerprinter::new();
    writer.push(&fp.push(&[0; 1]).unwrap()).unwrap();
    let staged_bytes: u64 = fs::read_dir(&directory)
        .unwrap()
        .map(|item| item.unwrap().metadata().unwrap().len())
        .sum();
    assert!(staged_bytes <= 600);
    assert!(matches!(
        writer.push(&fp.push(&[0; 4096]).unwrap()),
        Err(Error::Capacity)
    ));
    assert!(writer.finish().is_err());
    let bytes: u64 = entries(&directory)
        .iter()
        .map(|p| fs::metadata(p).unwrap().len())
        .sum();
    assert!(bytes <= 600);
    assert!(!directory.join(".partial").exists());
}

#[test]
fn replacement_publishes_only_a_complete_new_stream() {
    let temp = TempDir::new().unwrap();
    let mut cache = cache(&temp);
    let identity = key(b"source", 1);
    persist(&mut cache, identity, &[0; 2049]);
    {
        let mut incomplete = cache.begin(identity).unwrap();
        incomplete
            .push(&Fingerprinter::new().push(&[0; 100]).unwrap())
            .unwrap();
    }
    let mut total = None;
    assert!(
        cache
            .replay(identity, |chunk| {
                total = total.or(chunk.total_samples());
                Ok(())
            })
            .unwrap()
    );
    assert_eq!(total, Some(2049));
    persist(&mut cache, identity, &[0; 4097]);
    let mut total = None;
    assert!(
        cache
            .replay(identity, |chunk| {
                total = total.or(chunk.total_samples());
                Ok(())
            })
            .unwrap()
    );
    assert_eq!(total, Some(4097));
    assert_eq!(entries(&temp.path().join("private")).len(), 1);
}

#[test]
fn opening_with_smaller_entry_budget_evicts_oversized_data() {
    let temp = TempDir::new().unwrap();
    let mut cache = cache(&temp);
    persist(&mut cache, key(b"source", 1), &[0; 4096]);
    let directory = temp.path().join("private");
    let path = entries(&directory).pop().unwrap();
    assert!(fs::metadata(&path).unwrap().len() > 600);
    drop(cache);
    let mut cache = Cache::open(
        &directory,
        Limits {
            max_bytes: 10_000,
            max_entry_bytes: 600,
            max_entries: 9,
        },
    )
    .unwrap();
    assert!(!path.exists());
    assert!(
        !cache
            .replay(key(b"source", 1), |_| panic!("oversized hit"))
            .unwrap()
    );
}

#[test]
fn exclusive_lock_and_crash_cleanup() {
    let temp = TempDir::new().unwrap();
    let directory = temp.path().join("private");
    let cache = Cache::open(&directory, Limits::default()).unwrap();
    assert!(matches!(
        Cache::open(&directory, Limits::default()),
        Err(Error::Busy)
    ));
    drop(cache);
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .arg("--exact")
        .arg("crash_writer_child")
        .env("SOUNDSKIP_TEST_CACHE_CRASH", &directory)
        .status()
        .unwrap();
    assert!(status.success());
    assert!(directory.join(".partial").exists());
    let mut cache = Cache::open(&directory, Limits::default()).unwrap();
    assert!(!directory.join(".partial").exists());
    assert!(
        !cache
            .replay(key(b"source", 1), |_| panic!("crashed hit"))
            .unwrap()
    );
}

#[test]
fn crash_writer_child() {
    let Some(directory) = std::env::var_os("SOUNDSKIP_TEST_CACHE_CRASH") else {
        return;
    };
    let mut cache = Cache::open(directory, Limits::default()).unwrap();
    let mut writer = cache.begin(key(b"source", 1)).unwrap();
    writer
        .push(&Fingerprinter::new().push(&[0; 2048]).unwrap())
        .unwrap();
    std::process::exit(0);
}

#[cfg(unix)]
#[test]
fn private_permissions_and_symlink_rejection() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let temp = TempDir::new().unwrap();
    let mut cache = cache(&temp);
    let directory = temp.path().join("private");
    persist(&mut cache, key(b"source", 1), &[]);
    assert_eq!(
        fs::metadata(&directory).unwrap().permissions().mode() & 0o777,
        0o700
    );
    for item in fs::read_dir(&directory).unwrap() {
        assert_eq!(
            item.unwrap().metadata().unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    drop(cache);
    symlink(&directory, temp.path().join("alias")).unwrap();
    assert!(matches!(
        Cache::open(temp.path().join("alias"), Limits::default()),
        Err(Error::Invalid)
    ));
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(matches!(
        Cache::open(&directory, Limits::default()),
        Err(Error::Invalid)
    ));
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
    let lock = directory.join(".lock");
    fs::remove_file(&lock).unwrap();
    symlink(temp.path().join("unrelated"), &lock).unwrap();
    assert!(matches!(
        Cache::open(&directory, Limits::default()),
        Err(Error::Invalid)
    ));
    assert!(!temp.path().join("unrelated").exists());
}

#[test]
fn directory_is_dedicated_and_configuration_is_bounded() {
    let temp = TempDir::new().unwrap();
    for limits in [
        Limits {
            max_entries: 0,
            ..Limits::default()
        },
        Limits {
            max_entry_bytes: 1,
            ..Limits::default()
        },
        Limits {
            max_bytes: 1,
            ..Limits::default()
        },
    ] {
        assert!(matches!(
            Cache::open(temp.path().join("private"), limits),
            Err(Error::Invalid)
        ));
    }
    let cache = cache(&temp);
    drop(cache);
    let path = temp.path().join("private/keep-me");
    fs::write(&path, b"unrelated file").unwrap();
    assert!(matches!(
        Cache::open(temp.path().join("private"), Limits::default()),
        Err(Error::Invalid)
    ));
    assert!(path.exists());
    fs::remove_file(path).unwrap();
    fs::write(temp.path().join("private/.lock"), b"not an empty lock").unwrap();
    assert!(matches!(
        Cache::open(temp.path().join("private"), Limits::default()),
        Err(Error::Invalid)
    ));
}

#[test]
fn stored_names_and_profiles_are_digests_not_plaintext() {
    let temp = TempDir::new().unwrap();
    let mut cache = cache(&temp);
    let name = "PRIVATE PODCAST AND EPISODE NAME";
    let identity = CacheKey::new(
        ContentId::from_reader(name.as_bytes()).unwrap(),
        DecodeProfile::new(name, 1).unwrap(),
    );
    persist(&mut cache, identity, &[]);
    let path = entries(&temp.path().join("private")).pop().unwrap();
    assert_eq!(path.file_name().unwrap().to_string_lossy().len(), 70);
    let bytes = fs::read(path).unwrap();
    assert!(
        !bytes
            .windows(name.len())
            .any(|window| window == name.as_bytes())
    );
}
