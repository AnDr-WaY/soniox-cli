//! Soniox CLI v1: `auth login|status|logout`, `models`, `transcribe`.
//!
//! Exit codes: 0 ok, 1 auth/storage/API failure, 2 usage error.
//! Progress and warnings go to stderr; data goes to stdout.

mod auth;
mod client;
mod config;
mod mcp;
mod transcribe;

use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{CommandFactory, Parser, Subcommand};

use auth::{resolve_auth_with, ApiKey, StorageSeams};
use client::{ClientError, Region, SonioxClient};

#[derive(Parser)]
#[command(name = "soniox", version, about = "Unofficial Soniox CLI: auth, models, file transcription")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Manage the local Soniox API key (no server-side login/revoke).
    Auth {
        #[command(subcommand)]
        command: AuthCommands,
    },
    /// List models via GET /v1/models (also serves as a key probe). Default output is now a human summary (--full for raw JSON).
    Models {
        /// API region.
        #[arg(long, value_enum, default_value_t = Region::Us)]
        region: Region,
        /// Compact single-line JSON summary (default output is a human summary).
        #[arg(long = "json")]
        json: bool,
        /// Full raw /v1/models response instead of the summary.
        #[arg(long = "full")]
        full: bool,
        /// Keep only models whose id/name contains this text (case-insensitive).
        #[arg(long = "filter", value_name = "TEXT")]
        filter: Option<String>,
        /// Keep only models with this transcription_mode (async | real_time).
        #[arg(long = "mode", value_name = "MODE")]
        mode: Option<String>,
        /// Keep only models supporting this language code (e.g. en).
        #[arg(long = "lang", value_name = "CODE")]
        lang: Option<String>,
        /// Cap the number of returned models (after filtering).
        #[arg(long = "limit", value_name = "N")]
        limit: Option<usize>,
    },
    /// Diagnose local setup for humans and agents (auth source, config
    /// permissions, optional online key probe). Never prints the full key.
    Doctor {
        /// Machine-readable report.
        #[arg(long = "json")]
        json: bool,
        /// Also probe the API with GET /v1/models (network call).
        #[arg(long = "online")]
        online: bool,
        /// API region (only used with --online).
        #[arg(long, value_enum, default_value_t = Region::Us)]
        region: Region,
    },
    /// MCP server over stdio (tools: auth status, models, transcribe).
    Mcp {
        #[command(subcommand)]
        command: McpCommands,
    },
    /// Print shell completions to stdout.
    Completions {
        /// Shell to generate completions for.
        shell: clap_complete::Shell,
    },
    /// Text-to-speech: list voices, generate speech audio (POST /tts).
    Tts {
        #[command(subcommand)]
        command: TtsCommands,
    },
    /// Transcribe a local audio file or a URL (async file flow).
    Transcribe {
        /// Local audio file path, or http(s) URL to transcribe.
        input: String,
        /// Write transcript (or raw JSON with --json) to this file instead of stdout.
        #[arg(short = 'o', long = "output", value_name = "OUT")]
        output: Option<PathBuf>,
        /// Transcription model.
        #[arg(long = "model", default_value = "stt-async-v6")]
        model: String,
        /// Language hint (repeatable), e.g. --lang en --lang de.
        #[arg(long = "lang", value_name = "CODE")]
        lang: Vec<String>,
        /// Restrict recognition to the given language hints.
        #[arg(long = "lang-strict")]
        lang_strict: bool,
        /// Enable speaker diarization.
        #[arg(long = "diarize")]
        diarize: bool,
        /// Enable language identification.
        #[arg(long = "lang-id")]
        lang_id: bool,
        /// One-way translation target language code.
        #[arg(long = "translate-to", value_name = "CODE", conflicts_with = "translate_two_way")]
        translate_to: Option<String>,
        /// Two-way translation languages as A,B (e.g. en,fr).
        #[arg(long = "translate-two-way", value_name = "A,B")]
        translate_two_way: Option<String>,
        /// Print/write the raw transcript JSON instead of plain text.
        #[arg(long = "json")]
        json: bool,
        /// Keep the uploaded file and transcription on the server (skip cleanup).
        #[arg(long = "keep")]
        keep: bool,
        /// Overall polling timeout in seconds.
        #[arg(long = "timeout", value_name = "SECS", default_value_t = 600)]
        timeout: u64,
        /// API region.
        #[arg(long, value_enum, default_value_t = Region::Us)]
        region: Region,
    },
}

#[derive(Subcommand)]
enum McpCommands {
    /// Serve MCP over stdio (newline-delimited JSON-RPC; logs to stderr).
    Serve {
        /// Default API region for tool calls without an explicit region.
        #[arg(long, value_enum, default_value_t = Region::Us)]
        region: Region,
    },
}

