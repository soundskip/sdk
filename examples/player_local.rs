//! Run with `cargo run --locked --features player --example player_local`.

#[cfg(feature = "player")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use soundskip::{
        acoustic::Policy,
        player::{self, Context, FileOptions, PodcastKind},
    };

    let directory = tempfile::tempdir()?;
    let path = directory.path().join("generated-nonmusic.wav");
    let mut writer = hound::WavWriter::create(
        &path,
        hound::WavSpec {
            channels: 1,
            sample_rate: 8000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    let mut state = 123u64;
    let mut smooth = 0.0;
    for i in 0..96_000 {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let white = state as i32 as f64 / i32::MAX as f64;
        let pole = 0.25 + 0.65 * (i as f64 / 8000.0 * 1.73).sin().powi(2);
        smooth = pole * smooth + (1.0 - pole) * white;
        writer.write_sample((smooth * 12000.0) as i16)?;
    }
    writer.finalize()?;

    let identity = player::identify(
        PodcastKind::Guid,
        "synthetic-public-podcast",
        "demo-episode",
    )?;
    let options = FileOptions::default();
    let mut context = Context::default();
    let document = player::mark_normalized_file(
        &path,
        &identity.episode_key,
        4000,
        8000,
        &options,
        &mut context,
    )?;
    let exact = player::resolve_file(
        &path,
        &identity.episode_key,
        &document,
        &options,
        &mut context,
    )?;
    println!(
        "Exact proposal ({:?}): {:?}",
        exact.clock, exact.resolution.segments
    );

    let local = player::mark_acoustic_file(&path, 32000, 64000, true, &options, &mut context)?;
    let acoustic =
        player::resolve_acoustic_file(&path, local, Policy::default(), &options, &mut context)?;
    println!("Local acoustic proposal: {:?}", acoustic.resolution);
    Ok(())
}

#[cfg(not(feature = "player"))]
fn main() {
    eprintln!("Enable the player feature to run this example.");
}
