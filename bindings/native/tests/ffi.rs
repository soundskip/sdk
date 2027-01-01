use soundskip_native::*;
use std::{ptr, slice, str};

const KEY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

unsafe fn take(result: *mut SsResult, status: u32) -> String {
    assert!(!result.is_null());
    unsafe {
        let text = str::from_utf8(slice::from_raw_parts(
            ss_result_data_v1(result),
            ss_result_len_v1(result),
        ))
        .unwrap()
        .to_owned();
        let actual = ss_result_status_v1(result);
        ss_result_free_v1(result);
        assert_eq!(actual, status, "{text}");
        text
    }
}

fn samples() -> Vec<i16> {
    let mut seed = 1_u32;
    (0..48_000)
        .map(|_| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 16) as i16
        })
        .collect()
}

fn frames() -> Vec<u8> {
    (0_u32..80)
        .flat_map(|id| {
            let mut frame = vec![0; 417];
            frame[..4].copy_from_slice(&[0xff, 0xfb, 0x90, 0]);
            frame[100..104].copy_from_slice(&id.to_le_bytes());
            frame
        })
        .collect()
}

#[test]
fn portable_identity_vectors_and_owned_independent_results() {
    unsafe {
        assert_eq!(ss_abi_version_v1(), 1);
        let podcast = take(
            ss_podcast_key_v1(
                b"guid".as_ptr(),
                4,
                b"550e8400-e29b-41d4-a716-446655440000".as_ptr(),
                36,
            ),
            OK,
        );
        assert_eq!(
            podcast,
            "afb1442c28eb9c47bf841d58529be175f189b075c691b84b60325fb9e63839b4"
        );
        let guid = String::from("ep-1");
        let first = ss_episode_key_v1(podcast.as_ptr(), podcast.len(), guid.as_ptr(), guid.len());
        drop(guid);
        let second = ss_episode_key_v1(podcast.as_ptr(), podcast.len(), b"ep-2".as_ptr(), 4);
        take(second, OK);
        assert_eq!(
            take(first, OK),
            "0d8bc7f01150e89917e8e0e4de6cc4b425cf8780e0aa27a6866a5d8eeee0ca56"
        );
    }
}