#[derive(Subcommand)]
enum TtsCommands {
    /// List built-in (shared) voices for a model, optionally by accent.
    Voices {
        /// TTS model id.
        #[arg(long = "model", default_value = "tts-rt-v1")]
        model: String,
        /// Only voices with this accent (e.g. japanese, ukrainian, american).
        #[arg(long = "accent")]
        accent: Option<String>,
        /// Only voices of this gender (male | female | neutral).
        #[arg(long = "gender")]
        gender: Option<String>,
        /// Only voices in this age band (young | middle_aged | old).
        #[arg(long = "age")]
        age: Option<String>,
        /// Maximum voices to return (API allows 1-200).
        #[arg(long = "limit", value_name = "N")]
        limit: Option<u32>,
        /// Pagination cursor from a previous response's next_page_cursor.
        #[arg(long = "cursor", value_name = "CURSOR")]
        cursor: Option<String>,
        /// Compact JSON summary instead of the human list.
        #[arg(long = "json")]
        json: bool,
        /// Include full voice objects (descriptions + tags) instead of the summary.
        #[arg(long = "full")]
        full: bool,
        /// API region.
        #[arg(long, value_enum, default_value_t = Region::Us)]
        region: Region,
    },
    /// Generate speech audio from text and write it to a file.
    Speak {
        /// Text to speak, or "-" to read stdin.
        text: String,
        /// Output audio file (required; overwritten).
        #[arg(short = 'o', long = "output", value_name = "OUT")]
        output: PathBuf,
        /// Voice name/id from `tts voices` (e.g. Adrian).
        #[arg(long = "voice", required = true)]
        voice: String,
        /// Language code of the text.
        #[arg(long = "lang", default_value = "en")]
        lang: String,
        /// TTS model id.
        #[arg(long = "model", default_value = "tts-rt-v1")]
        model: String,
        /// Audio format (wav | mp3 | pcm_s16le | …).
        #[arg(long = "format", default_value = "wav")]
        format: String,
        /// Speaking rate 0.7-1.3 (default: model's normal speed).
        #[arg(long = "speed", value_name = "RATE")]
        speed: Option<f64>,
        /// Output sample rate in Hz.
        #[arg(long = "sample-rate", value_name = "HZ")]
        sample_rate: Option<u32>,
        /// API region.
        #[arg(long, value_enum, default_value_t = Region::Us)]
        region: Region,
    },
}

#[derive(Subcommand)]
enum AuthCommands {
    /// Store an API key locally (keychain, falling back to config file).
    Login(LoginArgs),
    /// Show local auth state (never prints the full key).
    Status {
        /// Machine-readable status.
        #[arg(long = "json")]
        json: bool,
        /// Presence only: never read a secret (no Keychain prompt). Masked
        /// key shown only when it comes from the environment.
        #[arg(long = "no-prompt")]
        no_prompt: bool,
    },
    /// Delete the stored key locally (no server revoke exists).
    Logout,
}

#[derive(clap::Args)]
struct LoginArgs {
    /// Copy the key from an environment variable (default SONIOX_API_KEY).
    #[arg(long = "from-env", value_name = "VAR", num_args = 0..=1, default_missing_value = "SONIOX_API_KEY", conflicts_with = "from_stdin")]
    from_env: Option<String>,
    /// Read the key from the first line of stdin.
    #[arg(long = "from-stdin")]
    from_stdin: bool,
}

fn env_get(k: &str) -> Option<String> {
    std::env::var(k).ok()
}

fn resolve(mode: auth::ResolveMode) -> auth::ResolvedAuth {
    let seams = StorageSeams::from_std_env();
    let (kc, cfg) = seams.backends();
    let kc_ref = kc.as_deref().map(|b| b as &dyn auth::TokenStore);
    resolve_auth_with(&env_get, kc_ref, cfg.as_ref(), mode)
}

/// Write one line to locked stdout (EPIPE-safe; see stdout_write_exit).
fn write_stdout_line(text: &str) -> std::io::Result<()> {
    let stdout = std::io::stdout();
    let mut lock = stdout.lock();
    writeln!(lock, "{text}")
}

/// Write transcript content to locked stdout, adding a trailing newline
/// only when the content does not already end with one.
fn write_stdout_content(content: &str) -> std::io::Result<()> {
    let stdout = std::io::stdout();
    let mut lock = stdout.lock();
    if content.ends_with('\n') {
        write!(lock, "{content}")
    } else {
        writeln!(lock, "{content}")
    }
}

/// Map a stdout write error to an exit code: BrokenPipe (e.g. piped into
/// head) is a clean exit 0, any other error is exit 1.
fn stdout_write_exit(e: &std::io::Error) -> i32 {
    if e.kind() == std::io::ErrorKind::BrokenPipe {
        0
    } else {
        eprintln!("error: could not write to stdout: {e}");
        1
    }
}

