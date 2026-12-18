//! Soniox REST client: models, file upload, async transcription lifecycle.
//!
//! Auth is `Authorization: Bearer <key>` on every request. The key is never
//! logged; server/transport error text is redacted against the exact token
//! before surfacing. Server errors are parsed from
//! `{status_code,error_type,message,validation_errors?,request_id}` and
//! surfaced with `error_type` + `request_id`.

use std::path::Path;
use std::time::Duration;

use clap::ValueEnum;
use serde::Deserialize;
use serde_json::Value;

use crate::auth::{redact, ApiKey};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Region {
    Us,
    Eu,
    Jp,
    In,
}

impl Region {
    pub fn base_url(&self) -> &'static str {
        match self {
            Region::Us => "https://api.soniox.com",
            Region::Eu => "https://api.eu.soniox.com",
            Region::Jp => "https://api.jp.soniox.com",
            Region::In => "https://api.in.soniox.com",
        }
    }
    /// TTS REST host. US endpoint is documented (`tts-rt.soniox.com/tts`);
    /// regional hosts follow the `tts-rt.{region}` pattern of the STT hosts.
    pub fn tts_base_url(&self) -> &'static str {
        match self {
            Region::Us => "https://tts-rt.soniox.com",
            Region::Eu => "https://tts-rt.eu.soniox.com",
            Region::Jp => "https://tts-rt.jp.soniox.com",
            Region::In => "https://tts-rt.in.soniox.com",
        }
    }

    #[allow(dead_code)]
    pub fn code(&self) -> &'static str {
        match self { Region::Us => "us", Region::Eu => "eu", Region::Jp => "jp", Region::In => "in" }
    }
}

impl Default for Region {
    fn default() -> Self { Region::Us }
}

#[derive(Debug, Clone, Deserialize)]
pub struct ApiErrorBody {
    #[serde(default)]
    pub status_code: Option<i64>,
    #[serde(default)]
    pub error_type: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub validation_errors: Option<Value>,
    #[serde(default)]
    pub request_id: Option<String>,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct ApiError {
    pub http_status: u16,
    pub status_code: Option<i64>,
    pub error_type: String,
    pub message: String,
    pub validation_errors: Option<Value>,
    pub request_id: Option<String>,
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Soniox API error HTTP {} [{}] {}", self.http_status, self.error_type, self.message)?;
        if let Some(v) = &self.validation_errors {
            write!(f, " validation_errors={v}")?;
        }
        if let Some(id) = &self.request_id {
            write!(f, " (request_id: {id})")?;
        }
        Ok(())
    }
}
impl std::error::Error for ApiError {}

#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error("{0}")]
    Api(#[from] ApiError),
    #[error("network error: {0}")]
    Transport(String),
    #[error("invalid response: {0}")]
    InvalidResponse(String),
}

pub type ClientResult<T> = Result<T, ClientError>;

#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
pub struct Transcript {
    pub id: String,
    pub text: String,
    #[serde(default)]
    pub tokens: Vec<Value>,
}

fn percent_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max { s.to_string() } else { s.chars().take(max).collect::<String>() + "…" }
}

/// Parse a server error body. Redacts the token if present anywhere.
pub fn parse_api_error(http_status: u16, body: &str, key: &ApiKey) -> ApiError {
    let redacted_body = redact(body, key);
    if let Ok(parsed) = serde_json::from_str::<ApiErrorBody>(&redacted_body) {
        return ApiError {
            http_status,
            status_code: parsed.status_code,
            error_type: parsed.error_type.filter(|v| !v.is_empty()).unwrap_or_else(|| "unknown_error".to_string()),
            message: parsed.message.filter(|v| !v.is_empty()).unwrap_or_else(|| truncate(redacted_body.trim(), 500)),
            validation_errors: parsed.validation_errors,
            request_id: parsed.request_id,
        };
    }
    ApiError {
        http_status,
        status_code: None,
        error_type: "unknown_error".to_string(),
        message: truncate(redacted_body.trim(), 500),
        validation_errors: None,
        request_id: None,
    }
}

