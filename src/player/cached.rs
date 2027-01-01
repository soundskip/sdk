use std::{
    fs::File,
    io::{self, Cursor, Read},
    path::Path,
};

use super::{Context, Error, Event, FileOptions, acoustic, fingerprint_into, media};
use crate::cache::{self, Cache, CacheKey, ContentId, DecodeProfile};

/// Cache events contain no media names, paths, fingerprints, or candidate intervals.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheEvent {
    Snapshot { input_bytes: u64 },
    Replay { frames: u64 },
    Hit,
    Miss,
}

#[derive(Debug)]
pub struct CachedAcousticResult {
    pub resolution: acoustic::Resolution,
    /// None on a hit: fingerprint streams do not retain decoder summaries.
    pub decode: Option<media::DecodeSummary>,
}

/// Opt-in acoustic playback using a private disk cache and a bounded encoded snapshot.
/// The snapshot binds hashing and decoding to the same immutable bytes without reopening paths.
pub struct AcousticCache<'a> {
    cache: &'a mut Cache,
    max_snapshot_bytes: u64,
}

impl<'a> AcousticCache<'a> {
    pub fn new(cache: &'a mut Cache) -> Self {
        Self {
            cache,
            max_snapshot_bytes: 64 * 1024 * 1024,
        }
    }

    /// Caps encoded bytes retained in memory, including on cache hits (default 64 MiB).
    pub fn with_snapshot_limit(mut self, max_bytes: u64) -> Self {
        self.max_snapshot_bytes = max_bytes;
        self
    }

    pub fn mark_file(
        &mut self,
        path: impl AsRef<Path>,
        start_sample: u64,
        end_sample: u64,
        include_inside: bool,
        options: &FileOptions,
        context: &mut Context<'_>,
    ) -> Result<acoustic::AnchorDocument, Error> {
        let mut marker = acoustic::Marker::new(start_sample, end_sample, include_inside)?;
        self.stream_file(path.as_ref(), options, context, |chunk| {
            Ok(marker.push(chunk)?)
        })?;
        Ok(marker.finish()?)
    }

    pub fn resolve_file(
        &mut self,
        path: impl AsRef<Path>,
        document: acoustic::AnchorDocument,
        policy: acoustic::Policy,
        options: &FileOptions,
        context: &mut Context<'_>,
    ) -> Result<CachedAcousticResult, Error> {
        let mut scanner = acoustic::Scanner::new(document, policy)?;
        let decode = self.stream_file(path.as_ref(), options, context, |chunk| {
            Ok(scanner.push(chunk)?)
        })?;
        Ok(CachedAcousticResult {
            resolution: scanner.finish()?,
            decode,
        })
    }

    fn stream_file(
        &mut self,
        path: &Path,
        options: &FileOptions,
        context: &mut Context<'_>,
        mut consume: impl FnMut(&acoustic::FingerprintChunk) -> Result<(), Error>,
    ) -> Result<Option<media::DecodeSummary>, Error> {
        check(options, context)?;
        validate_options(options)?;
        let (content, snapshot) = snapshot(path, self.max_snapshot_bytes, options, context)?;
        let hint = path.extension().and_then(|extension| extension.to_str());
        let key = CacheKey::new(content, decode_profile(options, hint)?);
        let mut failure = None;
        let replay = self.cache.replay(key, |chunk| {
            let result = check(options, context)
                .and_then(|()| check_chunk(chunk, options))
                .and_then(|()| consume(chunk))
                .and_then(|()| {
                    context.emit(Event::Cache(CacheEvent::Replay {
                        frames: chunk.first_frame() + chunk.frame_count() as u64,
                    }))
                })
                .and_then(|()| check(options, context));
            result.map_err(|error| {
                failure = Some(error);
                acoustic::Error::Invalid("cache replay interrupted")
            })
        });
        if let Some(error) = failure {
            return Err(error);
        }
        check(options, context)?;
        if replay? {
            context.emit(Event::Cache(CacheEvent::Hit))?;
            check(options, context)?;
            return Ok(None);
        }
        context.emit(Event::Cache(CacheEvent::Miss))?;
        check(options, context)?;
        let mut writer = self.cache.begin(key)?;
        let length = snapshot.len() as u64;
        let summary = fingerprint_into(
            options,
            context,
            |chunk| {
                writer.push(chunk)?;
                consume(chunk)
            },
            |callback| {
                media::decode_seekable(
                    Cursor::new(snapshot),
                    Some(length),
                    hint,
                    &options.decode,
                    callback,
                )
            },
        )?;
        check(options, context)?;
        writer.finish()?;
        check(options, context)?;
        Ok(Some(summary))
    }
}

