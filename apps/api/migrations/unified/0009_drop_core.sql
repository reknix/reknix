-- Nothing used these: the upgrade tool keeps its own list in _sqlx_migrations.
DROP TABLE core.schema_migrations, core.version_info;

-- In a shared database, another app may have its own tables in this schema.
DO $$
BEGIN
    DROP SCHEMA core;
EXCEPTION WHEN dependent_objects_still_exist THEN
    NULL;
END $$;
