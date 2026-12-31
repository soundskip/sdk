mod common;

use std::{
    env, fs,
    io::{Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    path::PathBuf,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use common::{samples, write_wav};
use serde_json::{Value, json};

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn input(name: &str) -> PathBuf {
    PathBuf::from(
        env::var_os(name).unwrap_or_else(|| panic!("set {name} to an explicit file path")),
    )
    .canonicalize()
    .unwrap_or_else(|error| panic!("{name}: {error}"))
}

fn cli(args: &[&str]) -> Vec<u8> {
    let output = Command::new(env!("CARGO_BIN_EXE_soundskip"))
        .args(args)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    output.stdout
}

fn get(mut stream: TcpStream, episode: &str) -> (u16, String) {
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    // HTTP/1.0 avoids chunked encoding; direct loopback bypasses proxies and redirects.
    write!(
        stream,
        "GET /v0/episodes/{episode}/segments HTTP/1.0\r\nHost: localhost\r\n\r\n"
    )
    .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    let (headers, body) = response.split_once("\r\n\r\n").expect("HTTP response");
    let status = headers.split_whitespace().nth(1).unwrap().parse().unwrap();
    if status == 200 {
        assert!(headers.lines().any(|line| {
            line.split_once(':').is_some_and(|(name, value)| {
                name.eq_ignore_ascii_case("content-type")
                    && value
                        .split(';')
                        .next()
                        .unwrap()
                        .trim()
                        .eq_ignore_ascii_case("application/json")
            })
        }));
    }
    (status, body.to_owned())
}

#[test]
#[ignore = "requires SOUNDSKIP_SERVER and SOUNDSKIP_PROTOCOL_FIXTURE"]
fn cli_mark_http_lookup_and_local_resolution() {
    let server_binary = input("SOUNDSKIP_SERVER");
    let fixture: Value =
        serde_json::from_slice(&fs::read(input("SOUNDSKIP_PROTOCOL_FIXTURE")).unwrap()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let reference = dir.path().join("reference.wav");
    let annotations = dir.path().join("annotations");
    fs::create_dir(&annotations).unwrap();
    write_wav(&reference, &samples(1_000, 2_000));
    let marked = cli(&[
        "mark",
        reference.to_str().unwrap(),
        "--episode",
        "demo",
        "--start-ms",
        "2000",
        "--end-ms",
        "4000",
    ]);
    assert_eq!(serde_json::from_slice::<Value>(&marked).unwrap(), fixture);
    fs::write(annotations.join("demo.json"), marked).unwrap();

    let reservation = TcpListener::bind("127.0.0.1:0").unwrap();
    let address: SocketAddr = reservation.local_addr().unwrap();
    // The server accepts an address, not an inherited socket: a small bind/start race remains.
    drop(reservation);
    let mut server = Server(
        Command::new(server_binary)
            .arg("-dir")
            .arg(&annotations)
            .arg("-addr")
            .arg(address.to_string())
            .stdin(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    let stream = loop {
        assert_eq!(server.0.try_wait().unwrap(), None, "server exited");
        match TcpStream::connect_timeout(&address, Duration::from_millis(100)) {
            Ok(stream) => break stream,
            Err(error) => {
                assert!(Instant::now() < deadline, "server not ready: {error}");
                thread::sleep(Duration::from_millis(50));
            }
        }
    };
    let (status, body) = get(stream, "demo");
    assert_eq!(status, 200);
    assert_eq!(serde_json::from_str::<Value>(&body).unwrap(), fixture);
    let response = dir.path().join("response.json");
    fs::write(&response, body).unwrap();
    assert_eq!(get(TcpStream::connect(address).unwrap(), "missing").0, 404);

    for (name, prefix, gap, interval) in [
        ("reference", 1_000, 2_000, Some((2_000, 4_000))),
        ("earlier", 250, 2_000, Some((1_250, 3_250))),
        ("later", 1_500, 2_000, Some((2_500, 4_500))),
        ("longer", 250, 3_000, Some((1_250, 4_250))),
        ("shorter", 1_230, 500, Some((2_230, 2_730))),
        ("no-fill", 250, 0, None),
    ] {
        let listener = dir.path().join(format!("{name}.wav"));
        write_wav(&listener, &samples(prefix, gap));
        let resolved = cli(&[
            "resolve",
            listener.to_str().unwrap(),
            "--episode",
            "demo",
            "--annotations",
            response.to_str().unwrap(),
        ]);
        let segments: Vec<_> = interval
            .map(|(start, end)| json!({"category":"sponsor", "startMs":start, "endMs":end}))
            .into_iter()
            .collect();
        assert_eq!(
            serde_json::from_slice::<Value>(&resolved).unwrap(),
            json!({"version":0, "episodeKey":"demo", "segments":segments}),
            "{name}"
        );
        println!("PASS: {name}");
    }
}