/// Filters for [`summarize_models`]. All present filters must match (AND).
#[derive(Debug, Clone, Default)]
pub struct ModelFilter {
    /// Case-insensitive substring match on model id + name.
    pub text: Option<String>,
    /// Exact `transcription_mode` match (e.g. `async`, `real_time`).
    pub mode: Option<String>,
    /// Keep only models listing this language code (e.g. `en`).
    pub lang: Option<String>,
    /// Cap on returned models, applied after filtering.
    pub limit: Option<usize>,
}

/// Compact, agent-friendly view of a raw `GET /v1/models` response.
///
/// The raw response is a wall of text (every model embeds its full
/// language list). The summary keeps each model's scalar fields, replaces
/// array fields with `<field>_count`, drops nulls, and — when a `lang`
/// filter matches — attaches the single matched language object. Use the
/// raw response (`--full`) when the full lists are actually needed.
pub fn summarize_models(raw: &Value, region: &str, filter: &ModelFilter) -> Value {
    let models = raw
        .get("models")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let total = models.len();
    let needle = filter.text.as_ref().map(|s| s.to_ascii_lowercase());

    let mut matched: Vec<Value> = Vec::new();
    for m in &models {
        let id = m.get("id").and_then(|v| v.as_str()).unwrap_or("");
        let name = m.get("name").and_then(|v| v.as_str()).unwrap_or("");
        if let Some(n) = &needle {
            let hay = format!("{id} {name}").to_ascii_lowercase();
            if !hay.contains(n.as_str()) {
                continue;
            }
        }
        if let Some(mode) = &filter.mode {
            if m.get("transcription_mode").and_then(|v| v.as_str()) != Some(mode.as_str()) {
                continue;
            }
        }
        let mut entry = serde_json::Map::new();
        let mut lang_hit: Option<Value> = None;
        if let Some(obj) = m.as_object() {
            for (k, v) in obj {
                match k.as_str() {
                    // Collapse big arrays to counts; surface one matched language.
                    "languages" => {
                        let arr = v.as_array().cloned().unwrap_or_default();
                        entry.insert("language_count".to_string(), serde_json::json!(arr.len()));
                        if let Some(want) = &filter.lang {
                            for lang in &arr {
                                if lang.get("code").and_then(|c| c.as_str())
                                    .map(|c| c.eq_ignore_ascii_case(want))
                                    .unwrap_or(false)
                                {
                                    lang_hit = Some(lang.clone());
                                    break;
                                }
                            }
                        }
                    }
                    "translation_targets" | "two_way_translation_pairs" => {
                        let n = v.as_array().map(|a| a.len()).unwrap_or(0);
                        if n > 0 {
                            entry.insert(format!("{k}_count"), serde_json::json!(n));
                        }
                    }
                    _ => {
                        if v.is_array() {
                            let n = v.as_array().map(|a| a.len()).unwrap_or(0);
                            entry.insert(format!("{k}_count"), serde_json::json!(n));
                        } else if !v.is_null() {
                            entry.insert(k.clone(), v.clone());
                        }
                    }
                }
            }
        }
        if filter.lang.is_some() {
            match lang_hit {
                Some(lang) => {
                    entry.insert("matched_language".to_string(), lang);
                }
                None => continue,
            }
        }
        matched.push(Value::Object(entry));
    }

    let truncated = match filter.limit {
        Some(n) if matched.len() > n => {
            matched.truncate(n);
            true
        }
        _ => false,
    };

    let mut filters = serde_json::Map::new();
    if let Some(t) = &filter.text {
        filters.insert("filter".to_string(), serde_json::json!(t));
    }
    if let Some(m) = &filter.mode {
        filters.insert("mode".to_string(), serde_json::json!(m));
    }
    if let Some(l) = &filter.lang {
        filters.insert("lang".to_string(), serde_json::json!(l));
    }
    if let Some(n) = filter.limit {
        filters.insert("limit".to_string(), serde_json::json!(n));
    }

    serde_json::json!({
        "region": region,
        "model_count": matched.len(),
        "total_models": total,
        "truncated": truncated,
        "filters": filters,
        "models": matched,
        "hint": "Summary view. Use --full (CLI) or detail=full (MCP) for the raw /v1/models response."
    })
}

