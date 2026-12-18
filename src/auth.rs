//! API-key type, validation, storage backends, and precedence resolution.
//!
//! Precedence: env `SONIOX_API_KEY` (non-empty, never persisted by
//! resolution) > OS keychain (service `soniox-cli`, account `default`) >
//! config file. A test seam (`SONIOX_FORCE_CONFIG_BACKEND=1`, see
//! [`StorageSeams`]) skips the keychain entirely so tests/smoke never touch
//! the real keychain.

use std::sync::Mutex;

use crate::config::{default_config_dir, ConfigFile, ConfigRead};

pub const KEYCHAIN_SERVICE: &str = "soniox-cli";
pub const KEYCHAIN_ACCOUNT: &str = "default";
pub const ENV_VAR: &str = "SONIOX_API_KEY";
pub const FORCE_CONFIG_ENV: &str = "SONIOX_FORCE_CONFIG_BACKEND";
pub const KEYCHAIN_PROMPT_ENV: &str = "SONIOX_KEYCHAIN_PROMPT";

/// An API key. Debug is redacted; there is deliberately no `Display` impl.
/// The only ways to observe it are `as_str()` (internal, for the
/// Authorization header / storage) and `masked()`.
pub struct ApiKey(String);

impl ApiKey {
    /// Validate and wrap a key from any login source. Leading/trailing
    /// whitespace is trimmed; internal whitespace, emptiness, length
    /// > 1024 chars, and the `snx_temp_` (temporary key) prefix are rejected.
    /// Error messages never contain the key.
    pub fn validate(raw: &str) -> Result<Self, ValidationError> {
        let t = raw.trim();
        if t.is_empty() {
            return Err(ValidationError::Empty);
        }
        let count = t.chars().count();
        if count > 1024 {
            return Err(ValidationError::TooLong { len: count });
        }
        if t.chars().any(|c| c.is_whitespace()) {
            return Err(ValidationError::Whitespace);
        }
        if t.starts_with("snx_temp_") {
            return Err(ValidationError::Temporary);
        }
        Ok(ApiKey(t.to_string()))
    }

    /// Wrap an already-trimmed, non-empty stored value without validation.
    /// Only used internally after an explicit emptiness check.
    pub(crate) fn from_raw_unchecked(raw: String) -> Self {
        ApiKey(raw)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// `••••` + last 4 chars (or just `••••` for keys of ≤4 chars).
    pub fn masked(&self) -> String {
        let chars: Vec<char> = self.0.chars().collect();
        if chars.len() <= 4 {
            "••••".to_string()
        } else {
            let last4: String = chars[chars.len() - 4..].iter().collect();
            format!("••••{last4}")
        }
    }
}

impl std::fmt::Debug for ApiKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ApiKey({})", self.masked())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ValidationError {
    #[error("API key is empty")]
    Empty,
    #[error("API key must not contain whitespace")]
    Whitespace,
    #[error("API key is too long ({len} chars; max 1024)")]
    TooLong { len: usize },
    #[error("temporary keys (snx_temp_…) cannot be stored; use a permanent API key")]
    Temporary,
}

/// Replace every exact occurrence of the token in `text` with its masked form.
pub fn redact(text: &str, key: &ApiKey) -> String {
    if key.as_str().is_empty() {
        return text.to_string();
    }
    text.replace(key.as_str(), &key.masked())
}

#[derive(Debug, Clone)]
pub struct StoreError {
    pub backend: &'static str,
    /// Stable kind string, e.g. keyring error variant name. Never the token.
    pub kind: String,
    pub message: String,
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {} ({})", self.backend, self.message, self.kind)
    }
}
impl std::error::Error for StoreError {}

pub type StoreResult<T> = Result<T, StoreError>;

fn kind_for_platform_code(code: i32) -> Option<&'static str> {
    // No distinct errSec code for keychain-locked exists in SecBase.h;
    // a locked keychain surfaces as one of the codes below.
    match code {
        -128 => Some("UserDenied"),
        -25293 => Some("AuthFailed"),
        -25308 => Some("InteractionNotAllowed"),
        _ => None,
    }
}

