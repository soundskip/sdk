//! Experimental, offline C ABI. Ownership and pointer preconditions are in the checked-in header.

use std::{
    mem::{align_of, size_of},
    panic::{AssertUnwindSafe, catch_unwind},
    slice, str,
};

use soundskip::{Manifest, PcmAudio, Resolution, identity, mp3};

pub const MAX_AUDIO_BYTES: usize = 512 * 1024 * 1024;
pub const OK: u32 = 0;
pub const INVALID_ARGUMENT: u32 = 1;
pub const OPERATION_FAILED: u32 = 2;
pub const PANIC: u32 = 3;

pub struct SsResult {
    status: u32,
    data: Box<[u8]>,
}

struct Failure {
    status: u32,
    message: String,
}

impl Failure {
    fn argument(message: &str) -> Self {
        Self {
            status: INVALID_ARGUMENT,
            message: message.into(),
        }
    }

    fn operation(error: impl std::fmt::Display) -> Self {
        Self {
            status: OPERATION_FAILED,
            message: error.to_string(),
        }
    }
}

fn boundary(f: impl FnOnce() -> Result<String, Failure>) -> *mut SsResult {
    let (status, data) = match catch_unwind(AssertUnwindSafe(f)) {
        Ok(Ok(data)) => (OK, data),
        Ok(Err(error)) => (error.status, error.message),
        Err(payload) => {
            // A custom panic payload can itself panic on drop.
            std::mem::forget(payload);
            (PANIC, "internal Rust panic".into())
        }
    };
    Box::into_raw(Box::new(SsResult {
        status,
        data: data.into_bytes().into_boxed_slice(),
    }))
}

unsafe fn input<'a, T>(ptr: *const T, len: usize, max_bytes: usize) -> Result<&'a [T], Failure> {
    if len > max_bytes / size_of::<T>() || len > isize::MAX as usize / size_of::<T>() {
        return Err(Failure::argument("input exceeds length limit"));
    }
    if len == 0 {
        return Ok(&[]);
    }
    if ptr.is_null() || !(ptr as usize).is_multiple_of(align_of::<T>()) {
        return Err(Failure::argument("nonempty input is null or misaligned"));
    }
    // Storage validity and absence of concurrent mutation remain the caller's obligation.
    Ok(unsafe { slice::from_raw_parts(ptr, len) })
}

unsafe fn text<'a>(ptr: *const u8, len: usize, max: usize) -> Result<&'a str, Failure> {
    str::from_utf8(unsafe { input(ptr, len, max)? })
        .map_err(|_| Failure::argument("text must be UTF-8"))
}

unsafe fn annotations(ptr: *const u8, len: usize) -> Result<Manifest, Failure> {
    let json = unsafe { text(ptr, len, soundskip::MAX_MANIFEST_BYTES)? };
    let manifest = Manifest::from_json(json).map_err(Failure::operation)?;
    if manifest.version != 1 {
        return Err(Failure::argument(
            "native ABI requires protocol-v1 annotations",
        ));
    }
    Ok(manifest)
}

fn resolution_json(resolution: Resolution, clock: &str) -> Result<String, Failure> {
    serde_json::to_string(&serde_json::json!({
        "abiVersion": 1,
        "clock": clock,
        "evidence": "exact-whole-listener-unique-anchors",
        "resolution": resolution
    }))
    .map_err(Failure::operation)
}

#[unsafe(no_mangle)]
pub extern "C" fn ss_abi_version_v1() -> u32 {
    1
}

/// # Safety
/// Inputs must satisfy the borrowed storage contract in soundskip.h.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ss_podcast_key_v1(
    kind: *const u8,
    kind_len: usize,
    identifier: *const u8,
    identifier_len: usize,
) -> *mut SsResult {
    boundary(|| unsafe {
        identity::podcast_key(
            text(kind, kind_len, 4)?,
            text(identifier, identifier_len, 4096)?,
        )
        .map_err(Failure::operation)
    })
}

/// # Safety
/// Inputs must satisfy the borrowed storage contract in soundskip.h.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ss_episode_key_v1(
    podcast_key: *const u8,
    podcast_key_len: usize,
    guid: *const u8,
    guid_len: usize,
) -> *mut SsResult {
    boundary(|| unsafe {
        identity::episode_key(
            text(podcast_key, podcast_key_len, 64)?,
            text(guid, guid_len, 4096)?,
        )
        .map_err(Failure::operation)
    })
}

