//! Experimental identity v1: lowercase SHA-256 hex over exact UTF-8 bytes.
//!
//! Podcast preimage: `soundskip:podcast:1\0{kind}\0{identifier}`.
//! Episode preimage: `soundskip:episode:1\0{podcast_key}\0{guid}`; the key is
//! its 64-byte lowercase hex text, not the decoded digest. Text inputs must be
//! nonempty, NUL-free, and at most 4096 UTF-8 bytes; `&str` guarantees UTF-8.
//! No trimming, Unicode normalization, URL rewriting, or GUID inference occurs.
//!
//! Prefer the exact publisher podcast GUID; otherwise retain the original public
//! feed URL across redirects. Callers must exclude private/tokenized feeds: string
//! validation cannot establish whether a publisher URL is safe to disclose.
//! Identity migrations require explicit trusted aliases, never inferred matches.
//!
//! Rendition IDs hash every local file byte, including metadata, without decoding
//! audio. They are optional local information, not required for public lookup.

use std::{fs::File, io, io::Read, path::Path};

use sha2::{Digest, Sha256};
use thiserror::Error;

/// Validation errors deliberately omit the supplied identifier.
#[derive(Debug, Error)]
pub enum IdentityError {
    #[error("invalid {field}: {reason}")]
    InvalidInput {
        field: &'static str,
        reason: &'static str,
    },
    #[error("rendition file: {0}")]
    Io(#[from] io::Error),
}

/// Hashes an exact publisher podcast GUID (`guid`) or original public feed URL (`feed`).
pub fn podcast_key(kind: &str, identifier: &str) -> Result<String, IdentityError> {
    if !matches!(kind, "guid" | "feed") {
        return Err(IdentityError::InvalidInput {
            field: "podcast kind",
            reason: "must be guid or feed",
        });
    }
    validate_text("podcast identifier", identifier)?;
    Ok(hash_parts(&[
        b"soundskip:podcast:1\0",
        kind.as_bytes(),
        b"\0",
        identifier.as_bytes(),
    ]))
}

/// Hashes an exact RSS item GUID scoped to a 64-character lowercase hex podcast key.
/// Missing GUIDs are errors; this function never substitutes an enclosure URL or title.
pub fn episode_key(podcast_key: &str, guid: &str) -> Result<String, IdentityError> {
    if podcast_key.len() != 64
        || !podcast_key
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(IdentityError::InvalidInput {
            field: "podcast key",
            reason: "must be 64 lowercase hex characters",
        });
    }
    validate_text("episode GUID", guid)?;
    Ok(hash_parts(&[
        b"soundskip:episode:1\0",
        podcast_key.as_bytes(),
        b"\0",
        guid.as_bytes(),
    ]))
}

/// Hashes every byte of a regular local file with bounded memory; empty files are valid.
/// The caller must keep the path and contents stable; same-length edits may go undetected.
/// Nonregular files and observed length changes are errors. Reads are bounded by the
/// initial file length plus one byte, so continued growth cannot prolong hashing forever.
pub fn rendition_id(path: impl AsRef<Path>) -> Result<String, IdentityError> {
    let path = path.as_ref();
    let initial_length = regular_file_length(std::fs::metadata(path)?)?;
    let mut file = File::open(path)?;
    if regular_file_length(file.metadata()?)? != initial_length {
        return Err(changed_file_length());
    }
    let mut remaining = initial_length;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read_limit = remaining.saturating_add(1).min(buffer.len() as u64) as usize;
        match file.read(&mut buffer[..read_limit]) {
            Ok(0) => {
                if remaining != 0 || file.metadata()?.len() != initial_length {
                    return Err(changed_file_length());
                }
                return Ok(finish_hex(hasher));
            }
            Ok(length) => {
                if length as u64 > remaining {
                    return Err(changed_file_length());
                }
                remaining -= length as u64;
                hasher.update(&buffer[..length]);
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.into()),
        }
    }
}

