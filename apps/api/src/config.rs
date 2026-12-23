//! Configuration loading from environment variables, mirroring the Go
//! implementation (internal/config/config.go). Zero external dependencies;
//! fails fast at startup with sane defaults for every local override.

use std::env;
use std::time::Duration;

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
    pub read_timeout: Duration,
    pub write_timeout: Duration,
    pub idle_timeout: Duration,
    pub max_body_bytes: usize,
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
    /// URLs use `https` when `STORAGE_USE_SSL` is unset or true.
    pub use_ssl: bool,
}

/// How much event data the server accepts, in KB per minute. 0 is no limit.
#[derive(Debug, Clone)]
pub struct LimitConfig {
    /// For one address. Many players can share one on a mobile network.
    pub ip_kb: u32,
    pub game_kb: u32,
    /// Take the address from `X-Forwarded-For`. Only safe behind a proxy.
    pub trust_proxy: bool,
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
        let cfg = Config {
            server: ServerConfig {
                port: env_u16("PORT", 8080),
                read_timeout: env_duration("READ_TIMEOUT", Duration::from_secs(5)),
                write_timeout: env_duration("WRITE_TIMEOUT", Duration::from_secs(15)),
                idle_timeout: env_duration("IDLE_TIMEOUT", Duration::from_secs(60)),
                max_body_bytes: env_usize("MAX_BODY_BYTES", 1 << 20),
            },
            database: DatabaseConfig {
                dsn: env_string(
                    "DATABASE_URL",
                    "postgres://analytics:analytics@localhost:5432/analytics?sslmode=disable",
                ),
                migration_dsn: env_optional_string("MIGRATION_DATABASE_URL"),
                max_open_conns: env_u32("DB_MAX_OPEN_CONNS", 25),
                max_idle_conns: env_u32("DB_MAX_IDLE_CONNS", 10),
                conn_max_lifetime: env_duration(
                    "DB_CONN_MAX_LIFETIME",
                    Duration::from_secs(30 * 60),
                ),
                event_retention_days: env_i64("EVENT_RETENTION_DAYS", 90),
            },
            storage: StorageConfig {
                endpoint: env_string("STORAGE_ENDPOINT", ""),
                bucket: env_string("STORAGE_BUCKET", "analytics"),
                access_key: env_string("STORAGE_ACCESS_KEY", ""),
                secret_key: env_string("STORAGE_SECRET_KEY", ""),
                region: env_string("STORAGE_REGION", "auto"),
                use_ssl: env_bool("STORAGE_USE_SSL", true),
            },
            auth: AuthConfig {
                api_key: env_string("API_KEY", ""),
                admin_key: env_string("ADMIN_KEY", ""),
            },
            limits: LimitConfig {
                ip_kb: env_u32("LIMIT_IP_KB_PER_MINUTE", 2_000),
                game_kb: env_u32("LIMIT_GAME_KB_PER_MINUTE", 20_000),
                trust_proxy: env_bool("TRUST_PROXY", false),
            },
            log: LogConfig {
                level: env_string("LOG_LEVEL", "info"),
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
        if self.server.max_body_bytes < 1024 {
            return Err(ConfigError::new("MAX_BODY_BYTES must be at least 1024"));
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

fn env_string(key: &str, fallback: &str) -> String {
    env::var(key).unwrap_or_else(|_| fallback.to_owned())
}

fn env_optional_string(key: &str) -> Option<String> {
    env::var(key).ok().filter(|s| !s.is_empty())
}

fn env_u16(key: &str, fallback: u16) -> u16 {
    env::var(key)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(fallback)
}

fn env_u32(key: &str, fallback: u32) -> u32 {
    env::var(key)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(fallback)
}

fn env_usize(key: &str, fallback: usize) -> usize {
    env::var(key)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(fallback)
}

fn env_i64(key: &str, fallback: i64) -> i64 {
    env::var(key)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(fallback)
}

fn env_duration(key: &str, fallback: Duration) -> Duration {
    env::var(key)
        .ok()
        .and_then(|v| parse_duration(&v))
        .unwrap_or(fallback)
}

fn env_bool(key: &str, fallback: bool) -> bool {
    env::var(key)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(fallback)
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
        let unit: String = std::iter::once(c)
            .chain(chars.by_ref().take_while(|c| c.is_ascii_alphabetic()))
            .collect();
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
        assert_eq!(parse_duration(""), None);
        assert_eq!(parse_duration("abc"), None);
    }
}
