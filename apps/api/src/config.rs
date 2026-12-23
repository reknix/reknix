//! Configuration loading from environment variables, mirroring the Go
//! implementation (internal/config/config.go). Zero external dependencies;
//! fails fast at startup with sane defaults for every local override.

use std::env;
use std::str::FromStr;
use std::time::Duration;

use axum::http::{HeaderName, HeaderValue};

/// A hundred years. More would leave the range of dates.
const MAX_RETENTION_DAYS: i64 = 36_500;

/// Root configuration object.
#[derive(Debug, Clone)]
pub struct Config {
    pub server: ServerConfig,
    pub database: DatabaseConfig,
    pub storage: StorageConfig,
    pub auth: AuthConfig,
    pub limits: LimitConfig,
    pub log: LogConfig,
}

/// HTTP server settings.
#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub port: u16,
    pub max_body_bytes: usize,
    /// Websites whose games may send events, such as `https://play.example.com`,
    /// or only `*` for all. A browser asks for this when the game is on another
    /// address than the server.
    pub allowed_origins: Vec<HeaderValue>,
}

/// PostgreSQL connection settings.
#[derive(Debug, Clone)]
pub struct DatabaseConfig {
    /// Primary DSN used by the application pool (can point to PgBouncer).
    pub dsn: String,
    /// Optional dedicated DSN for migrations (bypasses PgBouncer for DDL/advisory locks).
    /// If unset, falls back to `dsn`.
    pub migration_dsn: Option<String>,
    pub max_open_conns: u32,
    pub max_idle_conns: u32,
    pub conn_max_lifetime: Duration,
    /// Older events and sessions are deleted. 0 keeps them forever.
    pub event_retention_days: i64,
}

impl DatabaseConfig {
    /// Returns the DSN to use for migrations (DDL).
    pub fn migration_dsn(&self) -> &str {
        self.migration_dsn.as_deref().unwrap_or(&self.dsn)
    }
}

/// Optional S3-compatible object storage settings (Cloudflare R2, MinIO,
/// AWS S3, ...). Empty `endpoint` disables archival entirely.
#[derive(Debug, Clone)]
pub struct StorageConfig {
    pub endpoint: String,
    pub bucket: String,
    pub access_key: String,
    pub secret_key: String,
    /// Region for the S3-compatible endpoint. S3-compatible stores (R2,
    /// MinIO) typically accept `auto`; AWS S3 needs the real region.
    pub region: String,
}

/// How much event data the server accepts. 0 is no limit.
#[derive(Debug, Clone)]
pub struct LimitConfig {
    /// KB per minute for one address. Many players can share one on a mobile
    /// network.
    pub ip_kb: u32,
    /// KB per minute for one game.
    pub game_kb: u32,
    /// MB per day for one game, so a key taken out of it cannot fill the disk.
    pub game_mb_per_day: u32,
    /// Take the address from `X-Forwarded-For`. Only safe behind a proxy.
    pub trust_proxy: bool,
    /// Take the address from this header, such as `CF-Connecting-IP`. Only safe
    /// when every request comes through the proxy that sets it.
    pub client_ip_header: Option<HeaderName>,
}

/// The keys from the environment. Each game's own key is in the database.
#[derive(Debug, Clone)]
pub struct AuthConfig {
    /// Optional key that can write to every game. It ships inside games, so
    /// treat it as public: it must never open a read endpoint. Prefer a key
    /// per game.
    pub api_key: String,
    /// Opens the read endpoints (stats, games, events) and the management of
    /// game keys. Empty keeps them closed.
    pub admin_key: String,
}

/// Structured logging configuration.
#[derive(Debug, Clone)]
pub struct LogConfig {
    pub level: String,
}

