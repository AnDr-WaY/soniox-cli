//! Soniox CLI v1: `auth login|status|logout`, `models`, `transcribe`.
//!
//! Exit codes: 0 ok, 1 auth/storage/API failure, 2 usage error.
//! Progress and warnings go to stderr; data goes to stdout.

mod auth;
mod client;
mod config;
mod transcribe;

use std::io::{BufRead, IsTerminal};
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

use auth::{resolve_auth, ApiKey, StorageSeams};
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
    /// List models via GET /v1/models (also serves as a key probe).
    Models {
        /// API region.
        #[arg(long, value_enum, default_value_t = Region::Us)]
        region: Region,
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
enum AuthCommands {
    /// Store an API key locally (keychain, falling back to config file).
    Login(LoginArgs),
    /// Show local auth state (never prints the full key).
    Status {
        /// Machine-readable status.
        #[arg(long = "json")]
        json: bool,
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

fn resolve() -> auth::ResolvedAuth {
    let seams = StorageSeams::from_std_env();
    let (kc, cfg) = seams.backends();
    let kc_ref = kc.as_deref().map(|b| b as &dyn auth::TokenStore);
    resolve_auth(&env_get, kc_ref, cfg.as_ref())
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

fn cmd_status(json: bool) -> i32 {
    let r = resolve();
    print_warnings(&r.warnings);
    let authenticated = r.key.is_some();
    let source_str = r.source.map(|s| s.as_str().to_string());
    if json {
        let stored: Vec<serde_json::Value> = r.stored.iter()
            .map(|s| serde_json::json!({"backend": s.backend, "masked": s.masked}))
            .collect();
        let obj = serde_json::json!({
            "authenticated": authenticated,
            "source": source_str,
            "masked": r.key.as_ref().map(|k| k.masked()),
            "env_override": r.env_override,
            "stored": stored,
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

async fn cmd_models(region: Region) -> i32 {
    let r = resolve();
    print_warnings(&r.warnings);
    let Some(key) = r.key else { return auth_missing() };
    let client = match SonioxClient::new(key, region) {
        Ok(c) => c,
        Err(e) => { print_error(&e.to_string(), None); return 1; }
    };
    // Re-resolve key string for redaction via a fresh masked check: client errors are pre-redacted.
    match client.list_models().await {
        Ok(v) => {
            match serde_json::to_string_pretty(&v) {
                Ok(s) => { println!("{s}"); 0 }
                Err(e) => { eprintln!("error: could not render response: {e}"); 1 }
            }
        }
        Err(ClientError::Api(e)) if e.http_status == 401 => {
            eprintln!("error: API key rejected; run `soniox auth login`");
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
            if t.trim().is_empty() { eprintln!("error: --translate-to requires a language code"); return 2; }
            Some(transcribe::Translation::OneWay { target: t })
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
    let r = resolve();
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
                None => {
                    if content.ends_with('\n') { print!("{content}"); } else { println!("{content}"); }
                    0
                }
            }
        }
        Err(e) => { print_error(&e.to_string(), None); 1 }
    }
}

async fn real_main() -> i32 {
    let cli = Cli::parse();
    match cli.command {
        Commands::Auth { command } => match command {
            AuthCommands::Login(args) => cmd_login(args).await,
            AuthCommands::Status { json } => cmd_status(json),
            AuthCommands::Logout => cmd_logout(),
        },
        Commands::Models { region } => cmd_models(region).await,
        Commands::Transcribe { input, output, model, lang, lang_strict, diarize, lang_id, translate_to, translate_two_way, json, keep, timeout, region } => {
            cmd_transcribe(input, output, model, lang, lang_strict, diarize, lang_id, translate_to, translate_two_way, json, keep, timeout, region).await
        }
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    ExitCode::from(real_main().await as u8)
}