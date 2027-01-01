#![cfg(feature = "http")]

use std::{net::TcpListener, ops::ControlFlow, sync::Mutex};

use soundskip::client::{
    CacheMode, Client, Credential, EpisodeKey, Error, Progress, ReportReason, RequestContext,
    ServerUrl, TransportError, http::HttpTransport,
};

struct Capture(Mutex<Vec<String>>);

impl log::Log for Capture {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }
    fn log(&self, record: &log::Record<'_>) {
        self.0
            .lock()
            .unwrap()
            .push(format!("{} {}", record.target(), record.args()));
    }
    fn flush(&self) {}
}

static CAPTURE: Capture = Capture(Mutex::new(Vec::new()));

#[test]
fn trace_logging_refuses_io_instead_of_exposing_dependency_header_dumps() {
    log::set_logger(&CAPTURE).unwrap();
    log::set_max_level(log::LevelFilter::Trace);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let server = ServerUrl::new(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
    let credential = Credential::new(server.clone(), "dummy-trace-secret").unwrap();
    let key = EpisodeKey::new("a".repeat(64)).unwrap();
    let mut client = Client::new(server.clone(), HttpTransport::new()).with_write_server(server);
    assert!(matches!(
        client.lookup(&key),
        Err(Error::Transport(TransportError::UnsafeLogging))
    ));
    assert!(matches!(
        client.report(&credential, "private-observation", ReportReason::Privacy),
        Err(Error::Transport(TransportError::UnsafeLogging))
    ));

    log::set_max_level(log::LevelFilter::Debug);
    let mut callback = |event| {
        if event == (Progress::Sending { bytes: 0 }) {
            log::set_max_level(log::LevelFilter::Trace);
        }
        ControlFlow::Continue(())
    };
    assert!(matches!(
        client.lookup_with(
            &key,
            CacheMode::Fresh,
            &mut RequestContext {
                cancellation: None,
                progress: Some(&mut callback),
            }
        ),
        Err(Error::Transport(TransportError::UnsafeLogging))
    ));
    assert_eq!(
        log::max_level(),
        log::LevelFilter::Trace,
        "the SDK must not mutate the host logger"
    );
    assert!(
        matches!(listener.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock)
    );
    let logs = CAPTURE.0.lock().unwrap().join("\n");
    for sensitive in ["dummy-trace-secret", "private-observation", key.as_str()] {
        assert!(
            !logs.contains(sensitive),
            "dependency logs contained sensitive data"
        );
    }
    log::set_max_level(log::LevelFilter::Off);
}
