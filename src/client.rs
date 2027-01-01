#![doc = include_str!("../docs/client.md")]

use std::{
    collections::{HashSet, VecDeque},
    fmt,
    ops::ControlFlow,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use thiserror::Error;
use url::{Host, Url};

use crate::{Manifest, identity};

#[cfg(feature = "http")]
pub mod http;

const MAX_HEADERS_BYTES: usize = 16 * 1024;
const MAX_WRITE_RESPONSE_BYTES: usize = 16 * 1024;
const MAX_REQUEST_BYTES: usize = crate::MAX_MANIFEST_BYTES + 4096;

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct EpisodeKey(String);

impl EpisodeKey {
    pub fn new(value: impl Into<String>) -> Result<Self, Error> {
        let value = value.into();
        if !is_digest(&value) {
            return Err(Error::InvalidInput(
                "episode key must be 64 lowercase hex bytes",
            ));
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for EpisodeKey {
    type Error = Error;
    fn try_from(value: String) -> Result<Self, Error> {
        Self::new(value)
    }
}

impl From<EpisodeKey> for String {
    fn from(key: EpisodeKey) -> Self {
        key.0
    }
}

impl fmt::Display for EpisodeKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PodcastKind {
    Guid,
    Feed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identification {
    pub podcast_key: String,
    pub episode_key: EpisodeKey,
}

/// Uses exact publisher strings locally. The caller must exclude private feeds;
/// hashing a guessable identifier does not make it private.
pub fn identify(
    kind: PodcastKind,
    podcast_identifier: &str,
    episode_guid: &str,
) -> Result<Identification, Error> {
    let kind = match kind {
        PodcastKind::Guid => "guid",
        PodcastKind::Feed => "feed",
    };
    let podcast_key = identity::podcast_key(kind, podcast_identifier)
        .map_err(|_| Error::InvalidInput("invalid podcast identifier"))?;
    let episode_key = identity::episode_key(&podcast_key, episode_guid)
        .map_err(|_| Error::InvalidInput("invalid episode GUID"))?;
    Ok(Identification {
        podcast_key,
        episode_key: EpisodeKey::new(episode_key)?,
    })
}

/// A fixed API base, including an optional directory prefix. Plaintext is
/// restricted to literal loopback IPs, never a DNS name that may resolve remotely.
#[derive(Clone, PartialEq, Eq)]
pub struct ServerUrl(Url);

impl ServerUrl {
    pub fn new(value: &str) -> Result<Self, Error> {
        let invalid = || Error::InvalidInput("unsafe API base URL");
        if value
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
            || value.contains(['\\', '?', '#', '@'])
        {
            return Err(invalid());
        }
        let mut url = Url::parse(value).map_err(|_| invalid())?;
        if !url.username().is_empty() || url.password().is_some() || url.host().is_none() {
            return Err(invalid());
        }
        match url.scheme() {
            "https" => {}
            "http" => match url.host() {
                Some(Host::Ipv4(ip)) if ip.is_loopback() => {}
                Some(Host::Ipv6(ip)) if ip.is_loopback() => {}
                _ => return Err(invalid()),
            },
            _ => return Err(invalid()),
        }
        // Encoded separators and dot segments can select a different proxy route.
        let authority_end = value.find("://").ok_or_else(invalid)? + 3;
        let raw_path = value[authority_end..]
            .find('/')
            .map(|offset| &value[authority_end + offset..])
            .unwrap_or("");
        if raw_path.split('/').any(|part| {
            part == "."
                || part == ".."
                || !part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b))
        }) {
            return Err(invalid());
        }
        if !url.path().ends_with('/') {
            url.set_path(&format!("{}/", url.path()));
        }
        Ok(Self(url))
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    fn endpoint(&self, path: &str) -> String {
        format!("{}{path}", self.0)
    }
}

impl fmt::Debug for ServerUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ServerUrl([configured])")
    }
}

/// Tokens are never attached to GETs and cannot be reused on another API base.
#[derive(Clone)]
pub struct Credential {
    server: ServerUrl,
    token: String,
}

impl Credential {
    pub fn new(server: ServerUrl, token: impl Into<String>) -> Result<Self, Error> {
        let token = token.into();
        if token.is_empty()
            || token.len() > 249
            || !token.bytes().all(|b| (0x21..=0x7e).contains(&b))
        {
            return Err(Error::InvalidInput("invalid bearer credential"));
        }
        Ok(Self { server, token })
    }

    pub fn server(&self) -> &ServerUrl {
        &self.server
    }
}

impl fmt::Debug for Credential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Credential([redacted])")
    }
}