fn regular_file_length(metadata: std::fs::Metadata) -> Result<u64, IdentityError> {
    if !metadata.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "expected a regular file").into());
    }
    Ok(metadata.len())
}

fn changed_file_length() -> IdentityError {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "file length changed while hashing",
    )
    .into()
}

fn validate_text(field: &'static str, value: &str) -> Result<(), IdentityError> {
    if value.is_empty() || value.len() > 4096 || value.contains('\0') {
        return Err(IdentityError::InvalidInput {
            field,
            reason: "must be nonempty, NUL-free, and at most 4096 UTF-8 bytes",
        });
    }
    Ok(())
}

fn hash_parts(parts: &[&[u8]]) -> String {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update(part);
    }
    finish_hex(hasher)
}

fn finish_hex(hasher: Sha256) -> String {
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    // Literal vectors were computed independently with Python hashlib.sha256.
    const PODCAST: &str = "550e8400-e29b-41d4-a716-446655440000";
    const PODCAST_KEY: &str = "afb1442c28eb9c47bf841d58529be175f189b075c691b84b60325fb9e63839b4";
    const EPISODE_KEY: &str = "0d8bc7f01150e89917e8e0e4de6cc4b425cf8780e0aa27a6866a5d8eeee0ca56";

    #[test]
    fn published_podcast_vector() {
        assert_eq!(podcast_key("guid", PODCAST).unwrap(), PODCAST_KEY);
    }

    #[test]
    fn published_episode_vector_uses_podcast_hex_text() {
        assert_eq!(episode_key(PODCAST_KEY, "ep-1").unwrap(), EPISODE_KEY);
    }

    #[test]
    fn public_feed_vector() {
        let podcast = podcast_key("feed", "https://example.org/podcast.xml").unwrap();
        assert_eq!(
            podcast,
            "866cfc7c8607c56170805fc4fb81147e7842d34cbb9054f1cfd4958818e6b49a"
        );
        assert_eq!(
            episode_key(&podcast, "ep-1").unwrap(),
            "9e857950cb01d37eadfe98a9fbb497ce5688f0563c5874d3643a5c4b46a4d378"
        );
    }

    #[test]
    fn exact_utf8_and_whitespace_vectors_are_not_normalized() {
        for (identifier, guid, expected_podcast, expected_episode) in [
            (
                "é",
                "é",
                "0e2e85c931b11fa29e53aea19d98ff4fd11e3d2cd00598e7b8f2da5d3f875dcc",
                "26b4640873510451f8799c2e9864731c5189a9bf9e072477ebbd07bf2914508e",
            ),
            (
                "e\u{301}",
                "e\u{301}",
                "fef9f7e9279fc34960fcaf790a0685cbbdcdd8be6b9b223c74b8dace48d07926",
                "4d10ee25f82a0ac4db060f6e56fdba2bfb2c6bf2652a46a9fd69f5edae091b9d",
            ),
            (
                "  podcast\n",
                "  episode\n",
                "51e1c261a265f1a46562b7aa18b3875eaf08e864ba72a0667c7948e57512642b",
                "dd3356e220012e0debe007cd0ea8793222d5346084657a053dd8f997636d1ac9",
            ),
        ] {
            let podcast = podcast_key("guid", identifier).unwrap();
            assert_eq!(podcast, expected_podcast);
            assert_eq!(episode_key(&podcast, guid).unwrap(), expected_episode);
        }
    }

    #[test]
    fn kinds_and_podcast_scope_are_separate_identity_domains() {
        let guid = podcast_key("guid", PODCAST).unwrap();
        let feed = podcast_key("feed", PODCAST).unwrap();
        assert_ne!(guid, feed);
        assert_ne!(
            episode_key(&guid, "ep-1").unwrap(),
            episode_key(&feed, "ep-1").unwrap()
        );
        assert_ne!(
            podcast_key("guid", "ep-1").unwrap(),
            episode_key(&guid, "ep-1").unwrap()
        );
    }

    #[test]
    fn feed_urls_guid_case_and_guid_whitespace_are_not_rewritten() {
        for (left, right) in [
            ("https://example.org/feed", "https://EXAMPLE.org/feed"),
            ("https://example.org/feed", "https://example.org:443/feed"),
            ("https://example.org/feed", "https://example.org/feed/"),
            ("https://example.org/%61", "https://example.org/a"),
        ] {
            assert_ne!(
                podcast_key("feed", left).unwrap(),
                podcast_key("feed", right).unwrap()
            );
        }
        for other in ["EP-1", " ep-1", "ep-1 ", "ep-1\n"] {
            assert_ne!(episode_key(PODCAST_KEY, other).unwrap(), EPISODE_KEY);
        }
        assert_ne!(
            podcast_key("guid", &PODCAST.to_uppercase()).unwrap(),
            PODCAST_KEY
        );
    }

    #[test]
    fn nonnul_ascii_and_unicode_text_is_not_overvalidated() {
        for byte in 1_u8..=127 {
            let input = char::from(byte).to_string();
            assert!(podcast_key("guid", &input).is_ok());
            assert!(podcast_key("feed", &input).is_ok());
            assert!(episode_key(PODCAST_KEY, &input).is_ok());
        }
        for input in ["\u{0085}", "\u{2400}", "\u{feff}", "😀", "\u{10ffff}"] {
            assert!(podcast_key("guid", input).is_ok());
            assert!(episode_key(PODCAST_KEY, input).is_ok());
        }
        let maximum = "😀".repeat(1024);
        assert!(podcast_key("guid", &maximum).is_ok());
        assert!(episode_key(PODCAST_KEY, &maximum).is_ok());
        let excessive = maximum + "a";
        assert!(podcast_key("guid", &excessive).is_err());
        assert!(episode_key(PODCAST_KEY, &excessive).is_err());
    }

    #[test]
    fn validation_errors_identify_the_field_without_echoing_private_input() {
        for (error, expected_field) in [
            (
                podcast_key("PRIVATE-INVALID-KIND", PODCAST).unwrap_err(),
                "podcast kind",
            ),
            (
                podcast_key("guid", "PRIVATE-IDENTIFIER\0").unwrap_err(),
                "podcast identifier",
            ),
            (
                episode_key("PRIVATE-PODCAST-KEY", "ep-1").unwrap_err(),
                "podcast key",
            ),
            (
                episode_key(PODCAST_KEY, "PRIVATE-EPISODE\0").unwrap_err(),
                "episode GUID",
            ),
        ] {
            assert!(
                matches!(&error, IdentityError::InvalidInput { field, .. } if *field == expected_field)
            );
            assert!(error.to_string().contains(expected_field));
            assert!(!error.to_string().contains("PRIVATE"));
            assert!(!format!("{error:?}").contains("PRIVATE"));
            assert!(std::error::Error::source(&error).is_none());
        }
    }

    #[test]
    fn episode_requires_exactly_64_lowercase_hex_podcast_key_bytes() {
        for length in [0, 1, 32, 63, 65, 4096, 4097] {
            assert!(episode_key(&"a".repeat(length), "ep-1").is_err());
        }
        for key in [
            PODCAST_KEY.to_uppercase(),
            "é".repeat(32),
            format!(" {PODCAST_KEY}"),
            format!("{PODCAST_KEY}\n"),
        ] {
            assert!(episode_key(&key, "ep-1").is_err());
        }
        for byte in 0_u8..=127 {
            let allowed = byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte);
            for position in [0, 31, 63] {
                let mut key = PODCAST_KEY.as_bytes().to_vec();
                key[position] = byte;
                let key = String::from_utf8(key).unwrap();
                assert_eq!(
                    episode_key(&key, "ep-1").is_ok(),
                    allowed,
                    "key byte {byte} at position {position}"
                );
            }
        }
        for character in "0123456789abcdef".chars() {
            assert!(episode_key(&character.to_string().repeat(64), "ep-1").is_ok());
        }
    }

    #[test]
    fn episode_guid_must_be_nonempty_nul_free_and_at_most_4096_bytes() {
        for guid in [
            "".to_owned(),
            "\0".to_owned(),
            "\0episode".to_owned(),
            "epi\0sode".to_owned(),
            "episode\0".to_owned(),
            "a".repeat(4097),
            "é".repeat(2049),
        ] {
            assert!(episode_key(PODCAST_KEY, &guid).is_err());
        }
    }

    #[test]
    fn episode_guid_limit_counts_utf8_bytes_and_is_inclusive() {
        assert_eq!(
            episode_key(PODCAST_KEY, &"a".repeat(4096)).unwrap(),
            "824a51a77d4271c30aeebcc3d7465462eae7854c3a232480bba1ef7df00469fe"
        );
        assert_eq!(
            episode_key(PODCAST_KEY, &"é".repeat(2048)).unwrap(),
            "f4eb0f1c0667231e921f20e531f3140e9560452babea5a18d3ccf2a2884c5bf2"
        );
        assert!(episode_key(PODCAST_KEY, &("é".repeat(2048) + "a")).is_err());
    }

    #[test]
    fn published_rendition_vector_hashes_exact_abc_file_bytes() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("not-an-audio-file");
        std::fs::write(&path, b"abc").unwrap();
        assert_eq!(
            rendition_id(&path).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn empty_rendition_is_the_standard_empty_sha256_digest() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("empty");
        std::fs::write(&path, b"").unwrap();
        assert_eq!(
            rendition_id(path).unwrap(),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[test]
    fn rendition_hashes_binary_bytes_across_streaming_buffer_boundaries() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("binary");
        for (length, expected) in [
            (
                1,
                "6e340b9cffb37a989ca544e6bb780a2c78901d3fb33738768511a30617afa01d",
            ),
            (
                65535,
                "dda402a2c028f0cbbdbc5c6ebae965eed9c75f71236e7022b0386d3455d5ae2f",
            ),
            (
                65536,
                "4b640d85ab3ba30fd02c9fc9db4a8928f416322ad27022ea58a65aaee68a4df2",
            ),
            (
                65537,
                "237356e18b503616912abb8ffaed3a72591e397d4ac294c4637917d48a3f529d",
            ),
            (
                196625,
                "4bb7439bc39bc2d0e3d6a915d7c81e38250a9c5bb320a94a19a95bba0d5fe40a",
            ),
        ] {
            let bytes: Vec<u8> = (0..length).map(|index| (index % 251) as u8).collect();
            std::fs::write(&path, bytes).unwrap();
            assert_eq!(
                rendition_id(&path).unwrap(),
                expected,
                "file length {length}"
            );
        }
    }

    #[test]
    fn rendition_includes_metadata_and_non_utf8_bytes_without_decoding() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("opaque.mp3");
        for (bytes, expected) in [
            (
                b"ID3\x04\x00\x00\x00\x00\x00\x00abc".as_slice(),
                "55b7caddf6bed81d6a7ecd14de25824d133f2fcb12ea24e635423af35daafb27",
            ),
            (
                b"\x00\xff\xfe\x80abc\x00".as_slice(),
                "8f0d212e77a832f341cfc23f7fc5b3e53fa4fe091b7c8c0b81b7284db5b6ad78",
            ),
        ] {
            std::fs::write(&path, bytes).unwrap();
            assert_eq!(rendition_id(&path).unwrap(), expected);
        }
    }

    #[test]
    fn rendition_depends_on_current_contents_not_filename_or_cached_metadata() {
        let directory = tempfile::tempdir().unwrap();
        let first = directory.path().join("one");
        let second = directory.path().join("two");
        std::fs::write(&first, b"abc").unwrap();
        std::fs::write(&second, b"abc").unwrap();
        assert_eq!(
            rendition_id(&first).unwrap(),
            rendition_id(&second).unwrap()
        );
        std::fs::write(&first, b"abc\n").unwrap();
        assert_eq!(
            rendition_id(&first).unwrap(),
            "edeaaff3f1774ad2888673770c6d64097e391bc362d7d6fb34982ddf0efd18cb"
        );
        assert_ne!(
            rendition_id(&first).unwrap(),
            rendition_id(&second).unwrap()
        );
    }

    #[test]
    fn rendition_propagates_missing_file_error_with_standard_error_source() {
        let directory = tempfile::tempdir().unwrap();
        let error = rendition_id(directory.path().join("missing")).unwrap_err();
        assert!(
            matches!(&error, IdentityError::Io(source) if source.kind() == io::ErrorKind::NotFound)
        );
        assert!(std::error::Error::source(&error).is_some());
        assert!(error.to_string().starts_with("rendition file: "));
    }

    #[test]
    fn rendition_rejects_directory_instead_of_hashing_an_empty_file() {
        let directory = tempfile::tempdir().unwrap();
        assert!(matches!(
            rendition_id(directory.path()),
            Err(IdentityError::Io(_))
        ));
    }

    #[cfg(unix)]
    #[test]
    fn rendition_rejects_nonregular_device_files_before_reading() {
        assert!(matches!(
            rendition_id("/dev/null"),
            Err(IdentityError::Io(source)) if source.kind() == io::ErrorKind::InvalidInput
        ));
    }

    #[cfg(unix)]
    #[test]
    fn rendition_rejects_symlinks_to_nonregular_files() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("device-link");
        std::os::unix::fs::symlink("/dev/null", &path).unwrap();
        assert!(matches!(
            rendition_id(path),
            Err(IdentityError::Io(source)) if source.kind() == io::ErrorKind::InvalidInput
        ));
    }

    #[cfg(unix)]
    #[test]
    fn rendition_accepts_non_utf8_local_paths() {
        use std::{ffi::OsString, os::unix::ffi::OsStringExt};

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(OsString::from_vec(vec![b'a', 0xff]));
        std::fs::write(&path, b"abc").unwrap();
        assert_eq!(
            rendition_id(path).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn podcast_kind_must_be_exactly_guid_or_feed() {
        for kind in [
            "", "GUID", "Feed", " guid", "feed ", "guid\n", "other", "guid\0",
        ] {
            assert!(
                podcast_key(kind, PODCAST).is_err(),
                "accepted kind {kind:?}"
            );
        }
    }

    #[test]
    fn podcast_identifier_must_be_nonempty_nul_free_and_at_most_4096_bytes() {
        for identifier in [
            "".to_owned(),
            "\0".to_owned(),
            "\0podcast".to_owned(),
            "pod\0cast".to_owned(),
            "podcast\0".to_owned(),
            "a".repeat(4097),
            "é".repeat(2049),
        ] {
            assert!(podcast_key("guid", &identifier).is_err());
            assert!(podcast_key("feed", &identifier).is_err());
        }
    }

    #[test]
    fn podcast_identifier_limit_counts_utf8_bytes_and_is_inclusive() {
        assert_eq!(
            podcast_key("guid", &"a".repeat(4096)).unwrap(),
            "eabc8e401e5dad4053327a75e0fc379db611b0a3dc6a4cd53b31008a1c64c4ae"
        );
        assert_eq!(
            podcast_key("guid", &"é".repeat(2048)).unwrap(),
            "8a3f5e8310f58cefb4145456b076bb3eb914cb9b0550928a43d9f567d0922b45"
        );
        assert!(podcast_key("guid", &("é".repeat(2048) + "a")).is_err());
    }
}
