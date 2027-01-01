//! Opt-in, private, local persistence of complete acoustic fingerprint streams.
//!
//! Rehash the complete source and identify every decoder/normalizer revision before reuse.
//! Cache checksums detect damage, not malicious writes by the cache directory's owner.

#![doc = include_str!("../docs/cache.md")]

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::SystemTime,
};

use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::acoustic::{self, FingerprintChunk};

const MAGIC: &[u8; 8] = b"SSKC0001";
const MAX_CHUNK_BYTES: usize = 2_000_000;
const HEADER_BYTES: u64 = 40;
const FOOTER_BYTES: u64 = 36;
const PARTIAL: &str = ".partial";

#[derive(Debug, Error)]
pub enum Error {
    #[error("local cache I/O: {0:?}")]
    Io(io::ErrorKind),
    #[error("local cache is already in use")]
    Busy,
    #[error("invalid local cache configuration or directory")]
    Invalid,
    #[error("local cache capacity exceeded")]
    Capacity,
    #[error("invalid or incomplete acoustic fingerprint stream")]
    Stream,
    #[error("damaged or incompatible local cache entry")]
    Corrupt,
    #[error("acoustic consumer rejected cached fingerprints; discard the consumer")]
    Consumer,
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error.kind())
    }
}

/// Identity of the complete source bytes, independent of filenames and timestamps.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ContentId {
    digest: [u8; 32],
    bytes: u64,
}

impl ContentId {
    /// Read from the source's beginning through EOF, not a prefix or an episode identifier.
    /// The caller must keep these bytes unchanged through decoding and reuse.
    pub fn from_reader(mut source: impl Read) -> Result<Self, Error> {
        let mut hasher = Sha256::new();
        let mut bytes = 0_u64;
        let mut buffer = [0_u8; 65_536];
        loop {
            let len = match source.read(&mut buffer) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                result => result?,
            };
            if len == 0 {
                break;
            }
            bytes = bytes.checked_add(len as u64).ok_or(Error::Capacity)?;
            hasher.update(&buffer[..len]);
        }
        Ok(Self {
            digest: hasher.finalize().into(),
            bytes,
        })
    }
}

/// A caller-maintained decoder/normalizer identity; only its digest reaches disk.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct DecodeProfile([u8; 32]);

impl DecodeProfile {
    /// Include the decoder implementation, settings, resampler, channel mix, and output format.
    /// Bump `revision` whenever any of their semantics change.
    pub fn new(description: &str, revision: u32) -> Result<Self, Error> {
        if description.is_empty() || description.len() > 1024 || revision == 0 {
            return Err(Error::Invalid);
        }
        let mut hash = Sha256::new();
        hash.update(b"soundskip-decode-profile-v1\0");
        hash.update(revision.to_le_bytes());
        hash.update(description.as_bytes());
        Ok(Self(hash.finalize().into()))
    }
}

/// Includes the source bytes, decode profile, cache format, and acoustic algorithm version.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct CacheKey([u8; 32]);

impl CacheKey {
    pub fn new(content: ContentId, profile: DecodeProfile) -> Self {
        let mut hash = Sha256::new();
        hash.update(MAGIC);
        hash.update(acoustic::ALGORITHM.as_bytes());
        hash.update(content.digest);
        hash.update(content.bytes.to_le_bytes());
        hash.update(profile.0);
        Self(hash.finalize().into())
    }

    fn filename(self) -> String {
        let mut name = String::with_capacity(70);
        for byte in self.0 {
            use std::fmt::Write;
            write!(name, "{byte:02x}").expect("writing to a String cannot fail");
        }
        name.push_str(".cache");
        name
    }
}

/// Logical file-byte budgets, including an in-progress entry; filesystem overhead is excluded.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub max_bytes: u64,
    pub max_entry_bytes: u64,
    pub max_entries: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_bytes: 256 * 1024 * 1024,
            max_entry_bytes: 64 * 1024 * 1024,
            max_entries: 64,
        }
    }
}

