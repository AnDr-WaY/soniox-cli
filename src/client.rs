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
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub tokens: Vec<Value>,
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

pub struct SonioxClient {
    http: reqwest::Client,
    base: String,
    key: ApiKey,
}

impl SonioxClient {
    pub fn new(key: ApiKey, region: Region) -> ClientResult<Self> {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(30))
            .build()
            .map_err(|e| ClientError::Transport(redact(&e.to_string(), &key)))?;
        Ok(Self { http, base: region.base_url().to_string(), key })
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base, path)
    }

    fn transport_err(&self, e: reqwest::Error) -> ClientError {
        ClientError::Transport(redact(&e.to_string(), &self.key))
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
        resp.json::<Value>().await.map_err(|e| self.transport_err(e))
    }

    /// POST /v1/files (multipart, part `file`) → file id.
    pub async fn upload_file(&self, path: &Path) -> ClientResult<String> {
        let file_part = reqwest::multipart::Part::file(path).await
            .map_err(|e| ClientError::Transport(redact(&format!("could not open upload file {}: {e}", path.display()), &self.key)))?;
        let form = reqwest::multipart::Form::new().part("file", file_part);
        let resp = self.http.post(self.url("/v1/files")).bearer_auth(self.key.as_str()).multipart(form).send().await.map_err(|e| self.transport_err(e))?;
        let resp = self.check(resp).await?;
        let v: Value = resp.json().await.map_err(|e| self.transport_err(e))?;
        v.get("id").and_then(|x| x.as_str()).map(|s| s.to_string())
            .ok_or_else(|| ClientError::InvalidResponse("upload response missing `id`".to_string()))
    }

    /// POST /v1/transcriptions → (id, status).
    pub async fn create_transcription(&self, body: &Value) -> ClientResult<(String, String)> {
        let resp = self.http.post(self.url("/v1/transcriptions")).bearer_auth(self.key.as_str()).json(body).send().await.map_err(|e| self.transport_err(e))?;
        let resp = self.check(resp).await?;
        let v: Value = resp.json().await.map_err(|e| self.transport_err(e))?;
        let id = v.get("id").and_then(|x| x.as_str()).map(|s| s.to_string())
            .ok_or_else(|| ClientError::InvalidResponse("create response missing `id`".to_string()))?;
        let status = v.get("status").and_then(|x| x.as_str()).unwrap_or("queued").to_string();
        Ok((id, status))
    }

    /// GET /v1/transcriptions/{id} → raw status payload.
    pub async fn get_transcription(&self, id: &str) -> ClientResult<Value> {
        let resp = self.http.get(self.url(&format!("/v1/transcriptions/{id}"))).bearer_auth(self.key.as_str()).send().await.map_err(|e| self.transport_err(e))?;
        let resp = self.check(resp).await?;
        resp.json::<Value>().await.map_err(|e| self.transport_err(e))
    }

    /// GET /v1/transcriptions/{id}/transcript → (parsed, raw). 409 if not completed.
    pub async fn get_transcript(&self, id: &str) -> ClientResult<(Transcript, Value)> {
        let resp = self.http.get(self.url(&format!("/v1/transcriptions/{id}/transcript"))).bearer_auth(self.key.as_str()).send().await.map_err(|e| self.transport_err(e))?;
        let resp = self.check(resp).await?;
        let raw: Value = resp.json().await.map_err(|e| self.transport_err(e))?;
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
    fn region_base_urls() {
        assert_eq!(Region::Us.base_url(), "https://api.soniox.com");
        assert_eq!(Region::Eu.base_url(), "https://api.eu.soniox.com");
        assert_eq!(Region::Jp.base_url(), "https://api.jp.soniox.com");
        assert_eq!(Region::In.base_url(), "https://api.in.soniox.com");
    }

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