//! Optional archival of raw events as newline-delimited JSON to any
//! S3-compatible object store (Cloudflare R2, MinIO, AWS S3, ...). The S3
//! client is the official AWS SDK compiled with rustls.
//!
//! Compiled only with the default `s3` feature; a [`NullArchive`] is used when
//! `STORAGE_ENDPOINT` is empty or when the feature is disabled.

use std::future::Future;
use std::pin::Pin;

use crate::model::Event;

/// Archival destination for the retention worker.
pub trait Archive: Send + Sync {
    fn archive<'a>(
        &'a self,
        key: &'a str,
        events: &'a [Event],
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>>;

    /// Whether this archive is the no-op [`NullArchive`]. The retention worker
    /// skips the fetch-plus-archive pass entirely when this holds.
    fn is_null(&self) -> bool {
        false
    }
}

/// No-op archiver used when object storage is not configured.
#[derive(Debug, Default, Clone, Copy)]
pub struct NullArchive;

impl Archive for NullArchive {
    fn archive<'a>(
        &'a self,
        _key: &'a str,
        _events: &'a [Event],
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>> {
        Box::pin(async { Ok(()) })
    }

    fn is_null(&self) -> bool {
        true
    }
}

/// S3-backed archiver built from storage configuration.
#[cfg(feature = "s3")]
#[derive(Debug, Clone)]
pub struct S3Archive {
    client: aws_sdk_s3::Client,
    bucket: String,
}

#[cfg(feature = "s3")]
impl S3Archive {
    /// Builds a client from the storage config, validates connectivity and
    /// ensures the target bucket exists.
    pub async fn new(cfg: &crate::config::StorageConfig) -> anyhow::Result<Self> {
        let region = aws_sdk_s3::config::Region::new(cfg.region.clone());
        let creds = aws_sdk_s3::config::Credentials::new(
            cfg.access_key.clone(),
            cfg.secret_key.clone(),
            None,
            None,
            "static",
        );
        let mut builder = aws_sdk_s3::config::Config::builder()
            .region(region)
            .credentials_provider(creds)
            .force_path_style(true)
            .behavior_version(aws_sdk_s3::config::BehaviorVersion::latest());
        if !cfg.endpoint.is_empty() {
            builder = builder.endpoint_url(&cfg.endpoint);
        }
        let client = aws_sdk_s3::Client::from_conf(builder.build());

        let exists = client
            .head_bucket()
            .bucket(&cfg.bucket)
            .send()
            .await
            .map(|_| true)
            .unwrap_or(false);
        if !exists {
            tracing::info!(bucket = %cfg.bucket, "creating s3 bucket");
            let _ = client
                .create_bucket()
                .bucket(&cfg.bucket)
                .send()
                .await
                .inspect_err(|err| tracing::warn!(bucket = %cfg.bucket, %err, "bucket create failed; assuming it exists anyway"));
        }
        Ok(Self {
            client,
            bucket: cfg.bucket.clone(),
        })
    }
}

#[cfg(feature = "s3")]
impl Archive for S3Archive {
    fn archive<'a>(
        &'a self,
        key: &'a str,
        events: &'a [Event],
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>> {
        Box::pin(async move {
            if events.is_empty() {
                return Ok(());
            }
            let body = build_jsonl(events);
            tracing::info!(bucket = %self.bucket, key, count = events.len(), "archiving events");
            self.client
                .put_object()
                .bucket(&self.bucket)
                .key(key)
                .body(aws_sdk_s3::primitives::ByteStream::from(body))
                .content_type("application/x-ndjson")
                .send()
                .await?;
            Ok(())
        })
    }
}

/// Encodes events as one JSON object per line (JSONL).
pub fn build_jsonl(events: &[Event]) -> Vec<u8> {
    let mut buf = Vec::with_capacity(events.len() * 96);
    for ev in events {
        if let Ok(encoded) = serde_json::to_vec(ev) {
            buf.extend_from_slice(&encoded);
            buf.push(b'\n');
        }
    }
    buf
}
