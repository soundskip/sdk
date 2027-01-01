#![cfg(feature = "client")]

use std::{collections::VecDeque, ops::ControlFlow, sync::atomic::AtomicBool, time::Duration};

use soundskip::{
    ALGORITHM, Manifest, Segment,
    client::{
        CacheConfig, CacheMode, Client, Credential, EpisodeKey, Error, Lookup, Method, PodcastKind,
        Progress, ReportReason, Request, RequestContext, ResolveError, Response, ServerUrl,
        Transport, TransportError, Vote, identify,
    },
};

const KEY: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

struct Sent {
    method: Method,
    url: String,
    authorization: Option<String>,
    body: Vec<u8>,
}

#[derive(Default)]
struct Fake {
    responses: VecDeque<Result<Response, TransportError>>,
    sent: Vec<Sent>,
}

impl Fake {
    fn responses(responses: Vec<Response>) -> Self {
        Self {
            responses: responses.into_iter().map(Ok).collect(),
            sent: Vec::new(),
        }
    }
}

impl Transport for Fake {
    fn execute(
        &mut self,
        request: &Request,
        _: &mut RequestContext<'_>,
    ) -> Result<Response, TransportError> {
        self.sent.push(Sent {
            method: request.method(),
            url: request.url().into(),
            authorization: request.authorization().map(str::to_owned),
            body: request.body().to_vec(),
        });
        self.responses.pop_front().expect("unexpected request")
    }
}

fn server() -> ServerUrl {
    ServerUrl::new("https://read.example/api/").unwrap()
}
fn writer() -> ServerUrl {
    ServerUrl::new("https://write.example/private/").unwrap()
}
fn key() -> EpisodeKey {
    EpisodeKey::new(KEY).unwrap()
}
fn credential() -> Credential {
    Credential::new(writer(), "private-test-secret").unwrap()
}
fn manifest() -> Manifest {
    Manifest {
        version: 1,
        episode_key: KEY.into(),
        segments: vec![Segment {
            category: "sponsor".into(),
            start_ms: 2000,
            end_ms: 4000,
            algorithm: ALGORITHM.into(),
            before: "b".repeat(64),
            after: "c".repeat(64),
        }],
    }
}
fn json(status: u16, body: impl Into<Vec<u8>>) -> Response {
    Response {
        status,
        headers: vec![(
            "content-type".into(),
            "application/json; charset=utf-8".into(),
        )],
        body: body.into(),
    }
}
fn found() -> Response {
    json(200, serde_json::to_vec(&manifest()).unwrap())
}
fn cache() -> CacheConfig {
    CacheConfig::new(Duration::from_secs(60), 2, 4096).unwrap()
}
fn client(responses: Vec<Response>) -> Client<Fake> {
    Client::new(server(), Fake::responses(responses))
}

#[test]
fn typed_identity_is_local_and_preserves_exact_bytes() {
    let identity = identify(
        PodcastKind::Guid,
        "550e8400-e29b-41d4-a716-446655440000",
        "ep-1",
    )
    .unwrap();
    assert_eq!(
        identity.episode_key.as_str(),
        "0d8bc7f01150e89917e8e0e4de6cc4b425cf8780e0aa27a6866a5d8eeee0ca56"
    );
    assert_ne!(
        identity,
        identify(
            PodcastKind::Guid,
            "550e8400-e29b-41d4-a716-446655440000",
            " ep-1"
        )
        .unwrap()
    );
    assert!(identify(PodcastKind::Feed, "private\0invalid", "episode").is_err());
    assert!(identify(PodcastKind::Guid, "guid", "").is_err());
    for input in ["demo", &"A".repeat(64), &"0".repeat(63), &"é".repeat(32)] {
        assert!(EpisodeKey::new(input).is_err());
    }
    assert!(serde_json::from_str::<EpisodeKey>("\"demo\"").is_err());
}

#[test]
fn safe_origins_and_prefixes() {
    for safe in [
        "https://example.test",
        "https://example.test:8443/api/v1-root",
        "http://127.0.0.1:8080",
        "http://[::1]:8080/api/",
    ] {
        assert!(ServerUrl::new(safe).is_ok(), "{safe}");
    }
    for unsafe_url in [
        "http://example.test",
        "http://localhost",
        "http://[::ffff:127.0.0.1]",
        "ftp://example.test",
        "https://secret@example.test",
        "https://@example.test",
        "https://example.test/?token=secret",
        "https://example.test/?",
        "https://example.test/#",
        "https://example.test/a/../b",
        "https://example.test/a/./b",
        "https://example.test/%2fsecret",
        "https://example.test\\secret",
        " https://example.test",
        "https://example.test\n",
    ] {
        assert!(ServerUrl::new(unsafe_url).is_err(), "{unsafe_url:?}");
    }
    assert_eq!(
        ServerUrl::new("https://EXAMPLE.test:443/api")
            .unwrap()
            .as_str(),
        "https://example.test/api/"
    );
}

