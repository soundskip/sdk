use std::{
    fs::File,
    io::{self, Read, Write},
    path::PathBuf,
    process::ExitCode,
};

use clap::{Parser, Subcommand};
use soundskip::{
    ALGORITHM, MAX_MANIFEST_BYTES, Manifest, PcmAudio, identity, mark, mark_pcm_v1, mp3, resolve,
};

#[derive(Parser)]
#[command(
    version,
    about = "Match local exact audio anchors (experimental Soundskip)"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Print a manifest for one sponsor interval; v1 supports raw MP3 frame boundaries.
    Mark {
        file: PathBuf,
        #[arg(long)]
        episode: String,
        #[arg(long, requires = "end_ms", conflicts_with_all = ["start_frame", "end_frame"])]
        start_ms: Option<u32>,
        #[arg(long, requires = "start_ms", conflicts_with_all = ["start_frame", "end_frame"])]
        end_ms: Option<u32>,
        /// Zero-based raw MPEG frame boundary (requires --version 1).
        #[arg(long, requires = "end_frame")]
        start_frame: Option<usize>,
        #[arg(long, requires = "start_frame")]
        end_frame: Option<usize>,
        #[arg(long, default_value_t = 0)]
        version: u32,
    },
    /// Print local intervals only when every anchor has one exact match.
    Resolve {
        file: PathBuf,
        #[arg(long)]
        episode: String,
        #[arg(long)]
        annotations: PathBuf,
    },
    /// Derive v1 keys from exact public identifiers; audio stays local.
    Identity {
        #[arg(long, value_parser = ["guid", "feed"])]
        kind: String,
        #[arg(long)]
        podcast: String,
        #[arg(long)]
        guid: String,
        #[arg(long)]
        audio: Option<PathBuf>,
    },
}

fn run(cli: Cli) -> Result<(), Box<dyn std::error::Error>> {
    let value = match cli.command {
        Command::Mark {
            file,
            episode,
            start_ms,
            end_ms,
            start_frame,
            end_frame,
            version,
        } => {
            if version > 1 {
                return Err("version must be 0 or 1".into());
            }
            let manifest = if let (Some(start), Some(end)) = (start_frame, end_frame) {
                if version != 1 {
                    return Err("frame marking requires --version 1".into());
                }
                mp3::mark_frames(&mp3::Mp3Audio::read_mp3(file)?, &episode, start, end)?
            } else if let (Some(start), Some(end)) = (start_ms, end_ms) {
                if version == 0 {
                    mark(&PcmAudio::read_wav(file)?, &episode, start, end)?
                } else if is_wav(&file)? {
                    mark_pcm_v1(&PcmAudio::read_wav(file)?, &episode, start, end)?
                } else {
                    mp3::mark(&mp3::Mp3Audio::read_mp3(file)?, &episode, start, end)?
                }
            } else {
                return Err("provide --start-ms/--end-ms or --start-frame/--end-frame".into());
            };
            serde_json::to_vec(&manifest)?
        }
        Command::Resolve {
            file,
            episode,
            annotations,
        } => {
            let mut json = String::new();
            open_regular(&annotations)?
                .take(MAX_MANIFEST_BYTES as u64 + 1)
                .read_to_string(&mut json)?;
            let manifest = Manifest::from_json(&json)?;
            let resolution = match manifest.segments.first().map(|s| s.algorithm.as_str()) {
                Some(ALGORITHM) => resolve(&PcmAudio::read_wav(file)?, &episode, &manifest)?,
                None if manifest.version == 0 || is_wav(&file)? => {
                    resolve(&PcmAudio::read_wav(file)?, &episode, &manifest)?
                }
                _ => mp3::resolve(&mp3::Mp3Audio::read_mp3(file)?, &episode, &manifest)?,
            };
            serde_json::to_vec(&resolution)?
        }
        Command::Identity {
            kind,
            podcast,
            guid,
            audio,
        } => {
            let podcast_key = identity::podcast_key(&kind, &podcast)?;
            let episode_key = identity::episode_key(&podcast_key, &guid)?;
            let mut value =
                serde_json::json!({"podcastKey": podcast_key, "episodeKey": episode_key});
            if let Some(path) = audio {
                value["renditionId"] = identity::rendition_id(path)?.into();
            }
            serde_json::to_vec(&value)?
        }
    };
    let mut stdout = io::stdout().lock();
    stdout.write_all(&value)?;
    stdout.write_all(b"\n")?;
    Ok(())
}

fn is_wav(path: &std::path::Path) -> io::Result<bool> {
    let mut header = Vec::new();
    open_regular(path)?.take(12).read_to_end(&mut header)?;
    Ok(header.get(..4) == Some(b"RIFF") && header.get(8..12) == Some(b"WAVE"))
}

fn open_regular(path: &std::path::Path) -> io::Result<File> {
    if !std::fs::metadata(path)?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a regular file",
        ));
    }
    let file = File::open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a regular file",
        ));
    }
    Ok(file)
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("soundskip: {error}");
            ExitCode::FAILURE
        }
    }
}