#[derive(Debug, Error)]
pub enum Error {
    #[error("{0}")]
    InvalidInput(&'static str),
    #[error("invalid server response: {0}")]
    InvalidResponse(&'static str),
    #[error("no write server configured")]
    WritesDisabled,
    #[error("credential belongs to another server")]
    CredentialScope,
    #[error(transparent)]
    Transport(#[from] TransportError),
    #[error("server returned HTTP {status}")]
    Http {
        status: u16,
        retry_after: Option<Duration>,
    },
}

#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum TransportError {
    #[error("request cancelled; a dispatched write may already have been accepted")]
    Cancelled,
    #[error("request timed out; a dispatched write may already have been accepted")]
    Timeout,
    #[error("network request failed; a dispatched write may already have been accepted")]
    Network,
    #[error("response exceeds configured limit")]
    ResponseTooLarge,
    #[error("native HTTP refused: dependency TRACE logging can expose credentials and lookup keys")]
    UnsafeLogging,
}

#[derive(Debug, Error)]
pub enum ResolveError<E> {
    #[error(transparent)]
    Client(#[from] Error),
    #[error("local resolver declined annotations")]
    Local(E),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Progress {
    Connecting,
    Sending { bytes: usize },
    Receiving { bytes: usize },
    CacheHit,
    Complete,
}

/// Cancellation is cooperative. A transport must check between blocking I/O
/// operations; a pending operation remains bounded by its request timeout.
#[derive(Default)]
pub struct RequestContext<'a> {
    pub cancellation: Option<&'a AtomicBool>,
    pub progress: Option<&'a mut dyn FnMut(Progress) -> ControlFlow<()>>,
}

impl RequestContext<'_> {
    pub fn checkpoint(&mut self, event: Progress) -> Result<(), TransportError> {
        let cancelled = || {
            self.cancellation
                .is_some_and(|flag| flag.load(Ordering::Relaxed))
        };
        if cancelled()
            || self
                .progress
                .as_mut()
                .is_some_and(|callback| callback(event).is_break() || cancelled())
        {
            return Err(TransportError::Cancelled);
        }
        Ok(())
    }
}

pub struct Request {
    method: Method,
    url: String,
    authorization: Option<String>,
    body: Vec<u8>,
    timeout: Duration,
    max_response_bytes: usize,
}

impl Request {
    pub fn method(&self) -> Method {
        self.method
    }
    pub fn url(&self) -> &str {
        &self.url
    }
    pub fn authorization(&self) -> Option<&str> {
        self.authorization.as_deref()
    }
    pub fn body(&self) -> &[u8] {
        &self.body
    }
    pub fn timeout(&self) -> Duration {
        self.timeout
    }
    pub fn max_response_bytes(&self) -> usize {
        self.max_response_bytes
    }
}

impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Request")
            .field("method", &self.method)
            .finish_non_exhaustive()
    }
}

/// Header names are case-insensitive. Preserve repeated headers as separate
/// entries so the client can reject conflicting content types and cache policy.
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// Implementations must refuse redirects and implicit authentication, honor the
/// timeout and response limit, and avoid logging bodies, URLs, or bearer secrets.
/// The client validates returned bytes but cannot constrain a custom transport's I/O.
pub trait Transport {
    fn execute(
        &mut self,
        request: &Request,
        context: &mut RequestContext<'_>,
    ) -> Result<Response, TransportError>;
}

