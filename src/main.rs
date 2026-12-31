use std::{
    fs,
    io::{self, Write},
    path::PathBuf,
    process::ExitCode,
};

use clap::{Parser, Subcommand};
use soundskip::{Manifest, PcmAudio, mark, resolve};

#[derive(Parser)]
#[command(
    version,
    about = "Match unchanged PCM anchors (Soundskip v0 experiment)"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Print a v0 manifest for one sponsor interval.
    Mark {
        file: PathBuf,
        #[arg(long)]
        episode: String,
        #[arg(long)]
        start_ms: u32,
        #[arg(long)]
        end_ms: u32,
    },
    /// Print local intervals only when every anchor has one exact match.
    Resolve {
        file: PathBuf,
        #[arg(long)]
        episode: String,
        #[arg(long)]
        annotations: PathBuf,
    },
}

fn run(cli: Cli) -> Result<(), Box<dyn std::error::Error>> {
    let value = match cli.command {
        Command::Mark {
            file,
            episode,
            start_ms,
            end_ms,
        } => {
            let audio = PcmAudio::read_wav(file)?;
            serde_json::to_vec(&mark(&audio, &episode, start_ms, end_ms)?)?
        }
        Command::Resolve {
            file,
            episode,
            annotations,
        } => {
            let manifest = Manifest::from_json(&fs::read_to_string(annotations)?)?;
            let audio = PcmAudio::read_wav(file)?;
            serde_json::to_vec(&resolve(&audio, &episode, &manifest)?)?
        }
    };
    let mut stdout = io::stdout().lock();
    stdout.write_all(&value)?;
    stdout.write_all(b"\n")?;
    Ok(())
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