fn platform_error_code(err: &(dyn std::error::Error + Send + Sync + 'static)) -> Option<i32> {
    #[cfg(target_os = "macos")]
    if let Some(sf_err) = err.downcast_ref::<security_framework::base::Error>() {
        return Some(sf_err.code());
    }
    // Fallback: parse the "error code N" Display fallback.
    let text = err.to_string();
    let marker = "error code ";
    let pos = text.find(marker)?;
    let rest = text[pos + marker.len()..].trim_start();
    let end = rest.find(|c: char| !(c == '-' || c.is_ascii_digit())).unwrap_or(rest.len());
    rest[..end].parse::<i32>().ok()
}

fn kind_for_platform_error(err: &(dyn std::error::Error + Send + Sync + 'static), fallback: &'static str) -> &'static str {
    platform_error_code(err).and_then(kind_for_platform_code).unwrap_or(fallback)
}

fn keyring_error_kind(e: &keyring::Error) -> &'static str {
    match e {
        keyring::Error::PlatformFailure(inner) => kind_for_platform_error(&**inner, "PlatformFailure"),
        keyring::Error::NoStorageAccess(inner) => kind_for_platform_error(&**inner, "NoStorageAccess"),
        keyring::Error::NoEntry => "NoEntry",
        keyring::Error::BadEncoding(_) => "BadEncoding",
        keyring::Error::BadDataFormat(_, inner) => kind_for_platform_error(&**inner, "BadDataFormat"),
        keyring::Error::BadStoreFormat(_) => "BadStoreFormat",
        keyring::Error::TooLong(_, _) => "TooLong",
        keyring::Error::Invalid(_, _) => "Invalid",
        keyring::Error::Ambiguous(_) => "Ambiguous",
        keyring::Error::NoDefaultStore => "NoDefaultStore",
        keyring::Error::NotSupportedByStore(_) => "NotSupportedByStore",
        _ => "Unknown",
    }
}

fn keychain_remedy(kind: &str) -> Option<&'static str> {
    match kind {
        "UserDenied" => Some("click Always Allow in the keychain prompt to grant access, or set SONIOX_FORCE_CONFIG_BACKEND=1 to use the config file instead"),
        "InteractionNotAllowed" => Some("unlock the keychain or allow user interaction (click Always Allow in the keychain prompt), or set SONIOX_FORCE_CONFIG_BACKEND=1 to use the config file instead"),
        _ => None,
    }
}

fn remedy_suffix(kind: &str) -> String {
    match keychain_remedy(kind) {
        Some(hint) => format!("; hint: {hint}"),
        None => String::new(),
    }
}

fn keychain_warning(e: &StoreError) -> String {
    format!("keychain: {} (kind: {}){}", e.message, e.kind, remedy_suffix(&e.kind))
}

fn keychain_prompt_denied() -> bool {
    std::env::var(KEYCHAIN_PROMPT_ENV).map(|v| v.trim().eq_ignore_ascii_case("deny")).unwrap_or(false)
}

#[cfg(target_os = "macos")]
fn disable_keychain_interaction_if_denied() -> Option<security_framework::os::macos::keychain::KeychainUserInteractionLock> {
    if keychain_prompt_denied() {
        security_framework::os::macos::keychain::SecKeychain::disable_user_interaction().ok()
    } else {
        None
    }
}

#[cfg(not(target_os = "macos"))]
fn disable_keychain_interaction_if_denied() -> Option<std::convert::Infallible> {
    let _ = keychain_prompt_denied();
    None
}

#[allow(dead_code)] // backend() is part of the store interface; reserved for diagnostics
pub trait TokenStore: Send + Sync {
    fn backend(&self) -> &'static str;
    fn get(&self) -> StoreResult<Option<ApiKey>>;
    fn set(&self, key: &ApiKey) -> StoreResult<()>;
    /// Idempotent: deleting an absent entry is success.
    fn delete(&self) -> StoreResult<()>;
    /// Presence check without reading the secret. Default: unknown (false).
    fn peek_present(&self) -> Result<bool, StoreError> {
        Ok(false)
    }
}

/// OS keychain backend (keyring crate, service `soniox-cli`, account `default`).
pub struct KeychainStore;

impl KeychainStore {
    fn entry(&self) -> StoreResult<keyring::Entry> {
        keyring::Entry::new(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT).map_err(|e| StoreError {
            backend: "keychain",
            kind: keyring_error_kind(&e).to_string(),
            message: "could not open keychain entry".to_string(),
        })
    }
}

