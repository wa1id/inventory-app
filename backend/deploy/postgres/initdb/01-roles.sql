-- Thuis database roles. Cluster-level, so they are not part of any migration.
--
-- Runs as the Postgres superuser:
--   * automatically, from /docker-entrypoint-initdb.d on a fresh data directory;
--   * on every `scripts/dev-db.sh start` and in every test run (thuis_testkit),
--     through the same file, so it must stay idempotent.
--
-- thuis_owner  owns every schema, table and function. Migrations run as this role
--              (the runner does `SET ROLE thuis_owner`). Not a superuser and no
--              BYPASSRLS: FORCE ROW LEVEL SECURITY filters it too.
-- thuis_app    the API's login. Owns nothing, gets explicit grants per table from
--              the migrations, never BYPASSRLS, so every policy applies to it.
--
-- Both start as NOLOGIN; 02-database.sh (or the dev/test ensure step) gives them
-- LOGIN and a password.
DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'thuis_owner') THEN
        CREATE ROLE thuis_owner NOLOGIN;
    END IF;
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'thuis_app') THEN
        CREATE ROLE thuis_app NOLOGIN;
    END IF;
END
$$;

-- Enforce the attributes even when the roles already existed.
ALTER ROLE thuis_owner NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
ALTER ROLE thuis_app NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