/// A dedicated caller-chosen directory, exclusively locked until this handle is dropped.
/// No default directory, media names, audio samples, networking, or logging are used.
pub struct Cache {
    directory: PathBuf,
    limits: Limits,
    _lock: File,
}

impl Cache {
    /// Creates only the final directory; its parent must already exist and be trusted.
    /// Unix directories/files must deny all group/other access. Elsewhere the caller
    /// must configure a private OS ACL before opening the cache.
    pub fn open(directory: impl AsRef<Path>, limits: Limits) -> Result<Self, Error> {
        if limits.max_entries == 0
            || limits.max_entry_bytes < HEADER_BYTES + FOOTER_BYTES
            || limits.max_entry_bytes > limits.max_bytes
        {
            return Err(Error::Invalid);
        }
        let directory = directory.as_ref();
        let builder = fs::DirBuilder::new();
        #[cfg(unix)]
        let builder = {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = builder;
            builder.mode(0o700);
            builder
        };
        match builder.create(directory) {
            Ok(()) => (),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
            Err(error) => return Err(error.into()),
        }
        let metadata = fs::symlink_metadata(directory)?;
        if !metadata.is_dir() || !private(&metadata) {
            return Err(Error::Invalid);
        }
        let lock_path = directory.join(".lock");
        check_existing_file(&lock_path)?;
        let mut options = private_options();
        let lock = options
            .read(true)
            .write(true)
            .create(true)
            .open(lock_path)?;
        match lock.try_lock() {
            Ok(()) => (),
            Err(fs::TryLockError::WouldBlock) => return Err(Error::Busy),
            Err(fs::TryLockError::Error(error)) => return Err(error.into()),
        }
        if lock.metadata()?.len() != 0 {
            return Err(Error::Invalid);
        }
        let mut cache = Self {
            directory: directory.to_owned(),
            limits,
            _lock: lock,
        };
        // The OS releases the lock after a crash, so only abandoned staging remains.
        cache.remove_partial()?;
        cache.make_room(0, 0)?;
        Ok(cache)
    }

    /// A miss (including a corrupt/stale entry) invokes no callbacks. Each successful
    /// callback receives one validated chunk; only a verified complete stream gets EOF.
    /// On any returned error, discard the consumer rather than decoding into its partial state.
    pub fn replay(
        &mut self,
        key: CacheKey,
        mut consume: impl FnMut(&FingerprintChunk) -> Result<(), acoustic::Error>,
    ) -> Result<bool, Error> {
        let path = self.directory.join(key.filename());
        match check_existing_file(&path) {
            Ok(()) => (),
            Err(Error::Invalid) => return Ok(false),
            Err(error) => return Err(error),
        }
        // Windows needs write access to update LRU metadata.
        let mut file = match OpenOptions::new().read(true).write(true).open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error.into()),
        };
        match read_entry(&mut file, key, self.limits.max_entry_bytes, |_| Ok(())) {
            Ok(()) => (),
            Err(Error::Corrupt) => {
                fs::remove_file(path)?;
                return Ok(false);
            }
            Err(error) => return Err(error),
        }
        file.set_modified(SystemTime::now())?;
        file.seek(SeekFrom::Start(0))?;
        // Recheck during replay and withhold EOF: damage between passes cannot complete a scan.
        read_entry(&mut file, key, self.limits.max_entry_bytes, |chunk| {
            consume(chunk).map_err(|_| Error::Consumer)
        })?;
        Ok(true)
    }

    /// Append chunks from the same complete decoded source used to construct `key`.
    /// Dropping an unfinished or failed writer removes its staged data.
    pub fn begin(&mut self, key: CacheKey) -> Result<EntryWriter<'_>, Error> {
        self.make_room(HEADER_BYTES + FOOTER_BYTES, 1)?;
        let file = private_options()
            .write(true)
            .create_new(true)
            .open(self.directory.join(PARTIAL))?;
        let mut writer = EntryWriter {
            cache: self,
            key,
            file: Some(file),
            hasher: Sha256::new(),
            bytes: 0,
            next_frame: 0,
            terminal: false,
            failed: false,
        };
        writer.write_bytes(MAGIC)?;
        writer.write_bytes(&key.0)?;
        Ok(writer)
    }

    fn remove_partial(&self) -> Result<(), Error> {
        match fs::remove_file(self.directory.join(PARTIAL)) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    fn make_room(&mut self, staged_bytes: u64, new_entries: usize) -> Result<(), Error> {
        if staged_bytes > self.limits.max_entry_bytes || staged_bytes > self.limits.max_bytes {
            return Err(Error::Capacity);
        }
        loop {
            let mut bytes = staged_bytes;
            let mut count = new_entries;
            let mut oldest: Option<(SystemTime, PathBuf)> = None;
            // Retain one eviction candidate, even if a directory contains many old entries.
            for item in fs::read_dir(&self.directory)? {
                let item = item?;
                let name = item.file_name();
                if name == ".lock" || name == PARTIAL {
                    continue;
                }
                if !is_entry_name(&name.to_string_lossy()) {
                    return Err(Error::Invalid);
                }
                let metadata = fs::symlink_metadata(item.path())?;
                if !metadata.is_file() || !private(&metadata) {
                    return Err(Error::Invalid);
                }
                if metadata.len() > self.limits.max_entry_bytes {
                    fs::remove_file(item.path())?;
                    continue;
                }
                bytes = bytes.checked_add(metadata.len()).ok_or(Error::Capacity)?;
                count = count.checked_add(1).ok_or(Error::Capacity)?;
                let modified = metadata.modified()?;
                let candidate = (modified, item.path());
                if oldest.as_ref().is_none_or(|current| candidate < *current) {
                    oldest = Some(candidate);
                }
            }
            if bytes <= self.limits.max_bytes && count <= self.limits.max_entries {
                return Ok(());
            }
            let (_, path) = oldest.ok_or(Error::Capacity)?;
            fs::remove_file(path)?;
        }
    }
}