impl Config {
    /// Reads configuration from the environment with sane defaults.
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_vars(|key| env::var(key).ok())
    }

    fn from_vars(get: impl Fn(&str) -> Option<String>) -> Result<Self, ConfigError> {
        let vars = Vars(get);
        let cfg = Config {
            server: ServerConfig {
                port: vars.number("PORT", 8080)?,
                max_body_bytes: vars.number("MAX_BODY_BYTES", 1 << 20)?,
                allowed_origins: vars.read(
                    "ALLOWED_ORIGINS",
                    Vec::new(),
                    parse_origins,
                    "* or addresses such as https://play.example.com, separated by commas",
                )?,
            },
            database: DatabaseConfig {
                dsn: vars.text(
                    "DATABASE_URL",
                    "postgres://analytics:analytics@localhost:5432/analytics?sslmode=disable",
                ),
                migration_dsn: Some(vars.text("MIGRATION_DATABASE_URL", ""))
                    .filter(|dsn| !dsn.is_empty()),
                max_open_conns: vars.number("DB_MAX_OPEN_CONNS", 25)?,
                max_idle_conns: vars.number("DB_MAX_IDLE_CONNS", 10)?,
                conn_max_lifetime: vars
                    .duration("DB_CONN_MAX_LIFETIME", Duration::from_secs(30 * 60))?,
                event_retention_days: vars.number("EVENT_RETENTION_DAYS", 90)?,
            },
            storage: StorageConfig {
                endpoint: vars.text("STORAGE_ENDPOINT", ""),
                bucket: vars.text("STORAGE_BUCKET", "analytics"),
                access_key: vars.text("STORAGE_ACCESS_KEY", ""),
                secret_key: vars.text("STORAGE_SECRET_KEY", ""),
                region: vars.text("STORAGE_REGION", "auto"),
            },
            auth: AuthConfig {
                api_key: vars.text("API_KEY", ""),
                admin_key: vars.text("ADMIN_KEY", ""),
            },
            limits: LimitConfig {
                ip_kb: vars.number("LIMIT_IP_KB_PER_MINUTE", 2_000)?,
                game_kb: vars.number("LIMIT_GAME_KB_PER_MINUTE", 20_000)?,
                game_mb_per_day: vars.number("LIMIT_GAME_MB_PER_DAY", 5_000)?,
                trust_proxy: vars.flag("TRUST_PROXY", false)?,
                client_ip_header: vars.read(
                    "CLIENT_IP_HEADER",
                    None,
                    |raw| raw.parse().ok().map(Some),
                    "the name of a header",
                )?,
            },
            log: LogConfig {
                level: vars.text("LOG_LEVEL", "info"),
            },
        };
        cfg.validate()?;
        Ok(cfg)
    }

    /// Checks configuration invariants that would otherwise fail at runtime.
    fn validate(&self) -> Result<(), ConfigError> {
        if self.database.dsn.is_empty() {
            return Err(ConfigError::new("DATABASE_URL is required"));
        }
        if !(1..=1000).contains(&self.database.max_open_conns) {
            return Err(ConfigError::new(
                "DB_MAX_OPEN_CONNS must be between 1 and 1000",
            ));
        }
        if !(0..=MAX_RETENTION_DAYS).contains(&self.database.event_retention_days) {
            return Err(ConfigError::new(format!(
                "EVENT_RETENTION_DAYS must be between 0 (keep forever) and {MAX_RETENTION_DAYS}"
            )));
        }
        if self.server.max_body_bytes < 1024 {
            return Err(ConfigError::new("MAX_BODY_BYTES must be at least 1024"));
        }
        let endpoint = &self.storage.endpoint;
        if !(endpoint.is_empty()
            || endpoint.starts_with("https://")
            || endpoint.starts_with("http://"))
        {
            return Err(ConfigError::new(
                "STORAGE_ENDPOINT must start with https:// or http://",
            ));
        }
        let auth = &self.auth;
        if !auth.admin_key.is_empty() && auth.admin_key == auth.api_key {
            return Err(ConfigError::new(
                "ADMIN_KEY must differ from API_KEY, which ships inside games",
            ));
        }
        Ok(())
    }
}

/// A configuration validation failure.
#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct ConfigError {
    message: String,
}

impl ConfigError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

/// Where the settings come from: the environment, or a list in the tests.
struct Vars<F>(F);

impl<F: Fn(&str) -> Option<String>> Vars<F> {
    fn text(&self, key: &str, fallback: &str) -> String {
        (self.0)(key).unwrap_or_else(|| fallback.to_owned())
    }

    /// The value of `key`, or `fallback` when it is unset or empty. A value that
    /// cannot be read is an error: a silent fallback could delete events early.
    fn read<T>(
        &self,
        key: &str,
        fallback: T,
        parse: impl Fn(&str) -> Option<T>,
        expected: &str,
    ) -> Result<T, ConfigError> {
        match (self.0)(key).as_deref().map(str::trim) {
            None | Some("") => Ok(fallback),
            Some(raw) => parse(raw).ok_or_else(|| {
                ConfigError::new(format!("{key} must be {expected}, not \"{raw}\""))
            }),
        }
    }

    fn number<T: FromStr>(&self, key: &str, fallback: T) -> Result<T, ConfigError> {
        self.read(key, fallback, |raw| raw.parse().ok(), "a whole number")
    }

    fn flag(&self, key: &str, fallback: bool) -> Result<bool, ConfigError> {
        self.read(key, fallback, |raw| raw.parse().ok(), "true or false")
    }

    fn duration(&self, key: &str, fallback: Duration) -> Result<Duration, ConfigError> {
        self.read(
            key,
            fallback,
            parse_duration,
            "a duration such as 30s or 5m",
        )
    }
}