#[test]
fn lookup_sends_only_the_derived_key_without_credentials() {
    let mut client = client(vec![found()]).with_write_server(writer());
    assert_eq!(client.lookup(&key()).unwrap(), Lookup::Found(manifest()));
    let fake = client.into_transport();
    assert_eq!(fake.sent.len(), 1);
    let sent = &fake.sent[0];
    assert_eq!(sent.method, Method::Get);
    assert_eq!(
        sent.url,
        format!("https://read.example/api/v1/episodes/{KEY}/segments")
    );
    assert!(sent.authorization.is_none());
    assert!(sent.body.is_empty());
}

#[test]
fn missing_coverage_is_not_an_empty_annotation_or_a_skip() {
    let mut client = client(vec![json(404, b"not found".to_vec())]);
    assert_eq!(client.lookup(&key()).unwrap(), Lookup::NotFound);
}

#[test]
fn strict_key_matched_v1_validation() {
    let valid = String::from_utf8(serde_json::to_vec(&manifest()).unwrap()).unwrap();
    let invalid = [
        valid.replace(KEY, &"d".repeat(64)),
        valid.replace("\"version\":1", "\"version\":0"),
        valid.replace("\"version\":1", "\"version\":1.0"),
        valid.replace("\"version\":1", "\"version\":1e0"),
        valid.replace("\"startMs\":2000", "\"startMs\":-0"),
        valid.replace("\"startMs\":2000", "\"startMs\":2000.0"),
        valid.replace("\"endMs\":4000", "\"endMs\":2000"),
        valid.replace("\"version\":1", "\"version\":1,\"\\u0076ersion\":1"),
        valid.replace(
            "\"category\":\"sponsor\"",
            "\"category\":\"sponsor\",\"category\":\"sponsor\"",
        ),
        valid.replace(
            "\"category\":\"sponsor\"",
            "\"category\":\"sponsor\",\"extra\":false",
        ),
        format!("\u{feff}{valid}"),
        format!("{valid} {{}}"),
        "[]".into(),
        "null".into(),
    ];
    for body in invalid {
        assert!(matches!(
            client(vec![json(200, body)]).lookup(&key()),
            Err(Error::InvalidResponse(_))
        ));
    }
    assert!(client(vec![json(200, vec![0xff])]).lookup(&key()).is_err());
}

#[test]
fn generic_playback_acceptance_is_not_narrowed_to_publication_policy() {
    let mut document = manifest();
    let mut earlier = document.segments[0].clone();
    earlier.start_ms = 1000;
    earlier.end_ms = 2000;
    document.segments.push(earlier);
    let mut client = client(vec![json(200, serde_json::to_vec(&document).unwrap())]);
    assert_eq!(client.lookup(&key()).unwrap(), Lookup::Found(document));
}

#[test]
fn response_metadata_and_sizes_are_bounded_even_for_custom_transports() {
    let mut invalid = found();
    invalid
        .headers
        .push(("Content-Type".into(), "application/json".into()));
    let mut missing = found();
    missing.headers.clear();
    let mut encoding = found();
    encoding
        .headers
        .push(("Content-Encoding".into(), "gzip".into()));
    let mut invalid_header = found();
    invalid_header
        .headers
        .push(("X-Invalid".into(), "line\r\nbreak".into()));
    let mut many = found();
    many.headers
        .extend((0..129).map(|i| (format!("x-{i}"), "value".into())));
    let mut huge_headers = found();
    huge_headers
        .headers
        .push(("X-Huge".into(), "a".repeat(16385)));
    let huge_body = json(200, vec![b' '; soundskip::MAX_MANIFEST_BYTES + 1]);
    for response in [
        invalid,
        missing,
        encoding,
        invalid_header,
        many,
        huge_headers,
        huge_body,
    ] {
        assert!(client(vec![response]).lookup(&key()).is_err());
    }
}

