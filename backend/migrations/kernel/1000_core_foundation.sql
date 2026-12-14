-- Kernel base schema, part 1: the `core` schema, the session-context helpers
-- every row-level security policy uses, and shared trigger functions.
--
-- Runs as thuis_owner (see CONVENTIONS.md, "Migrations"). Version range of the
-- base schema: 1000-1099.

CREATE SCHEMA core;
COMMENT ON SCHEMA core IS
    'Thuis kernel: people, sessions, spaces, permissions and the shared platform services.';

-- thuis_app may resolve names in the schema; table privileges are granted per
-- table, next to each CREATE TABLE.
GRANT USAGE ON SCHEMA core TO thuis_app;

-- /readyz and `thuis verify` compare the applied migrations with the binary's.
-- The table is created by the migration runner before this script runs.
GRANT SELECT ON TABLE public._sqlx_migrations TO thuis_app;

------------------------------------------------------------------------------
-- Session context
--
-- thuis_db sets these per transaction with set_config(name, value, true):
--   ScopedDb  app.user_id = <uuid>, app.is_admin = on|off, app.system = off
--   SystemDb  app.system = on (no user)
-- A custom setting set earlier in a session reads back as '' once that
-- transaction has ended, hence the NULLIF/coalesce.
--
-- These settings are trusted: they stop a query that forgot its filter, not
-- someone who can run arbitrary SQL as thuis_app.
------------------------------------------------------------------------------

CREATE FUNCTION core.current_user_id() RETURNS uuid
LANGUAGE sql STABLE PARALLEL SAFE
AS $$ SELECT NULLIF(current_setting('app.user_id', true), '')::uuid $$;
COMMENT ON FUNCTION core.current_user_id() IS
    'The signed-in person of this transaction (app.user_id), or NULL.';

CREATE FUNCTION core.is_admin() RETURNS boolean
LANGUAGE sql STABLE PARALLEL SAFE
AS $$ SELECT coalesce(current_setting('app.is_admin', true), '') = 'on' $$;
COMMENT ON FUNCTION core.is_admin() IS
    'True when the household admin is acting (app.is_admin = on). Passes every space check.';

CREATE FUNCTION core.is_system() RETURNS boolean
LANGUAGE sql STABLE PARALLEL SAFE
AS $$ SELECT coalesce(current_setting('app.system', true), '') = 'on' $$;
COMMENT ON FUNCTION core.is_system() IS
    'True inside a SystemDb transaction (kernel-internal work without a person). '
    'Honoured only by the policies of kernel tables, never by core.can_access.';

------------------------------------------------------------------------------
-- Trigger functions for the standard columns
------------------------------------------------------------------------------

-- updated_at only.
CREATE FUNCTION core.touch() RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    NEW.updated_at := now();
    RETURN NEW;
END
$$;

-- updated_at and version (version backs If-Match: UPDATE ... WHERE version = $n).
CREATE FUNCTION core.touch_versioned() RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    NEW.updated_at := now();
    NEW.version := OLD.version + 1;
    RETURN NEW;
END
$$;
