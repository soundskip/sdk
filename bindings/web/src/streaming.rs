use soundskip::stream;
use wasm_bindgen::prelude::*;

use super::{core_error, failure, json, manifest};

fn closed() -> JsValue {
    failure("INVALID_STATE", "matcher is closed")
}

fn stream_end(value: &str) -> Result<stream::StreamEnd, JsValue> {
    match value {
        "complete" => Ok(stream::StreamEnd::Complete),
        "incomplete" => Ok(stream::StreamEnd::Incomplete),
        _ => Err(failure(
            "INVALID_ARGUMENT",
            "expected complete or incomplete",
        )),
    }
}

fn expected_bytes(value: f64) -> Result<u64, JsValue> {
    if !value.is_finite()
        || value.fract() != 0.0
        || !(0.0..=9_007_199_254_740_991.0).contains(&value)
    {
        return Err(failure(
            "INVALID_ARGUMENT",
            "expectedInputBytes must be a nonnegative safe integer",
        ));
    }
    Ok(value as u64)
}

fn progress(value: stream::Progress) -> Result<String, JsValue> {
    let clock = match value.clock {
        stream::ExactClock::Pcm8kSamples => "pcm-8000hz",
        stream::ExactClock::Mp3Frames => "mpeg1-layer3-frames",
    };
    json(&serde_json::json!({
        "clock": clock,
        "inputBytes": value.input_bytes,
        "audioUnits": value.audio_units,
        "windowsHashed": value.windows_hashed,
        "bufferedAudioBytes": value.buffered_audio_bytes,
    }))
}

#[wasm_bindgen]
pub struct PcmMatcher {
    inner: Option<stream::PcmStreamResolver>,
}

#[wasm_bindgen]
impl PcmMatcher {
    #[wasm_bindgen(constructor)]
    pub fn new(
        episode_key: &str,
        input: &str,
        expected_input_bytes: Option<f64>,
    ) -> Result<PcmMatcher, JsValue> {
        let mut inner =
            stream::PcmStreamResolver::new(episode_key, &manifest(input)?).map_err(core_error)?;
        if let Some(bytes) = expected_input_bytes {
            inner = inner
                .with_expected_input_bytes(expected_bytes(bytes)?)
                .map_err(core_error)?;
        }
        Ok(Self { inner: Some(inner) })
    }

    pub fn push(&mut self, samples: &[i16]) -> Result<String, JsValue> {
        progress(
            self.inner
                .as_mut()
                .ok_or_else(closed)?
                .push(samples)
                .map_err(core_error)?,
        )
    }

    /// Consumes matching state even when EOF validation fails.
    pub fn finish(&mut self, end: &str) -> Result<String, JsValue> {
        let inner = self.inner.take().ok_or_else(closed)?;
        json(&inner.finish(stream_end(end)?).map_err(core_error)?)
    }
}

#[wasm_bindgen]
pub struct Mp3Matcher {
    inner: Option<stream::Mp3StreamResolver>,
}

#[wasm_bindgen]
impl Mp3Matcher {
    #[wasm_bindgen(constructor)]
    pub fn new(
        episode_key: &str,
        input: &str,
        expected_input_bytes: Option<f64>,
    ) -> Result<Mp3Matcher, JsValue> {
        let mut inner =
            stream::Mp3StreamResolver::new(episode_key, &manifest(input)?).map_err(core_error)?;
        if let Some(bytes) = expected_input_bytes {
            inner = inner
                .with_expected_input_bytes(expected_bytes(bytes)?)
                .map_err(core_error)?;
        }
        Ok(Self { inner: Some(inner) })
    }

    pub fn push(&mut self, bytes: &[u8]) -> Result<String, JsValue> {
        progress(
            self.inner
                .as_mut()
                .ok_or_else(closed)?
                .push(bytes)
                .map_err(core_error)?,
        )
    }

    pub fn finish(&mut self, end: &str) -> Result<String, JsValue> {
        let inner = self.inner.take().ok_or_else(closed)?;
        json(&inner.finish(stream_end(end)?).map_err(core_error)?)
    }
}