fn check(options: &FileOptions, context: &Context<'_>) -> Result<(), Error> {
    context.check()?;
    if options.decode.cancellation.is_cancelled() {
        return Err(Error::Cancelled);
    }
    Ok(())
}

fn validate_options(options: &FileOptions) -> Result<(), Error> {
    if !(1..=65_536).contains(&options.decode.block_samples) {
        return Err(media::MediaError::InvalidOptions("block_samples must be in 1..=65536").into());
    }
    if options.decode.max_input_bytes == 0 || options.decode.max_output_samples == 0 {
        return Err(media::MediaError::InvalidOptions("resource limits must be positive").into());
    }
    Ok(())
}

fn decode_profile(
    options: &FileOptions,
    hint: Option<&str>,
) -> Result<DecodeProfile, cache::Error> {
    // Bump this revision whenever media decoding, normalization, or backend versions change.
    DecodeProfile::new(
        &format!(
            "soundskip-player;symphonia-0.5.5;mono-i16-8000;{};{};hint={hint:?};block={};input={};output={};completion={:?}",
            std::env::consts::OS,
            std::env::consts::ARCH,
            options.decode.block_samples,
            options.decode.max_input_bytes,
            options.decode.max_output_samples,
            options.completeness,
        ),
        1,
    )
}

fn check_chunk(chunk: &acoustic::FingerprintChunk, options: &FileOptions) -> Result<(), Error> {
    let minimum = (chunk.first_frame() + chunk.frame_count() as u64)
        .checked_sub(1)
        .map_or(0, |last| {
            last * acoustic::HOP_SAMPLES + acoustic::WINDOW_SAMPLES
        });
    if minimum > options.decode.max_output_samples
        || chunk
            .total_samples()
            .is_some_and(|total| total > options.decode.max_output_samples)
    {
        return Err(media::MediaError::Limit("cached output samples").into());
    }
    Ok(())
}

fn snapshot(
    path: &Path,
    max_snapshot_bytes: u64,
    options: &FileOptions,
    context: &mut Context<'_>,
) -> Result<(ContentId, Vec<u8>), Error> {
    let limit = max_snapshot_bytes.min(options.decode.max_input_bytes);
    if !std::fs::metadata(path)?.is_file() {
        return Err(media::MediaError::Unsupported("expected a regular file".into()).into());
    }
    let mut file = File::open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(media::MediaError::Unsupported("expected a regular file".into()).into());
    }
    if metadata.len() > limit {
        return Err(media::MediaError::Limit("encoded snapshot bytes").into());
    }
    let mut bytes = Vec::new();
    let mut failure = None;
    context.emit(Event::Cache(CacheEvent::Snapshot { input_bytes: 0 }))?;
    let content = ContentId::from_reader(Reader(|buffer: &mut [u8]| {
        let result = (|| {
            check(options, context)?;
            let count = loop {
                match file.read(buffer) {
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                        check(options, context)?;
                    }
                    result => break result?,
                }
            };
            if count == 0 {
                return Ok(0);
            }
            if count as u64 > limit.saturating_sub(bytes.len() as u64) {
                return Err(media::MediaError::Limit("encoded snapshot bytes").into());
            }
            bytes
                .try_reserve_exact(count)
                .map_err(|_| media::MediaError::Limit("encoded snapshot allocation"))?;
            bytes.extend_from_slice(&buffer[..count]);
            context.emit(Event::Cache(CacheEvent::Snapshot {
                input_bytes: bytes.len() as u64,
            }))?;
            check(options, context)?;
            Ok(count)
        })();
        result.map_err(|error| {
            failure = Some(error);
            io::Error::other("encoded snapshot interrupted")
        })
    }));
    if let Some(error) = failure {
        return Err(error);
    }
    let content = content?;
    check(options, context)?;
    if metadata.len() != bytes.len() as u64 || file.metadata()?.len() != metadata.len() {
        return Err(
            media::MediaError::Decode("file size changed while snapshotting".into()).into(),
        );
    }
    Ok((content, bytes))
}

struct Reader<F>(F);

impl<F: FnMut(&mut [u8]) -> io::Result<usize>> Read for Reader<F> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        (self.0)(buffer)
    }
}