/// One bounded, sequential, atomic publication. A push error permanently poisons the writer.
pub struct EntryWriter<'a> {
    cache: &'a mut Cache,
    key: CacheKey,
    file: Option<File>,
    hasher: Sha256,
    bytes: u64,
    next_frame: u64,
    terminal: bool,
    failed: bool,
}

impl EntryWriter<'_> {
    pub fn push(&mut self, chunk: &FingerprintChunk) -> Result<(), Error> {
        if self.failed {
            return Err(Error::Stream);
        }
        let result = self.push_inner(chunk);
        if result.is_err() {
            self.failed = true;
        }
        result
    }

    fn push_inner(&mut self, chunk: &FingerprintChunk) -> Result<(), Error> {
        if self.terminal || chunk.first_frame() != self.next_frame {
            return Err(Error::Stream);
        }
        let json = chunk.to_json().map_err(|_| Error::Stream)?;
        if json.len() > MAX_CHUNK_BYTES {
            return Err(Error::Capacity);
        }
        let size = self
            .bytes
            .checked_add(4 + json.len() as u64 + FOOTER_BYTES)
            .ok_or(Error::Capacity)?;
        self.cache.make_room(size, 1)?;
        self.write_bytes(&(json.len() as u32).to_le_bytes())?;
        self.write_bytes(json.as_bytes())?;
        self.next_frame = self
            .next_frame
            .checked_add(chunk.frame_count() as u64)
            .ok_or(Error::Stream)?;
        self.terminal = chunk.total_samples().is_some();
        Ok(())
    }

    pub fn finish(mut self) -> Result<(), Error> {
        if self.failed || !self.terminal {
            return Err(Error::Stream);
        }
        self.write_bytes(&0_u32.to_le_bytes())?;
        let checksum = self.hasher.clone().finalize();
        let mut file = self.file.take().ok_or(Error::Stream)?;
        file.write_all(&checksum)?;
        file.sync_all()?;
        drop(file);
        let target = self.cache.directory.join(self.key.filename());
        match fs::remove_file(&target) {
            Ok(()) => (),
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            Err(error) => return Err(error.into()),
        }
        fs::rename(self.cache.directory.join(PARTIAL), target)?;
        #[cfg(unix)]
        File::open(&self.cache.directory)?.sync_all()?;
        Ok(())
    }

    fn write_bytes(&mut self, bytes: &[u8]) -> Result<(), Error> {
        self.file.as_mut().ok_or(Error::Stream)?.write_all(bytes)?;
        self.hasher.update(bytes);
        self.bytes += bytes.len() as u64;
        Ok(())
    }
}

