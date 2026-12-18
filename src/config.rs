//! Config-file token storage: `dirs::config_dir()/soniox/config.json`
//! (macOS: `~/Library/Application Support/soniox/config.json`,
//! Linux: `~/.config/soniox/config.json`), unless overridden via
//! `SONIOX_CONFIG_DIR` / `XDG_CONFIG_HOME` (see [`default_config_dir`]).
//!
//! Format: `{"version":1,"api_key":"..."}`. The file is written atomically
//! with mode 0600 inside a directory chmodded to 0700. On read, a symlink or a
//! file with any group/other permission bits fails closed (token refused).
//! A malformed file is treated as absent with a warning that never echoes
//! file contents.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::auth::ApiKey;

#[derive(Debug, Serialize, Deserialize)]
struct ConfigJson {
    version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    api_key: Option<String>,
}

/// Outcome of reading the config file. Warnings carry a stable `kind` string
/// for `auth status` and a human message that never contains file contents
/// or the token.
#[derive(Debug)]
pub enum ConfigRead {
    Token(ApiKey),
    Absent,
    Warning { kind: &'static str, message: String },
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("{0}")]
    Io(String),
}

pub struct ConfigFile {
    dir: PathBuf,
}

impl ConfigFile {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    #[allow(dead_code)]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn path(&self) -> PathBuf {
        self.dir.join("config.json")
    }

    /// Whether the config file exists (metadata only; contents are not read).
    pub fn exists(&self) -> bool {
        fs::symlink_metadata(self.path()).is_ok()
    }

    pub fn read_token(&self) -> ConfigRead {
        let path = self.path();
        let meta = match fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return ConfigRead::Absent,
            Err(e) => {
                return ConfigRead::Warning {
                    kind: "io",
                    message: format!("could not stat config file ({}); treating as absent", e.kind()),
                }
            }
        };
        if meta.file_type().is_symlink() {
            return ConfigRead::Warning {
                kind: "symlink",
                message: format!(
                    "config file {} is a symlink; refusing to read it — remove the symlink and run `soniox auth login` again",
                    path.display()
                ),
            };
        }
        let mode = meta.mode();
        if mode & 0o077 != 0 {
            return ConfigRead::Warning {
                kind: "permissions",
                message: format!(
                    "config file {} has mode {:04o}; refusing to read it — run `chmod 600 {}` (or re-login) and try again",
                    path.display(),
                    mode & 0o777,
                    path.display()
                ),
            };
        }
        let contents = match fs::read_to_string(&path) {
            Ok(c) => c,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return ConfigRead::Absent,
            Err(e) => {
                return ConfigRead::Warning {
                    kind: "io",
                    message: format!("could not read config file ({}); treating as absent", e.kind()),
                }
            }
        };
        let parsed: ConfigJson = match serde_json::from_str(&contents) {
            Ok(p) => p,
            Err(_) => {
                return ConfigRead::Warning {
                    kind: "malformed",
                    message: "config file is malformed; treating as absent — run `soniox auth login` again".to_string(),
                }
            }
        };
        if parsed.version != 1 {
            return ConfigRead::Warning {
                kind: "malformed",
                message: "config file has an unsupported version; treating as absent — run `soniox auth login` again".to_string(),
            };
        }
        match parsed.api_key {
            Some(raw) if !raw.trim().is_empty() => match ApiKey::validate(&raw) {
                Ok(key) => ConfigRead::Token(key),
                Err(_) => ConfigRead::Warning {
                    kind: "invalid_stored_token",
                    message: "stored config token is not a valid API key; treating as absent — run `soniox auth login` again".to_string(),
                },
            },
            _ => ConfigRead::Absent,
        }
    }

    /// Atomic write: create temp file (0600, create_new) in the same dir,
    /// write + sync, rename over config.json, chmod 0600, sync dir.
    pub fn write_token(&self, key: &ApiKey) -> Result<(), ConfigError> {
        fs::create_dir_all(&self.dir)
            .map_err(|e| ConfigError::Io(format!("could not create config dir {}: {e}", self.dir.display())))?;
        // chmod the soniox dir only (not ancestors).
        let _ = fs::set_permissions(&self.dir, fs::Permissions::from_mode(0o700));

        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let tmp_name = format!(".config.json.tmp.{}-{nanos}", std::process::id());
        let tmp_path = self.dir.join(&tmp_name);
        let target = self.path();

        let result = (|| -> Result<(), ConfigError> {
            let mut f = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&tmp_path)
                .map_err(|e| ConfigError::Io(format!("could not create temp config file: {e}")))?;
            let json = ConfigJson { version: 1, api_key: Some(key.as_str().to_string()) };
            let text = serde_json::to_string(&json).map_err(|e| ConfigError::Io(format!("could not serialize config: {e}")))?;
            f.write_all(text.as_bytes())
                .and_then(|()| f.write_all(b"\n"))
                .map_err(|e| ConfigError::Io(format!("could not write config file: {e}")))?;
            f.sync_all().map_err(|e| ConfigError::Io(format!("could not sync config file: {e}")))?;
            drop(f);
            fs::rename(&tmp_path, &target)
                .map_err(|e| ConfigError::Io(format!("could not install config file {}: {e}", target.display())))?;
            let _ = fs::set_permissions(&target, fs::Permissions::from_mode(0o600));
            if let Ok(d) = fs::File::open(&self.dir) {
                let _ = d.sync_all();
            }
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&tmp_path);
        }
        result
    }

    pub fn delete_token(&self) -> Result<(), ConfigError> {
        match fs::remove_file(self.path()) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(ConfigError::Io(format!("could not delete config file {}: {e}", self.path().display()))),
        }
    }
}