#[test]
fn status_and_retry_after_are_typed_without_echoing_server_content() {
    let mut response = json(429, b"private-internal-error".to_vec());
    response.headers.push(("Retry-After".into(), "60".into()));
    let error = client(vec![response]).lookup(&key()).unwrap_err();
    assert!(
        matches!(error, Error::Http { status: 429, retry_after: Some(value) } if value == Duration::from_secs(60))
    );
    assert!(!format!("{error:?} {error}").contains("private-internal"));
    for status in [201, 204, 301, 302, 307, 308, 401, 503] {
        assert!(
            matches!(client(vec![json(status, vec![])]).lookup(&key()), Err(Error::Http { status: returned, .. }) if returned == status)
        );
    }
}

#[test]
fn cache_requires_explicit_configuration_and_explicit_cached_lookup() {
    let mut disabled = client(vec![found(), found()]);
    disabled.lookup_cached(&key()).unwrap();
    disabled.lookup_cached(&key()).unwrap();
    assert_eq!(disabled.into_transport().sent.len(), 2);
    let mut configured = client(vec![found(), found()]).with_cache(cache());
    configured.lookup(&key()).unwrap();
    configured.lookup_cached(&key()).unwrap();
    configured.lookup(&key()).unwrap();
    assert_eq!(configured.into_transport().sent.len(), 2);
}

#[test]
fn never_store_server_no_store_no_cache_or_expired_entries() {
    for policy in [
        "no-store",
        "public, max-age=300, NO-STORE",
        "no-cache",
        "must-revalidate",
        "private",
        "max-age=0",
        "max-age=oops",
    ] {
        let mut response = found();
        response
            .headers
            .push(("Cache-Control".into(), policy.into()));
        let mut client = client(vec![response, found()]).with_cache(cache());
        client.lookup(&key()).unwrap();
        client.lookup_cached(&key()).unwrap();
        assert_eq!(client.into_transport().sent.len(), 2, "{policy}");
    }
    let mut aged = found();
    aged.headers.push(("Age".into(), "60".into()));
    let mut client = client(vec![aged, found()]).with_cache(cache());
    client.lookup(&key()).unwrap();
    client.lookup_cached(&key()).unwrap();
    assert_eq!(client.into_transport().sent.len(), 2);
}

#[test]
fn withdrawal_and_failed_refresh_evict_cached_annotations() {
    for next in [
        Ok(json(404, vec![])),
        Ok(json(503, vec![])),
        Ok(json(200, b"invalid".to_vec())),
        Err(TransportError::Network),
    ] {
        let fake = Fake {
            responses: VecDeque::from([Ok(found()), next, Ok(json(404, vec![]))]),
            sent: vec![],
        };
        let mut client = Client::new(server(), fake).with_cache(cache());
        client.lookup(&key()).unwrap();
        let _ = client.lookup(&key());
        assert_eq!(client.lookup_cached(&key()).unwrap(), Lookup::NotFound);
        assert_eq!(client.into_transport().sent.len(), 3);
    }
}

#[test]
fn explicit_invalidation_and_capacity_evict_old_entries() {
    let mut client = client(vec![found(), found(), found()]).with_cache(cache());
    client.lookup(&key()).unwrap();
    client.invalidate(&key());
    client.lookup_cached(&key()).unwrap();
    client.clear_cache();
    client.lookup_cached(&key()).unwrap();
    assert_eq!(client.into_transport().sent.len(), 3);

    let other = EpisodeKey::new("d".repeat(64)).unwrap();
    let mut other_doc = manifest();
    other_doc.episode_key = other.to_string();
    let mut client = self::client(vec![
        found(),
        json(200, serde_json::to_vec(&other_doc).unwrap()),
        found(),
    ])
    .with_cache(CacheConfig::new(Duration::from_secs(60), 1, 4096).unwrap());
    client.lookup_cached(&key()).unwrap();
    client.lookup_cached(&other).unwrap();
    client.lookup_cached(&key()).unwrap();
    assert_eq!(client.into_transport().sent.len(), 3);
}

#[test]
fn byte_budget_can_disable_retention_for_large_documents() {
    let mut client = client(vec![found(), found()])
        .with_cache(CacheConfig::new(Duration::from_secs(60), 1, 10).unwrap());
    client.lookup_cached(&key()).unwrap();
    client.lookup_cached(&key()).unwrap();
    assert_eq!(client.into_transport().sent.len(), 2);
    assert!(CacheConfig::new(Duration::from_secs(301), 1, 1024).is_err());
    assert!(CacheConfig::new(Duration::from_secs(1), 0, 1024).is_err());
    assert!(CacheConfig::new(Duration::from_secs(1), 1, 17 * 1024 * 1024).is_err());
}