impl Drop for EntryWriter<'_> {
    fn drop(&mut self) {
        // Windows requires the handle closed before removing an interrupted entry.
        self.file.take();
        let _ = self.cache.remove_partial();
    }
}

fn read_entry(
    file: &mut File,
    key: CacheKey,
    max_bytes: u64,
    mut consume: impl FnMut(&FingerprintChunk) -> Result<(), Error>,
) -> Result<(), Error> {
    let size = file.metadata()?.len();
    if size < HEADER_BYTES + FOOTER_BYTES || size > max_bytes {
        return Err(Error::Corrupt);
    }
    let mut hasher = Sha256::new();
    let mut header = [0_u8; HEADER_BYTES as usize];
    read_exact(file, &mut header)?;
    if &header[..8] != MAGIC || header[8..] != key.0 {
        return Err(Error::Corrupt);
    }
    hasher.update(header);
    let mut next_frame = 0_u64;
    let mut terminal = None;
    let mut bytes_read = HEADER_BYTES;
    loop {
        let mut length = [0_u8; 4];
        read_exact(file, &mut length)?;
        hasher.update(length);
        bytes_read += 4;
        let length = u32::from_le_bytes(length) as usize;
        if length == 0 {
            break;
        }
        if terminal.is_some()
            || length > MAX_CHUNK_BYTES
            || bytes_read + length as u64 + FOOTER_BYTES > size
        {
            return Err(Error::Corrupt);
        }
        let mut json = vec![0_u8; length];
        read_exact(file, &mut json)?;
        hasher.update(&json);
        bytes_read += length as u64;
        let json = std::str::from_utf8(&json).map_err(|_| Error::Corrupt)?;
        let chunk = FingerprintChunk::from_json(json).map_err(|_| Error::Corrupt)?;
        if chunk.first_frame() != next_frame {
            return Err(Error::Corrupt);
        }
        next_frame = next_frame
            .checked_add(chunk.frame_count() as u64)
            .ok_or(Error::Corrupt)?;
        if chunk.total_samples().is_some() {
            terminal = Some(chunk);
        } else {
            consume(&chunk)?;
        }
    }
    let terminal = terminal.ok_or(Error::Corrupt)?;
    let mut checksum = [0_u8; 32];
    read_exact(file, &mut checksum)?;
    if checksum != <[u8; 32]>::from(hasher.finalize())
        || file.read(&mut [0_u8; 1])? != 0
        || bytes_read + 32 != size
    {
        return Err(Error::Corrupt);
    }
    consume(&terminal)
}

fn read_exact(file: &mut File, bytes: &mut [u8]) -> Result<(), Error> {
    file.read_exact(bytes).map_err(|error| {
        if error.kind() == io::ErrorKind::UnexpectedEof {
            Error::Corrupt
        } else {
            error.into()
        }
    })
}

fn is_entry_name(name: &str) -> bool {
    name.len() == 70
        && name.ends_with(".cache")
        && name.as_bytes()[..64]
            .iter()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
}

fn check_existing_file(path: &Path) -> Result<(), Error> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && private(&metadata) => Ok(()),
        Ok(_) => Err(Error::Invalid),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn private_options() -> OpenOptions {
    let options = OpenOptions::new();
    #[cfg(unix)]
    let options = {
        use std::os::unix::fs::OpenOptionsExt;
        let mut options = options;
        options.mode(0o600);
        options
    };
    options
}

fn private(metadata: &fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o077 == 0
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        true
    }
}