#[test]
fn pcm_v1_shifted_deleted_and_duplicate_anchor_results() {
    let original = samples();
    unsafe {
        let marked = take(
            ss_pcm_mark_v1(
                original.as_ptr(),
                original.len(),
                KEY.as_ptr(),
                KEY.len(),
                2000,
                4000,
            ),
            OK,
        );
        let mut shifted = vec![0_i16; 800];
        shifted.extend_from_slice(&original);
        let resolved = take(
            ss_pcm_resolve_v1(
                shifted.as_ptr(),
                shifted.len(),
                KEY.as_ptr(),
                KEY.len(),
                marked.as_ptr(),
                marked.len(),
            ),
            OK,
        );
        let value: serde_json::Value = serde_json::from_str(&resolved).unwrap();
        assert_eq!(value["clock"], "pcm-s16-mono-8000hz");
        assert_eq!(value["evidence"], "exact-whole-listener-unique-anchors");
        assert_eq!(value["resolution"]["segments"][0]["startMs"], 2100);
        assert_eq!(value["resolution"]["segments"][0]["endMs"], 4100);
        let mut deleted = original[..16_000].to_vec();
        deleted.extend_from_slice(&original[32_000..]);
        let resolved = take(
            ss_pcm_resolve_v1(
                deleted.as_ptr(),
                deleted.len(),
                KEY.as_ptr(),
                KEY.len(),
                marked.as_ptr(),
                marked.len(),
            ),
            OK,
        );
        assert!(
            serde_json::from_str::<serde_json::Value>(&resolved).unwrap()["resolution"]["segments"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        shifted.extend_from_slice(&original[8_000..16_000]);
        let failed = take(
            ss_pcm_resolve_v1(
                shifted.as_ptr(),
                shifted.len(),
                KEY.as_ptr(),
                KEY.len(),
                marked.as_ptr(),
                marked.len(),
            ),
            OPERATION_FAILED,
        );
        assert!(failed.contains("ambiguous"));
        take(
            ss_pcm_mark_v1(
                shifted.as_ptr(),
                shifted.len(),
                KEY.as_ptr(),
                KEY.len(),
                2100,
                4100,
            ),
            OPERATION_FAILED,
        );
        let mut changed = original.clone();
        changed[8_000] ^= 1;
        assert!(
            take(
                ss_pcm_resolve_v1(
                    changed.as_ptr(),
                    changed.len(),
                    KEY.as_ptr(),
                    KEY.len(),
                    marked.as_ptr(),
                    marked.len()
                ),
                OPERATION_FAILED
            )
            .contains("missing")
        );
    }
}

#[test]
fn mp3_v1_raw_frame_clock_and_late_duplicate_rejection() {
    let original = frames();
    unsafe {
        let marked = take(
            ss_mp3_mark_frames_v1(
                original.as_ptr(),
                original.len(),
                KEY.as_ptr(),
                KEY.len(),
                20,
                40,
            ),
            OK,
        );
        let resolved = take(
            ss_mp3_resolve_v1(
                original.as_ptr(),
                original.len(),
                KEY.as_ptr(),
                KEY.len(),
                marked.as_ptr(),
                marked.len(),
            ),
            OK,
        );
        let value: serde_json::Value = serde_json::from_str(&resolved).unwrap();
        assert_eq!(value["clock"], "mp3-encoded-frame-milliseconds");
        assert_eq!(value["resolution"]["segments"][0]["startMs"], 522);
        assert_eq!(value["resolution"]["segments"][0]["endMs"], 1044);
        let mut duplicate = original.clone();
        duplicate.extend_from_slice(&original[12 * 417..20 * 417]);
        assert!(
            take(
                ss_mp3_resolve_v1(
                    duplicate.as_ptr(),
                    duplicate.len(),
                    KEY.as_ptr(),
                    KEY.len(),
                    marked.as_ptr(),
                    marked.len()
                ),
                OPERATION_FAILED
            )
            .contains("ambiguous")
        );
        take(
            ss_mp3_mark_frames_v1(
                original.as_ptr(),
                original.len(),
                KEY.as_ptr(),
                KEY.len(),
                u32::MAX,
                u32::MAX,
            ),
            OPERATION_FAILED,
        );
        take(
            ss_mp3_mark_frames_v1(b"bad".as_ptr(), 3, KEY.as_ptr(), KEY.len(), 20, 40),
            OPERATION_FAILED,
        );
    }
}

#[test]
fn invalid_inputs_are_owned_errors_and_null_free_is_safe() {
    unsafe {
        ss_result_free_v1(ptr::null_mut());
        assert_eq!(ss_result_status_v1(ptr::null()), INVALID_ARGUMENT);
        assert_eq!(ss_result_len_v1(ptr::null()), 0);
        assert!(ss_result_data_v1(ptr::null()).is_null());
        take(
            ss_podcast_key_v1(ptr::null(), 1, ptr::null(), 0),
            INVALID_ARGUMENT,
        );
        take(
            ss_podcast_key_v1(b"guid".as_ptr(), 4, b"\xff".as_ptr(), 1),
            INVALID_ARGUMENT,
        );
        take(
            ss_podcast_key_v1(b"guid".as_ptr(), 4, ptr::null(), 0),
            OPERATION_FAILED,
        );
        take(
            ss_podcast_key_v1(b"guid".as_ptr(), 4, b"a\0b".as_ptr(), 3),
            OPERATION_FAILED,
        );
        take(
            ss_pcm_mark_v1(ptr::null(), usize::MAX, KEY.as_ptr(), KEY.len(), 2000, 4000),
            INVALID_ARGUMENT,
        );
        let aligned = [0_u16; 2];
        let misaligned = aligned.as_ptr().cast::<u8>().add(1).cast::<i16>();
        take(
            ss_pcm_mark_v1(misaligned, 1, KEY.as_ptr(), KEY.len(), 2000, 4000),
            INVALID_ARGUMENT,
        );
        take(
            ss_pcm_resolve_v1(
                ptr::null(),
                0,
                KEY.as_ptr(),
                KEY.len(),
                ptr::null(),
                soundskip::MAX_MANIFEST_BYTES + 1,
            ),
            INVALID_ARGUMENT,
        );
        let v0 = br#"{"version":0,"episodeKey":"demo","segments":[]}"#;
        take(
            ss_pcm_resolve_v1(
                ptr::null(),
                0,
                KEY.as_ptr(),
                KEY.len(),
                v0.as_ptr(),
                v0.len(),
            ),
            INVALID_ARGUMENT,
        );
        let duplicate =
            format!(r#"{{"version":1,"version":1,"episodeKey":"{KEY}","segments":[]}}"#);
        take(
            ss_pcm_resolve_v1(
                ptr::null(),
                0,
                KEY.as_ptr(),
                KEY.len(),
                duplicate.as_ptr(),
                duplicate.len(),
            ),
            OPERATION_FAILED,
        );
        let wrong = format!(
            r#"{{"version":1,"episodeKey":"{}","segments":[]}}"#,
            "a".repeat(64)
        );
        take(
            ss_pcm_resolve_v1(
                ptr::null(),
                0,
                KEY.as_ptr(),
                KEY.len(),
                wrong.as_ptr(),
                wrong.len(),
            ),
            OPERATION_FAILED,
        );
    }
}

#[test]
fn independent_calls_on_threads_do_not_share_error_state() {
    let threads: Vec<_> = (0..4)
        .map(|_| {
            std::thread::spawn(|| unsafe {
                for _ in 0..10 {
                    take(
                        ss_podcast_key_v1(b"guid".as_ptr(), 4, b"synthetic".as_ptr(), 9),
                        OK,
                    );
                    take(
                        ss_episode_key_v1(ptr::null(), 0, ptr::null(), 0),
                        OPERATION_FAILED,
                    );
                }
            })
        })
        .collect();
    for thread in threads {
        thread.join().unwrap();
    }
}
