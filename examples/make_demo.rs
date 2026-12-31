use std::{env, fs, path::Path};

fn write_demo(
    path: &Path,
    prefix_ms: usize,
    gap_ms: usize,
) -> Result<(), Box<dyn std::error::Error>> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 8_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::create(path, spec)?;
    for sample in std::iter::repeat_n(123_i16, prefix_ms * 8) {
        writer.write_sample(sample)?;
    }
    for k in [1_i64, 2] {
        if k == 2 {
            for sample in std::iter::repeat_n(-456_i16, gap_ms * 8) {
                writer.write_sample(sample)?;
            }
        }
        for i in 0..8_000 {
            let sample = ((i * i * k + 7_919 * i + 31 * k) % 60_001 - 30_000) as i16;
            writer.write_sample(sample)?;
        }
    }
    writer.finalize()?;
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args_os().collect();
    if args.len() != 2 {
        return Err("usage: cargo run --example make_demo -- OUTPUT_DIRECTORY".into());
    }
    let dir = Path::new(&args[1]);
    fs::create_dir_all(dir)?;
    write_demo(&dir.join("reference.wav"), 1_000, 2_000)?;
    write_demo(&dir.join("listener.wav"), 500, 700)?;
    Ok(())
}