/// Doc: config file check via symlink_metadata so symlinks are seen as
/// symlinks (not their target). Symlink -> fail; NotFound -> ok
/// (no stored key); other stat errors -> warn (not ok).
fn config_file_check(path: &Path) -> (&'static str, String) {
    use std::os::unix::fs::PermissionsExt;
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => (
            "fail",
            format!("{} is a symlink; refusing to read it", path.display()),
        ),
        Ok(meta) => {
            let mode = meta.permissions().mode() & 0o777;
            if mode & 0o077 == 0 {
                ("ok", format!("{} (mode {:03o})", path.display(), mode))
            } else {
                (
                    "fail",
                    format!("{} has mode {:03o}; run chmod 600 {}", path.display(), mode, path.display()),
                )
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (
            "ok",
            format!("no stored key at {} (env/keychain may still provide one)", path.display()),
        ),
        Err(e) => (
            "warn",
            format!("could not stat {} ({:?}); config file status unknown", path.display(), e.kind()),
        ),
    }
}

/// Doctor check for the config directory: warn when it exists but is
/// group/world accessible (mode & 0o077 != 0).
fn config_dir_check(path: &Path) -> (&'static str, String) {
    use std::os::unix::fs::PermissionsExt;
    match std::fs::metadata(path) {
        Ok(meta) => {
            let mode = meta.permissions().mode() & 0o777;
            if mode & 0o077 != 0 {
                (
                    "warn",
                    format!("{} has mode {:03o}; run chmod 700 {}", path.display(), mode, path.display()),
                )
            } else {
                ("ok", format!("{} (mode {:03o})", path.display(), mode))
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (
            "ok",
            format!("no config dir yet at {} (will be created on login)", path.display()),
        ),
        Err(e) => (
            "warn",
            format!("could not stat config dir {} ({:?})", path.display(), e.kind()),
        ),
    }
}

/// Extract the cdhash from codesign output: a "CDHash=<hex>" line
/// (verbose output) or the designated-requirement line printed by
/// "codesign -dv -r-":  # designated => cdhash H"<hex>"
fn extract_cdhash(text: &str) -> Option<String> {
    for l in text.lines() {
        let t = l.trim();
        if let Some(v) = t.strip_prefix("CDHash=").or_else(|| t.strip_prefix("cdhash=")) {
            let v = v.trim();
            if !v.is_empty() {
                return Some(v.to_string());
            }
        }
    }
    for marker in ["cdhash H\"", "CDHash H\""] {
        if let Some(pos) = text.find(marker) {
            let rest = &text[pos + marker.len()..];
            let hex: String = rest.chars().take_while(|c| c.is_ascii_hexdigit()).collect();
            if !hex.is_empty() {
                return Some(hex);
            }
        }
    }
    None
}

/// Classify codesign -dv -r- output (printed to stderr on macOS).
/// Never returns "fail": adhoc signing is a warn (keychain entries may not
/// persist across rebuilds), anything else signed is ok.
#[allow(dead_code)]
fn parse_codesign_output(text: &str) -> (&'static str, String) {
    if text.trim().is_empty() {
        return ("warn", "skipped: codesign produced no output".to_string());
    }
    let cdhash = extract_cdhash(text);
    if text.contains("adhoc") {
        let cd = cdhash.as_deref().unwrap_or("(cdhash not found)");
        (
            "warn",
            format!(
                "binary is adhoc-signed (CDHash={cd}); keychain access may not persist across rebuilds \u{2014} sign with a stable identity (see Makefile sign target) or use the config backend (SONIOX_FORCE_CONFIG_BACKEND=1)"
            ),
        )
    } else if let Some(cd) = cdhash {
        ("ok", format!("binary is signed (CDHash={cd})"))
    } else {
        ("ok", "binary is not adhoc-signed".to_string())
    }
}

fn print_warnings(warnings: &[String]) {
    for w in warnings {
        eprintln!("warning: {w}");
    }
}

/// Print an error string, redacting `key` if one is known.
fn print_error(msg: &str, key: Option<&ApiKey>) {
    match key {
        Some(k) => eprintln!("error: {}", auth::redact(msg, k)),
        None => eprintln!("error: {msg}"),
    }
}

fn auth_missing() -> i32 {
    eprintln!("error: not authenticated — run `soniox auth login` or set SONIOX_API_KEY");
    1
}

async fn cmd_login(args: LoginArgs) -> i32 {
    // --- obtain raw key (usage errors -> exit 2) ---
    let raw: String;
    if let Some(var) = &args.from_env {
        match std::env::var(var) {
            Ok(v) if !v.trim().is_empty() => raw = v,
            _ => {
                eprintln!("error: environment variable {var} is not set or is empty");
                return 2;
            }
        }
    } else if args.from_stdin {
        let mut line = String::new();
        let stdin = std::io::stdin();
        let mut lock = stdin.lock();
        match lock.read_line(&mut line) {
            Ok(_) => raw = line,
            Err(e) => {
                eprintln!("error: could not read from stdin: {e}");
                return 2;
            }
        }
    } else {
        if !std::io::stdin().is_terminal() {
            eprintln!("error: interactive login requires a TTY on stdin; use --from-stdin or --from-env");
            return 2;
        }
        let cfg = rpassword::ConfigBuilder::new()
            .output_writer(std::io::stderr())
            .build();
        match rpassword::prompt_password_with_config("Soniox API key: ", cfg) {
            Ok(s) => raw = s,
            Err(e) => {
                eprintln!("error: could not prompt for API key: {e}");
                return 1;
            }
        }
    }
    let key = match ApiKey::validate(&raw) {
        Ok(k) => k,
        Err(e) => {
            eprintln!("error: {e}");
            return 2;
        }
    };
    // --- store (storage errors -> exit 1) ---
    let seams = StorageSeams::from_std_env();
    let (kc, cfg) = seams.backends();
    let kc_ref = kc.as_deref().map(|b| b as &dyn auth::TokenStore);
    match auth::store_login(&key, kc_ref, cfg.as_ref()) {
        Ok(outcome) => {
            if let Some(w) = &outcome.warning {
                eprintln!("warning: {}", auth::redact(w, &key));
            }
            println!("Logged in ({}): {}", outcome.source.as_str(), key.masked());
            0
        }
        Err(e) => {
            print_error(&format!("failed to store API key: {e}"), Some(&key));
            1
        }
    }
}

fn cmd_status_no_prompt(json: bool) -> i32 {
    let seams = StorageSeams::from_std_env();
    let (kc, cfg) = seams.backends();
    let kc_ref = kc.as_deref().map(|b| b as &dyn auth::TokenStore);
    let p = auth::peek_auth(&env_get, kc_ref, cfg.as_ref());
    print_warnings(&p.warnings);
    if json {
        let stored: Vec<serde_json::Value> = p.stored.iter()
            .map(|s| serde_json::json!({"backend": s.backend, "masked": s.masked}))
            .collect();
        println!("{}", serde_json::json!({
            "authenticated": p.present,
            "source": p.source.map(|s| s.as_str()),
            "masked": p.masked,
            "env_override": p.env_override,
            "stored": stored,
            "no_prompt": true,
        }));
    } else {
        println!("authenticated: {}", if p.present { "yes" } else { "no" });
        println!("source: {}", p.source.map(|s| s.as_str()).unwrap_or("none"));
        match &p.masked {
            Some(m) => println!("key: {m}"),
            None if p.present => println!("key: (present, not read)"),
            None => println!("key: (none)"),
        }
        if p.stored.is_empty() {
            println!("stored: none");
        } else {
            let parts: Vec<String> = p.stored.iter().map(|s| format!("{} ({})", s.backend, s.masked)).collect();
            println!("stored: {}", parts.join(", "));
        }
        if p.env_override {
            println!("env_override: yes (SONIOX_API_KEY is set and takes precedence)");
        }
    }
    if p.present {
        0
    } else {
        eprintln!("not authenticated — run `soniox auth login` or set SONIOX_API_KEY");
        1
    }
}

fn cmd_status(json: bool, no_prompt: bool) -> i32 {
    if no_prompt {
        return cmd_status_no_prompt(json);
    }
    let r = resolve(auth::ResolveMode::Full);
    print_warnings(&r.warnings);
    let authenticated = r.key.is_some();
    let source_str = r.source.map(|s| s.as_str().to_string());
    if json {
        let stored: Vec<serde_json::Value> = r.stored.iter()
            .map(|s| serde_json::json!({"backend": s.backend, "masked": s.masked}))
            .collect();
        let seams = StorageSeams::from_std_env();
        let cfg_path = config::ConfigFile::new(seams.config_dir).path();
        let obj = serde_json::json!({
            "authenticated": authenticated,
            "source": source_str,
            "masked": r.key.as_ref().map(|k| k.masked()),
            "env_override": r.env_override,
            "stored": stored,
            "config_path": cfg_path.display().to_string(),
        });
        println!("{}", obj);
    } else {
        println!("authenticated: {}", if authenticated { "yes" } else { "no" });
        println!("source: {}", source_str.as_deref().unwrap_or("none"));
        match &r.key {
            Some(k) => println!("key: {}", k.masked()),
            None => println!("key: (none)"),
        }
        if r.stored.is_empty() {
            println!("stored: none");
        } else {
            let parts: Vec<String> = r.stored.iter().map(|s| format!("{} ({})", s.backend, s.masked)).collect();
            println!("stored: {}", parts.join(", "));
        }
        if r.env_override {
            println!("env_override: yes (SONIOX_API_KEY is set and takes precedence)");
        }
    }
    if authenticated {
        0
    } else {
        eprintln!("not authenticated — run `soniox auth login` or set SONIOX_API_KEY");
        1
    }
}

fn cmd_logout() -> i32 {
    let seams = StorageSeams::from_std_env();
    let (kc, cfg) = seams.backends();
    let kc_ref = kc.as_deref().map(|b| b as &dyn auth::TokenStore);
    let failures = auth::logout_stores(kc_ref, cfg.as_ref());
    let env_set = std::env::var("SONIOX_API_KEY").map(|v| !v.trim().is_empty()).unwrap_or(false);
    if env_set {
        eprintln!("warning: SONIOX_API_KEY is set in the environment and will still take precedence; unset it to fully log out");
    }
    if failures.is_empty() {
        println!("Logged out.");
        0
    } else {
        eprintln!("error: logout incomplete — failed to delete from: {}", failures.join("; "));
        1
    }
}

async fn cmd_models(region: Region, json: bool, full: bool, filter: Option<String>, mode: Option<String>, lang: Option<String>, limit: Option<usize>) -> i32 {
    if matches!(limit, Some(0)) {
        eprintln!("error: --limit must be greater than 0");
        return 2;
    }
    let r = resolve(auth::ResolveMode::Operational);
    print_warnings(&r.warnings);
    let Some(key) = r.key else { return auth_missing() };
    let client = match SonioxClient::new(key, region) {
        Ok(c) => c,
        Err(e) => { print_error(&e.to_string(), None); return 1; }
    };
    // Re-resolve key string for redaction via a fresh masked check: client errors are pre-redacted.
    match client.list_models().await {
        Ok(v) => {
            if full {
                let rendered = if json { serde_json::to_string(&v) } else { serde_json::to_string_pretty(&v) };
                return match rendered {
                    Ok(s) => match write_stdout_line(&s) {
                        Ok(()) => 0,
                        Err(e) => stdout_write_exit(&e),
                    },
                    Err(e) => { eprintln!("error: could not render response: {e}"); 1 }
                };
            }
            let filter = client::ModelFilter { text: filter, mode, lang, limit };
            let summary = client::summarize_models(&v, region.code(), &filter);
            if json {
                return match write_stdout_line(&summary.to_string()) {
                    Ok(()) => 0,
                    Err(e) => stdout_write_exit(&e),
                };
            }
            let total = summary["total_models"].as_u64().unwrap_or(0);
            let count = summary["model_count"].as_u64().unwrap_or(0);
            if let Err(e) = write_stdout_line(&format!("{count} model(s) in region {} ({total} total)", region.code())) {
                return stdout_write_exit(&e);
            }
            if let Some(models) = summary["models"].as_array() {
                for m in models {
                    let id = m.get("id").and_then(|x| x.as_str()).unwrap_or("?");
                    let md = m.get("transcription_mode").and_then(|x| x.as_str()).unwrap_or("?");
                    let name = m.get("name").and_then(|x| x.as_str()).unwrap_or("");
                    let langs = m.get("language_count").and_then(|x| x.as_u64()).unwrap_or(0);
                    if let Err(e) = write_stdout_line(&format!("  {id:<24} {md:<10} {name} ({langs} languages)")) {
                        return stdout_write_exit(&e);
                    }
                }
            }
            eprintln!("[soniox] summary view — use --full for the raw response, --filter/--mode/--lang/--limit to narrow");
            0
        }
        Err(ClientError::Api(e)) if e.http_status == 401 => {
            eprintln!("error: API key rejected; run `soniox auth login` or check --region matches your key's project (keys are region-bound)");
            1
        }
        Err(e) => { print_error(&e.to_string(), None); 1 }
    }
}

async fn cmd_transcribe(
    input: String,
    output: Option<PathBuf>,
    model: String,
    lang: Vec<String>,
    lang_strict: bool,
    diarize: bool,
    lang_id: bool,
    translate_to: Option<String>,
    translate_two_way: Option<String>,
    json_out: bool,
    keep: bool,
    timeout: u64,
    region: Region,
) -> i32 {
    if timeout == 0 {
        eprintln!("error: --timeout must be greater than 0");
        return 2;
    }
    let translation = match (translate_to, translate_two_way) {
        (Some(t), None) => {
            let target = t.trim().to_string();
            if target.is_empty() { eprintln!("error: --translate-to requires a language code"); return 2; }
            Some(transcribe::Translation::OneWay { target })
        }
        (None, Some(pair)) => {
            let parts: Vec<&str> = pair.split(',').collect();
            if parts.len() != 2 || parts.iter().any(|p| p.trim().is_empty()) {
                eprintln!("error: --translate-two-way expects exactly two codes as A,B (e.g. en,fr)");
                return 2;
            }
            Some(transcribe::Translation::TwoWay { a: parts[0].trim().to_string(), b: parts[1].trim().to_string() })
        }
        (None, None) => None,
        (Some(_), Some(_)) => {
            eprintln!("error: --translate-to and --translate-two-way are mutually exclusive");
            return 2;
        }
    };
    if !transcribe::is_url(&input) && !std::path::Path::new(&input).is_file() {
        eprintln!("error: input file not found: {input}");
        return 2;
    }
    let r = resolve(auth::ResolveMode::Operational);
    print_warnings(&r.warnings);
    let Some(key) = r.key else { return auth_missing() };
    let client = match SonioxClient::new(key, region) {
        Ok(c) => c,
        Err(e) => { print_error(&e.to_string(), None); return 1; }
    };
    let opts = transcribe::TranscribeOptions {
        input,
        model,
        lang_hints: lang,
        lang_strict,
        diarize,
        lang_id,
        translation,
        timeout_secs: timeout,
        keep,
    };
    match transcribe::run(&client, &opts).await {
        Ok(outcome) => {
            let content = if json_out {
                serde_json::to_string_pretty(&outcome.raw).unwrap_or_else(|_| outcome.raw.to_string())
            } else {
                outcome.transcript.text.clone()
            };
            match output {
                Some(path) => {
                    let text = if content.ends_with('\n') { content } else { format!("{content}\n") };
                    match std::fs::write(&path, text) {
                        Ok(()) => {
                            eprintln!("[soniox] wrote transcript to {}", path.display());
                            0
                        }
                        Err(e) => { eprintln!("error: could not write {}: {e}", path.display()); 1 }
                    }
                }
                None => match write_stdout_content(&content) {
                    Ok(()) => 0,
                    Err(e) => stdout_write_exit(&e),
                },
            }
        }
        Err(transcribe::TranscribeError::Client(ClientError::Api(ref e))) if e.http_status == 401 => {
            eprintln!("error: API key rejected; run `soniox auth login` or check --region matches your key's project (keys are region-bound)");
            1
        }
        Err(e) => { print_error(&e.to_string(), None); 1 }
    }
}

async fn cmd_doctor(json: bool, online: bool, region: Region) -> i32 {

    let mut checks: Vec<serde_json::Value> = Vec::new();
    let mut add = |name: &str, status: &str, detail: String| {
        checks.push(serde_json::json!({"name": name, "status": status, "detail": detail}));
    };
    add("binary", "ok", format!("soniox {}", env!("CARGO_PKG_VERSION")));

    let seams = StorageSeams::from_std_env();
    let cfg_path = config::ConfigFile::new(seams.config_dir.clone()).path();
    {
        let (status, detail) = config_file_check(&cfg_path);
        add("config_file", status, detail);
    }
    {
        let (status, detail) = config_dir_check(&seams.config_dir);
        add("config_dir", status, detail);
    }
    #[cfg(target_os = "macos")]
    {
        // Never "fail" solely for this: adhoc signing only warns (keychain
        // entries may not persist across rebuilds). Unavailable codesign
        // also only warns as skipped.
        match std::env::current_exe() {
            Ok(exe) => {
                match std::process::Command::new("/usr/bin/codesign").args(["-dv", "-r-"]).arg(&exe).output() {
                    Ok(out) => {
                        // codesign prints details (incl. "adhoc") to stderr
                        // and the designated requirement (incl. the cdhash)
                        // to stdout; parse both combined.
                        let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
                        text.push('\n');
                        text.push_str(&String::from_utf8_lossy(&out.stderr));
                        let (status, detail) = parse_codesign_output(&text);
                        add("binary_signature", status, detail);
                    }
                    Err(e) => add("binary_signature", "warn", format!("skipped: codesign unavailable ({e})")),
                }
            }
            Err(e) => add("binary_signature", "warn", format!("skipped: could not determine current exe ({e})")),
        }
    }
    if seams.force_config {
        add("keychain", "warn", "OS keychain disabled via SONIOX_FORCE_CONFIG_BACKEND".to_string());
    }

    let r = resolve(auth::ResolveMode::Full);
    for w in &r.warnings {
        add("auth_warning", "warn", w.clone());
    }
    let authenticated = r.key.is_some();
    let masked = r.key.as_ref().map(|k| k.masked());
    let source = r.source.map(|s| s.as_str().to_string());
    if authenticated {
        add("auth", "ok", format!("authenticated via {} ({})", source.as_deref().unwrap_or("?"), masked.as_deref().unwrap_or("?")));
    } else {
        add("auth", "fail", "not authenticated — run `soniox auth login` or set SONIOX_API_KEY".to_string());
    }

    // Snapshot report fields before the online probe moves r.key.
    let snap_env_override = r.env_override;
    let snap_stored: Vec<(String, String)> = r
        .stored
        .iter()
        .map(|s| (s.backend.to_string(), s.masked.clone()))
        .collect();

    if online {
        match r.key {
            None => add("api_probe", "warn", "skipped: not authenticated".to_string()),
            Some(key) => {
                let client = match SonioxClient::new(key, region) {
                    Ok(c) => c,
                    Err(e) => {
                        add("api_probe", "fail", e.to_string());
                        print_report(json, &checks, authenticated, &source, &masked, snap_env_override, &snap_stored, online, region, &cfg_path);
                        return 1;
                    }
                };
                match client.list_models().await {
                    Ok(_) => add("api_probe", "ok", format!("GET /v1/models succeeded (region {})", region.code())),
                    Err(ClientError::Api(e)) if e.http_status == 401 => {
                        add("api_probe", "fail", "API key rejected (401); run `soniox auth login`".to_string())
                    }
                    Err(e) => add("api_probe", "fail", e.to_string()),
                }
            }
        }
    }

    let any_fail = checks.iter().any(|c| c["status"] == "fail");
    print_report(json, &checks, authenticated, &source, &masked, snap_env_override, &snap_stored, online, region, &cfg_path);
    if authenticated && !any_fail { 0 } else { 1 }
}

#[allow(clippy::too_many_arguments)]
fn print_report(json: bool, checks: &[serde_json::Value], authenticated: bool, source: &Option<String>, masked: &Option<String>, env_override: bool, stored: &[(String, String)], online: bool, _region: Region, config_path: &Path) {
    if json {
        let stored_json: Vec<serde_json::Value> = stored
            .iter()
            .map(|(backend, m)| serde_json::json!({"backend": backend, "masked": m}))
            .collect();
        let obj = serde_json::json!({
            "version": env!("CARGO_PKG_VERSION"),
            "authenticated": authenticated,
            "source": source.as_deref(),
            "masked": masked,
            "env_override": env_override,
            "stored": stored_json,
            "online_probe": online,
            "config_path": config_path.display().to_string(),
            "checks": checks,
        });
        println!("{obj}");
    } else {
        for c in checks {
            println!("{:5} {}: {}", c["status"].as_str().unwrap_or("?"), c["name"].as_str().unwrap_or("?"), c["detail"].as_str().unwrap_or("?"));
        }
    }
}

fn cmd_completions(shell: clap_complete::Shell) -> i32 {
    let mut cli_cmd = Cli::command();
    clap_complete::generate(shell, &mut cli_cmd, "soniox", &mut std::io::stdout());
    0
}

async fn cmd_tts_voices(model: String, accent: Option<String>, gender: Option<String>, age: Option<String>, limit: Option<u32>, cursor: Option<String>, json: bool, full: bool, region: Region) -> i32 {
    let r = resolve(auth::ResolveMode::Operational);
    print_warnings(&r.warnings);
    let Some(key) = r.key else { return auth_missing() };
    let client = match SonioxClient::new(key, region) {
        Ok(c) => c,
        Err(e) => { print_error(&e.to_string(), None); return 1; }
    };
    match client.list_shared_voices(&model, accent.as_deref(), gender.as_deref(), age.as_deref(), limit, cursor.as_deref()).await {
        Ok(v) => {
            let summary = client::summarize_voices(&v, full);
            if json || full {
                println!("{summary}");
                return 0;
            }
            let count = summary["count"].as_u64().unwrap_or(0);
            eprintln!("[soniox] {count} voice(s) for model {model} — use --json for machine-readable output");
            if let Some(voices) = summary["voices"].as_array() {
                for voice in voices {
                    let id = voice.get("id").and_then(|x| x.as_str()).unwrap_or("?");
                    let accent = voice.get("accent").and_then(|x| x.as_str()).unwrap_or("?");
                    let gender = voice.get("gender").and_then(|x| x.as_str()).unwrap_or("?");
                    let age = voice.get("age").and_then(|x| x.as_str()).unwrap_or("?");
                    let desc = voice.get("description").and_then(|x| x.as_str()).unwrap_or("");
                    println!("  {id:<28} {accent:<14} {gender:<8} {age:<12} {desc}");
                }
            }
            0
        }
        Err(ClientError::Api(e)) if e.http_status == 401 => {
            eprintln!("error: API key rejected; run `soniox auth login` or check --region matches your key's project (keys are region-bound)");
            1
        }
        Err(e) => { print_error(&e.to_string(), None); 1 }
    }
}

async fn cmd_tts_speak(text: String, output: PathBuf, voice: String, lang: String, model: String, format: String, speed: Option<f64>, sample_rate: Option<u32>, region: Region) -> i32 {
    use std::io::Read;
    let text = if text == "-" {
        let mut buf = String::new();
        if std::io::stdin().read_to_string(&mut buf).is_err() {
            eprintln!("error: could not read text from stdin");
            return 2;
        }
        buf.trim_end_matches(['\n', '\r']).to_string()
    } else {
        text
    };
    if text.trim().is_empty() {
        eprintln!("error: text must not be empty");
        return 2;
    }
    if text.chars().count() > 5000 {
        eprintln!("error: text exceeds the 5000 character API limit");
        return 2;
    }
    if let Some(s) = speed {
        if !(0.7..=1.3).contains(&s) {
            eprintln!("error: --speed must be between 0.7 and 1.3");
            return 2;
        }
    }
    let r = resolve(auth::ResolveMode::Operational);
    print_warnings(&r.warnings);
    let Some(key) = r.key else { return auth_missing() };
    let client = match SonioxClient::new(key, region) {
        Ok(c) => c,
        Err(e) => { print_error(&e.to_string(), None); return 1; }
    };
    let body = client::build_tts_body(&text, &model, &lang, &voice, &format, speed, sample_rate);
    match client.generate_speech(&body).await {
        Ok(bytes) => {
            match std::fs::write(&output, &bytes) {
                Ok(()) => {
                    eprintln!("[soniox] wrote {} bytes to {}", bytes.len(), output.display());
                    println!("{}", serde_json::json!({
                        "path": output.display().to_string(),
                        "bytes": bytes.len(),
                        "voice": voice,
                        "language": lang,
                        "model": model,
                        "audio_format": format,
                    }));
                    0
                }
                Err(e) => { eprintln!("error: could not write {}: {e}", output.display()); 1 }
            }
        }
        Err(ClientError::Api(e)) if e.http_status == 401 => {
            eprintln!("error: API key rejected; run `soniox auth login` or check --region matches your key's project (keys are region-bound)");
            1
        }
        Err(e) => { print_error(&e.to_string(), None); 1 }
    }
}

async fn real_main() -> i32 {
    let cli = Cli::parse();
    match cli.command {
        Commands::Auth { command } => match command {
            AuthCommands::Login(args) => cmd_login(args).await,
            AuthCommands::Status { json, no_prompt } => cmd_status(json, no_prompt),
            AuthCommands::Logout => cmd_logout(),
        },
        Commands::Models { region, json, full, filter, mode, lang, limit } => cmd_models(region, json, full, filter, mode, lang, limit).await,
        Commands::Doctor { json, online, region } => cmd_doctor(json, online, region).await,
        Commands::Mcp { command } => match command {
            McpCommands::Serve { region } => mcp::serve(region).await,
        },
        Commands::Completions { shell } => cmd_completions(shell),
        Commands::Tts { command } => match command {
            TtsCommands::Voices { model, accent, gender, age, limit, cursor, json, full, region } =>
                cmd_tts_voices(model, accent, gender, age, limit, cursor, json, full, region).await,
            TtsCommands::Speak { text, output, voice, lang, model, format, speed, sample_rate, region } =>
                cmd_tts_speak(text, output, voice, lang, model, format, speed, sample_rate, region).await,
        },
        Commands::Transcribe { input, output, model, lang, lang_strict, diarize, lang_id, translate_to, translate_two_way, json, keep, timeout, region } => {
            cmd_transcribe(input, output, model, lang, lang_strict, diarize, lang_id, translate_to, translate_two_way, json, keep, timeout, region).await
        }
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    ExitCode::from(real_main().await as u8)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn test_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("soniox-main-test-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn config_file_symlink_fails() {
        let dir = test_dir("symlink");
        let target = dir.join("real.json");
        std::fs::write(&target, "{}").unwrap();
        let link = dir.join("config.json");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let (status, detail) = config_file_check(&link);
        assert_eq!(status, "fail");
        assert!(detail.contains("is a symlink; refusing to read it"), "{detail}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_file_missing_is_ok() {
        let dir = test_dir("missing");
        let (status, detail) = config_file_check(&dir.join("nope.json"));
        assert_eq!(status, "ok");
        assert!(detail.contains("no stored key"), "{detail}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_file_loose_mode_fails() {
        let dir = test_dir("loose");
        let f = dir.join("config.json");
        std::fs::write(&f, "{}").unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644)).unwrap();
        let (status, _detail) = config_file_check(&f);
        assert_eq!(status, "fail");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_dir_loose_mode_warns() {
        let dir = test_dir("cfgdir");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let (status, detail) = config_dir_check(&dir);
        assert_eq!(status, "warn");
        assert!(detail.contains("chmod 700"), "{detail}");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let (status, _detail) = config_dir_check(&dir);
        assert_eq!(status, "ok");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn codesign_adhoc_warns_with_cdhash_and_hint() {
        let text = "Executable=/tmp/soniox\nSignature=adhoc\nCDHash=abc123def456\nTeamIdentifier=not set\n";
        let (status, detail) = parse_codesign_output(text);
        assert_eq!(status, "warn");
        assert!(detail.contains("abc123def456"), "{detail}");
        assert!(detail.contains("adhoc"), "{detail}");
        assert!(detail.contains("stable identity"), "{detail}");
        assert!(detail.contains("config backend"), "{detail}");
    }

    #[test]
    fn codesign_designated_requirement_cdhash_extracted() {
        // Real "codesign -dv -r-" shape: no CDHash= line, cdhash in the
        // designated-requirement comment.
        let text = "Executable=/tmp/soniox\nCodeDirectory v=20400 size=188720 flags=0x20002(adhoc,linker-signed) hashes=5894+0 location=embedded\nSignature=adhoc\nTeamIdentifier=not set\n# designated => cdhash H\"1588701769d4a1e3adaba01d787fa43a06860900\"\n";
        let (status, detail) = parse_codesign_output(text);
        assert_eq!(status, "warn");
        assert!(detail.contains("1588701769d4a1e3adaba01d787fa43a06860900"), "{detail}");
    }

    #[test]
    fn codesign_signed_is_ok_and_empty_warns_skipped() {
        let (status, detail) = parse_codesign_output("Signature size=4712\nCDHash=feed99\n");
        assert_eq!(status, "ok");
        assert!(detail.contains("feed99"), "{detail}");
        let (status, detail) = parse_codesign_output("  ");
        assert_eq!(status, "warn");
        assert!(detail.contains("skipped"), "{detail}");
    }
}
