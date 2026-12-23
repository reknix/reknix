-- Let create_event_partition() run for a month that already has rows.
--
-- Rows for a month without a partition land in events_default. PostgreSQL then
-- refuses to create that month's partition while those rows are still there, so
-- the function moves them first. Month bounds are always UTC.
--
-- The server calls this for the current and next three months (worker.rs), so no
-- external schedule is needed.
CREATE OR REPLACE FUNCTION analytics.create_event_partition(p_month date)
RETURNS void
LANGUAGE plpgsql
SET timezone TO 'UTC'
AS $fn$
DECLARE
    start_date date := date_trunc('month', p_month)::date;
    end_date   date := (date_trunc('month', p_month) + interval '1 month')::date;
    part_name  text := 'events_' || to_char(start_date, 'YYYY_MM');
BEGIN
    IF to_regclass(format('analytics.%I', part_name)) IS NOT NULL THEN
        RETURN;
    END IF;

    EXECUTE format('CREATE TABLE analytics.%I (LIKE analytics.events INCLUDING ALL)', part_name);
    -- No insert may add a row for this month between the move and the attach.
    LOCK TABLE analytics.events_default IN ACCESS EXCLUSIVE MODE;
    EXECUTE format(
        'WITH moved AS ('
        '  DELETE FROM analytics.events_default'
        '  WHERE created_at >= %1$L AND created_at < %2$L RETURNING *'
        ') INSERT INTO analytics.%3$I SELECT * FROM moved',
        start_date, end_date, part_name
    );
    EXECUTE format(
        'ALTER TABLE analytics.events ATTACH PARTITION analytics.%I FOR VALUES FROM (%L) TO (%L)',
        part_name, start_date, end_date
    );
END;
$fn$;