impl TokenStore for KeychainStore {
    fn backend(&self) -> &'static str { "keychain" }
    fn get(&self) -> StoreResult<Option<ApiKey>> {
        let entry = self.entry()?;
        // Keep the guard alive for the whole read: with
        // SONIOX_KEYCHAIN_PROMPT=deny this disables keychain UI prompts.
        let _interaction_guard = disable_keychain_interaction_if_denied();
        match entry.get_password() {
            Ok(raw) => {
                let t = raw.trim();
                if t.is_empty() { return Ok(None); }
                match ApiKey::validate(t) {
                    Ok(k) => Ok(Some(k)),
                    Err(_) => Err(StoreError {
                        backend: "keychain",
                        kind: "invalid_stored_token".to_string(),
                        message: "stored keychain token is not a valid API key".to_string(),
                    }),
                }
            }
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(StoreError {
                backend: "keychain",
                kind: keyring_error_kind(&e).to_string(),
                message: "keychain read failed; falling through to config file".to_string(),
            }),
        }
    }
    fn set(&self, key: &ApiKey) -> StoreResult<()> {
        self.entry()?.set_password(key.as_str()).map_err(|e| StoreError {
            backend: "keychain",
            kind: keyring_error_kind(&e).to_string(),
            message: "keychain write failed".to_string(),
        })
    }
    fn delete(&self) -> StoreResult<()> {
        match self.entry()?.delete_credential() {
            Ok(()) => Ok(()),
            Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(StoreError {
                backend: "keychain",
                kind: keyring_error_kind(&e).to_string(),
                message: "keychain delete failed".to_string(),
            }),
        }
    }
    fn peek_present(&self) -> Result<bool, StoreError> {
        #[cfg(target_os = "macos")]
        {
            use security_framework::item::{ItemClass, ItemSearchOptions};
            // Attributes-only search: matches presence without load_data,
            // so the secret is never read (and no password prompt is needed
            // merely to learn whether an entry exists).
            match ItemSearchOptions::new()
                .class(ItemClass::generic_password())
                .service(KEYCHAIN_SERVICE)
                .account(KEYCHAIN_ACCOUNT)
                .limit(1_i64)
                .load_attributes(true)
                .load_data(false)
                .search()
            {
                Ok(results) => Ok(!results.is_empty()),
                // errSecItemNotFound (-25300): absent, not an error.
                Err(e) if e.code() == -25300 => Ok(false),
                Err(e) => Err(StoreError {
                    backend: "keychain",
                    kind: kind_for_platform_code(e.code())
                        .unwrap_or("PlatformFailure")
                        .to_string(),
                    message: "keychain peek failed".to_string(),
                }),
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            Ok(false)
        }
    }
}

/// Config-file backend.
pub struct ConfigStore {
    pub file: ConfigFile,
}

impl TokenStore for ConfigStore {
    fn backend(&self) -> &'static str { "config" }
    fn get(&self) -> StoreResult<Option<ApiKey>> {
        match self.file.read_token() {
            ConfigRead::Token(k) => Ok(Some(k)),
            ConfigRead::Absent => Ok(None),
            ConfigRead::Warning { kind, message } => Err(StoreError {
                backend: "config",
                kind: kind.to_string(),
                message,
            }),
        }
    }
    fn set(&self, key: &ApiKey) -> StoreResult<()> {
        self.file.write_token(key).map_err(|e| StoreError {
            backend: "config",
            kind: "io".to_string(),
            message: e.to_string(),
        })
    }
    fn delete(&self) -> StoreResult<()> {
        self.file.delete_token().map_err(|e| StoreError {
            backend: "config",
            kind: "io".to_string(),
            message: e.to_string(),
        })
    }
    fn peek_present(&self) -> Result<bool, StoreError> {
        // Metadata only; never reads the file contents.
        Ok(self.file.exists())
    }
}

/// In-memory store for tests. Optionally fails `get` with a chosen kind to
/// exercise fallthrough.
#[derive(Clone, Default)]
pub struct MemoryStore {
    value: std::sync::Arc<Mutex<Option<ApiKey>>>,
    pub fail_get_kind: Option<String>,
    backend_name: &'static str,
}

#[allow(dead_code)]
impl MemoryStore {
    pub fn new(backend_name: &'static str, initial: Option<ApiKey>) -> Self {
        Self { value: std::sync::Arc::new(Mutex::new(initial)), fail_get_kind: None, backend_name }
    }
}

impl TokenStore for MemoryStore {
    fn backend(&self) -> &'static str { self.backend_name }
    fn get(&self) -> StoreResult<Option<ApiKey>> {
        if let Some(kind) = &self.fail_get_kind {
            return Err(StoreError { backend: self.backend_name, kind: kind.clone(), message: "injected get failure".to_string() });
        }
        let guard = self.value.lock().unwrap();
        match &*guard {
            Some(k) => Ok(Some(ApiKey::from_raw_unchecked(k.as_str().to_string()))),
            None => Ok(None),
        }
    }
    fn set(&self, key: &ApiKey) -> StoreResult<()> {
        *self.value.lock().unwrap() = Some(ApiKey::from_raw_unchecked(key.as_str().to_string()));
        Ok(())
    }
    fn delete(&self) -> StoreResult<()> {
        *self.value.lock().unwrap() = None;
        Ok(())
    }
    fn peek_present(&self) -> Result<bool, StoreError> {
        Ok(self.value.lock().unwrap().is_some())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source { Env, Keychain, Config }

impl Source {
    pub fn as_str(&self) -> &'static str {
        match self { Source::Env => "env", Source::Keychain => "keychain", Source::Config => "config" }
    }
}

#[derive(Debug, Clone)]
pub struct StoredInfo {
    pub backend: &'static str,
    pub masked: String,
}

#[derive(Debug)]
pub struct ResolvedAuth {
    pub key: Option<ApiKey>,
    pub source: Option<Source>,
    pub env_override: bool,
    pub stored: Vec<StoredInfo>,
    pub warnings: Vec<String>,
}

/// How much probing resolution does.
/// - `Operational`: for commands that only need a usable key. A valid env
///   key short-circuits with no store reads at all; a keychain hit skips
///   the config read entirely.
/// - `Full`: probe every store and fill `stored` (auth status).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolveMode {
    Operational,
    Full,
}

/// Resolve with injected env lookup and stores (tests never touch the real
/// keychain or real ~/.config through this path). Full mode.
#[allow(dead_code)] // Full-mode wrapper used by tests; operational code calls resolve_auth_with
pub fn resolve_auth<F: Fn(&str) -> Option<String>>(
    env_fn: &F,
    keychain: Option<&dyn TokenStore>,
    config: &dyn TokenStore,
) -> ResolvedAuth {
    resolve_auth_with(env_fn, keychain, config, ResolveMode::Full)
}

pub fn resolve_auth_with<F: Fn(&str) -> Option<String>>(
    env_fn: &F,
    keychain: Option<&dyn TokenStore>,
    config: &dyn TokenStore,
    mode: ResolveMode,
) -> ResolvedAuth {
    let mut warnings = Vec::new();
    // Empty/whitespace-only env is treated as unset (no warning); a
    // present-but-invalid value warns and is ignored.
    let mut env_key: Option<ApiKey> = None;
    if let Some(raw) = env_fn(ENV_VAR) {
        if !raw.trim().is_empty() {
            match ApiKey::validate(&raw) {
                Ok(k) => env_key = Some(k),
                Err(e) => warnings.push(format!(
                    "SONIOX_API_KEY environment variable is invalid: {e}; ignoring it"
                )),
            }
        }
    }
    let env_override = env_key.is_some();

    // Operational short-circuit: a valid env key needs no store reads.
    if mode == ResolveMode::Operational {
        if let Some(k) = env_key {
            return ResolvedAuth {
                key: Some(k),
                source: Some(Source::Env),
                env_override: true,
                stored: Vec::new(),
                warnings,
            };
        }
    }

    let mut stored = Vec::new();
    let mut keychain_key: Option<ApiKey> = None;
    let mut config_key: Option<ApiKey> = None;

    if let Some(kc) = keychain {
        match kc.get() {
            Ok(Some(k)) => { stored.push(StoredInfo { backend: "keychain", masked: k.masked() }); keychain_key = Some(k); }
            Ok(None) => {}
            Err(e) => warnings.push(keychain_warning(&e)),
        }
    }

    // Operational: a keychain hit makes the config store irrelevant.
    if !(mode == ResolveMode::Operational && keychain_key.is_some()) {
        match config.get() {
            Ok(Some(k)) => { stored.push(StoredInfo { backend: "config", masked: k.masked() }); config_key = Some(k); }
            Ok(None) => {}
            Err(e) => warnings.push(format!("config: {} (kind: {})", e.message, e.kind)),
        }
    }

    let (key, source) = if let Some(k) = env_key {
        (Some(k), Some(Source::Env))
    } else if let Some(k) = keychain_key {
        (Some(k), Some(Source::Keychain))
    } else if let Some(k) = config_key {
        (Some(k), Some(Source::Config))
    } else {
        (None, None)
    };
    ResolvedAuth { key, source, env_override, stored, warnings }
}

/// Prompt-free presence check: does a usable key exist, and where from —
/// without reading any secret (Keychain peek is attributes-only).
pub struct PeekedAuth {
    pub present: bool,
    pub source: Option<Source>,
    pub masked: Option<String>,
    pub env_override: bool,
    pub stored: Vec<StoredInfo>,
    pub warnings: Vec<String>,
}

pub fn peek_auth<F: Fn(&str) -> Option<String>>(
    env_fn: &F,
    keychain: Option<&dyn TokenStore>,
    config: &dyn TokenStore,
) -> PeekedAuth {
    let mut warnings = Vec::new();
    let env_raw = env_fn(ENV_VAR).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    let mut masked: Option<String> = None;
    let mut env_override = false;
    let mut source: Option<Source> = None;
    if let Some(raw) = env_raw {
        match ApiKey::validate(&raw) {
            Ok(k) => {
                masked = Some(k.masked());
                env_override = true;
                source = Some(Source::Env);
            }
            Err(e) => warnings.push(format!("SONIOX_API_KEY environment variable is invalid: {e}; ignoring it")),
        }
    }
    let mut stored = Vec::new();
    let mut kc_present = false;
    let mut cfg_present = false;
    if let Some(kc) = keychain {
        match kc.peek_present() {
            Ok(true) => {
                kc_present = true;
                stored.push(StoredInfo { backend: "keychain", masked: "(not read)".to_string() });
            }
            Ok(false) => {}
            Err(e) => warnings.push(format!("keychain: {} (kind: {})", e.message, e.kind)),
        }
    }
    match config.peek_present() {
        Ok(true) => {
            cfg_present = true;
            stored.push(StoredInfo { backend: "config", masked: "(not read)".to_string() });
        }
        Ok(false) => {}
        Err(e) => warnings.push(format!("config: {} (kind: {})", e.message, e.kind)),
    }
    if source.is_none() {
        source = if kc_present {
            Some(Source::Keychain)
        } else if cfg_present {
            Some(Source::Config)
        } else {
            None
        };
    }
    PeekedAuth { present: source.is_some(), source, masked, env_override, stored, warnings }
}

pub struct LoginOutcome {
    pub source: Source,
    pub warning: Option<String>,
}

/// Store a freshly validated key. Tries the keychain first; on success the
/// config-file token is removed best-effort. On keychain failure, deletes
/// any stale keychain entry best-effort before falling back to the atomic
/// config write with a warning (if that delete fails, the warning says the
/// old entry still takes precedence). With no keychain backend
/// (force-config seam), writes config directly.
pub fn store_login(
    key: &ApiKey,
    keychain: Option<&dyn TokenStore>,
    config: &dyn TokenStore,
) -> StoreResult<LoginOutcome> {
    if let Some(kc) = keychain {
        match kc.set(key) {
            Ok(()) => {
                let warning = match config.delete() {
                    Ok(()) => None,
                    Err(e) => Some(format!("stored in keychain, but could not remove config-file token ({e})")),
                };
                return Ok(LoginOutcome { source: Source::Keychain, warning });
            }
            Err(e) => {
                // Best-effort delete of any stale keychain entry BEFORE the
                // config fallback: otherwise the old keychain key would
                // silently take precedence over the newly stored config key.
                let delete_result = kc.delete();
                config.set(key)?;
                let warning = match delete_result {
                    Ok(()) => format!(
                        "keychain unavailable ({}: {}); stored in config file instead{}",
                        e.kind,
                        e.message,
                        remedy_suffix(&e.kind)
                    ),
                    Err(de) => format!(
                        "keychain unavailable ({}: {}); stored in config file instead, but the old keychain entry still takes precedence over the config file because it could not be deleted ({}: {}){} — run `soniox auth logout` then `soniox auth login` again",
                        e.kind,
                        e.message,
                        de.kind,
                        de.message,
                        remedy_suffix(&e.kind)
                    ),
                };
                return Ok(LoginOutcome { source: Source::Config, warning: Some(warning) });
            }
        }
    }
    config.set(key)?;
    Ok(LoginOutcome { source: Source::Config, warning: None })
}

/// Delete from both backends. Returns failure messages naming the backend;
/// absent entries are success (idempotent).
pub fn logout_stores(keychain: Option<&dyn TokenStore>, config: &dyn TokenStore) -> Vec<String> {
    let mut failures = Vec::new();
    if let Some(kc) = keychain {
        if let Err(e) = kc.delete() {
            failures.push(format!("keychain: {e}"));
        }
    }
    if let Err(e) = config.delete() {
        failures.push(format!("config: {e}"));
    }
    failures
}

/// Test/hermeticity seam, read from the environment:
/// - `SONIOX_FORCE_CONFIG_BACKEND=1|true|yes|on` — skip the OS keychain
///   entirely (login writes config only; resolution never probes keychain;
///   logout deletes config only). Use for CI/smoke tests.
/// - `SONIOX_CONFIG_DIR=<path>` — config dir override (see config.rs).
#[derive(Debug, Clone)]
pub struct StorageSeams {
    pub force_config: bool,
    pub config_dir: std::path::PathBuf,
}

impl StorageSeams {
    pub fn from_env<F: Fn(&str) -> Option<String>>(env_fn: &F) -> Self {
        let force_config = env_fn(FORCE_CONFIG_ENV)
            .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"))
            .unwrap_or(false);
        Self { force_config, config_dir: default_config_dir(env_fn) }
    }
    pub fn from_std_env() -> Self {
        Self::from_env(&|k: &str| std::env::var(k).ok())
    }
    /// Build the production store pair honoring the seam.
    pub fn backends(&self) -> (Option<Box<dyn TokenStore>>, Box<dyn TokenStore>) {
        let config: Box<dyn TokenStore> = Box::new(ConfigStore { file: ConfigFile::new(self.config_dir.clone()) });
        let keychain: Option<Box<dyn TokenStore>> = if self.force_config { None } else { Some(Box::new(KeychainStore)) };
        (keychain, config)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn key(raw: &str) -> ApiKey { ApiKey::validate(raw).unwrap() }
    fn env_map(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let m: HashMap<String, String> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        move |k: &str| m.get(k).cloned()
    }

    struct CountingStore {
        inner: MemoryStore,
        gets: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }
    impl CountingStore {
        fn new(backend: &'static str, initial: Option<ApiKey>) -> (Self, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
            let gets = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            (Self { inner: MemoryStore::new(backend, initial), gets: gets.clone() }, gets)
        }
    }
    impl TokenStore for CountingStore {
        fn backend(&self) -> &'static str { self.inner.backend() }
        fn get(&self) -> StoreResult<Option<ApiKey>> {
            self.gets.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.inner.get()
        }
        fn set(&self, key: &ApiKey) -> StoreResult<()> { self.inner.set(key) }
        fn delete(&self) -> StoreResult<()> { self.inner.delete() }
    }
    fn get_count(c: &std::sync::Arc<std::sync::atomic::AtomicUsize>) -> usize {
        c.load(std::sync::atomic::Ordering::SeqCst)
    }

    #[test]
    fn mask_fake_token() {
        assert_eq!(key("fake-token-1234").masked(), "••••1234");
        assert_eq!(key("abcd").masked(), "••••");
        assert_eq!(key("abcde").masked(), "••••bcde");
    }

    #[test]
    fn validation_rules() {
        assert!(key("fake-token-1234").as_str() == "fake-token-1234");
        assert!(matches!(ApiKey::validate(""), Err(ValidationError::Empty)));
        assert!(matches!(ApiKey::validate("   "), Err(ValidationError::Empty)));
        assert!(matches!(ApiKey::validate("has space"), Err(ValidationError::Whitespace)));
        assert!(matches!(ApiKey::validate("tab\tinside"), Err(ValidationError::Whitespace)));
        assert!(matches!(ApiKey::validate(&"x".repeat(1025)), Err(ValidationError::TooLong { len: 1025 })));
        assert!(ApiKey::validate(&"x".repeat(1024)).is_ok());
        assert!(matches!(ApiKey::validate("snx_temp_abc123"), Err(ValidationError::Temporary)));
        assert_eq!(key("  fake-token-1234 \n").as_str(), "fake-token-1234");
        let e = ApiKey::validate("snx_temp_secretvalue").unwrap_err().to_string();
        assert!(!e.contains("secretvalue"), "{e}");
    }

    #[test]
    fn debug_and_redact_never_contain_full_token() {
        let k = key("fake-token-1234");
        assert!(!format!("{k:?}").contains("fake-token-1234"));
        assert!(!k.masked().contains("fake-token-1234"));
        let r = redact("boom fake-token-1234 again fake-token-1234", &k);
        assert!(!r.contains("fake-token-1234"), "{r}");
        assert!(r.contains("1234"));
    }

    #[test]
    fn precedence_env_over_keychain_over_config() {
        let kc = MemoryStore::new("keychain", Some(key("keychain-key-AAAA")));
        let cfg = MemoryStore::new("config", Some(key("config-key-BBBB")));
        let env = env_map(&[("SONIOX_API_KEY", "env-key-CCCC")]);
        let r = resolve_auth(&env, Some(&kc), &cfg);
        assert_eq!(r.source, Some(Source::Env));
        assert_eq!(r.key.unwrap().masked(), "••••CCCC");
        assert!(r.env_override);
        assert_eq!(r.stored.len(), 2);
        let stored_json = format!("{:?}", r.stored);
        assert!(!stored_json.contains("keychain-key-AAAA") && !stored_json.contains("config-key-BBBB") && !stored_json.contains("env-key-CCCC"));
        let env = env_map(&[]);
        let r = resolve_auth(&env, Some(&kc), &cfg);
        assert_eq!(r.source, Some(Source::Keychain));
        let env = env_map(&[("SONIOX_API_KEY", "")]);
        let r = resolve_auth(&env, Some(&kc), &cfg);
        assert_eq!(r.source, Some(Source::Keychain));
        assert!(!r.env_override);
        let kc_empty = MemoryStore::new("keychain", None);
        let env = env_map(&[]);
        let r = resolve_auth(&env, Some(&kc_empty), &cfg);
        assert_eq!(r.source, Some(Source::Config));
        let cfg_empty = MemoryStore::new("config", None);
        let r = resolve_auth(&env, Some(&kc_empty), &cfg_empty);
        assert!(r.key.is_none() && r.source.is_none());
    }

    #[test]
    fn keychain_error_falls_through_with_kind_only() {
        let mut kc = MemoryStore::new("keychain", Some(key("keychain-key-AAAA")));
        kc.fail_get_kind = Some("PlatformFailure".to_string());
        let cfg = MemoryStore::new("config", Some(key("config-key-BBBB")));
        let env = env_map(&[]);
        let r = resolve_auth(&env, Some(&kc), &cfg);
        assert_eq!(r.source, Some(Source::Config));
        assert_eq!(r.warnings.len(), 1);
        assert!(r.warnings[0].contains("PlatformFailure"), "{}", r.warnings[0]);
        assert!(!r.warnings[0].contains("keychain-key-AAAA"));
    }

    #[test]
    fn login_falls_back_to_config_when_keychain_fails() {
        struct FailingSet(MemoryStore);
        impl TokenStore for FailingSet {
            fn backend(&self) -> &'static str { "keychain" }
            fn get(&self) -> StoreResult<Option<ApiKey>> { self.0.get() }
            fn set(&self, _key: &ApiKey) -> StoreResult<()> {
                Err(StoreError { backend: "keychain", kind: "NoStorageAccess".into(), message: "injected".into() })
            }
            fn delete(&self) -> StoreResult<()> { self.0.delete() }
        }
        let kc = FailingSet(MemoryStore::new("keychain", None));
        let cfg = MemoryStore::new("config", None);
        let out = store_login(&key("fake-token-1234"), Some(&kc), &cfg).unwrap();
        assert_eq!(out.source, Source::Config);
        assert!(out.warning.unwrap().contains("NoStorageAccess"));
        let env = env_map(&[]);
        let r = resolve_auth(&env, Some(&kc), &cfg);
        assert_eq!(r.source, Some(Source::Config));
    }

    #[test]
    fn force_config_seam_parsing() {
        let env = env_map(&[("SONIOX_FORCE_CONFIG_BACKEND", "1"), ("SONIOX_CONFIG_DIR", "/tmp/seam-dir")]);
        let s = StorageSeams::from_env(&env);
        assert!(s.force_config);
        assert_eq!(s.config_dir, std::path::PathBuf::from("/tmp/seam-dir"));
        let env = env_map(&[("SONIOX_FORCE_CONFIG_BACKEND", "0")]);
        assert!(!StorageSeams::from_env(&env).force_config);
    }

    #[test]
    fn keyring_error_kind_names() {
        assert_eq!(keyring_error_kind(&keyring::Error::NoEntry), "NoEntry");
        assert_eq!(keyring_error_kind(&keyring::Error::NoDefaultStore), "NoDefaultStore");
        let io: Box<dyn std::error::Error + Send + Sync> = Box::new(std::io::Error::new(std::io::ErrorKind::Other, "x"));
        assert_eq!(keyring_error_kind(&keyring::Error::PlatformFailure(io)), "PlatformFailure");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn platform_error_code_kinds() {
        for (code, expected) in [(-128, "UserDenied"), (-25293, "AuthFailed"), (-25308, "InteractionNotAllowed"), (-36, "PlatformFailure")] {
            let err: Box<dyn std::error::Error + Send + Sync> = Box::new(security_framework::base::Error::from_code(code));
            assert_eq!(keyring_error_kind(&keyring::Error::PlatformFailure(err)), expected, "code {code}");
        }
    }

    #[test]
    fn operational_env_short_circuit_never_calls_get() {
        let (kc, kc_gets) = CountingStore::new("keychain", Some(key("keychain-key-AAAA")));
        let (cfg, cfg_gets) = CountingStore::new("config", Some(key("config-key-BBBB")));
        let env = env_map(&[("SONIOX_API_KEY", "env-key-CCCC")]);
        let r = resolve_auth_with(&env, Some(&kc), &cfg, ResolveMode::Operational);
        assert_eq!(r.source, Some(Source::Env));
        assert!(r.env_override);
        assert!(r.stored.is_empty());
        assert!(r.warnings.is_empty(), "{:?}", r.warnings);
        assert_eq!(get_count(&kc_gets), 0);
        assert_eq!(get_count(&cfg_gets), 0);
        // Full mode (the resolve_auth default) still probes both stores.
        let r = resolve_auth(&env, Some(&kc), &cfg);
        assert_eq!(r.source, Some(Source::Env));
        assert_eq!(r.stored.len(), 2);
        assert_eq!(get_count(&kc_gets), 1);
        assert_eq!(get_count(&cfg_gets), 1);
    }

    #[test]
    fn operational_keychain_hit_skips_config_get() {
        let (kc, kc_gets) = CountingStore::new("keychain", Some(key("keychain-key-AAAA")));
        let (cfg, cfg_gets) = CountingStore::new("config", Some(key("config-key-BBBB")));
        let env = env_map(&[]);
        let r = resolve_auth_with(&env, Some(&kc), &cfg, ResolveMode::Operational);
        assert_eq!(r.source, Some(Source::Keychain));
        assert_eq!(r.stored.len(), 1);
        assert_eq!(r.stored[0].backend, "keychain");
        assert_eq!(get_count(&kc_gets), 1);
        assert_eq!(get_count(&cfg_gets), 0);
        // Keychain miss falls through to the config probe.
        let (kc_empty, kc_empty_gets) = CountingStore::new("keychain", None);
        let (cfg2, cfg2_gets) = CountingStore::new("config", Some(key("config-key-BBBB")));
        let r = resolve_auth_with(&env, Some(&kc_empty), &cfg2, ResolveMode::Operational);
        assert_eq!(r.source, Some(Source::Config));
        assert_eq!(get_count(&kc_empty_gets), 1);
        assert_eq!(get_count(&cfg2_gets), 1);
    }

    #[test]
    fn env_invalid_warns_and_falls_through_to_config() {
        let kc = MemoryStore::new("keychain", None);
        let cfg = MemoryStore::new("config", Some(key("config-key-BBBB")));
        let env = env_map(&[("SONIOX_API_KEY", "snx_temp_abc123secret")]);
        for mode in [ResolveMode::Operational, ResolveMode::Full] {
            let r = resolve_auth_with(&env, Some(&kc), &cfg, mode);
            assert_eq!(r.source, Some(Source::Config));
            assert!(!r.env_override);
            assert_eq!(r.key.as_ref().unwrap().masked(), "••••BBBB");
            assert_eq!(r.warnings.len(), 1, "{mode:?}: {:?}", r.warnings);
            assert!(r.warnings[0].contains("SONIOX_API_KEY environment variable is invalid:"), "{}", r.warnings[0]);
            assert!(r.warnings[0].contains("; ignoring it"), "{}", r.warnings[0]);
            assert!(!r.warnings[0].contains("abc123secret"), "{}", r.warnings[0]);
        }
    }

    #[test]
    fn user_denied_warning_includes_remedy() {
        let mut kc = MemoryStore::new("keychain", None);
        kc.fail_get_kind = Some("UserDenied".to_string());
        let cfg = MemoryStore::new("config", Some(key("config-key-BBBB")));
        let env = env_map(&[]);
        let r = resolve_auth(&env, Some(&kc), &cfg);
        assert_eq!(r.warnings.len(), 1);
        assert!(r.warnings[0].contains("UserDenied"), "{}", r.warnings[0]);
        assert!(r.warnings[0].contains("Always Allow"), "{}", r.warnings[0]);
        assert!(r.warnings[0].contains("SONIOX_FORCE_CONFIG_BACKEND=1"), "{}", r.warnings[0]);
    }

    #[test]
    fn store_login_fallback_deletes_stale_keychain_entry() {
        struct FailingSet {
            inner: MemoryStore,
            fail_delete: bool,
            events: std::sync::Arc<Mutex<Vec<String>>>,
        }
        impl TokenStore for FailingSet {
            fn backend(&self) -> &'static str { "keychain" }
            fn get(&self) -> StoreResult<Option<ApiKey>> { self.inner.get() }
            fn set(&self, _key: &ApiKey) -> StoreResult<()> {
                Err(StoreError { backend: "keychain", kind: "NoStorageAccess".into(), message: "injected".into() })
            }
            fn delete(&self) -> StoreResult<()> {
                self.events.lock().unwrap().push("kc-delete".to_string());
                if self.fail_delete {
                    Err(StoreError { backend: "keychain", kind: "PlatformFailure".into(), message: "injected delete failure".into() })
                } else {
                    self.inner.delete()
                }
            }
        }
        struct RecordingConfig {
            inner: MemoryStore,
            events: std::sync::Arc<Mutex<Vec<String>>>,
        }
        impl TokenStore for RecordingConfig {
            fn backend(&self) -> &'static str { "config" }
            fn get(&self) -> StoreResult<Option<ApiKey>> { self.inner.get() }
            fn set(&self, key: &ApiKey) -> StoreResult<()> {
                self.events.lock().unwrap().push("config-set".to_string());
                self.inner.set(key)
            }
            fn delete(&self) -> StoreResult<()> { self.inner.delete() }
        }

        // Delete succeeds: stale entry gone, normal fallback warning,
        // and the delete happens before the config write.
        let events = std::sync::Arc::new(Mutex::new(Vec::new()));
        let kc = FailingSet { inner: MemoryStore::new("keychain", Some(key("old-keychain-OLD1"))), fail_delete: false, events: events.clone() };
        let cfg = RecordingConfig { inner: MemoryStore::new("config", None), events: events.clone() };
        let out = store_login(&key("fake-token-1234"), Some(&kc), &cfg).unwrap();
        assert_eq!(out.source, Source::Config);
        let warning = out.warning.unwrap();
        assert!(warning.contains("stored in config file instead"), "{warning}");
        assert!(!warning.contains("still takes precedence"), "{warning}");
        assert!(kc.get().unwrap().is_none(), "stale keychain entry must be deleted");
        assert_eq!(cfg.get().unwrap().unwrap().masked(), "••••1234");
        assert_eq!(*events.lock().unwrap(), vec!["kc-delete".to_string(), "config-set".to_string()]);

        // Delete fails: warning must say the old entry still takes
        // precedence and how to fix it; the old entry remains.
        let events = std::sync::Arc::new(Mutex::new(Vec::new()));
        let kc = FailingSet { inner: MemoryStore::new("keychain", Some(key("old-keychain-OLD1"))), fail_delete: true, events: events.clone() };
        let cfg = RecordingConfig { inner: MemoryStore::new("config", None), events: events.clone() };
        let out = store_login(&key("fake-token-1234"), Some(&kc), &cfg).unwrap();
        assert_eq!(out.source, Source::Config);
        let warning = out.warning.unwrap();
        assert!(warning.contains("still takes precedence"), "{warning}");
        assert!(warning.contains("`soniox auth logout`"), "{warning}");
        assert!(warning.contains("`soniox auth login`"), "{warning}");
        assert_eq!(kc.get().unwrap().unwrap().masked(), "••••OLD1");
        assert_eq!(cfg.get().unwrap().unwrap().masked(), "••••1234");
        assert_eq!(*events.lock().unwrap(), vec!["kc-delete".to_string(), "config-set".to_string()]);
    }

    #[test]
    fn peek_present_memory_store() {
        let store = MemoryStore::new("config", None);
        assert_eq!(store.peek_present().unwrap(), false);
        store.set(&key("fake-token-1234")).unwrap();
        assert_eq!(store.peek_present().unwrap(), true);
        store.delete().unwrap();
        assert_eq!(store.peek_present().unwrap(), false);
        let seeded = MemoryStore::new("keychain", Some(key("fake-token-1234")));
        assert_eq!(seeded.peek_present().unwrap(), true);
    }
}