#[cfg(test)]
mod summarize_tests {
    use super::*;
    use serde_json::json;

    fn fixture() -> Value {
        json!({"models": [
            {"id": "stt-async-v6", "name": "Speech-to-Text Async v6", "transcription_mode": "async",
             "context_version": 2, "supports_endpoint_sensitivity": true, "aliased_model_id": null,
             "languages": [{"code": "en", "name": "English"}, {"code": "de", "name": "German"}],
             "translation_targets": [], "two_way_translation_pairs": [{"a": "en", "b": "de"}]},
            {"id": "stt-rt-v6", "name": "Speech-to-Text Real-time v6", "transcription_mode": "real_time",
             "languages": [{"code": "fr", "name": "French"}],
             "translation_targets": [], "two_way_translation_pairs": []}
        ]})
    }

    #[test]
    fn summary_collapses_arrays_and_drops_nulls() {
        let s = summarize_models(&fixture(), "us", &ModelFilter::default());
        assert_eq!(s["model_count"], 2);
        assert_eq!(s["total_models"], 2);
        let m0 = &s["models"][0];
        assert_eq!(m0["language_count"], 2);
        assert_eq!(m0["two_way_translation_pairs_count"], 1);
        assert!(m0.get("languages").is_none());
        assert!(m0.get("aliased_model_id").is_none());
        assert_eq!(m0["supports_endpoint_sensitivity"], true);
    }

    #[test]
    fn summary_filters_by_mode_lang_text_and_limit() {
        let by_mode = summarize_models(&fixture(), "us", &ModelFilter { mode: Some("async".into()), ..Default::default() });
        assert_eq!(by_mode["model_count"], 1);
        assert_eq!(by_mode["models"][0]["id"], "stt-async-v6");

        let by_lang = summarize_models(&fixture(), "eu", &ModelFilter { lang: Some("DE".into()), ..Default::default() });
        assert_eq!(by_lang["model_count"], 1);
        assert_eq!(by_lang["models"][0]["matched_language"]["code"], "de");

        let by_text = summarize_models(&fixture(), "us", &ModelFilter { text: Some("real-time".into()), limit: Some(1), ..Default::default() });
        assert_eq!(by_text["model_count"], 1);
        assert_eq!(by_text["filters"]["limit"], 1);
    }
}
/// Request body for POST /tts. Required by the API: model, language, voice,
/// audio_format, text. Optional fields are omitted when None.
pub fn build_tts_body(
    text: &str,
    model: &str,
    language: &str,
    voice: &str,
    audio_format: &str,
    speed: Option<f64>,
    sample_rate: Option<u32>,
) -> Value {
    let mut body = serde_json::json!({
        "model": model,
        "language": language,
        "voice": voice,
        "audio_format": audio_format,
        "text": text,
    });
    if let Some(s) = speed {
        body["speed"] = serde_json::json!(s);
    }
    if let Some(sr) = sample_rate {
        body["sample_rate"] = serde_json::json!(sr);
    }
    body
}

/// Compact view of a GET /v1/shared-voices response. Summary keeps
/// id/accent/gender/age and a truncated description per voice; full keeps
/// the raw voice objects (tags included).
pub fn summarize_voices(raw: &Value, full: bool) -> Value {
    let voices = raw
        .get("voices")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let out: Vec<Value> = voices
        .iter()
        .map(|v| {
            if full {
                v.clone()
            } else {
                serde_json::json!({
                    "id": v.get("id").cloned().unwrap_or(Value::Null),
                    "accent": v.get("accent").cloned().unwrap_or(Value::Null),
                    "gender": v.get("gender").cloned().unwrap_or(Value::Null),
                    "age": v.get("age").cloned().unwrap_or(Value::Null),
                    "description": v.get("description").and_then(|d| d.as_str()).map(|d| truncate(d, 120)),
                })
            }
        })
        .collect();
    let mut summary = serde_json::json!({
        "count": out.len(),
        "voices": out,
    });
    if let Some(cur) = raw.get("next_page_cursor").filter(|c| !c.is_null()) {
        summary["next_page_cursor"] = cur.clone();
    }
    summary
}