#[test]
fn resolve_is_fresh_calls_closure_only_on_valid_document_and_does_not_fallback() {
    let mut client = client(vec![found()]);
    let resolved = client
        .resolve(&key(), |document| Ok::<_, ()>(document.episode_key.clone()))
        .unwrap();
    assert_eq!(resolved, Some(KEY.into()));
    let mut missing = self::client(vec![json(404, vec![])]);
    assert_eq!(
        missing
            .resolve(&key(), |_| -> Result<(), ()> {
                panic!("must not resolve missing coverage")
            })
            .unwrap(),
        None
    );
    let mut invalid = self::client(vec![json(200, b"{}".to_vec())]);
    assert!(matches!(
        invalid.resolve(&key(), |_| -> Result<(), ()> {
            panic!("must not resolve invalid document")
        }),
        Err(ResolveError::Client(_))
    ));
    let mut refused = self::client(vec![found()]);
    assert!(matches!(
        refused.resolve(&key(), |_| Err::<(), _>("ambiguous anchor")),
        Err(ResolveError::Local("ambiguous anchor"))
    ));
    assert_eq!(refused.into_transport().sent.len(), 1);
}

#[test]
fn writes_require_explicit_configuration_and_exact_scoped_credentials() {
    let mut disabled = client(vec![]);
    assert!(matches!(
        disabled.submit(&credential(), "stable", &manifest()),
        Err(Error::WritesDisabled)
    ));
    let mut configured = client(vec![]).with_write_server(writer());
    for other in [
        server(),
        ServerUrl::new("https://write.example/other/").unwrap(),
        ServerUrl::new("https://write.example:8443/private/").unwrap(),
    ] {
        let foreign = Credential::new(other, "other-token").unwrap();
        assert!(matches!(
            configured.vote(&foreign, "id", Vote::Positive),
            Err(Error::CredentialScope)
        ));
    }
    assert!(configured.into_transport().sent.is_empty());
    for bad in ["", "bad\r\nheader", "contains space", &"a".repeat(250)] {
        assert!(Credential::new(writer(), bad).is_err());
    }
    assert!(!format!("{:?}", credential()).contains("private-test-secret"));
}

#[test]
fn submit_replay_vote_and_report_match_community_wire() {
    let mut client = client(vec![
        json(201, br#"{"observationId":"opaque-id"}"#.to_vec()),
        json(200, br#"{"observationId":"opaque-id"}"#.to_vec()),
        json(200, br#"{"ok":true}"#.to_vec()),
        json(200, br#"{"ok":true}"#.to_vec()),
    ])
    .with_write_server(writer());
    let accepted = client
        .submit(&credential(), "stable-retry-key", &manifest())
        .unwrap();
    let replay = client
        .submit(&credential(), "stable-retry-key", &manifest())
        .unwrap();
    assert_eq!(accepted.observation_id, replay.observation_id);
    assert!(!accepted.replayed);
    assert!(replay.replayed);
    client
        .vote(&credential(), "opaque-id", Vote::Negative)
        .unwrap();
    client
        .report(&credential(), "opaque-id", ReportReason::Privacy)
        .unwrap();
    let fake = client.into_transport();
    assert_eq!(fake.sent[0].body, fake.sent[1].body);
    for sent in &fake.sent {
        assert_eq!(sent.method, Method::Post);
        assert_eq!(
            sent.authorization.as_deref(),
            Some("Bearer private-test-secret")
        );
        assert!(
            sent.url
                .starts_with("https://write.example/private/v1/community/")
        );
    }
    let submit: serde_json::Value = serde_json::from_slice(&fake.sent[0].body).unwrap();
    assert_eq!(submit["idempotencyKey"], "stable-retry-key");
    assert_eq!(submit["document"]["episodeKey"], KEY);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&fake.sent[2].body).unwrap(),
        serde_json::json!({"observationId":"opaque-id", "value":-1})
    );
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&fake.sent[3].body).unwrap(),
        serde_json::json!({"observationId":"opaque-id", "reason":"privacy"})
    );
}

#[test]
fn submission_enforces_publication_profile_without_touching_transport() {
    let mut client = client(vec![]).with_write_server(writer());
    for invalid_key in ["", "contains space", &"a".repeat(129)] {
        assert!(
            client
                .submit(&credential(), invalid_key, &manifest())
                .is_err()
        );
    }
    let mut empty = manifest();
    empty.segments.clear();
    let mut shared = manifest();
    shared.segments[0].after = shared.segments[0].before.clone();
    let mut overlap = manifest();
    overlap.segments.push(overlap.segments[0].clone());
    let mut v0 = manifest();
    v0.version = 0;
    for document in [empty, shared, overlap, v0] {
        assert!(client.submit(&credential(), "stable", &document).is_err());
    }
    assert!(client.into_transport().sent.is_empty());
}

