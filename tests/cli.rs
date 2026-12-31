mod common;

use std::{
    path::Path,
    process::{Command, Output},
};

use common::{samples, write_wav};
use serde_json::{Value, json};

fn cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_soundskip"))
        .args(args)
        .output()
        .unwrap()
}

fn path(path: &Path) -> &str {
    path.to_str().unwrap()
}

fn success(output: Output) -> Value {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    serde_json::from_slice(&output.stdout).unwrap()
}

fn failure(output: Output) {
    assert!(!output.status.success());
    assert!(
        output.stdout.is_empty(),
        "errors must not print partial results"
    );
    assert!(!output.stderr.is_empty());
}

#[test]
fn mark_and_resolve_end_to_end() {
    let dir = tempfile::tempdir().unwrap();
    let reference = dir.path().join("reference.wav");
    let listener = dir.path().join("listener.wav");
    let annotations = dir.path().join("annotations.json");
    write_wav(&reference, &samples(1_000, 2_000));
    let output = cli(&[
        "mark",
        path(&reference),
        "--episode",
        "demo",
        "--start-ms",
        "2000",
        "--end-ms",
        "4000",
    ]);
    let expected: Value = serde_json::from_str(include_str!("../examples/demo.json")).unwrap();
    std::fs::write(&annotations, &output.stdout).unwrap();
    assert_eq!(success(output), expected);
    for (gap, expected_segments) in [
        (
            700,
            json!([{"category":"sponsor","startMs":1500,"endMs":2200}]),
        ),
        (0, json!([])),
    ] {
        write_wav(&listener, &samples(500, gap));
        let result = success(cli(&[
            "resolve",
            path(&listener),
            "--episode",
            "demo",
            "--annotations",
            path(&annotations),
        ]));
        assert_eq!(
            result,
            json!({"version":0,"episodeKey":"demo","segments":expected_segments})
        );
    }
}

#[test]
fn resolve_errors_do_not_fall_back_or_print_partial_json() {
    let dir = tempfile::tempdir().unwrap();
    let listener = dir.path().join("listener.wav");
    let annotations = dir.path().join("annotations.json");
    std::fs::write(&annotations, include_str!("../examples/demo.json")).unwrap();
    let mut changed = samples(1_000, 2_000);
    changed[8_000] += 1;
    write_wav(&listener, &changed);
    let output = cli(&[
        "resolve",
        path(&listener),
        "--episode",
        "demo",
        "--annotations",
        path(&annotations),
    ]);
    assert!(String::from_utf8_lossy(&output.stderr).contains("missing before anchor"));
    failure(output);
    write_wav(&listener, &samples(1_000, 2_000));
    failure(cli(&[
        "resolve",
        path(&listener),
        "--episode",
        "other",
        "--annotations",
        path(&annotations),
    ]));
    std::fs::write(
        &annotations,
        include_str!("../examples/demo.json")
            .replace("\"version\":0", "\"version\":0,\"version\":0"),
    )
    .unwrap();
    failure(cli(&[
        "resolve",
        path(&listener),
        "--episode",
        "demo",
        "--annotations",
        path(&annotations),
    ]));
}

#[test]
fn validates_cli_arguments_and_mark_bounds() {
    let dir = tempfile::tempdir().unwrap();
    let reference = dir.path().join("reference.wav");
    write_wav(&reference, &samples(1_000, 2_000));
    for args in [
        vec!["mark", path(&reference)],
        vec![
            "mark",
            path(&reference),
            "--episode",
            "demo",
            "--start-ms",
            "2e3",
            "--end-ms",
            "4000",
        ],
        vec![
            "mark",
            path(&reference),
            "--episode",
            "Demo",
            "--start-ms",
            "2000",
            "--end-ms",
            "4000",
        ],
        vec![
            "mark",
            path(&reference),
            "--episode",
            "demo",
            "--start-ms",
            "2000",
            "--end-ms",
            "2000",
        ],
        vec![
            "mark",
            path(&reference),
            "--episode",
            "demo",
            "--start-ms",
            "2000",
            "--end-ms",
            "4010",
        ],
        vec!["resolve", path(&reference), "--episode", "demo"],
        vec!["unknown"],
    ] {
        failure(cli(&args));
    }
    assert!(cli(&["--help"]).status.success());
}
