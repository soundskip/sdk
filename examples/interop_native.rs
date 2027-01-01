//! Private JSON-line driver for `scripts/interoperability.py`; not a public CLI.

#[cfg(all(feature = "http", feature = "player"))]
mod native {
    use std::{
        io::{self, BufRead, Read, Write},
        path::PathBuf,
        time::Duration,
    };

    use serde::Deserialize;
    use serde_json::{Value, json};
    use soundskip::{
        Manifest,
        client::{
            CacheConfig, Client, Credential, EpisodeKey, Lookup, ReportReason, ServerUrl, Vote,
            http::HttpTransport,
        },
        player::{Api, Clock, Completeness, Context, Error, FileOptions},
    };

    #[derive(Deserialize)]
    #[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
    enum Command {
        Lookup {
            key: EpisodeKey,
        },
        Find {
            key: EpisodeKey,
            audio: PathBuf,
            #[serde(default)]
            verified_complete: bool,
        },
        Submit {
            credential: String,
            idempotency_key: String,
            document: Manifest,
        },
        Vote {
            credential: String,
            observation_id: String,
        },
        Report {
            credential: String,
            observation_id: String,
        },
    }

    fn execute(
        api: &mut Api<HttpTransport>,
        server: &ServerUrl,
        command: Command,
    ) -> Result<Value, Box<dyn std::error::Error>> {
        Ok(match command {
            Command::Lookup { key } => {
                let document = match api.lookup(&key, &mut Context::default())? {
                    Lookup::Found(document) => Some(document),
                    Lookup::NotFound => None,
                };
                json!({"document": document})
            }
            Command::Find {
                key,
                audio,
                verified_complete,
            } => {
                let options = FileOptions {
                    completeness: if verified_complete {
                        Completeness::CallerVerifiedComplete
                    } else {
                        Completeness::RequireDeclaredDuration
                    },
                    ..FileOptions::default()
                };
                match api.find_segments(audio, &key, &options, &mut Context::default()) {
                    Ok(Some(result)) => json!({
                        "clock": match result.clock {
                            Clock::DecodedPcm8000Hz => "decoded_pcm_8000_hz",
                            Clock::EncodedMp3Frames => "encoded_mp3_frames",
                        },
                        "resolution": result.resolution,
                        "decodedSamples": result.decode.map(|summary| summary.progress.output_samples),
                    }),
                    Ok(None) => Value::Null,
                    Err(Error::Exact(soundskip::Error::AmbiguousAnchor { .. })) => {
                        json!({"declined": "ambiguous_anchor"})
                    }
                    Err(error) => return Err(error.into()),
                }
            }
            Command::Submit {
                credential,
                idempotency_key,
                document,
            } => {
                let credential = Credential::new(server.clone(), credential)?;
                let accepted = api
                    .client_mut()
                    .submit(&credential, &idempotency_key, &document)?;
                json!({"observationId": accepted.observation_id, "replayed": accepted.replayed})
            }
            Command::Vote {
                credential,
                observation_id,
            } => {
                let credential = Credential::new(server.clone(), credential)?;
                api.client_mut()
                    .vote(&credential, &observation_id, Vote::Positive)?;
                json!({"ok": true})
            }
            Command::Report {
                credential,
                observation_id,
            } => {
                let credential = Credential::new(server.clone(), credential)?;
                api.client_mut()
                    .report(&credential, &observation_id, ReportReason::Incorrect)?;
                json!({"ok": true})
            }
        })
    }

    pub fn run() -> Result<(), Box<dyn std::error::Error>> {
        let url = std::env::args().nth(1).ok_or("missing loopback origin")?;
        let server = ServerUrl::new(&url)?;
        if !server.as_str().starts_with("http://127.0.0.1:") {
            return Err("interop requires IPv4 loopback HTTP".into());
        }
        let client = Client::new(server.clone(), HttpTransport::new())
            .with_write_server(server.clone())
            .with_timeout(Duration::from_secs(5))?
            .with_cache(CacheConfig::new(Duration::from_secs(300), 8, 1 << 20)?);
        let mut api = Api::new(client);
        let mut input = io::stdin().lock();
        let mut output = io::stdout().lock();
        loop {
            let mut line = Vec::new();
            input.by_ref().take(4097).read_until(b'\n', &mut line)?;
            if line.is_empty() {
                return Ok(());
            }
            if line.len() > 4096 || !line.ends_with(b"\n") {
                return Err("invalid command size or framing".into());
            }
            let response = execute(&mut api, &server, serde_json::from_slice(&line)?)?;
            serde_json::to_writer(&mut output, &response)?;
            output.write_all(b"\n")?;
            output.flush()?;
        }
    }
}

#[cfg(all(feature = "http", feature = "player"))]
fn main() -> std::process::ExitCode {
    match native::run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(_) => {
            // Parser and transport errors may contain private request material.
            eprintln!("native interop failed");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(all(feature = "http", feature = "player")))]
fn main() -> std::process::ExitCode {
    eprintln!("Enable the http and player features to run native interop.");
    std::process::ExitCode::FAILURE
}
