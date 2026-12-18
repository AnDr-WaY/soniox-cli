//! MCP server (`soniox mcp serve`): stdio transport, newline-delimited
//! JSON-RPC 2.0 (supported protocol versions 2024-11-05, 2025-03-26,
//! 2025-06-18; latest is negotiated by default). Stdout is protocol-only;
//! every log line goes to stderr, and the API key is never included in any
//! reply (auth status surfaces only the masked form).
//!
//! Tools: soniox_auth_status, soniox_models, soniox_transcribe_file,
//! soniox_transcribe_url. Tool-level failures are returned as results with
//! isError=true; protocol-level failures use standard JSON-RPC errors.

use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

use crate::auth::{resolve_auth_with, ResolveMode, ResolvedAuth, StorageSeams};
use crate::client::{ClientError, Region, SonioxClient};
use crate::transcribe::{self, TranscribeOptions, Translation};

pub const SERVER_NAME: &str = "soniox-cli";
/// Latest supported protocol version; echoed for unsupported/absent client
/// versions.
pub const PROTOCOL_VERSION: &str = "2025-06-18";
pub const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &["2024-11-05", "2025-03-26", "2025-06-18"];

const INSTRUCTIONS: &str = "Unofficial Soniox CLI MCP server (not affiliated with Soniox). \
Tools transcribe audio files/URLs with the Soniox async API using the API key \
already stored locally on this machine (env SONIOX_API_KEY > OS keychain > \
0600 config file) — never ask the user to paste a key into chat; check \
soniox_auth_status first and tell them to run `soniox auth login` if \
unauthenticated. soniox_transcribe_file/soniox_transcribe_url return the \
transcript text; server-side copies are deleted after completion unless \
keep=true. soniox_tts_voices lists built-in TTS voices (filter by accent); \
soniox_tts_speak generates speech audio to a local output_path file.";

fn region_from_code(s: &str) -> Option<Region> {
    match s {
        "us" => Some(Region::Us),
        "eu" => Some(Region::Eu),
        "jp" => Some(Region::Jp),
        "in" => Some(Region::In),
        _ => None,
    }
}

fn resolve_here(mode: ResolveMode) -> ResolvedAuth {
    let seams = StorageSeams::from_std_env();
    let (kc, cfg) = seams.backends();
    let kc_ref = kc.as_deref().map(|b| b as &dyn crate::auth::TokenStore);
    resolve_auth_with(&|k| std::env::var(k).ok(), kc_ref, cfg.as_ref(), mode)
}

fn auth_status_value(r: &ResolvedAuth) -> Value {
    let stored: Vec<Value> = r
        .stored
        .iter()
        .map(|s| json!({"backend": s.backend, "masked": s.masked}))
        .collect();
    json!({
        "authenticated": r.key.is_some(),
        "source": r.source.map(|s| s.as_str()),
        "masked": r.key.as_ref().map(|k| k.masked()),
        "env_override": r.env_override,
        "stored": stored,
        "warnings": r.warnings,
    })
}

fn transcribe_schema(input_name: &str, input_desc: &str) -> Value {
    json!({
        "type": "object",
        "properties": {
            input_name: {"type": "string", "description": input_desc},
            "model": {"type": "string", "default": "stt-async-v6"},
            "language_hints": {"type": "array", "items": {"type": "string"}, "description": "Spoken-language hints, e.g. [\"en\", \"de\"]."},
            "language_strict": {"type": "boolean", "default": false},
            "diarize": {"type": "boolean", "default": false, "description": "Enable speaker diarization."},
            "enable_language_identification": {"type": "boolean", "default": false},
            "translate_to": {"type": "string", "description": "One-way translation target language code. Mutually exclusive with translate_two_way."},
            "translate_two_way": {"type": "string", "description": "Two-way translation as A,B, e.g. en,fr. Mutually exclusive with translate_to."},
            "timeout_secs": {"type": "integer", "minimum": 1, "default": 600},
            "keep": {"type": "boolean", "default": false, "description": "Keep server-side upload/transcription instead of deleting after completion."},
            "include_raw_tokens": {"type": "boolean", "default": false, "description": "Include the raw transcript JSON (per-token timings/confidences) in the result."},
            "region": {"type": "string", "enum": ["us", "eu", "jp", "in"], "default": "us"}
        },
        "required": [input_name],
        "additionalProperties": false
    })
}