#[cfg(test)]
mod tts_tests {
    use super::*;

    #[test]
    fn tts_body_required_and_optional_fields() {
        let b = build_tts_body("hello", "tts-rt-v1", "en", "Adrian", "wav", None, None);
        assert_eq!(b["voice"], "Adrian");
        assert!(b.get("speed").is_none());
        let b2 = build_tts_body("hello", "tts-rt-v1", "en", "Adrian", "wav", Some(1.2), Some(24000));
        assert_eq!(b2["speed"], 1.2);
        assert_eq!(b2["sample_rate"], 24000);
    }

    #[test]
    fn voices_summary_truncates_descriptions() {
        let raw = serde_json::json!({"voices": [
            {"id": "Taras", "accent": "ukrainian", "gender": "male", "age": "middle_aged",
             "description": "Warm and steady.", "use_case": ["narration"], "style": ["calm"]}
        ], "next_page_cursor": null});
        let s = summarize_voices(&raw, false);
        assert_eq!(s["count"], 1);
        assert_eq!(s["voices"][0]["id"], "Taras");
        assert!(s["voices"][0].get("use_case").is_none());
        let f = summarize_voices(&raw, true);
        assert_eq!(f["voices"][0]["style"], serde_json::json!(["calm"]));
    }
}

pub struct SonioxClient {
    http: reqwest::Client,
    base: String,
    tts_base: String,
    key: ApiKey,
}

