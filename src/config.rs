//! Runtime configuration, loaded from `dartpijl.toml`.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use anyhow::Context;
use ipnet::IpNet;
use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Path of the SQLite database file.
    #[serde(default = "default_database_path")]
    pub database_path: PathBuf,

    /// Address the HTTP server binds to.
    #[serde(default = "default_bind")]
    pub bind: SocketAddr,

    /// Public base URL, used to build invite links (no trailing slash).
    #[serde(default = "default_public_url")]
    pub public_url: String,

    /// Reverse proxies whose `X-Forwarded-For` header is trusted.
    #[serde(default)]
    pub trusted_proxies: Vec<IpNet>,

    /// No longer used (v0.1.5 and earlier had a separate admin listener for
    /// `tailscale serve`). Still accepted so older config files load; the
    /// server logs a warning when one is set.
    #[serde(default)]
    pub admin_bind: Option<toml::Value>,
    /// No longer used; see `admin_bind`.
    #[serde(default)]
    pub admin_subnets: Option<toml::Value>,
    /// No longer used; see `admin_bind`.
    #[serde(default)]
    pub admin_public: Option<toml::Value>,

    /// Set the `Secure` flag on cookies. Only disable for local development.
    #[serde(default = "default_true")]
    pub cookie_secure: bool,

    /// Session lifetime in days.
    #[serde(default = "default_session_days")]
    pub session_days: i64,

    /// Directory for the hourly snapshots; defaults to `backup/` next to the
    /// database file.
    #[serde(default)]
    pub backup_dir: Option<PathBuf>,

    /// Number of snapshots to keep.
    #[serde(default = "default_backup_keep")]
    pub backup_keep: usize,

    /// DataSportsAPI secret key (`sk_live_…`). With a key, results, stats
    /// and start times are synced automatically. `DARTPIJL_DATASPORTSAPI_KEY`
    /// in the environment takes precedence.
    #[serde(default)]
    pub datasportsapi_key: Option<String>,

    /// DataSportsAPI base URL.
    #[serde(default = "default_datasportsapi_url")]
    pub datasportsapi_url: String,

    /// DataSportsAPI league id of the PDC World Championship.
    #[serde(default = "default_datasportsapi_league")]
    pub datasportsapi_league: i64,

    /// Minutes between syncs of today's matches.
    #[serde(default = "default_sync_interval")]
    pub sync_interval_minutes: u64,
}

fn default_database_path() -> PathBuf {
    PathBuf::from("dartpijl.db")
}

fn default_bind() -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], 8080))
}

fn default_public_url() -> String {
    "http://127.0.0.1:8080".to_owned()
}

fn default_true() -> bool {
    true
}

fn default_session_days() -> i64 {
    30
}

fn default_backup_keep() -> usize {
    48
}

fn default_datasportsapi_url() -> String {
    "https://api.datasportsapi.com".to_owned()
}

fn default_datasportsapi_league() -> i64 {
    195_852
}

fn default_sync_interval() -> u64 {
    20
}

impl Default for Config {
    fn default() -> Self {
        Self {
            database_path: default_database_path(),
            bind: default_bind(),
            admin_bind: None,
            public_url: default_public_url(),
            trusted_proxies: Vec::new(),
            admin_subnets: None,
            admin_public: None,
            cookie_secure: true,
            session_days: default_session_days(),
            backup_dir: None,
            backup_keep: default_backup_keep(),
            datasportsapi_key: None,
            datasportsapi_url: default_datasportsapi_url(),
            datasportsapi_league: default_datasportsapi_league(),
            sync_interval_minutes: default_sync_interval(),
        }
    }
}

impl Config {
    pub fn from_toml(text: &str) -> anyhow::Result<Self> {
        let mut config: Config = toml::from_str(text).context("invalid configuration")?;
        config.public_url = config.public_url.trim_end_matches('/').to_owned();
        Ok(config)
    }

    /// Settings in the file that no longer do anything (to warn about).
    pub fn obsolete_settings(&self) -> Vec<&'static str> {
        [
            ("admin_bind", self.admin_bind.is_some()),
            ("admin_subnets", self.admin_subnets.is_some()),
            ("admin_public", self.admin_public.is_some()),
        ]
        .into_iter()
        .filter_map(|(name, set)| set.then_some(name))
        .collect()
    }

    /// The sync key: environment first, then the config file. Empty = off.
    pub fn sync_key(&self) -> Option<String> {
        std::env::var("DARTPIJL_DATASPORTSAPI_KEY")
            .ok()
            .or_else(|| self.datasportsapi_key.clone())
            .map(|k| k.trim().to_owned())
            .filter(|k| !k.is_empty())
    }

    pub fn backup_dir(&self) -> PathBuf {
        self.backup_dir.clone().unwrap_or_else(|| {
            self.database_path
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .join("backup")
        })
    }

    pub fn load(path: &Path) -> anyhow::Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("cannot read config file {}", path.display()))?;
        Self::from_toml(&text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_config_uses_defaults() {
        let config = Config::from_toml("").expect("valid");
        assert_eq!(config.bind.port(), 8080);
        assert!(config.cookie_secure);
    }

    #[test]
    fn example_config_parses() {
        let text = include_str!("../dartpijl.example.toml");
        let config = Config::from_toml(text).expect("example config must parse");
        assert!(!config.public_url.ends_with('/'));
    }

    #[test]
    fn old_admin_settings_still_load() {
        let config = Config::from_toml(
            "admin_bind = \"127.0.0.1:8081\"\nadmin_subnets = [\"100.64.0.0/10\"]\nadmin_public = true",
        )
        .expect("older config files keep working");
        assert_eq!(
            config.obsolete_settings(),
            ["admin_bind", "admin_subnets", "admin_public"]
        );
        assert!(
            Config::from_toml("")
                .expect("valid")
                .obsolete_settings()
                .is_empty()
        );
    }

    #[test]
    fn unknown_keys_are_rejected() {
        assert!(Config::from_toml("bnid = \"0.0.0.0:80\"").is_err());
    }
}