#[test]
fn uncertain_writes_are_not_retried_and_evict_playback_cache() {
    let fake = Fake {
        responses: VecDeque::from([
            Ok(found()),
            Err(TransportError::Timeout),
            Ok(json(404, vec![])),
        ]),
        sent: vec![],
    };
    let mut client = Client::new(server(), fake)
        .with_write_server(writer())
        .with_cache(cache());
    client.lookup(&key()).unwrap();
    assert!(matches!(
        client.report(&credential(), "id", ReportReason::Incorrect),
        Err(Error::Transport(TransportError::Timeout))
    ));
    assert_eq!(client.lookup_cached(&key()).unwrap(), Lookup::NotFound);
    assert_eq!(client.into_transport().sent.len(), 3);
}

#[test]
fn write_response_validation_is_strict() {
    for body in [
        br#"{"ok":false}"#.as_slice(),
        br#"{"ok":true,"extra":0}"#,
        br#"{"ok":true,"ok":true}"#,
        br#"[]"#,
        br#"[true]"#,
    ] {
        let mut client = client(vec![json(200, body.to_vec())]).with_write_server(writer());
        assert!(matches!(
            client.vote(&credential(), "id", Vote::Positive),
            Err(Error::InvalidResponse(_))
        ));
    }
    for body in [
        br#"{"observationId":""}"#.as_slice(),
        br#"{"observationId":"id","observationId":"other"}"#,
        br#"{"observationId":"id","extra":true}"#,
        br#"["opaque-id"]"#,
    ] {
        let mut client = client(vec![json(201, body.to_vec())]).with_write_server(writer());
        assert!(client.submit(&credential(), "stable", &manifest()).is_err());
    }
}

#[test]
fn cancellation_at_completion_prevents_return_and_caching() {
    let mut client = client(vec![found(), found()]).with_cache(cache());
    let cancelled = AtomicBool::new(false);
    let mut callback = |event| {
        if event == Progress::Complete {
            cancelled.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        ControlFlow::Continue(())
    };
    let mut context = RequestContext {
        cancellation: Some(&cancelled),
        progress: Some(&mut callback),
    };
    assert!(matches!(
        client.lookup_with(&key(), CacheMode::Fresh, &mut context),
        Err(Error::Transport(TransportError::Cancelled))
    ));
    client.lookup_cached(&key()).unwrap();
    assert_eq!(client.into_transport().sent.len(), 2);
}

#[test]
fn cancellation_and_progress_work_for_custom_transports_and_cache_hits() {
    let cancelled = AtomicBool::new(true);
    let mut context = RequestContext {
        cancellation: Some(&cancelled),
        progress: None,
    };
    let mut client = client(vec![]);
    assert!(matches!(
        client.lookup_with(&key(), CacheMode::Fresh, &mut context),
        Err(Error::Transport(TransportError::Cancelled))
    ));
    assert!(client.into_transport().sent.is_empty());

    let mut events = Vec::new();
    let mut callback = |event| {
        events.push(event);
        ControlFlow::Continue(())
    };
    let mut context = RequestContext {
        cancellation: None,
        progress: Some(&mut callback),
    };
    let mut client = self::client(vec![found()]).with_cache(cache());
    client
        .lookup_with(&key(), CacheMode::Fresh, &mut context)
        .unwrap();
    client
        .lookup_with(&key(), CacheMode::AllowCached, &mut context)
        .unwrap();
    assert_eq!(
        events,
        vec![
            Progress::Connecting,
            Progress::Complete,
            Progress::CacheHit,
            Progress::Complete
        ]
    );
    let mut cancel_callback = |_| ControlFlow::Break(());
    assert!(
        client
            .lookup_with(
                &key(),
                CacheMode::AllowCached,
                &mut RequestContext {
                    cancellation: None,
                    progress: Some(&mut cancel_callback)
                }
            )
            .is_err()
    );
}

#[test]
fn closures_can_supply_mobile_transport_without_native_http() {
    let mut client = Client::new(
        server(),
        |request: &Request, context: &mut RequestContext<'_>| {
            assert!(request.authorization().is_none());
            assert!(request.timeout() <= Duration::from_secs(15));
            assert_eq!(request.max_response_bytes(), soundskip::MAX_MANIFEST_BYTES);
            context.checkpoint(Progress::Receiving { bytes: 0 })?;
            Ok(found())
        },
    );
    assert!(matches!(client.lookup(&key()).unwrap(), Lookup::Found(_)));
}
