# Rust metadata client

The `client` feature provides typed v1 lookup and explicit private-alpha writes
through a caller-supplied transport. The separate `http` feature adds a blocking
ureq/rustls HTTPS transport. Both are off by default. The client opens no audio
files, selects no public service, and sends no contributions automatically.

The crate is experimental and not published. Add `features = ["http"]` to your
application's existing local or Git dependency declaration. Applications with
their own networking stack need only `features = ["client"]`.

## Lookup

Derive identity locally from the exact publisher podcast GUID and episode RSS
GUID. Use `PodcastKind::Feed` only for an original public feed URL when the
publisher podcast GUID is unavailable. Reject private/tokenized feeds before
calling `identify`; hashing identifiers does not make them private.

This example runs without a network connection:

```rust
use soundskip::client::{
    identify, Client, Lookup, PodcastKind, Request, RequestContext, Response, ServerUrl,
};

# fn main() -> Result<(), Box<dyn std::error::Error>> {
let identity = identify(
    PodcastKind::Guid,
    "550e8400-e29b-41d4-a716-446655440000",
    "ep-1",
)?;
let body = format!(
    r#"{{"version":1,"episodeKey":"{}","segments":[]}}"#,
    identity.episode_key,
).into_bytes();
let transport = move |_: &Request, _: &mut RequestContext<'_>| {
    Ok(Response {
        status: 200,
        headers: vec![("Content-Type".into(), "application/json".into())],
        body: body.clone(),
    })
};
let mut client = Client::new(ServerUrl::new("https://example.test/api/")?, transport);
assert!(matches!(client.lookup(&identity.episode_key)?, Lookup::Found(_)));
# Ok(())
# }
```

For native HTTP, replace the transport with `HttpTransport`:

```rust,no_run
# #[cfg(feature = "http")]
# fn main() -> Result<(), Box<dyn std::error::Error>> {
use soundskip::client::{Client, EpisodeKey, ServerUrl, http::HttpTransport};

let mut client = Client::new(
    ServerUrl::new("https://your-service.example/api/")?,
    HttpTransport::new(),
);
let episode = EpisodeKey::new("a".repeat(64))?;
let annotations = client.lookup(&episode)?;
# let _ = annotations;
# Ok(())
# }
# #[cfg(not(feature = "http"))]
# fn main() {}
```

`lookup` always makes a fresh request. `Lookup::NotFound` means missing coverage,
not a successful match. A 200 must contain a complete strict v1 document with the
requested key. Unknown or duplicate decoded fields, wrong numeric spellings,
invalid UTF-8, mixed algorithms, and unsupported metadata fail the entire
lookup. Generic playback permits unsorted reference intervals and repeated
anchors; the client does not impose the stricter contribution policy on reads.

`resolve` fetches fresh annotations and calls a local closure only after
validation. Its result is `Result<Option<R>, ResolveError<E>>`: 404 returns
`None`, a network/protocol failure returns `Client`, and a resolver refusal
returns `Local`. The client never retries a refusal with weaker matching or
copies reference times into listener positions. For example, an application
that already holds normalized PCM can pass
`|document| soundskip::resolve(&pcm, episode.as_str(), document)`. Use the MP3
resolver for raw-frame anchors. The closure owns local matching and its clock;
`resolve` performs no audio access or playback action.

## Cache and withdrawals

Caching requires both a `CacheConfig` and an explicit `lookup_cached` call, or
`lookup_with(..., CacheMode::AllowCached, ...)`. `lookup` and `resolve` remain
fresh even when a cache is configured. The memory-only cache bounds retained
wire bytes and entry count; it stores validated annotation documents, never
listener resolutions or negative responses. `CacheConfig::new(ttl, entries,
bytes)` permits a positive TTL up to 300 seconds, 1..1024 entries, and up to
16 MiB of retained wire bytes. Parsed-object overhead is additional and bounded
by the entry and document limits.

The client never stores responses marked `no-store`, `no-cache`, `private`, or
`must-revalidate`. `max-age` and `Age` can shorten the configured TTL. Community
playback responses use `Cache-Control: no-store`, so every lookup contacts that
server even through `lookup_cached`. A fresh attempt evicts the previous entry
before I/O: 404, invalid responses, cancellation, and network failures cannot
revive old coverage. Writes clear the cache before dispatch, including writes
with uncertain outcomes. Use `invalidate(&episode)` or `clear_cache()` when the
application observes a withdrawal elsewhere.

An opt-in cached lookup cannot discover an unobserved remote withdrawal before
its TTL expires. Use the default fresh methods when immediate rechecking is
required. The native transport requests upstream cache bypass and never serves
a stale-on-error fallback. It does not erase documents an application has
already copied into its own storage.

## Explicit contributions

The private community profile remains limited to invited participants using
authorized synthetic annotations. This client grants no data license or
permission to enable public writes. Configure a write base separately from a
read-only mirror and obtain credentials through the operator's private flow.
The client does not implement invitation redemption or administration.