impl SonioxClient {
    pub fn new(key: ApiKey, region: Region) -> ClientResult<Self> {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(30))
            .timeout(Duration::from_secs(300))
            .build()
            .map_err(|e| ClientError::Transport(redact(&e.to_string(), &key)))?;
        Ok(Self { http, base: region.base_url().to_string(), tts_base: region.tts_base_url().to_string(), key })
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base, path)
    }

    fn transport_err(&self, e: reqwest::Error) -> ClientError {
        ClientError::Transport(redact(&e.to_string(), &self.key))
    }

    /// JSON decode failure of a (successful) response body: this is an
    /// invalid response, not a transport failure. Redacted like transport errors.
    fn invalid_response_err(&self, context: &str, e: reqwest::Error) -> ClientError {
        ClientError::InvalidResponse(redact(&format!("{context}: {e}"), &self.key))
    }

    async fn check(&self, resp: reqwest::Response) -> ClientResult<reqwest::Response> {
        let status = resp.status();
        if status.is_success() {
            Ok(resp)
        } else {
            let code = status.as_u16();
            let body = resp.text().await.unwrap_or_default();
            Err(ClientError::Api(parse_api_error(code, &body, &self.key)))
        }
    }

    /// GET /v1/models — cheap auth probe (401 on a bad key).
    pub async fn list_models(&self) -> ClientResult<Value> {
        let resp = self.http.get(self.url("/v1/models")).bearer_auth(self.key.as_str()).send().await.map_err(|e| self.transport_err(e))?;
        let resp = self.check(resp).await?;
        resp.json::<Value>().await.map_err(|e| self.invalid_response_err("could not decode models response as JSON", e))
    }


    /// GET /v1/shared-voices — built-in voices for one TTS model, optionally
    /// filtered by accent/gender/age. Returns the raw JSON value.
    pub async fn list_shared_voices(
        &self,
        model: &str,
        accent: Option<&str>,
        gender: Option<&str>,
        age: Option<&str>,
        limit: Option<u32>,
        cursor: Option<&str>,
    ) -> ClientResult<Value> {
        let mut q: Vec<(&str, String)> = vec![("model", model.to_string())];
        if let Some(v) = accent {
            q.push(("accent", v.to_string()));
        }
        if let Some(v) = gender {
            q.push(("gender", v.to_string()));
        }
        if let Some(v) = age {
            q.push(("age", v.to_string()));
        }
        if let Some(v) = limit {
            q.push(("limit", v.to_string()));
        }
        if let Some(v) = cursor {
            q.push(("cursor", v.to_string()));
        }
        let qs = q
            .iter()
            .map(|(k, v)| format!("{k}={}", percent_encode(v)))
            .collect::<Vec<_>>()
            .join("&");
        let resp = self
            .http
            .get(format!("{}?{qs}", self.url("/v1/shared-voices")))
            .bearer_auth(self.key.as_str())
            .send()
            .await
            .map_err(|e| self.transport_err(e))?;
        let resp = self.check(resp).await?;
        resp.json::<Value>()
            .await
            .map_err(|e| ClientError::InvalidResponse(redact(&e.to_string(), &self.key)))
    }

    /// POST /tts — generate speech, return raw audio bytes.
    pub async fn generate_speech(&self, body: &Value) -> ClientResult<Vec<u8>> {
        let resp = self
            .http
            .post(format!("{}/tts", self.tts_base))
            .bearer_auth(self.key.as_str())
            .json(body)
            .send()
            .await
            .map_err(|e| self.transport_err(e))?;
        let resp = self.check(resp).await?;
        let bytes = resp
            .bytes()
            .await
            .map_err(|e| ClientError::InvalidResponse(redact(&e.to_string(), &self.key)))?;
        Ok(bytes.to_vec())
    }

    /// POST /v1/files (multipart, part `file`) → file id.
    pub async fn upload_file(&self, path: &Path) -> ClientResult<String> {
        let file_part = reqwest::multipart::Part::file(path).await
            .map_err(|e| ClientError::Transport(redact(&format!("could not open upload file {}: {e}", path.display()), &self.key)))?;
        let form = reqwest::multipart::Form::new().part("file", file_part);
        let resp = self.http.post(self.url("/v1/files")).bearer_auth(self.key.as_str()).multipart(form).send().await.map_err(|e| self.transport_err(e))?;
        let resp = self.check(resp).await?;
        let v: Value = resp.json().await.map_err(|e| self.invalid_response_err("could not decode upload response as JSON", e))?;
        v.get("id").and_then(|x| x.as_str()).map(|s| s.to_string())
            .ok_or_else(|| ClientError::InvalidResponse("upload response missing `id`".to_string()))
    }

    /// POST /v1/transcriptions → (id, status).
    pub async fn create_transcription(&self, body: &Value) -> ClientResult<(String, String)> {
        let resp = self.http.post(self.url("/v1/transcriptions")).bearer_auth(self.key.as_str()).json(body).send().await.map_err(|e| self.transport_err(e))?;
        let resp = self.check(resp).await?;
        let v: Value = resp.json().await.map_err(|e| self.invalid_response_err("could not decode create-transcription response as JSON", e))?;
        let id = v.get("id").and_then(|x| x.as_str()).map(|s| s.to_string())
            .ok_or_else(|| ClientError::InvalidResponse("create response missing `id`".to_string()))?;
        let status = v.get("status").and_then(|x| x.as_str()).unwrap_or("queued").to_string();
        Ok((id, status))
    }

    /// GET /v1/transcriptions/{id} → raw status payload.
    pub async fn get_transcription(&self, id: &str) -> ClientResult<Value> {
        let resp = self.http.get(self.url(&format!("/v1/transcriptions/{id}"))).bearer_auth(self.key.as_str()).send().await.map_err(|e| self.transport_err(e))?;
        let resp = self.check(resp).await?;
        resp.json::<Value>().await.map_err(|e| self.invalid_response_err("could not decode transcription response as JSON", e))
    }

    /// GET /v1/transcriptions/{id}/transcript → (parsed, raw). 409 if not completed.
    pub async fn get_transcript(&self, id: &str) -> ClientResult<(Transcript, Value)> {
        let resp = self.http.get(self.url(&format!("/v1/transcriptions/{id}/transcript"))).bearer_auth(self.key.as_str()).send().await.map_err(|e| self.transport_err(e))?;
        let resp = self.check(resp).await?;
        let raw: Value = resp.json().await.map_err(|e| self.invalid_response_err("could not decode transcript response as JSON", e))?;
        let parsed: Transcript = serde_json::from_value(raw.clone())
            .map_err(|e| ClientError::InvalidResponse(redact(&format!("could not parse transcript: {e}"), &self.key)))?;
        Ok((parsed, raw))
    }

    pub async fn delete_transcription(&self, id: &str) -> ClientResult<()> {
        self.delete(&format!("/v1/transcriptions/{id}")).await
    }

    pub async fn delete_file(&self, id: &str) -> ClientResult<()> {
        self.delete(&format!("/v1/files/{id}")).await
    }

    async fn delete(&self, path: &str) -> ClientResult<()> {
        let resp = self.http.delete(self.url(path)).bearer_auth(self.key.as_str()).send().await.map_err(|e| self.transport_err(e))?;
        if resp.status().as_u16() == 404 {
            return Ok(()); // already gone; cleanup is idempotent
        }
        self.check(resp).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::ApiKey;

    fn test_key() -> ApiKey { ApiKey::validate("fake-token-1234").unwrap() }

    #[test]
    fn parses_transcript_fixture() {
        let raw: Value = serde_json::json!({
            "id": "tr_123",
            "text": "Hello world.",
            "tokens": [
                {"text": "Hello", "start_ms": 0, "end_ms": 100},
                {"text": " world.", "start_ms": 100, "end_ms": 300}
            ]
        });
        let t: Transcript = serde_json::from_value(raw).unwrap();
        assert_eq!(t.id, "tr_123");
        assert_eq!(t.text, "Hello world.");
        assert_eq!(t.tokens.len(), 2);
    }

    #[test]
    fn transcript_without_text_is_rejected() {
        let raw: Value = serde_json::json!({"id": "tr_123", "tokens": []});
        assert!(serde_json::from_value::<Transcript>(raw).is_err());
    }

    #[test]
    fn parses_error_fixture_and_surfaces_type_and_request_id() {
        let body = r#"{"status_code":401,"error_type":"invalid_api_key","message":"Invalid API key","request_id":"req_abc123"}"#;
        let e = parse_api_error(401, body, &test_key());
        assert_eq!(e.http_status, 401);
        assert_eq!(e.status_code, Some(401));
        assert_eq!(e.error_type, "invalid_api_key");
        assert_eq!(e.message, "Invalid API key");
        assert_eq!(e.request_id.as_deref(), Some("req_abc123"));
        let s = e.to_string();
        assert!(s.contains("invalid_api_key") && s.contains("req_abc123"), "{s}");
    }

    #[test]
    fn parses_error_with_validation_errors() {
        let body = r#"{"status_code":400,"error_type":"validation_error","message":"Bad request","validation_errors":{"model":["required"]},"request_id":"req_v1"}"#;
        let e = parse_api_error(400, body, &test_key());
        assert_eq!(e.error_type, "validation_error");
        assert!(e.validation_errors.is_some());
        assert!(e.to_string().contains("req_v1"));
    }

    #[test]
    fn error_text_is_redacted() {
        let body = r#"{"status_code":401,"error_type":"invalid_api_key","message":"key fake-token-1234 rejected","request_id":"req_r"}"#;
        let e = parse_api_error(401, body, &test_key());
        assert!(!e.to_string().contains("fake-token-1234"), "{}", e);
        assert!(!format!("{e:?}").contains("fake-token-1234"));
    }

    #[test]
    fn non_json_error_body_falls_back() {
        let e = parse_api_error(502, "Bad Gateway", &test_key());
        assert_eq!(e.http_status, 502);
        assert_eq!(e.error_type, "unknown_error");
        assert_eq!(e.message, "Bad Gateway");
    }

    /// Live probe, only with a real key in the environment:
    /// `SONIOX_API_KEY=... cargo test -- --ignored live`
    /// With no key set it returns immediately without any network call.
    #[tokio::test]
    #[ignore = "live Soniox API test; requires SONIOX_API_KEY"]
    async fn live_models_probe() {
        let Ok(raw) = std::env::var("SONIOX_API_KEY") else { return };
        let Ok(key) = ApiKey::validate(&raw) else { return };
        let client = SonioxClient::new(key, Region::Us).unwrap();
        let out = client.list_models().await;
        // Either success, or a well-formed API error — never a panic/leak.
        if let Err(ClientError::Api(e)) = &out {
            assert!(!e.to_string().contains(&raw));
        }
        assert!(out.is_ok() || matches!(out, Err(ClientError::Api(_))));
    }
}