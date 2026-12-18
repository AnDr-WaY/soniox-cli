//! File/URL transcription flow: upload (local files only) -> create ->
//! poll -> transcript -> cleanup (unless `--keep`).
//!
//! Cleanup deletes the transcription, then the uploaded file, only after a
//! terminal state (completed/error). On timeout nothing is deleted (deleting
//! the file early would fail the job); the ids are reported on stderr.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::client::{ClientError, SonioxClient, Transcript};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Translation {
    OneWay { target: String },
    TwoWay { a: String, b: String },
}

#[derive(Debug, Clone)]
pub struct TranscribeOptions {
    pub input: String,
    pub model: String,
    pub lang_hints: Vec<String>,
    pub lang_strict: bool,
    pub diarize: bool,
    pub lang_id: bool,
    pub translation: Option<Translation>,
    pub timeout_secs: u64,
    pub keep: bool,
}

#[allow(dead_code)]
pub struct TranscribeOutcome {
    pub transcript: Transcript,
    pub raw: Value,
    pub file_id: Option<String>,
    pub transcription_id: String,
}

#[derive(Debug, thiserror::Error)]
pub enum TranscribeError {
    #[error("{0}")]
    Client(#[from] ClientError),
    #[error("transcription {id} failed: {message}")]
    JobFailed { id: String, message: String },
    #[error("timed out after {timeout_secs}s waiting for transcription {id} (file_id: {file}); nothing was deleted — re-run with a larger --timeout, or clean up manually")]
    Timeout { id: String, file: String, timeout_secs: u64 },
}

pub type TranscribeResult<T> = Result<T, TranscribeError>;

pub fn is_url(s: &str) -> bool {
    s.get(..8).map(|p| p.eq_ignore_ascii_case("https://")).unwrap_or(false)
        || s.get(..7).map(|p| p.eq_ignore_ascii_case("http://")).unwrap_or(false)
}

/// Build the JobFailed message from a terminal (status=error) payload,
/// surfacing error_type / error_message when the server provides them.
pub fn job_failed_message(payload: &Value) -> String {
    let error_type = payload.get("error_type").and_then(|v| v.as_str()).filter(|s| !s.is_empty());
    let error_message = payload.get("error_message").and_then(|v| v.as_str()).filter(|s| !s.is_empty());
    match (error_type, error_message) {
        (Some(t), Some(m)) => format!("server reported status=error (error_type: {t}; error_message: {m})"),
        (Some(t), None) => format!("server reported status=error (error_type: {t})"),
        (None, Some(m)) => format!("server reported status=error (error_message: {m})"),
        (None, None) => "server reported status=error (see transcription payload)".to_string(),
    }
}

/// Build the POST /v1/transcriptions body. Exactly one of file_id/audio_url.
pub fn build_create_body(opts: &TranscribeOptions, file_id: Option<&str>) -> Value {
    let mut body = json!({ "model": opts.model });
    if let Some(fid) = file_id {
        body["file_id"] = json!(fid);
    } else {
        body["audio_url"] = json!(opts.input);
    }
    if !opts.lang_hints.is_empty() {
        body["language_hints"] = json!(opts.lang_hints);
    }
    if opts.lang_strict {
        body["language_hints_strict"] = json!(true);
    }
    if opts.diarize {
        body["enable_speaker_diarization"] = json!(true);
    }
    if opts.lang_id {
        body["enable_language_identification"] = json!(true);
    }
    if let Some(t) = &opts.translation {
        body["translation"] = match t {
            Translation::OneWay { target } => json!({ "type": "one_way", "target_language": target }),
            Translation::TwoWay { a, b } => json!({ "type": "two_way", "language_a": a, "language_b": b }),
        };
    }
    body
}

async fn cleanup(client: &SonioxClient, transcription_id: &str, file_id: Option<&str>, keep: bool) {
    if keep {
        eprintln!("[soniox] --keep: leaving transcription {transcription_id} and uploaded file on the server");
        return;
    }
    if let Err(e) = client.delete_transcription(transcription_id).await {
        eprintln!("[soniox] warning: could not delete transcription {transcription_id}: {e}");
    }
    if let Some(fid) = file_id {
        if let Err(e) = client.delete_file(fid).await {
            eprintln!("[soniox] warning: could not delete file {fid}: {e}");
        }
    }
}

#[allow(unused_assignments)] // terminal_payload initial None is overwritten on the terminal break
pub async fn run(client: &SonioxClient, opts: &TranscribeOptions) -> TranscribeResult<TranscribeOutcome> {
    let url_input = is_url(&opts.input);
    let file_id: Option<String> = if url_input {
        eprintln!("[soniox] transcribing URL {}", opts.input);
        None
    } else {
        eprintln!("[soniox] uploading {}", opts.input);
        let fid = client.upload_file(std::path::Path::new(&opts.input)).await?;
        eprintln!("[soniox] uploaded file {fid}");
        Some(fid)
    };

    let body = build_create_body(opts, file_id.as_deref());
    let (id, status) = match client.create_transcription(&body).await {
        Ok(pair) => pair,
        Err(e) => {
            // Create failed after upload: delete the orphaned uploaded file
            // best-effort (unless --keep), then return the original error.
            if let Some(fid) = &file_id {
                if opts.keep {
                    eprintln!("[soniox] --keep: leaving uploaded file {fid} on the server (transcription was not created)");
                } else if let Err(de) = client.delete_file(fid).await {
                    eprintln!("[soniox] warning: could not delete uploaded file {fid} after create failure: {de}");
                }
            }
            return Err(TranscribeError::Client(e));
        }
    };
    eprintln!("[soniox] transcription {id} created (status: {status})");

    let deadline = Instant::now() + Duration::from_secs(opts.timeout_secs);
    let mut interval = Duration::from_secs(2);
    let terminal_status: String;
    let mut terminal_payload: Option<Value> = None;
    loop {
        let payload = client.get_transcription(&id).await?;
        let st = payload.get("status").and_then(|v| v.as_str()).unwrap_or("").to_string();
        eprintln!("[soniox] transcription {id}: {st}");
        match st.as_str() {
            "completed" | "error" => {
                terminal_status = st;
                terminal_payload = Some(payload.clone());
                break;
            }
            _ => {
                if Instant::now() >= deadline {
                    return Err(TranscribeError::Timeout {
                        id: id.clone(),
                        file: file_id.clone().unwrap_or_else(|| "(url input; no file)".to_string()),
                        timeout_secs: opts.timeout_secs,
                    });
                }
                tokio::time::sleep(interval).await;
                let next_ms = (interval.as_millis() * 3 / 2).max(2000);
                interval = Duration::from_millis(u64::try_from(next_ms.min(10_000)).unwrap_or(10_000));
            }
        }
    }

    if terminal_status == "error" {
        // Cleanup is safe now (terminal state), even though no transcript exists.
        cleanup(client, &id, file_id.as_deref(), opts.keep).await;
        return Err(TranscribeError::JobFailed {
            id: id.clone(),
            message: job_failed_message(terminal_payload.as_ref().unwrap_or(&Value::Null)),
        });
    }

    let (transcript, raw) = match client.get_transcript(&id).await {
        Ok(v) => v,
        Err(e) => {
            // Transcript fetch failed after completion; deleting is still safe,
            // but keep artifacts if the user asked to keep them.
            cleanup(client, &id, file_id.as_deref(), opts.keep).await;
            return Err(TranscribeError::Client(e));
        }
    };
    cleanup(client, &id, file_id.as_deref(), opts.keep).await;
    Ok(TranscribeOutcome { transcript, raw, file_id, transcription_id: id })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_opts() -> TranscribeOptions {
        TranscribeOptions {
            input: "audio.mp3".to_string(),
            model: "stt-async-v6".to_string(),
            lang_hints: vec![],
            lang_strict: false,
            diarize: false,
            lang_id: false,
            translation: None,
            timeout_secs: 600,
            keep: false,
        }
    }

    #[test]
    fn create_body_file_id_exclusive_with_url() {
        let o = base_opts();
        let b = build_create_body(&o, Some("file_1"));
        assert_eq!(b["model"], "stt-async-v6");
        assert_eq!(b["file_id"], "file_1");
        assert!(b.get("audio_url").is_none());

        let mut o2 = base_opts();
        o2.input = "https://example.com/a.mp3".to_string();
        let b2 = build_create_body(&o2, None);
        assert_eq!(b2["audio_url"], "https://example.com/a.mp3");
        assert!(b2.get("file_id").is_none());
    }

    #[test]
    fn create_body_options_and_translation_shapes() {
        let mut o = base_opts();
        o.lang_hints = vec!["en".into(), "de".into()];
        o.lang_strict = true;
        o.diarize = true;
        o.lang_id = true;
        o.translation = Some(Translation::OneWay { target: "es".into() });
        let b = build_create_body(&o, Some("file_1"));
        assert_eq!(b["language_hints"], json!(["en", "de"]));
        assert_eq!(b["language_hints_strict"], true);
        assert_eq!(b["enable_speaker_diarization"], true);
        assert_eq!(b["enable_language_identification"], true);
        assert_eq!(b["translation"], json!({"type": "one_way", "target_language": "es"}));

        let mut o = base_opts();
        o.translation = Some(Translation::TwoWay { a: "en".into(), b: "fr".into() });
        let b = build_create_body(&o, Some("file_1"));
        assert_eq!(b["translation"], json!({"type": "two_way", "language_a": "en", "language_b": "fr"}));
    }

    #[test]
    fn defaults_omit_optional_fields() {
        let b = build_create_body(&base_opts(), Some("file_1"));
        assert!(b.get("language_hints").is_none());
        assert!(b.get("language_hints_strict").is_none());
        assert!(b.get("enable_speaker_diarization").is_none());
        assert!(b.get("enable_language_identification").is_none());
        assert!(b.get("translation").is_none());
    }

    #[test]
    fn url_detection() {
        assert!(is_url("https://example.com/x.mp3"));
        assert!(is_url("http://example.com/x.mp3"));
        assert!(!is_url("/tmp/x.mp3"));
        assert!(!is_url("audio.mp3"));
    }

    #[test]
    fn url_detection_case_insensitive_scheme() {
        assert!(is_url("HTTPS://example.com/x.mp3"));
        assert!(is_url("Http://example.com/x.mp3"));
        assert!(is_url("hTtPs://example.com/x.mp3"));
        assert!(!is_url("HTTPSx://example.com/x.mp3"));
        assert!(!is_url("https:/example.com/x.mp3"));
        // Non-ASCII prefix must not panic on slicing.
        assert!(!is_url("\u{00fc}https://example.com/x.mp3"));
    }

    #[test]
    fn job_failed_message_carries_error_type_and_message() {
        let payload = json!({"id": "tr_1", "status": "error", "error_type": "audio_decode_error", "error_message": "could not decode audio"});
        let msg = job_failed_message(&payload);
        assert!(msg.contains("audio_decode_error"), "{msg}");
        assert!(msg.contains("could not decode audio"), "{msg}");
        let e = TranscribeError::JobFailed { id: "tr_1".to_string(), message: msg };
        let rendered = e.to_string();
        assert!(rendered.contains("audio_decode_error") && rendered.contains("could not decode audio"), "{rendered}");
    }

    #[test]
    fn job_failed_message_fallbacks() {
        assert_eq!(
            job_failed_message(&json!({"status": "error"})),
            "server reported status=error (see transcription payload)"
        );
        let only_type = job_failed_message(&json!({"error_type": "quota_exceeded"}));
        assert!(only_type.contains("quota_exceeded"), "{only_type}");
        let only_msg = job_failed_message(&json!({"error_message": "boom"}));
        assert!(only_msg.contains("boom"), "{only_msg}");
    }
    // NOTE: create-failure cleanup (delete uploaded file when
    // create_transcription fails) needs a mock HTTP server to exercise
    // end-to-end and is left as an integration check; not unit-tested here.
}