/// Parses `*` or a list of addresses the way a browser names them: scheme, host
/// and port in small letters. An address with a path would never match.
fn parse_origins(raw: &str) -> Option<Vec<HeaderValue>> {
    if raw == "*" {
        return Some(vec![HeaderValue::from_static("*")]);
    }
    let origin = |raw: &str| {
        let raw = raw.trim().trim_end_matches('/').to_ascii_lowercase();
        let host = raw
            .strip_prefix("https://")
            .or_else(|| raw.strip_prefix("http://"))?;
        let plain = |c: char| c.is_ascii_alphanumeric() || ".-:[]".contains(c);
        if host.is_empty() || !host.chars().all(plain) {
            return None;
        }
        raw.parse().ok()
    };
    raw.split(',').map(origin).collect()
}

/// Parses a Go-style duration (e.g. "30s", "5m", "1h", "15m30s").
fn parse_duration(raw: &str) -> Option<Duration> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let mut total = Duration::ZERO;
    let mut num = String::new();
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c.is_ascii_digit() || c == '.' {
            num.push(c);
            continue;
        }
        let mut unit = String::from(c);
        while let Some(letter) = chars.next_if(char::is_ascii_alphabetic) {
            unit.push(letter);
        }
        let value: f64 = num.parse().ok()?;
        let segment = match unit.as_str() {
            "ns" => Duration::from_nanos(value as u64),
            "us" | "µs" => Duration::from_micros(value as u64),
            "ms" => Duration::from_millis(value as u64),
            "s" => Duration::from_secs_f64(value),
            "m" => Duration::from_secs_f64(value * 60.0),
            "h" => Duration::from_secs_f64(value * 3600.0),
            _ => return None,
        };
        total += segment;
        num.clear();
    }
    if !num.is_empty() {
        return None;
    }
    Some(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_go_style_durations() {
        assert_eq!(parse_duration("30s"), Some(Duration::from_secs(30)));
        assert_eq!(parse_duration("5m"), Some(Duration::from_secs(300)));
        assert_eq!(parse_duration("1h"), Some(Duration::from_secs(3600)));
        assert_eq!(parse_duration("90s"), Some(Duration::from_secs(90)));
        assert_eq!(parse_duration("15m30s"), Some(Duration::from_secs(930)));
        assert_eq!(parse_duration("1h5m"), Some(Duration::from_secs(3900)));
        assert_eq!(parse_duration(""), None);
        assert_eq!(parse_duration("abc"), None);
    }

    fn load(vars: &[(&str, &str)]) -> Result<Config, String> {
        let get = |key: &str| {
            let found = vars.iter().find(|(name, _)| *name == key);
            found.map(|(_, value)| (*value).to_owned())
        };
        Config::from_vars(get).map_err(|err| err.to_string())
    }

    #[test]
    fn unset_and_empty_values_use_the_default() {
        for vars in [
            &[][..],
            &[("EVENT_RETENTION_DAYS", ""), ("TRUST_PROXY", " ")],
        ] {
            let cfg = load(vars).unwrap();
            assert_eq!(cfg.database.event_retention_days, 90);
            assert!(!cfg.limits.trust_proxy);
        }
        let cfg = load(&[("EVENT_RETENTION_DAYS", "0"), ("TRUST_PROXY", "true")]).unwrap();
        assert_eq!(cfg.database.event_retention_days, 0);
        assert!(cfg.limits.trust_proxy);
    }

    #[test]
    fn allowed_origins_are_written_as_a_browser_sends_them() {
        let origins = |value| load(&[("ALLOWED_ORIGINS", value)]).unwrap().server;
        assert!(origins("").allowed_origins.is_empty());
        assert_eq!(origins("*").allowed_origins, ["*"]);
        assert_eq!(
            origins("https://Play.Example.com/, http://localhost:8000").allowed_origins,
            ["https://play.example.com", "http://localhost:8000"]
        );
    }

    #[test]
    fn a_wrong_value_stops_the_start_instead_of_using_the_default() {
        for (key, value) in [
            ("EVENT_RETENTION_DAYS", "365d"),
            ("EVENT_RETENTION_DAYS", "-1"),
            ("EVENT_RETENTION_DAYS", "99999999"),
            ("TRUST_PROXY", "1"),
            ("PORT", "80800"),
            ("LIMIT_IP_KB_PER_MINUTE", "2,000"),
            ("DB_CONN_MAX_LIFETIME", "30"),
            ("STORAGE_ENDPOINT", "minio:9000"),
            ("CLIENT_IP_HEADER", "not a header"),
            ("ALLOWED_ORIGINS", "play.example.com"),
            ("ALLOWED_ORIGINS", "https://example.com/game"),
            ("ALLOWED_ORIGINS", "https://*.example.com"),
            ("ALLOWED_ORIGINS", "*, https://example.com"),
            ("ALLOWED_ORIGINS", "https://a.example,,https://b.example"),
        ] {
            let err = load(&[(key, value)]).unwrap_err();
            assert!(err.contains(key), "{key}={value}: {err}");
        }
    }
}