Construct `Credential::new(write_server.clone(), secret)` from application
secret storage, then configure `client.with_write_server(write_server)`.
Credentials are bound to the canonical scheme, host, port, and base path; another
base is rejected before transport dispatch. A caller who explicitly constructs
a new credential binding takes responsibility for that destination. Reads
never carry credentials, even when read and write bases are equal.

- `submit(&credential, stable_idempotency_key, &manifest)` sends a v1 observation.
  It requires 1..64 ordered, nonoverlapping reference intervals with globally
  distinct anchors. Keep the same 1..128 printable nonspace ASCII key and document
  for a manual retry after an uncertain result. `Submission` contains the opaque
  `observation_id` and whether the server acknowledged a replay.
- `vote(&credential, observation_id, Vote::Positive | Vote::Negative)` sends one
  current vote. Positive votes do not create observations or increase trust.
- `report(&credential, observation_id, ReportReason::Incorrect | Privacy | Abuse)`
  sends an immutable report. The server treats duplicate reports as no-ops.

No operation retries automatically. A cancelled, timed-out, malformed-response,
or failed connection after dispatch can leave a write accepted by the server.
A successful acknowledgement means durable acceptance, not publication. The
server enforces invitations, quotas, and contributor permissions. HTTP failures
retain their status and numeric `Retry-After` duration without echoing response
bodies, private errors, or bearer secrets.

## Native transport and mobile adapters

`ServerUrl` requires HTTPS except for literal loopback IPs such as
`http://127.0.0.1:8081/`. It rejects URL credentials, queries, fragments, encoded
path segments, and traversal. Optional ASCII directory prefixes are supported.
There is no HTTP exception for `localhost` or other DNS names.

`HttpTransport` uses rustls with WebPKI roots and the ring provider. It verifies
server names and certificates, sends no client certificate, ignores environment
proxies, and refuses all redirects, including same-origin redirects. It enables
neither cookies nor compression. Dependency TRACE logs can dump raw bearer
headers as well as lookup keys, ignoring sensitive-header markers. The native
transport therefore returns `TransportError::UnsafeLogging` before I/O whenever
the process-wide `log::max_level()` is TRACE. This conservative check also refuses
requests when only unrelated dependencies enable TRACE. The SDK never changes
the host logger. Keep its maximum at DEBUG or lower for the entire request;
concurrent logger reconfiguration is outside the transport's control. Applications
that require TRACE elsewhere should use a custom transport with enforced
credential-safe logging.

The default overall request deadline is 15 seconds. `with_timeout` accepts a
positive duration up to 300 seconds. Native DNS and connect phases are capped
at five seconds each, and individual socket reads/writes at three seconds,
always within the overall deadline. Response bodies are bounded to 1 MiB for
lookup and 16 KiB for write acknowledgements; headers are bounded to 16 KiB and
128 parsed entries. Requests are bounded to 1 MiB + 4096 bytes. No audio or local
rendition hash is part of a request.

For progress or cancellation, use `lookup_with`, `resolve_with`, `submit_with`,
`vote_with`, or `report_with` and a `RequestContext`. Supply an `AtomicBool` and/or
a callback returning `ControlFlow::Break(())` to cancel. Native progress reports
request-level sending and chunk-level receiving; `Complete` means the bounded
HTTP exchange ended, before semantic validation. Callbacks run synchronously on
the calling thread. Blocking DNS, TLS, and socket operations cannot be interrupted
mid-call; cancellation is checked at the next checkpoint and bounded by the
configured deadlines. Cancellation supplies no partial annotations and does not
undo accepted writes.

Run blocking HTTP on an application worker thread. Mobile or web hosts can
implement `Transport::execute`, or supply a `FnMut(&Request, &mut RequestContext)
-> Result<Response, TransportError>` closure. Map the request method, URL, body,
explicit authorization, timeout, and response-byte limit to the host stack. Send
`Accept: application/json`, `Accept-Encoding: identity`, and
`Cache-Control: no-cache, no-store`; POST also needs
`Content-Type: application/json`. Disable redirects, cookies, implicit credentials,
and stale HTTP caching. Preserve repeated response headers and check cancellation
between I/O operations. Core validation bounds returned data, but cannot stop a
custom transport from allocating oversized buffers, blocking indefinitely, or
leaking a credential; the transport is part of the application's trust boundary.

## Checks

```sh
cargo test --locked --features client --test client
cargo test --locked --all-features
cargo clippy --locked --all-features --all-targets -- -D warnings
```

Client tests use fake transports and loopback sockets only. They cover strict
validation, missing coverage, cache withdrawal behavior, credential scoping,
explicit writes/replay, redirects, size limits, cancellation, deadlines,
fail-closed TRACE logging, and TLS handshake initiation without plaintext downgrade. They do not contact a public
service or prove real-podcast matching accuracy.
