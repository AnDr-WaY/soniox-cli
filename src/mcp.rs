//! MCP server (`soniox mcp serve`): stdio transport, newline-delimited
//! JSON-RPC 2.0 (protocol 2024-11-05). Stdout is protocol-only; every log
//! line goes to stderr, and the API key is never included in any reply
//! (auth status surfaces only the masked form).
//!
//! Tools: soniox_auth_status, soniox_models, soniox_transcribe_file,
//! soniox_transcribe_url. Tool-level failures are returned as results with
//! isError=true; protocol-level failures use standard JSON-RPC errors.

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::auth::{resolve_auth, ResolvedAuth, StorageSeams};
use crate::client::{ClientError, Region, SonioxClient};
use crate::transcribe::{self, TranscribeOptions, Translation};

pub const SERVER_NAME: &str = "soniox-cli";
pub const PROTOCOL_VERSION: &str = "2024-11-05";

const INSTRUCTIONS: &str = "Unofficial Soniox CLI MCP server (not affiliated with Soniox). \
Tools transcribe audio files/URLs with the Soniox async API using the API key \
already stored locally on this machine (env SONIOX_API_KEY > OS keychain > \
0600 config file) — never ask the user to paste a key into chat; check \
soniox_auth_status first and tell them to run `soniox auth login` if \
unauthenticated. soniox_transcribe_file/soniox_transcribe_url return the \
transcript text; server-side copies are deleted after completion unless \
keep=true.";

fn region_from_code(s: &str) -> Option<Region> {
    match s {
        "us" => Some(Region::Us),
        "eu" => Some(Region::Eu),
        "jp" => Some(Region::Jp),
        "in" => Some(Region::In),
        _ => None,
    }
}

fn resolve_here() -> ResolvedAuth {
    let seams = StorageSeams::from_std_env();
    let (kc, cfg) = seams.backends();
    let kc_ref = kc.as_deref().map(|b| b as &dyn crate::auth::TokenStore);
    resolve_auth(&|k| std::env::var(k).ok(), kc_ref, cfg.as_ref())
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
            "description": "Report whether a Soniox API key is available locally (env var, OS keychain, or 0600 config file), which source wins, and the masked key (last 4 chars only — never the full key). Local-only check, no network.",
            "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false},
            "annotations": {"readOnlyHint": true, "openWorldHint": false}
        }),
        json!({
            "name": "soniox_models",
            "title": "List Soniox models",
            "description": "GET /v1/models for the region (also validates the stored key; 401 = rejected). Default detail=summary returns a compact list (id, name, transcription_mode, language_count per model) — the raw response embeds every model's full language list and is large. Use detail=full only when needed; filter/mode/lang/limit narrow the summary.",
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
    ]
}

fn ok_result(v: Value) -> Value {
    json!({
        "content": [{"type": "text", "text": v.to_string()}],
        "structuredContent": v,
        "isError": false
    })
}

fn err_result(msg: &str) -> Value {
    json!({
        "content": [{"type": "text", "text": msg}],
        "isError": true
    })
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

fn opts_from_args(input: String, args: &Value) -> Result<(Region, TranscribeOptions), String> {
    let region = match args.get("region") {
        None => Region::Us,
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
        "soniox_auth_status" => ok_result(auth_status_value(&resolve_here())),
        "soniox_models" => {
            let region = match args.get("region") {
                None => default_region,
                Some(v) => match v.as_str().and_then(region_from_code) {
                    Some(r) => r,
                    None => return err_result(&format!("invalid region {v}; expected us, eu, jp, or in")),
                },
            };
            let r = resolve_here();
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
                    err_result("API key rejected; run `soniox auth login`")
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
            let (region, opts) = match opts_from_args(input, args) {
                Ok(pair) => pair,
                Err(e) => return err_result(&e),
            };
            // opts_from_args already validated region; default_region is
            // only a fallback for soniox_models above.
            let _ = default_region;
            let r = resolve_here();
            let Some(key) = r.key else {
                return err_result("not authenticated — run `soniox auth login` or set SONIOX_API_KEY");
            };
            let client = match SonioxClient::new(key, region) {
                Ok(c) => c,
                Err(e) => return err_result(&e.to_string()),
            };
            match transcribe::run(&client, &opts).await {
                Ok(outcome) => {
                    let mut out = json!({
                        "text": outcome.transcript.text,
                        "transcription_id": outcome.transcription_id,
                        "file_id": outcome.file_id,
                        "kept_on_server": opts.keep,
                    });
                    if args.get("include_raw_tokens").and_then(|v| v.as_bool()).unwrap_or(false) {
                        out["raw"] = outcome.raw;
                    }
                    ok_result(out)
                }
                Err(e) => err_result(&e.to_string()),
            }
        }
        other => err_result(&format!("unknown tool: {other}")),
    }
}

/// Handle one JSON-RPC request. Returns None for notifications/responses
/// (requests without an id), which require no reply.
pub async fn handle(req: &Value, default_region: Region) -> Option<Value> {
    let id = req.get("id")?.clone();
    let method = req.get("method").and_then(|m| m.as_str()).unwrap_or("");
    let params = req.get("params").cloned().unwrap_or_else(|| json!({}));
    let result: Result<Value, (i64, String)> = match method {
        "initialize" => {
            let version = params
                .get("protocolVersion")
                .and_then(|v| v.as_str())
                .unwrap_or(PROTOCOL_VERSION);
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
            let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            if name.is_empty() {
                Err((-32602, "missing tool name in params".to_string()))
            } else {
                Ok(call_tool(name, &args, default_region).await)
            }
        }
        _ => Err((-32601, format!("method not found: {method}"))),
    };
    Some(match result {
        Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
        Err((code, message)) => json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}),
    })
}

/// Serve on stdio until stdin closes. Returns a process exit code.
pub async fn serve(default_region: Region) -> i32 {
    eprintln!("[soniox-mcp] serving on stdio (default region {})", default_region.code());
    let stdin = tokio::io::stdin();
    let mut lines = BufReader::new(stdin).lines();
    let mut out = tokio::io::stdout();
    while let Ok(Some(line)) = lines.next_line().await {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(e) => {
                let resp = json!({"jsonrpc": "2.0", "id": Value::Null, "error": {"code": -32700, "message": format!("parse error: {e}")}});
                if out.write_all(format!("{resp}\n").as_bytes()).await.is_err() {
                    break;
                }
                let _ = out.flush().await;
                continue;
            }
        };
        if let Some(resp) = handle(&req, default_region).await {
            if out.write_all(format!("{resp}\n").as_bytes()).await.is_err() {
                break;
            }
            if out.flush().await.is_err() {
                break;
            }
        }
    }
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
    async fn tools_list_has_four_tools_with_schemas() {
        let req = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}});
        let resp = handle(&req, Region::Us).await.unwrap();
        let tools = resp["result"]["tools"].as_array().unwrap();
        let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["soniox_auth_status", "soniox_models", "soniox_transcribe_file", "soniox_transcribe_url"]);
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
    async fn unknown_tool_is_tool_error() {
        let req = json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "nope", "arguments": {}}});
        let resp = handle(&req, Region::Us).await.unwrap();
        assert_eq!(resp["result"]["isError"], true);
    }
}