/// # Safety
/// Inputs must satisfy the borrowed storage and PCM alignment contracts in soundskip.h.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ss_pcm_mark_v1(
    samples: *const i16,
    sample_count: usize,
    episode_key: *const u8,
    episode_key_len: usize,
    start_ms: u32,
    end_ms: u32,
) -> *mut SsResult {
    boundary(|| unsafe {
        let key = text(episode_key, episode_key_len, 64)?;
        let audio = PcmAudio::from_samples(input(samples, sample_count, MAX_AUDIO_BYTES)?);
        let manifest =
            soundskip::mark_pcm_v1(&audio, key, start_ms, end_ms).map_err(Failure::operation)?;
        soundskip::resolve(&audio, key, &manifest).map_err(Failure::operation)?;
        serde_json::to_string(&manifest).map_err(Failure::operation)
    })
}

/// # Safety
/// Inputs must satisfy the borrowed storage and PCM alignment contracts in soundskip.h.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ss_pcm_resolve_v1(
    samples: *const i16,
    sample_count: usize,
    episode_key: *const u8,
    episode_key_len: usize,
    json: *const u8,
    json_len: usize,
) -> *mut SsResult {
    boundary(|| unsafe {
        let key = text(episode_key, episode_key_len, 64)?;
        let manifest = annotations(json, json_len)?;
        let audio = PcmAudio::from_samples(input(samples, sample_count, MAX_AUDIO_BYTES)?);
        resolution_json(
            soundskip::resolve(&audio, key, &manifest).map_err(Failure::operation)?,
            "pcm-s16-mono-8000hz",
        )
    })
}

/// # Safety
/// Inputs must satisfy the borrowed storage contract in soundskip.h.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ss_mp3_mark_frames_v1(
    bytes: *const u8,
    byte_count: usize,
    episode_key: *const u8,
    episode_key_len: usize,
    start_frame: u32,
    end_frame: u32,
) -> *mut SsResult {
    boundary(|| unsafe {
        let key = text(episode_key, episode_key_len, 64)?;
        let audio = mp3::Mp3Audio::from_bytes(input(bytes, byte_count, MAX_AUDIO_BYTES)?)
            .map_err(Failure::operation)?;
        let manifest = mp3::mark_frames(&audio, key, start_frame as usize, end_frame as usize)
            .map_err(Failure::operation)?;
        serde_json::to_string(&manifest).map_err(Failure::operation)
    })
}

/// # Safety
/// Inputs must satisfy the borrowed storage contract in soundskip.h.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ss_mp3_resolve_v1(
    bytes: *const u8,
    byte_count: usize,
    episode_key: *const u8,
    episode_key_len: usize,
    json: *const u8,
    json_len: usize,
) -> *mut SsResult {
    boundary(|| unsafe {
        let key = text(episode_key, episode_key_len, 64)?;
        let manifest = annotations(json, json_len)?;
        let audio = mp3::Mp3Audio::from_bytes(input(bytes, byte_count, MAX_AUDIO_BYTES)?)
            .map_err(Failure::operation)?;
        resolution_json(
            mp3::resolve(&audio, key, &manifest).map_err(Failure::operation)?,
            "mp3-encoded-frame-milliseconds",
        )
    })
}

/// # Safety
/// A non-null result must be a live handle returned by this library.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ss_result_status_v1(result: *const SsResult) -> u32 {
    unsafe { result.as_ref() }.map_or(INVALID_ARGUMENT, |r| r.status)
}

/// # Safety
/// A non-null result must be live; the returned bytes are borrowed until it is freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ss_result_data_v1(result: *const SsResult) -> *const u8 {
    unsafe { result.as_ref() }.map_or(std::ptr::null(), |r| r.data.as_ptr())
}

/// # Safety
/// A non-null result must be a live handle returned by this library.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ss_result_len_v1(result: *const SsResult) -> usize {
    unsafe { result.as_ref() }.map_or(0, |r| r.data.len())
}

/// # Safety
/// A non-null handle must come from this library and must not have been freed.
/// No other thread may access the handle or its data during or after this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ss_result_free_v1(result: *mut SsResult) {
    if !result.is_null() {
        drop(unsafe { Box::from_raw(result) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panic_is_an_owned_failure() {
        let result = boundary(|| panic!("synthetic panic"));
        unsafe {
            assert_eq!(ss_result_status_v1(result), PANIC);
            assert_eq!(
                str::from_utf8(slice::from_raw_parts(
                    ss_result_data_v1(result),
                    ss_result_len_v1(result)
                ))
                .unwrap(),
                "internal Rust panic"
            );
            ss_result_free_v1(result);
        }
    }
}