pub fn tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "soniox_auth_status",
            "title": "Soniox auth status",
            "description": "Report whether a Soniox API key is available locally (env var, OS keychain, or 0600 config file), which source wins, and the masked key (last 4 chars only — never the full key). Local-only check, no network. Note: when SONIOX_API_KEY is unset this may trigger a macOS Keychain prompt.",
            "inputSchema": {"type": "object", "properties": {"no_prompt": {"type": "boolean", "default": false, "description": "Presence only, attributes-only Keychain peek: never reads the secret, never triggers a password prompt. Masked key only when sourced from env."}}, "additionalProperties": false},
            "annotations": {"readOnlyHint": true, "openWorldHint": false}
        }),
        json!({
            "name": "soniox_models",
            "title": "List Soniox models",
            "description": "GET /v1/models for the region (also validates the stored key; 401 = rejected — keys are region-bound, so a 401 may mean the region does not match the key's region). Default detail=summary returns a compact list (id, name, transcription_mode, language_count per model) — the raw response embeds every model's full language list and is large. Use detail=full only when needed; filter/mode/lang/limit narrow the summary.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "region": {"type": "string", "enum": ["us", "eu", "jp", "in"], "default": "us"},
                    "detail": {"type": "string", "enum": ["summary", "full"], "default": "summary"},
                    "filter": {"type": "string", "description": "Case-insensitive substring match on model id + name."},
                    "mode": {"type": "string", "description": "Exact transcription_mode: async or real_time."},
                    "lang": {"type": "string", "description": "Language code the model must support, e.g. en."},
                    "limit": {"type": "integer", "minimum": 1}
                },
                "additionalProperties": false
            },
            "annotations": {"readOnlyHint": true, "openWorldHint": true}
        }),
        json!({
            "name": "soniox_transcribe_file",
            "title": "Transcribe a local audio file",
            "description": "Transcribe a local audio file via the Soniox async API (upload, create, poll, fetch transcript). Returns the transcript text. Server-side copies are deleted after completion unless keep=true.",
            "inputSchema": transcribe_schema("path", "Absolute or relative path to a local audio file on this machine."),
            "annotations": {"readOnlyHint": false, "destructiveHint": false, "openWorldHint": true}
        }),
        json!({
            "name": "soniox_transcribe_url",
            "title": "Transcribe an audio URL",
            "description": "Transcribe a public http(s) audio URL via the Soniox async API (create, poll, fetch transcript). Returns the transcript text. The transcription is deleted after completion unless keep=true.",
            "inputSchema": transcribe_schema("url", "Public http(s) URL of the audio file."),
            "annotations": {"readOnlyHint": false, "destructiveHint": false, "openWorldHint": true}
        }),
        json!({
            "name": "soniox_tts_voices",
            "title": "List TTS voices",
            "description": "List built-in Soniox TTS voices for a model, optionally filtered by accent/gender/age. Default detail=summary returns id/accent/gender/age plus a short description per voice.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "model": {"type": "string", "default": "tts-rt-v1"},
                    "accent": {"type": "string", "description": "e.g. japanese, ukrainian, american"},
                    "gender": {"type": "string", "enum": ["male", "female", "neutral"]},
                    "age": {"type": "string", "enum": ["young", "middle_aged", "old"]},
                    "limit": {"type": "integer", "minimum": 1},
                    "cursor": {"type": "string", "description": "Pagination cursor from a previous response's next_page_cursor."},
                    "detail": {"type": "string", "enum": ["summary", "full"], "default": "summary"},
                    "region": {"type": "string", "enum": ["us", "eu", "jp", "in"], "default": "us"}
                },
                "additionalProperties": false
            },
            "annotations": {"readOnlyHint": true, "openWorldHint": true}
        }),
        json!({
            "name": "soniox_tts_speak",
            "title": "Generate speech audio",
            "description": "Generate speech from text with a built-in TTS voice (POST /tts) and write the audio to output_path on this machine (overwrites). Returns file metadata JSON, not the audio itself.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "text": {"type": "string"},
                    "voice": {"type": "string", "description": "Voice name/id from soniox_tts_voices, e.g. Adrian."},
                    "output_path": {"type": "string", "description": "Local file path to write audio to. Parent directory must exist."},
                    "language": {"type": "string", "default": "en"},
                    "model": {"type": "string", "default": "tts-rt-v1"},
                    "audio_format": {"type": "string", "default": "wav"},
                    "speed": {"type": "number", "description": "Speaking rate 0.7-1.3."},
                    "region": {"type": "string", "enum": ["us", "eu", "jp", "in"], "default": "us"}
                },
                "required": ["text", "voice", "output_path"],
                "additionalProperties": false
            },
            "annotations": {"readOnlyHint": false, "destructiveHint": true, "openWorldHint": true}
        }),
    ]
}

fn tool_schema(name: &str) -> Option<Value> {
    tool_definitions()
        .into_iter()
        .find(|t| t.get("name").and_then(|v| v.as_str()) == Some(name))
        .and_then(|t| t.get("inputSchema").cloned())
}

