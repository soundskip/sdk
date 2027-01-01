#![cfg(feature = "http")]

use std::{
    io::{Read, Write},
    net::{Shutdown, TcpListener, TcpStream},
    ops::ControlFlow,
    sync::mpsc,
    thread,
    time::Duration,
};

use soundskip::client::{
    CacheConfig, CacheMode, Client, Credential, EpisodeKey, Error, Lookup, Progress, ReportReason,
    RequestContext, ServerUrl, TransportError, http::HttpTransport,
};

const KEY: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn key() -> EpisodeKey {
    EpisodeKey::new(KEY).unwrap()
}
fn document() -> Vec<u8> {
    format!(r#"{{"version":1,"episodeKey":"{KEY}","segments":[]}}"#).into_bytes()
}
fn response(status: &str, headers: &str, body: &[u8]) -> Vec<u8> {
    let mut result = format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n", body.len()).into_bytes();
    result.extend_from_slice(body);
    result
}

fn read_request(stream: &mut TcpStream) -> Vec<u8> {
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut request = Vec::new();
    let mut buffer = [0u8; 4096];
    loop {
        let count = stream.read(&mut buffer).unwrap();
        assert!(count > 0, "request truncated");
        request.extend_from_slice(&buffer[..count]);
        assert!(request.len() <= 2 * 1024 * 1024);
        if let Some(end) = request.windows(4).position(|bytes| bytes == b"\r\n\r\n") {
            let headers = std::str::from_utf8(&request[..end]).unwrap();
            let length = headers
                .lines()
                .filter_map(|line| line.split_once(':'))
                .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                .map(|(_, value)| value.trim().parse::<usize>().unwrap())
                .unwrap_or(0);
            if request.len() >= end + 4 + length {
                return request;
            }
        }
    }
}

fn serve(responses: Vec<Vec<u8>>) -> (ServerUrl, thread::JoinHandle<Vec<Vec<u8>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let server =
        ServerUrl::new(&format!("http://{}/api/", listener.local_addr().unwrap())).unwrap();
    let thread = thread::spawn(move || {
        responses
            .into_iter()
            .map(|response| {
                let (mut socket, _) = listener.accept().unwrap();
                let request = read_request(&mut socket);
                let _ = socket.write_all(&response);
                let _ = socket.shutdown(Shutdown::Both);
                request
            })
            .collect()
    });
    (server, thread)
}

#[test]
fn native_loopback_lookup_withdrawal_and_server_no_store() {
    let (server, thread) = serve(vec![
        response("200 OK", "Cache-Control: no-store\r\n", &document()),
        response("404 Not Found", "Cache-Control: no-store\r\n", b"absent"),
    ]);
    let mut client = Client::new(server, HttpTransport::new())
        .with_cache(CacheConfig::new(Duration::from_secs(60), 2, 4096).unwrap());
    assert!(matches!(client.lookup(&key()).unwrap(), Lookup::Found(_)));
    assert_eq!(client.lookup_cached(&key()).unwrap(), Lookup::NotFound);
    let requests = thread.join().unwrap();
    assert_eq!(requests.len(), 2);
    for request in requests {
        let request = String::from_utf8(request).unwrap().to_ascii_lowercase();
        assert!(request.starts_with(&format!("get /api/v1/episodes/{KEY}/segments http/1.1\r\n")));
        assert!(!request.contains("authorization:"));
        assert!(request.contains("accept-encoding: identity\r\n"));
        assert!(request.contains("cache-control: no-cache, no-store\r\n"));
    }
}

#[test]
fn native_explicit_write_uses_only_its_server_and_json_headers() {
    let (writer, thread) = serve(vec![response(
        "200 OK",
        "Cache-Control: no-store\r\n",
        br#"{"ok":true}"#,
    )]);
    let credential = Credential::new(writer.clone(), "local-dummy-secret").unwrap();
    let mut client = Client::new(
        ServerUrl::new("https://read.invalid").unwrap(),
        HttpTransport::new(),
    )
    .with_write_server(writer);
    client
        .report(&credential, "opaque-observation", ReportReason::Abuse)
        .unwrap();
    let requests = thread.join().unwrap();
    let request = std::str::from_utf8(&requests[0]).unwrap();
    assert!(request.starts_with("POST /api/v1/community/reports HTTP/1.1\r\n"));
    assert!(
        request
            .to_ascii_lowercase()
            .contains("content-type: application/json\r\n")
    );
    assert!(request.contains("Bearer local-dummy-secret"));
    assert!(request.ends_with(r#"{"observationId":"opaque-observation","reason":"abuse"}"#));
}

#[test]
fn native_refuses_read_and_write_redirects_without_forwarding_auth() {
    let target = TcpListener::bind("127.0.0.1:0").unwrap();
    target.set_nonblocking(true).unwrap();
    let location = format!("Location: http://{}/sink\r\n", target.local_addr().unwrap());
    for status in [
        "302 Found",
        "307 Temporary Redirect",
        "308 Permanent Redirect",
    ] {
        let (server, thread) = serve(vec![
            response(status, &location, b""),
            response(status, &location, b""),
        ]);
        let credential = Credential::new(server.clone(), "never-forward-this-secret").unwrap();
        let mut client = Client::new(server.clone(), HttpTransport::new())
            .with_write_server(server)
            .with_timeout(Duration::from_millis(500))
            .unwrap();
        assert!(matches!(
            client.lookup(&key()),
            Err(Error::Http {
                status: 302 | 307 | 308,
                ..
            })
        ));
        assert!(matches!(
            client.report(&credential, "id", ReportReason::Incorrect),
            Err(Error::Http {
                status: 302 | 307 | 308,
                ..
            })
        ));
        assert!(
            matches!(target.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock)
        );
        assert_eq!(thread.join().unwrap().len(), 2);
    }
}

#[test]
fn native_bounds_announced_and_chunked_response_sizes() {
    let huge = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n", soundskip::MAX_MANIFEST_BYTES + 1).into_bytes();
    let (server, thread) = serve(vec![huge]);
    let mut client = Client::new(server, HttpTransport::new());
    assert!(matches!(
        client.lookup(&key()),
        Err(Error::Transport(TransportError::ResponseTooLarge))
    ));
    thread.join().unwrap();

    let mut chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n".to_vec();
    let body = vec![b' '; soundskip::MAX_MANIFEST_BYTES + 1];
    chunked.extend_from_slice(format!("{:x}\r\n", body.len()).as_bytes());
    chunked.extend_from_slice(&body);
    chunked.extend_from_slice(b"\r\n0\r\n\r\n");
    let (server, thread) = serve(vec![chunked]);
    let mut client = Client::new(server, HttpTransport::new());
    assert!(matches!(
        client.lookup(&key()),
        Err(Error::Transport(TransportError::ResponseTooLarge))
    ));
    thread.join().unwrap();
}

#[test]
fn native_cancels_while_receiving_without_returning_partial_annotations() {
    let (server, thread) = serve(vec![response("200 OK", "", &vec![b' '; 64 * 1024])]);
    let mut client = Client::new(server, HttpTransport::new());
    let mut events = Vec::new();
    let mut callback = |event| {
        events.push(event);
        if matches!(event, Progress::Receiving { bytes } if bytes > 0) {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    };
    let mut context = RequestContext {
        cancellation: None,
        progress: Some(&mut callback),
    };
    assert!(matches!(
        client.lookup_with(&key(), CacheMode::Fresh, &mut context),
        Err(Error::Transport(TransportError::Cancelled))
    ));
    assert!(!events.contains(&Progress::Complete));
    thread.join().unwrap();
}

#[test]
fn native_deadline_bounds_a_server_that_never_sends_headers() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let server = ServerUrl::new(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
    let (release, blocked) = mpsc::channel();
    let peer = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        read_request(&mut socket);
        blocked.recv_timeout(Duration::from_secs(3)).unwrap();
    });
    let mut client = Client::new(server, HttpTransport::new())
        .with_timeout(Duration::from_millis(100))
        .unwrap();
    let result = client.lookup(&key());
    release.send(()).unwrap();
    peer.join().unwrap();
    assert!(
        matches!(result, Err(Error::Transport(TransportError::Timeout))),
        "{result:?}"
    );
}

#[test]
fn https_uses_tls_without_plaintext_downgrade() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let server = ServerUrl::new(&format!("https://{}", listener.local_addr().unwrap())).unwrap();
    let peer = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut prefix = [0u8; 5];
        socket.read_exact(&mut prefix).unwrap();
        assert_eq!(prefix[0], 0x16, "TLS handshake record");
        assert_eq!(prefix[1], 0x03, "TLS record version");
    });
    let mut client = Client::new(server, HttpTransport::new());
    assert!(matches!(
        client.lookup(&key()),
        Err(Error::Transport(TransportError::Network))
    ));
    peer.join().unwrap();
}
