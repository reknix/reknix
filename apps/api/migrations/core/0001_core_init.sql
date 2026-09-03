-- Core: shared infrastructure, extensions, metadata
-- Applied first, provides foundation for all other schemas

CREATE EXTENSION IF NOT EXISTS "uuid-ossp";
CREATE EXTENSION IF NOT EXISTS "pg_stat_statements";
CREATE EXTENSION IF NOT EXISTS "pg_trgm";

-- Schema for core tables
CREATE SCHEMA IF NOT EXISTS core;

-- Migration tracking (custom, not sqlx's _sqlx_migrations)
CREATE TABLE IF NOT EXISTS core.schema_migrations (
    schema_name   VARCHAR(64) NOT NULL,
    version       VARCHAR(32) NOT NULL,
    description   TEXT,
    applied_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    checksum      VARCHAR(64),
    PRIMARY KEY (schema_name, version)
);

-- Version info
CREATE TABLE IF NOT EXISTS core.version_info (
    key   VARCHAR(64) PRIMARY KEY,
    value JSONB NOT NULL
);

INSERT INTO core.version_info (key, value) VALUES
    ('db_schema_version', '"1.0.0"'),
    ('app_min_version', '"0.1.0"')
ON CONFLICT (key) DO NOTHING;