impl<F> Transport for F
where
    F: FnMut(&Request, &mut RequestContext<'_>) -> Result<Response, TransportError>,
{
    fn execute(
        &mut self,
        request: &Request,
        context: &mut RequestContext<'_>,
    ) -> Result<Response, TransportError> {
        self(request, context)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CacheMode {
    Fresh,
    AllowCached,
}

#[derive(Clone, Debug, Default)]
pub struct CacheConfig {
    ttl: Duration,
    max_entries: usize,
    max_bytes: usize,
}

impl CacheConfig {
    /// TTL is capped at five minutes. Byte accounting uses retained wire lengths;
    /// the entry bound also limits parsed-object overhead. No disk state is kept.
    pub fn new(ttl: Duration, max_entries: usize, max_bytes: usize) -> Result<Self, Error> {
        if ttl.is_zero()
            || ttl > Duration::from_secs(300)
            || max_entries == 0
            || max_entries > 1024
            || max_bytes == 0
            || max_bytes > 16 * 1024 * 1024
        {
            return Err(Error::InvalidInput(
                "cache requires positive TTL up to 300 seconds, 1..1024 entries, and 1..16 MiB",
            ));
        }
        Ok(Self {
            ttl,
            max_entries,
            max_bytes,
        })
    }
}

struct CacheEntry {
    key: EpisodeKey,
    manifest: Manifest,
    expires: Instant,
    bytes: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Lookup {
    Found(Manifest),
    NotFound,
}

#[derive(Debug)]
pub struct Submission {
    pub observation_id: String,
    pub replayed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ReportReason {
    Incorrect,
    Privacy,
    Abuse,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Vote {
    Positive,
    Negative,
}

pub struct Client<T> {
    read_server: ServerUrl,
    write_server: Option<ServerUrl>,
    transport: T,
    timeout: Duration,
    cache_config: CacheConfig,
    cache: VecDeque<CacheEntry>,
}

impl<T: Transport> Client<T> {
    pub fn new(read_server: ServerUrl, transport: T) -> Self {
        Self {
            read_server,
            transport,
            write_server: None,
            timeout: Duration::from_secs(15),
            cache_config: CacheConfig::default(),
            cache: VecDeque::new(),
        }
    }

    pub fn with_write_server(mut self, server: ServerUrl) -> Self {
        self.write_server = Some(server);
        self
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Result<Self, Error> {
        if timeout.is_zero() || timeout > Duration::from_secs(300) {
            return Err(Error::InvalidInput(
                "request timeout must be positive and at most 300 seconds",
            ));
        }
        self.timeout = timeout;
        Ok(self)
    }

    pub fn with_cache(mut self, config: CacheConfig) -> Self {
        self.clear_cache();
        self.cache_config = config;
        self
    }

    pub fn clear_cache(&mut self) {
        self.cache.clear();
    }

    pub fn invalidate(&mut self, key: &EpisodeKey) {
        self.cache.retain(|entry| entry.key != *key);
    }

    pub fn into_transport(self) -> T {
        self.transport
    }

    /// Always contacts the server; failures and withdrawals never fall back to cache.
    pub fn lookup(&mut self, key: &EpisodeKey) -> Result<Lookup, Error> {
        self.lookup_with(key, CacheMode::Fresh, &mut RequestContext::default())
    }

    pub fn lookup_cached(&mut self, key: &EpisodeKey) -> Result<Lookup, Error> {
        self.lookup_with(key, CacheMode::AllowCached, &mut RequestContext::default())
    }

    pub fn lookup_with(
        &mut self,
        key: &EpisodeKey,
        mode: CacheMode,
        context: &mut RequestContext<'_>,
    ) -> Result<Lookup, Error> {
        self.cache.retain(|entry| entry.expires > Instant::now());
        if mode == CacheMode::AllowCached
            && let Some(index) = self.cache.iter().position(|entry| entry.key == *key)
        {
            context.checkpoint(Progress::CacheHit)?;
            context.checkpoint(Progress::Complete)?;
            let entry = self.cache.remove(index).expect("located cache entry");
            let manifest = entry.manifest.clone();
            self.cache.push_back(entry);
            return Ok(Lookup::Found(manifest));
        }
        // Evict before I/O: even a failed refresh must not revive withdrawn data.
        self.invalidate(key);
        let started = Instant::now();
        let request = Request {
            method: Method::Get,
            url: self
                .read_server
                .endpoint(&format!("v1/episodes/{key}/segments")),
            authorization: None,
            body: Vec::new(),
            timeout: self.timeout,
            max_response_bytes: crate::MAX_MANIFEST_BYTES,
        };
        let response = self.execute(request, context)?;
        if response.status == 404 {
            return Ok(Lookup::NotFound);
        }
        require_status(&response, &[200])?;
        require_json(&response)?;
        let json = std::str::from_utf8(&response.body)
            .map_err(|_| Error::InvalidResponse("invalid UTF-8"))?;
        let manifest = Manifest::from_json(json)
            .map_err(|_| Error::InvalidResponse("invalid v1 annotation document"))?;
        if manifest.version != 1 || manifest.episode_key != key.as_str() {
            return Err(Error::InvalidResponse("version or episode key mismatch"));
        }
        if let Some(ttl) = cache_ttl(&response, self.cache_config.ttl) {
            let expires = started + ttl;
            if expires > Instant::now() && response.body.len() <= self.cache_config.max_bytes {
                while !self.cache.is_empty()
                    && (self.cache.len() >= self.cache_config.max_entries
                        || self.cache.iter().map(|entry| entry.bytes).sum::<usize>()
                            + response.body.len()
                            > self.cache_config.max_bytes)
                {
                    self.cache.pop_front();
                }
                self.cache.push_back(CacheEntry {
                    key: key.clone(),
                    manifest: manifest.clone(),
                    expires,
                    bytes: response.body.len(),
                });
            }
        }
        Ok(Lookup::Found(manifest))
    }

    /// Invokes the local resolver only after a fresh, complete, key-matched lookup.
    /// A 404 produces None; a local refusal is never retried with weaker matching.
    pub fn resolve<R, E>(
        &mut self,
        key: &EpisodeKey,
        resolver: impl FnOnce(&Manifest) -> Result<R, E>,
    ) -> Result<Option<R>, ResolveError<E>> {
        self.resolve_with(key, &mut RequestContext::default(), resolver)
    }

    pub fn resolve_with<R, E>(
        &mut self,
        key: &EpisodeKey,
        context: &mut RequestContext<'_>,
        resolver: impl FnOnce(&Manifest) -> Result<R, E>,
    ) -> Result<Option<R>, ResolveError<E>> {
        match self.lookup_with(key, CacheMode::Fresh, context)? {
            Lookup::NotFound => Ok(None),
            Lookup::Found(manifest) => resolver(&manifest).map(Some).map_err(ResolveError::Local),
        }
    }

    pub fn submit(
        &mut self,
        credential: &Credential,
        idempotency_key: &str,
        document: &Manifest,
    ) -> Result<Submission, Error> {
        self.submit_with(
            credential,
            idempotency_key,
            document,
            &mut RequestContext::default(),
        )
    }

    /// Reuse the same key and document after an uncertain result. No write is retried
    /// automatically; successful acceptance does not imply public coverage.
    pub fn submit_with(
        &mut self,
        credential: &Credential,
        idempotency_key: &str,
        document: &Manifest,
        context: &mut RequestContext<'_>,
    ) -> Result<Submission, Error> {
        if idempotency_key.is_empty()
            || idempotency_key.len() > 128
            || !idempotency_key.bytes().all(|b| (0x21..=0x7e).contains(&b))
        {
            return Err(Error::InvalidInput("invalid idempotency key"));
        }
        validate_observation(document)?;
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Body<'a> {
            idempotency_key: &'a str,
            document: &'a Manifest,
        }
        let body = encode(&Body {
            idempotency_key,
            document,
        })?;
        let response = self.post("observations", credential, body, context)?;
        require_status(&response, &[200, 201])?;
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Accepted {
            observation_id: String,
        }
        let accepted: Accepted = decode(&response)?;
        validate_id(&accepted.observation_id)
            .map_err(|_| Error::InvalidResponse("invalid observation ID"))?;
        Ok(Submission {
            observation_id: accepted.observation_id,
            replayed: response.status == 200,
        })
    }

    pub fn vote(
        &mut self,
        credential: &Credential,
        observation_id: &str,
        vote: Vote,
    ) -> Result<(), Error> {
        self.vote_with(
            credential,
            observation_id,
            vote,
            &mut RequestContext::default(),
        )
    }

    pub fn vote_with(
        &mut self,
        credential: &Credential,
        observation_id: &str,
        vote: Vote,
        context: &mut RequestContext<'_>,
    ) -> Result<(), Error> {
        validate_id(observation_id)?;
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Body<'a> {
            observation_id: &'a str,
            value: i8,
        }
        let value = match vote {
            Vote::Positive => 1,
            Vote::Negative => -1,
        };
        let response = self.post(
            "votes",
            credential,
            encode(&Body {
                observation_id,
                value,
            })?,
            context,
        )?;
        decode_ok(&response)
    }

    pub fn report(
        &mut self,
        credential: &Credential,
        observation_id: &str,
        reason: ReportReason,
    ) -> Result<(), Error> {
        self.report_with(
            credential,
            observation_id,
            reason,
            &mut RequestContext::default(),
        )
    }

    pub fn report_with(
        &mut self,
        credential: &Credential,
        observation_id: &str,
        reason: ReportReason,
        context: &mut RequestContext<'_>,
    ) -> Result<(), Error> {
        validate_id(observation_id)?;
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Body<'a> {
            observation_id: &'a str,
            reason: ReportReason,
        }
        let response = self.post(
            "reports",
            credential,
            encode(&Body {
                observation_id,
                reason,
            })?,
            context,
        )?;
        decode_ok(&response)
    }

    fn post(
        &mut self,
        path: &str,
        credential: &Credential,
        body: Vec<u8>,
        context: &mut RequestContext<'_>,
    ) -> Result<Response, Error> {
        let server = self.write_server.as_ref().ok_or(Error::WritesDisabled)?;
        if credential.server != *server {
            return Err(Error::CredentialScope);
        }
        let request = Request {
            method: Method::Post,
            url: server.endpoint(&format!("v1/community/{path}")),
            authorization: Some(format!("Bearer {}", credential.token)),
            body,
            timeout: self.timeout,
            max_response_bytes: MAX_WRITE_RESPONSE_BYTES,
        };
        // A timeout or cancellation can occur after acceptance, including withdrawals.
        self.clear_cache();
        self.execute(request, context)
    }

    fn execute(
        &mut self,
        request: Request,
        context: &mut RequestContext<'_>,
    ) -> Result<Response, Error> {
        context.checkpoint(Progress::Connecting)?;
        let start = Instant::now();
        let response = self.transport.execute(&request, context)?;
        if start.elapsed() >= request.timeout {
            return Err(TransportError::Timeout.into());
        }
        if response.body.len() > request.max_response_bytes {
            return Err(TransportError::ResponseTooLarge.into());
        }
        validate_headers(&response)?;
        context.checkpoint(Progress::Complete)?;
        Ok(response)
    }
}

fn is_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn validate_id(id: &str) -> Result<(), Error> {
    if id.is_empty() || id.len() > 1024 || id.chars().any(char::is_control) {
        return Err(Error::InvalidInput("invalid observation ID"));
    }
    Ok(())
}

fn validate_observation(document: &Manifest) -> Result<(), Error> {
    document
        .validate()
        .map_err(|_| Error::InvalidInput("invalid observation document"))?;
    if document.version != 1 || document.segments.is_empty() || document.segments.len() > 64 {
        return Err(Error::InvalidInput(
            "observation requires v1 and 1..64 segments",
        ));
    }
    let mut anchors = HashSet::new();
    for (index, segment) in document.segments.iter().enumerate() {
        if index > 0 && document.segments[index - 1].end_ms > segment.start_ms {
            return Err(Error::InvalidInput(
                "observation segments must be ordered and nonoverlapping",
            ));
        }
        if !anchors.insert(&segment.before) || !anchors.insert(&segment.after) {
            return Err(Error::InvalidInput(
                "observation anchors must be globally distinct",
            ));
        }
    }
    let bytes = encode(document)?;
    if bytes.len() > crate::MAX_MANIFEST_BYTES {
        return Err(Error::InvalidInput("observation exceeds 1 MiB"));
    }
    Ok(())
}

fn encode(value: &impl Serialize) -> Result<Vec<u8>, Error> {
    let body =
        serde_json::to_vec(value).map_err(|_| Error::InvalidInput("cannot encode request"))?;
    if body.len() > MAX_REQUEST_BYTES {
        return Err(Error::InvalidInput("request exceeds size limit"));
    }
    Ok(body)
}

fn validate_headers(response: &Response) -> Result<(), Error> {
    let bytes = response
        .headers
        .iter()
        .try_fold(0usize, |total, (name, value)| {
            total.checked_add(name.len())?.checked_add(value.len())
        });
    if response.status < 100
        || response.status > 599
        || response.headers.len() > 128
        || bytes.is_none_or(|bytes| bytes > MAX_HEADERS_BYTES)
        || response.headers.iter().any(|(name, value)| {
            name.is_empty()
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
                || value
                    .bytes()
                    .any(|b| (b.is_ascii_control() && b != b'\t') || b == 127)
        })
    {
        return Err(Error::InvalidResponse(
            "invalid or excessive response headers",
        ));
    }
    Ok(())
}

fn header_values<'a>(response: &'a Response, name: &'a str) -> impl Iterator<Item = &'a str> {
    response
        .headers
        .iter()
        .filter(move |(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

fn require_json(response: &Response) -> Result<(), Error> {
    let values: Vec<_> = header_values(response, "content-type").collect();
    if values.len() != 1
        || !values[0]
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .eq_ignore_ascii_case("application/json")
    {
        return Err(Error::InvalidResponse(
            "expected application/json content type",
        ));
    }
    if header_values(response, "content-encoding")
        .any(|value| !value.eq_ignore_ascii_case("identity"))
    {
        return Err(Error::InvalidResponse("unsupported content encoding"));
    }
    Ok(())
}

fn require_status(response: &Response, expected: &[u16]) -> Result<(), Error> {
    if expected.contains(&response.status) {
        return Ok(());
    }
    let retry_after = header_values(response, "retry-after")
        .next()
        .and_then(|value| value.parse::<u64>().ok())
        .map(Duration::from_secs);
    Err(Error::Http {
        status: response.status,
        retry_after,
    })
}

fn decode<T: for<'de> Deserialize<'de>>(response: &Response) -> Result<T, Error> {
    require_json(response)?;
    // Serde structs also accept positional arrays; the wire requires objects.
    if response
        .body
        .iter()
        .copied()
        .find(|byte| !byte.is_ascii_whitespace())
        != Some(b'{')
    {
        return Err(Error::InvalidResponse("expected JSON object response"));
    }
    serde_json::from_slice(&response.body)
        .map_err(|_| Error::InvalidResponse("invalid JSON response"))
}

fn decode_ok(response: &Response) -> Result<(), Error> {
    require_status(response, &[200])?;
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct OkResponse {
        ok: bool,
    }
    let body: OkResponse = decode(response)?;
    if !body.ok {
        return Err(Error::InvalidResponse("write was not acknowledged"));
    }
    Ok(())
}

fn cache_ttl(response: &Response, configured: Duration) -> Option<Duration> {
    if configured.is_zero() {
        return None;
    }
    let mut ttl = configured;
    for value in header_values(response, "cache-control") {
        for directive in value.split(',') {
            let (name, value) = directive
                .trim()
                .split_once('=')
                .unwrap_or((directive.trim(), ""));
            match name.trim().to_ascii_lowercase().as_str() {
                "no-store" | "no-cache" | "must-revalidate" | "private" => return None,
                "max-age" => {
                    let seconds = value.trim().trim_matches('"').parse::<u64>().ok()?;
                    ttl = ttl.min(Duration::from_secs(seconds));
                }
                _ => {}
            }
        }
    }
    for age in header_values(response, "age") {
        ttl = ttl.checked_sub(Duration::from_secs(age.parse::<u64>().ok()?))?;
    }
    (!ttl.is_zero()).then_some(ttl)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_honors_the_shorter_ttl_and_upstream_age() {
        let response = Response {
            status: 200,
            headers: vec![
                ("Cache-Control".into(), "public, max-age=30".into()),
                ("Age".into(), "5".into()),
            ],
            body: vec![],
        };
        assert_eq!(
            cache_ttl(&response, Duration::from_secs(60)),
            Some(Duration::from_secs(25))
        );
        assert_eq!(
            cache_ttl(&response, Duration::from_secs(10)),
            Some(Duration::from_secs(5))
        );
    }

    #[test]
    fn expired_entries_are_removed_before_a_cached_lookup() {
        let key = EpisodeKey::new("a".repeat(64)).unwrap();
        let transport = |_: &Request, _: &mut RequestContext<'_>| {
            Ok(Response {
                status: 404,
                headers: vec![],
                body: vec![],
            })
        };
        let mut client = Client::new(ServerUrl::new("https://example.test").unwrap(), transport);
        client.cache.push_back(CacheEntry {
            key: key.clone(),
            manifest: Manifest {
                version: 1,
                episode_key: key.to_string(),
                segments: vec![],
            },
            expires: Instant::now() - Duration::from_secs(1),
            bytes: 100,
        });
        assert_eq!(client.lookup_cached(&key).unwrap(), Lookup::NotFound);
        assert!(client.cache.is_empty());
    }
}
