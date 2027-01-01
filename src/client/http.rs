//! Blocking native HTTPS transport, intended for a worker thread on mobile.

use std::{
    io::{self, Read},
    sync::Arc,
    time::Duration,
};

use super::{
    MAX_HEADERS_BYTES, Method, Progress, Request, RequestContext, Response, Transport,
    TransportError,
};

#[derive(Clone)]
pub struct HttpTransport {
    agent: ureq::Agent,
}

impl Default for HttpTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl HttpTransport {
    pub fn new() -> Self {
        // Ring avoids a CMake dependency on native/mobile builds.
        #[allow(deprecated)]
        let provider = rustls::crypto::ring::default_provider();
        let tls = ureq::tls::TlsConfig::builder()
            .unversioned_rustls_crypto_provider(Arc::new(provider))
            .build();
        let agent = ureq::Agent::config_builder()
            .tls_config(tls)
            .proxy(None)
            .max_redirects(0)
            .max_redirects_will_error(false)
            .http_status_as_error(false)
            .max_response_header_size(MAX_HEADERS_BYTES)
            .user_agent("soundskip-sdk")
            .build()
            .into();
        Self { agent }
    }
}

impl Transport for HttpTransport {
    fn execute(
        &mut self,
        request: &Request,
        context: &mut RequestContext<'_>,
    ) -> Result<Response, TransportError> {
        context.checkpoint(Progress::Sending { bytes: 0 })?;
        require_private_logging()?;
        let method = match request.method() {
            Method::Get => "GET",
            Method::Post => "POST",
        };
        let mut builder = ureq::http::Request::builder()
            .method(method)
            .uri(request.url())
            .header("Accept", "application/json")
            .header("Accept-Encoding", "identity")
            // Caller-owned TTL entries are the only permitted playback cache.
            .header("Cache-Control", "no-cache, no-store");
        if request.method() == Method::Post {
            builder = builder.header("Content-Type", "application/json");
        }
        if let Some(authorization) = request.authorization() {
            let mut value = ureq::http::HeaderValue::from_str(authorization)
                .map_err(|_| TransportError::Network)?;
            value.set_sensitive(true);
            builder = builder.header("Authorization", value);
        }
        let raw = builder
            .body(request.body())
            .map_err(|_| TransportError::Network)?;
        let raw = self
            .agent
            .configure_request(raw)
            .timeout_global(Some(request.timeout()))
            .timeout_resolve(Some(request.timeout().min(Duration::from_secs(5))))
            .timeout_connect(Some(request.timeout().min(Duration::from_secs(5))))
            .timeout_per_read(Some(request.timeout().min(Duration::from_secs(3))))
            .timeout_per_write(Some(request.timeout().min(Duration::from_secs(3))))
            .build();
        let mut response = self.agent.run(raw).map_err(map_error)?;
        context.checkpoint(Progress::Sending {
            bytes: request.body().len(),
        })?;
        let status = response.status().as_u16();
        let mut headers = Vec::new();
        for (name, value) in response.headers() {
            let value = value.to_str().map_err(|_| TransportError::Network)?;
            headers.push((name.as_str().to_owned(), value.to_owned()));
        }
        if response
            .headers()
            .get("content-length")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<u64>().ok())
            .is_some_and(|length| length > request.max_response_bytes() as u64)
        {
            return Err(TransportError::ResponseTooLarge);
        }
        let mut body = Vec::new();
        let mut reader = response.body_mut().as_reader();
        let mut buffer = [0_u8; 8192];
        loop {
            context.checkpoint(Progress::Receiving { bytes: body.len() })?;
            require_private_logging()?;
            let limit = buffer
                .len()
                .min(request.max_response_bytes() - body.len() + 1);
            let count = match reader.read(&mut buffer[..limit]) {
                Ok(count) => count,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(map_io_error(&error)),
            };
            if count == 0 {
                break;
            }
            if body.len() + count > request.max_response_bytes() {
                return Err(TransportError::ResponseTooLarge);
            }
            body.extend_from_slice(&buffer[..count]);
        }
        Ok(Response {
            status,
            headers,
            body,
        })
    }
}

fn require_private_logging() -> Result<(), TransportError> {
    // ureq-proto's TRACE hex dumps bypass sensitive-header redaction.
    if log::max_level() >= log::LevelFilter::Trace {
        return Err(TransportError::UnsafeLogging);
    }
    Ok(())
}

fn map_error(error: ureq::Error) -> TransportError {
    match error {
        ureq::Error::Timeout(_) => TransportError::Timeout,
        ureq::Error::Io(error) => map_io_error(&error),
        _ => TransportError::Network,
    }
}

fn map_io_error(error: &io::Error) -> TransportError {
    if matches!(
        error.kind(),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
    ) || error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<ureq::Error>())
        .is_some_and(|inner| matches!(inner, ureq::Error::Timeout(_)))
    {
        TransportError::Timeout
    } else {
        TransportError::Network
    }
}
