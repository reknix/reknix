-- Extend the analytics.events monthly partition range.
--
-- The parent table is PARTITION BY RANGE (created_at) but ships with no child
-- partitions (see 0003_analytics_init.sql), so every insert fails with
-- "no partition of relation events found for row". This migration guarantees a
-- partition always exists:
--   * a rolling window of monthly partitions (current month + future months),
--   * a DEFAULT partition as a last-resort safety net so ingestion never fails
--     on an out-of-window timestamp (it stays empty under normal operation),
--   * an idempotent helper FUNCTION so the window can be extended later.
--
-- Maintenance: keep the window ahead of 'now'. e.g. weekly:
--   SELECT analytics.create_event_partition(date_trunc('month', now())::date
--                                            + ((SELECT COUNT(*) FROM pg_class
--                                                WHERE relname LIKE 'events\_%') || ' month')::interval);
-- or simply run the seeding DO-block below on a schedule. See docs.

-- Helper: idempotently ensure a leaf partition exists for a given month.
CREATE OR REPLACE FUNCTION analytics.create_event_partition(p_month date)
RETURNS void
LANGUAGE plpgsql
AS $fn$
DECLARE
    start_date date := date_trunc('month', p_month)::date;
    end_date   date := (date_trunc('month', p_month) + interval '1 month')::date;
    part_name  text  := 'events_' || to_char(start_date, 'YYYY_MM');
BEGIN
    IF NOT EXISTS (
        SELECT 1
        FROM pg_class c
        JOIN pg_namespace n ON n.oid = c.relnamespace
        WHERE n.nspname = 'analytics'
          AND c.relname  = part_name
          AND c.relkind IN ('r', 'p')
    ) THEN
        EXECUTE format(
            'CREATE TABLE analytics.%I PARTITION OF analytics.events '
            'FOR VALUES FROM (%L) TO (%L)',
            part_name, start_date, end_date
        );
    END IF;
END;
$fn$;

-- DEFAULT partition: safety net for rows outside the pre-created window.
CREATE TABLE IF NOT EXISTS analytics.events_default PARTITION OF analytics.events DEFAULT;

-- Seed a rolling window: current month + the next 3 months.
DO $do$
DECLARE
    base date := date_trunc('month', now())::date;
BEGIN
    FOR i IN 0..3 LOOP
        PERFORM analytics.create_event_partition((base + make_interval(months => i))::date);
    END LOOP;
END;
$do$;