/// Resolve the config dir: `SONIOX_CONFIG_DIR` (test seam) >
/// `$XDG_CONFIG_HOME/soniox` > `dirs::config_dir()/soniox` > `~/.config/soniox`.
pub fn default_config_dir<F: Fn(&str) -> Option<String>>(env_fn: &F) -> PathBuf {
    if let Some(p) = env_fn("SONIOX_CONFIG_DIR").filter(|v| !v.trim().is_empty()) {
        return expand_tilde(PathBuf::from(p.trim()));
    }
    if let Some(x) = env_fn("XDG_CONFIG_HOME").filter(|v| !v.trim().is_empty()) {
        return PathBuf::from(x.trim()).join("soniox");
    }
    if let Some(c) = dirs::config_dir() {
        return c.join("soniox");
    }
    if let Some(h) = dirs::home_dir() {
        return h.join(".config").join("soniox");
    }
    PathBuf::from(".config").join("soniox")
}

fn expand_tilde(p: PathBuf) -> PathBuf {
    if let Ok(rest) = p.strip_prefix("~") {
        if let Some(h) = dirs::home_dir() {
            return h.join(rest);
        }
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::os::unix::fs::PermissionsExt;

    fn tempdir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let p = std::env::temp_dir().join(format!("soniox-cli-test-{tag}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&p).unwrap();
        p
    }

    fn fake_key() -> ApiKey {
        ApiKey::validate("fake-token-1234").unwrap()
    }

    #[test]
    fn write_read_roundtrip_and_perms() {
        let dir = tempdir("roundtrip");
        let cf = ConfigFile::new(dir.clone());
        cf.write_token(&fake_key()).unwrap();
        let file_mode = fs::metadata(cf.path()).unwrap().permissions().mode() & 0o777;
        assert_eq!(file_mode, 0o600, "config file must be 0600");
        let dir_mode = fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700, "config dir must be 0700");
        match cf.read_token() {
            ConfigRead::Token(k) => {
                assert_eq!(k.masked(), "\u{2022}\u{2022}\u{2022}\u{2022}1234");
                assert!(!format!("{k:?}").contains("fake-token-1234"));
            }
            other => panic!("expected Token, got {other:?}"),
        }
        // delete is idempotent
        cf.delete_token().unwrap();
        cf.delete_token().unwrap();
        assert!(matches!(cf.read_token(), ConfigRead::Absent));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn refuses_group_or_world_readable() {
        let dir = tempdir("perms");
        let cf = ConfigFile::new(dir.clone());
        cf.write_token(&fake_key()).unwrap();
        fs::set_permissions(cf.path(), fs::Permissions::from_mode(0o644)).unwrap();
        match cf.read_token() {
            ConfigRead::Warning { kind, message } => {
                assert_eq!(kind, "permissions");
                assert!(message.contains("chmod 600"), "{message}");
                assert!(!message.contains("fake-token-1234"));
            }
            other => panic!("expected Warning, got {other:?}"),
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn refuses_symlink() {
        let dir = tempdir("symlink");
        let cf = ConfigFile::new(dir.clone());
        let elsewhere = tempdir("symlink-target");
        fs::write(elsewhere.join("real.json"), "{\"version\":1,\"api_key\":\"fake-token-1234\"}").unwrap();
        std::os::unix::fs::symlink(elsewhere.join("real.json"), cf.path()).unwrap();
        match cf.read_token() {
            ConfigRead::Warning { kind, message } => {
                assert_eq!(kind, "symlink");
                assert!(!message.contains("fake-token-1234"));
            }
            other => panic!("expected Warning, got {other:?}"),
        }
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&elsewhere);
    }

    #[test]
    fn malformed_is_absent_and_never_echoes_contents() {
        let dir = tempdir("malformed");
        let cf = ConfigFile::new(dir.clone());
        fs::write(cf.path(), "{not json fake-token-1234").unwrap();
        fs::set_permissions(cf.path(), fs::Permissions::from_mode(0o600)).unwrap();
        match cf.read_token() {
            ConfigRead::Warning { kind, message } => {
                assert_eq!(kind, "malformed");
                assert!(!message.contains("fake-token-1234"), "must not echo contents: {message}");
                assert!(message.contains("auth login"));
            }
            other => panic!("expected Warning, got {other:?}"),
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_dir_seams() {
        {
            let m: HashMap<String, String> = HashMap::from([
                ("SONIOX_CONFIG_DIR".to_string(), "/tmp/xyz-soniox".to_string()),
                ("XDG_CONFIG_HOME".to_string(), "/tmp/xdg".to_string()),
            ]);
            let get = |k: &str| m.get(k).cloned();
            assert_eq!(default_config_dir(&get), PathBuf::from("/tmp/xyz-soniox"));
        }
        {
            let m: HashMap<String, String> = HashMap::from([
                ("XDG_CONFIG_HOME".to_string(), "/tmp/xdg".to_string()),
            ]);
            let get = |k: &str| m.get(k).cloned();
            assert_eq!(default_config_dir(&get), PathBuf::from("/tmp/xdg/soniox"));
        }
    }
}