fn ok_result(v: Value) -> Value {
    json!({
        "content": [{"type": "text", "text": v.to_string()}],
        "structuredContent": v,
        "isError": false
    })
}

/// Transcribe variant: plain transcript text (plus the transcription id
/// line) as the text content; `structured` stays the JSON object.
fn transcribe_ok_result(text: &str, transcription_id: &str, structured: Value) -> Value {
    json!({
        "content": [{"type": "text", "text": format!("{text}\n[transcription_id: {transcription_id}]")}],
        "structuredContent": structured,
        "isError": false
    })
}

fn err_result(msg: &str) -> Value {
    json!({
        "content": [{"type": "text", "text": msg}],
        "isError": true
    })
}

/// Strictly validate tool arguments against the tool's input schema before
/// any I/O: unknown keys (additionalProperties:false), scalar types,
/// integer minimum, array-of-strings, and enum membership. Every error
/// names the offending key. Required-ness is deliberately not enforced
/// here (missing required args stay tool-level isError results).
fn validate_args(schema: &Value, args: &Value) -> Result<(), String> {
    let Some(obj) = args.as_object() else {
        return Err("invalid argument \"arguments\": expected object".to_string());
    };
    let properties = schema.get("properties").and_then(|v| v.as_object());
    let additional = schema
        .get("additionalProperties")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    for (key, value) in obj {
        let prop = match properties.and_then(|p| p.get(key)) {
            Some(p) => p,
            None => {
                if !additional {
                    return Err(format!("unknown argument \"{key}\""));
                }
                continue;
            }
        };
        if let Some(expected) = prop.get("enum").and_then(|v| v.as_array()) {
            if !expected.contains(value) {
                let allowed: Vec<String> = expected.iter().map(|v| v.to_string()).collect();
                return Err(format!(
                    "invalid argument \"{key}\": value {value} is not one of [{}]",
                    allowed.join(", ")
                ));
            }
            continue;
        }
        match prop.get("type").and_then(|v| v.as_str()) {
            Some("string") => {
                if !value.is_string() {
                    return Err(format!("invalid argument \"{key}\": expected string"));
                }
            }
            Some("boolean") => {
                if !value.is_boolean() {
                    return Err(format!("invalid argument \"{key}\": expected boolean"));
                }
            }
            Some("integer") => {
                let is_int = value
                    .as_number()
                    .is_some_and(|n| n.is_i64() || n.is_u64());
                if !is_int {
                    return Err(format!("invalid argument \"{key}\": expected integer"));
                }
                if let Some(minimum) = prop.get("minimum").and_then(|v| v.as_i64()) {
                    let n = value
                        .as_i64()
                        .or_else(|| value.as_u64().and_then(|u| i64::try_from(u).ok()))
                        .unwrap_or(i64::MIN);
                    if n < minimum {
                        return Err(format!(
                            "invalid argument \"{key}\": must be an integer >= {minimum}"
                        ));
                    }
                }
            }
            Some("array") => {
                let Some(items) = value.as_array() else {
                    return Err(format!("invalid argument \"{key}\": expected array"));
                };
                let item_type = prop
                    .get("items")
                    .and_then(|v| v.get("type"))
                    .and_then(|v| v.as_str());
                if item_type == Some("string") && items.iter().any(|i| !i.is_string()) {
                    return Err(format!(
                        "invalid argument \"{key}\": expected array of strings"
                    ));
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn translation_from_args(args: &Value) -> Result<Option<Translation>, String> {
    let to = args.get("translate_to").and_then(|v| v.as_str());
    let two = args.get("translate_two_way").and_then(|v| v.as_str());
    match (to, two) {
        (Some(t), None) => {
            if t.trim().is_empty() {
                Err("--translate-to requires a language code".to_string())
            } else {
                Ok(Some(Translation::OneWay { target: t.to_string() }))
            }
        }
        (None, Some(pair)) => {
            let parts: Vec<&str> = pair.split(',').collect();
            if parts.len() != 2 || parts.iter().any(|p| p.trim().is_empty()) {
                Err("--translate-two-way expects exactly two codes as A,B (e.g. en,fr)".to_string())
            } else {
                Ok(Some(Translation::TwoWay {
                    a: parts[0].trim().to_string(),
                    b: parts[1].trim().to_string(),
                }))
            }
        }
        (None, None) => Ok(None),
        (Some(_), Some(_)) => Err("--translate-to and --translate-two-way are mutually exclusive".to_string()),
    }
}

fn opts_from_args(
    input: String,
    args: &Value,
    default_region: Region,
) -> Result<(Region, TranscribeOptions), String> {
    let region = match args.get("region") {
        None => default_region,
        Some(v) => match v.as_str().and_then(region_from_code) {
            Some(r) => r,
            None => return Err(format!("invalid region {v}; expected us, eu, jp, or in")),
        },
    };
    let timeout_secs = match args.get("timeout_secs") {
        None => 600,
        Some(v) => match v.as_u64() {
            Some(n) if n >= 1 => n,
            _ => return Err("timeout_secs must be an integer >= 1".to_string()),
        },
    };
    let lang_hints = match args.get("language_hints") {
        None => Vec::new(),
        Some(Value::Array(items)) => {
            let mut out = Vec::new();
            for it in items {
                match it.as_str() {
                    Some(s) => out.push(s.to_string()),
                    None => return Err("language_hints must be an array of strings".to_string()),
                }
            }
            out
        }
        Some(_) => return Err("language_hints must be an array of strings".to_string()),
    };
    Ok((
        region,
        TranscribeOptions {
            input,
            model: args
                .get("model")
                .and_then(|v| v.as_str())
                .unwrap_or("stt-async-v6")
                .to_string(),
            lang_hints,
            lang_strict: args.get("language_strict").and_then(|v| v.as_bool()).unwrap_or(false),
            diarize: args.get("diarize").and_then(|v| v.as_bool()).unwrap_or(false),
            lang_id: args
                .get("enable_language_identification")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            translation: translation_from_args(args)?,
            timeout_secs,
            keep: args.get("keep").and_then(|v| v.as_bool()).unwrap_or(false),
        },
    ))
}

async fn call_tool(name: &str, args: &Value, default_region: Region) -> Value {
    match name {
        "soniox_auth_status" => {
            if args.get("no_prompt").and_then(|v| v.as_bool()).unwrap_or(false) {
                let seams = StorageSeams::from_std_env();
                let (kc, cfg) = seams.backends();
                let kc_ref = kc.as_deref().map(|b| b as &dyn crate::auth::TokenStore);
                let p = crate::auth::peek_auth(&|k| std::env::var(k).ok(), kc_ref, cfg.as_ref());
                let stored: Vec<Value> = p.stored.iter().map(|s| json!({"backend": s.backend, "masked": s.masked})).collect();
                ok_result(json!({
                    "authenticated": p.present,
                    "source": p.source.map(|s| s.as_str()),
                    "masked": p.masked,
                    "env_override": p.env_override,
                    "stored": stored,
                    "warnings": p.warnings,
                    "no_prompt": true
                }))
            } else {
                ok_result(auth_status_value(&resolve_here(ResolveMode::Full)))
            }
        }
        "soniox_models" => {
            let region = match args.get("region") {
                None => default_region,
                Some(v) => match v.as_str().and_then(region_from_code) {
                    Some(r) => r,
                    None => return err_result(&format!("invalid region {v}; expected us, eu, jp, or in")),
                },
            };
            let r = resolve_here(ResolveMode::Operational);
            let Some(key) = r.key else {
                return err_result("not authenticated — run `soniox auth login` or set SONIOX_API_KEY");
            };
            let client = match SonioxClient::new(key, region) {
                Ok(c) => c,
                Err(e) => return err_result(&e.to_string()),
            };
            let detail_full = matches!(args.get("detail").and_then(|v| v.as_str()), Some("full"));
            match client.list_models().await {
                Ok(v) => {
                    if detail_full {
                        ok_result(v)
                    } else {
                        let limit = match args.get("limit") {
                            None => None,
                            Some(x) => match x.as_u64() {
                                Some(n) if n >= 1 => Some(n as usize),
                                _ => return err_result("limit must be an integer >= 1"),
                            },
                        };
                        let filter = crate::client::ModelFilter {
                            text: args.get("filter").and_then(|x| x.as_str()).map(|s| s.to_string()),
                            mode: args.get("mode").and_then(|x| x.as_str()).map(|s| s.to_string()),
                            lang: args.get("lang").and_then(|x| x.as_str()).map(|s| s.to_string()),
                            limit,
                        };
                        ok_result(crate::client::summarize_models(&v, region.code(), &filter))
                    }
                }
                Err(ClientError::Api(e)) if e.http_status == 401 => {
                    err_result("API key rejected; keys are region-bound — check region; run `soniox auth login`")
                }
                Err(e) => err_result(&e.to_string()),
            }
        }
        "soniox_transcribe_file" | "soniox_transcribe_url" => {
            let is_file = name == "soniox_transcribe_file";
            let field = if is_file { "path" } else { "url" };
            let input = match args.get(field).and_then(|v| v.as_str()) {
                Some(s) if !s.trim().is_empty() => s.to_string(),
                _ => return err_result(&format!("missing or empty required argument: {field}")),
            };
            if is_file && !std::path::Path::new(&input).is_file() {
                return err_result(&format!("input file not found: {input}"));
            }
            if !is_file && !transcribe::is_url(&input) {
                return err_result(&format!("url must start with http:// or https://: {input}"));
            }
            let (region, opts) = match opts_from_args(input, args, default_region) {
                Ok(pair) => pair,
                Err(e) => return err_result(&e),
            };
            let r = resolve_here(ResolveMode::Operational);
            let Some(key) = r.key else {
                return err_result("not authenticated — run `soniox auth login` or set SONIOX_API_KEY");
            };
            let client = match SonioxClient::new(key, region) {
                Ok(c) => c,
                Err(e) => return err_result(&e.to_string()),
            };
            match transcribe::run(&client, &opts).await {
                Ok(outcome) => {
                    let text = outcome.transcript.text.clone();
                    let transcription_id = outcome.transcription_id.clone();
                    let mut out = json!({
                        "text": outcome.transcript.text,
                        "transcription_id": outcome.transcription_id,
                        "file_id": outcome.file_id,
                        "kept_on_server": opts.keep,
                    });
                    if args.get("include_raw_tokens").and_then(|v| v.as_bool()).unwrap_or(false) {
                        out["raw"] = outcome.raw;
                    }
                    transcribe_ok_result(&text, &transcription_id, out)
                }
                Err(e) => err_result(&e.to_string()),
            }
        }
        "soniox_tts_voices" => {
            let region = match args.get("region") {
                None => default_region,
                Some(v) => match v.as_str().and_then(region_from_code) {
                    Some(r) => r,
                    None => return err_result(&format!("invalid region {v}; expected us, eu, jp, or in")),
                },
            };
            let limit = match args.get("limit") {
                None => None,
                Some(x) => match x.as_u64() {
                    Some(n) if n >= 1 => Some(n as u32),
                    _ => return err_result("limit must be an integer >= 1"),
                },
            };
            let model = args.get("model").and_then(|v| v.as_str()).unwrap_or("tts-rt-v1");
            let r = resolve_here(ResolveMode::Operational);
            let Some(key) = r.key else {
                return err_result("not authenticated — run `soniox auth login` or set SONIOX_API_KEY");
            };
            let client = match SonioxClient::new(key, region) {
                Ok(c) => c,
                Err(e) => return err_result(&e.to_string()),
            };
            let accent = args.get("accent").and_then(|v| v.as_str());
            let gender = args.get("gender").and_then(|v| v.as_str());
            let age = args.get("age").and_then(|v| v.as_str());
            match client.list_shared_voices(model, accent, gender, age, limit, args.get("cursor").and_then(|v| v.as_str())).await {
                Ok(v) => {
                    let full = matches!(args.get("detail").and_then(|v| v.as_str()), Some("full"));
                    ok_result(crate::client::summarize_voices(&v, full))
                }
                Err(ClientError::Api(e)) if e.http_status == 401 => {
                    err_result("API key rejected; keys are region-bound — check region, or run `soniox auth login`")
                }
                Err(e) => err_result(&e.to_string()),
            }
        }
        "soniox_tts_speak" => {
            let text = match args.get("text").and_then(|v| v.as_str()) {
                Some(s) if !s.trim().is_empty() => s.to_string(),
                _ => return err_result("missing or empty required argument: text"),
            };
            if text.chars().count() > 5000 {
                return err_result("text exceeds the 5000 character API limit");
            }
            let voice = match args.get("voice").and_then(|v| v.as_str()) {
                Some(s) if !s.trim().is_empty() => s.to_string(),
                _ => return err_result("missing or empty required argument: voice"),
            };
            let output_path = match args.get("output_path").and_then(|v| v.as_str()) {
                Some(s) if !s.trim().is_empty() => s.to_string(),
                _ => return err_result("missing or empty required argument: output_path"),
            };
            let out_path = std::path::Path::new(&output_path);
            if let Some(parent) = out_path.parent() {
                if !parent.as_os_str().is_empty() && !parent.is_dir() {
                    return err_result(&format!("output directory does not exist: {}", parent.display()));
                }
            }
            let speed = match args.get("speed") {
                None => None,
                Some(v) => match v.as_f64() {
                    Some(s) if (0.7..=1.3).contains(&s) => Some(s),
                    _ => return err_result("speed must be a number between 0.7 and 1.3"),
                },
            };
            let region = match args.get("region") {
                None => default_region,
                Some(v) => match v.as_str().and_then(region_from_code) {
                    Some(r) => r,
                    None => return err_result(&format!("invalid region {v}; expected us, eu, jp, or in")),
                },
            };
            let lang = args.get("language").and_then(|v| v.as_str()).unwrap_or("en");
            let model = args.get("model").and_then(|v| v.as_str()).unwrap_or("tts-rt-v1");
            let format = args.get("audio_format").and_then(|v| v.as_str()).unwrap_or("wav");
            let r = resolve_here(ResolveMode::Operational);
            let Some(key) = r.key else {
                return err_result("not authenticated — run `soniox auth login` or set SONIOX_API_KEY");
            };
            let client = match SonioxClient::new(key, region) {
                Ok(c) => c,
                Err(e) => return err_result(&e.to_string()),
            };
            let body = crate::client::build_tts_body(&text, model, lang, &voice, format, speed, None);
            match client.generate_speech(&body).await {
                Ok(bytes) => match std::fs::write(out_path, &bytes) {
                    Ok(()) => ok_result(json!({
                        "path": output_path,
                        "bytes": bytes.len(),
                        "voice": voice,
                        "language": lang,
                        "model": model,
                        "audio_format": format,
                        "text_preview": text.chars().take(120).collect::<String>(),
                    })),
                    Err(e) => err_result(&format!("could not write {output_path}: {e}")),
                },
                Err(ClientError::Api(e)) if e.http_status == 401 => {
                    err_result("API key rejected; keys are region-bound — check region, or run `soniox auth login`")
                }
                Err(e) => err_result(&e.to_string()),
            }
        }
        other => err_result(&format!("unknown tool: {other}")),
    }
}

fn error_response(id: Value, code: i64, message: String) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

/// Handle one JSON-RPC request. Returns None for notifications (requests
/// without an id and with a method), which require no reply. Invalid
/// framing (non-object, batch array, missing method, wrong jsonrpc
/// version) returns a -32600 error with the request id if present, else
/// null.
pub async fn handle(req: &Value, default_region: Region) -> Option<Value> {
    if req.is_array() {
        return Some(error_response(
            Value::Null,
            -32600,
            "invalid request: batch arrays are not supported".to_string(),
        ));
    }
    let Some(obj) = req.as_object() else {
        return Some(error_response(
            Value::Null,
            -32600,
            "invalid request: expected a JSON object".to_string(),
        ));
    };
    let id = obj.get("id").cloned().unwrap_or(Value::Null);
    let has_id = obj.contains_key("id");
    if obj.get("jsonrpc").and_then(|v| v.as_str()) != Some("2.0") {
        return Some(error_response(
            id,
            -32600,
            "invalid request: jsonrpc must be \"2.0\"".to_string(),
        ));
    }
    let Some(method) = obj.get("method").and_then(|m| m.as_str()).map(str::to_string) else {
        return Some(error_response(
            id,
            -32600,
            "invalid request: missing method".to_string(),
        ));
    };
    if !has_id {
        return None;
    }
    let params = obj.get("params").cloned().unwrap_or_else(|| json!({}));
    let result: Result<Value, (i64, String)> = match method.as_str() {
        "initialize" => {
            let client_version = params.get("protocolVersion").and_then(|v| v.as_str());
            let version = match client_version {
                Some(v) if SUPPORTED_PROTOCOL_VERSIONS.contains(&v) => v,
                _ => PROTOCOL_VERSION,
            };
            Ok(json!({
                "protocolVersion": version,
                "capabilities": {"tools": {"listChanged": false}},
                "serverInfo": {"name": SERVER_NAME, "version": env!("CARGO_PKG_VERSION")},
                "instructions": INSTRUCTIONS
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": tool_definitions()})),
        "tools/call" => {
            let name = params
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            if name.is_empty() {
                Err((-32602, "missing tool name in params".to_string()))
            } else if let Some(schema) = tool_schema(&name) {
                match validate_args(&schema, &args) {
                    Ok(()) => Ok(call_tool(&name, &args, default_region).await),
                    Err(msg) => Err((-32602, msg)),
                }
            } else {
                Err((-32602, format!("unknown tool: {name}")))
            }
        }
        _ => Err((-32601, format!("method not found: {method}"))),
    };
    Some(match result {
        Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
        Err((code, message)) => error_response(id, code, message),
    })
}

/// If `req` is a tools/call carrying `params._meta.progressToken`, spawn a
/// heartbeat emitting notifications/progress every ~5s until aborted (the
/// caller aborts it when the call finishes). This resets client timeouts
/// on long transcriptions.
fn spawn_progress_heartbeat(
    req: &Value,
    tx: mpsc::Sender<Value>,
) -> Option<tokio::task::JoinHandle<()>> {
    if req.get("method").and_then(|v| v.as_str()) != Some("tools/call") {
        return None;
    }
    let params = req.get("params")?;
    let token = params.get("_meta")?.get("progressToken")?;
    if token.is_null() {
        return None;
    }
    let token = token.clone();
    let tool = params
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("tool")
        .to_string();
    Some(tokio::spawn(async move {
        let mut progress: i64 = 0;
        loop {
            tokio::time::sleep(Duration::from_secs(5)).await;
            progress += 1;
            let notif = json!({
                "jsonrpc": "2.0",
                "method": "notifications/progress",
                "params": {
                    "progressToken": token,
                    "progress": progress,
                    "message": format!("{tool} still running"),
                }
            });
            if tx.send(notif).await.is_err() {
                break;
            }
        }
    }))
}

/// Serve on stdio until stdin closes. Returns a process exit code.
/// Each request runs in its own task; all outbound messages funnel through
/// one mpsc channel to a single stdout writer task, so concurrent replies
/// never interleave on the wire.
pub async fn serve(default_region: Region) -> i32 {
    // MCP must never block on a GUI keychain dialog.
    if std::env::var_os("SONIOX_KEYCHAIN_PROMPT").is_none() {
        // SAFETY: set once at startup, before any worker task reads the env.
        unsafe {
            std::env::set_var("SONIOX_KEYCHAIN_PROMPT", "deny");
        }
    }
    eprintln!("[soniox-mcp] serving on stdio (default region {})", default_region.code());
    let (tx, mut rx) = mpsc::channel::<Value>(64);
    let writer = tokio::spawn(async move {
        let mut out = tokio::io::stdout();
        while let Some(resp) = rx.recv().await {
            if out.write_all(format!("{resp}\n").as_bytes()).await.is_err() {
                break;
            }
            let _ = out.flush().await;
        }
    });
    let stdin = tokio::io::stdin();
    let mut lines = BufReader::new(stdin).lines();
    loop {
        let line = match lines.next_line().await {
            Ok(Some(line)) => line,
            Ok(None) => break,
            Err(e) => {
                eprintln!("[soniox-mcp] stdin read error: {e}");
                continue;
            }
        };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("[soniox-mcp] line decode error: {e}");
                let resp = error_response(
                    Value::Null,
                    -32700,
                    format!("parse error: {e}"),
                );
                if tx.send(resp).await.is_err() {
                    break;
                }
                continue;
            }
        };
        let tx_req = tx.clone();
        tokio::spawn(async move {
            let heartbeat = spawn_progress_heartbeat(&req, tx_req.clone());
            let resp = handle(&req, default_region).await;
            if let Some(h) = heartbeat {
                h.abort();
            }
            if let Some(resp) = resp {
                let _ = tx_req.send(resp).await;
            }
        });
    }
    drop(tx);
    let _ = writer.await;
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn initialize_echoes_protocol_and_advertises_tools() {
        let req = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": {"name": "t", "version": "0"}}});
        let resp = handle(&req, Region::Us).await.unwrap();
        assert_eq!(resp["result"]["protocolVersion"], "2024-11-05");
        assert_eq!(resp["result"]["serverInfo"]["name"], "soniox-cli");
        assert!(resp["result"]["instructions"].as_str().unwrap().contains("Unofficial"));
    }

    #[tokio::test]
    async fn initialize_unsupported_version_falls_back_to_ours() {
        for params in [json!({"protocolVersion": "1999-01-01"}), json!({})] {
            let req = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": params});
            let resp = handle(&req, Region::Us).await.unwrap();
            assert_eq!(resp["result"]["protocolVersion"], "2025-06-18");
        }
        for supported in SUPPORTED_PROTOCOL_VERSIONS {
            let req = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": supported}});
            let resp = handle(&req, Region::Us).await.unwrap();
            assert_eq!(resp["result"]["protocolVersion"], *supported);
        }
    }

    #[tokio::test]
    async fn tools_list_has_four_tools_with_schemas() {
        let req = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}});
        let resp = handle(&req, Region::Us).await.unwrap();
        let tools = resp["result"]["tools"].as_array().unwrap();
        let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["soniox_auth_status", "soniox_models", "soniox_transcribe_file", "soniox_transcribe_url", "soniox_tts_voices", "soniox_tts_speak"]);
        for t in tools {
            assert!(t["inputSchema"].is_object(), "schema missing for {}", t["name"]);
        }
        let file_tool = &tools[2];
        assert_eq!(file_tool["inputSchema"]["required"], json!(["path"]));
    }

    #[tokio::test]
    async fn notifications_get_no_reply_and_unknown_method_errors() {
        let notif = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
        assert!(handle(&notif, Region::Us).await.is_none());
        let req = json!({"jsonrpc": "2.0", "id": 9, "method": "bogus/method", "params": {}});
        let resp = handle(&req, Region::Us).await.unwrap();
        assert_eq!(resp["error"]["code"], -32601);
    }

    #[tokio::test]
    async fn transcribe_file_without_path_is_tool_error() {
        let req = json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "soniox_transcribe_file", "arguments": {}}});
        let resp = handle(&req, Region::Us).await.unwrap();
        assert_eq!(resp["result"]["isError"], true);
        assert!(resp["result"]["content"][0]["text"].as_str().unwrap().contains("path"));
    }

    #[tokio::test]
    async fn unknown_tool_is_jsonrpc_error_not_tool_error() {
        let req = json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "nope", "arguments": {}}});
        let resp = handle(&req, Region::Us).await.unwrap();
        assert_eq!(resp["error"]["code"], -32602);
        assert!(resp["error"]["message"].as_str().unwrap().contains("unknown tool: nope"));
        assert!(resp.get("result").is_none());
    }

    #[tokio::test]
    async fn invalid_args_are_rejected_before_io() {
        // (tool, arguments, offending key named in the error message)
        let cases: Vec<(&str, Value, &str)> = vec![
            ("soniox_models", json!({"bogus": 1}), "bogus"),
            ("soniox_models", json!({"limit": "five"}), "limit"),
            ("soniox_models", json!({"limit": 0}), "limit"),
            ("soniox_models", json!({"region": "xx"}), "region"),
            ("soniox_models", json!({"detail": "verbose"}), "detail"),
            ("soniox_transcribe_url", json!({"url": "https://example.com/a.mp3", "language_hints": ["en", 42]}), "language_hints"),
            ("soniox_transcribe_url", json!({"url": "https://example.com/a.mp3", "diarize": "yes"}), "diarize"),
            ("soniox_transcribe_url", json!({"url": "https://example.com/a.mp3", "timeout_secs": 0}), "timeout_secs"),
        ];
        for (tool, arguments, key) in cases {
            let req = json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {"name": tool, "arguments": arguments}});
            let resp = handle(&req, Region::Us).await.unwrap();
            assert_eq!(resp["error"]["code"], -32602, "case {tool} {arguments}: {resp}");
            let msg = resp["error"]["message"].as_str().unwrap();
            assert!(msg.contains(key), "case {tool}: message {msg} should name {key}");
            assert!(resp.get("result").is_none(), "case {tool}: no tool result expected");
        }
    }

    #[tokio::test]
    async fn framing_errors_are_invalid_request() {
        // Missing method on a request keeps its id.
        let req = json!({"jsonrpc": "2.0", "id": 11, "params": {}});
        let resp = handle(&req, Region::Us).await.unwrap();
        assert_eq!(resp["error"]["code"], -32600);
        assert_eq!(resp["id"], 11);
        // Wrong jsonrpc version keeps its id.
        let req = json!({"jsonrpc": "1.0", "id": 12, "method": "ping", "params": {}});
        let resp = handle(&req, Region::Us).await.unwrap();
        assert_eq!(resp["error"]["code"], -32600);
        assert_eq!(resp["id"], 12);
        // Batch arrays and non-objects get id null.
        let req = json!([{"jsonrpc": "2.0", "id": 1, "method": "ping", "params": {}}]);
        let resp = handle(&req, Region::Us).await.unwrap();
        assert_eq!(resp["error"]["code"], -32600);
        assert_eq!(resp["id"], Value::Null);
        let req = Value::String("hello".to_string());
        let resp = handle(&req, Region::Us).await.unwrap();
        assert_eq!(resp["error"]["code"], -32600);
        assert_eq!(resp["id"], Value::Null);
        // Valid notifications still get no reply.
        let req = json!({"jsonrpc": "2.0", "method": "notifications/progress", "params": {}});
        assert!(handle(&req, Region::Us).await.is_none());
    }

    #[test]
    fn opts_from_args_uses_default_region_when_absent() {
        let (region, opts) = opts_from_args("x.mp3".to_string(), &json!({}), Region::Eu).unwrap();
        assert_eq!(region, Region::Eu);
        assert_eq!(opts.model, "stt-async-v6");
        let (region, _) = opts_from_args("x.mp3".to_string(), &json!({"region": "jp"}), Region::Eu).unwrap();
        assert_eq!(region, Region::Jp);
    }

    #[test]
    fn transcribe_ok_result_is_plain_text_with_id_line() {
        let v = transcribe_ok_result(
            "hello world",
            "tid-123",
            json!({"text": "hello world", "transcription_id": "tid-123"}),
        );
        assert_eq!(v["content"][0]["text"], "hello world\n[transcription_id: tid-123]");
        assert_eq!(v["structuredContent"]["transcription_id"], "tid-123");
        assert_eq!(v["structuredContent"]["text"], "hello world");
        assert_eq!(v["isError"], false);
        // ok_result (models/auth) stays JSON text.
        let m = ok_result(json!({"a": 1}));
        assert_eq!(m["content"][0]["text"], "{\"a\":1}");
    }
}