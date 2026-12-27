#!/usr/bin/env bash
# The production-only role in the thuis-db cluster, next to thuis_owner and
# thuis_app. Idempotent. It runs only when its password is given, so
# development and CI (scripts/dev-db.sh, scripts/db-bootstrap.sh, the tests),
# which never set it, are unaffected.
#
#   thuis_backup  pg_dump for thuis-backup. LOGIN, BYPASSRLS and
#                 pg_read_all_data: it reads every row (FORCE ROW LEVEL
#                 SECURITY would otherwise hide them, or make pg_dump stop)
#                 and can change nothing. Needs THUIS_BACKUP_PASSWORD(_FILE).
#
# (Pocket ID's role and database, pocketid, were made here too until Thuis
# stopped running Pocket ID; deploy/README.md, "Pocket ID is gone", drops
# them from a cluster that has them.)
#
# In the thuis-db container this runs from /docker-entrypoint-initdb.d on a
# fresh data directory, after 01-roles.sql and 02-database.sh. To add the
# role to an existing cluster, run it once by hand inside the container:
#   docker exec ix-thuis-app-thuis-db-1 /docker-entrypoint-initdb.d/03-service-roles.sh
#
# Passwords reach psql through its environment (\getenv, psql 15+).
set -euo pipefail

# Sets VAR from the file named by VAR_FILE when that is set (not both).
from_file() {
    local var="$1" file_var="${1}_FILE"
    [[ -n "${!file_var:-}" ]] || return 0
    if [[ -n "${!var:-}" ]]; then
        echo "03-service-roles.sh: set $var or $file_var, not both" >&2
        exit 1
    fi
    if [[ ! -r "${!file_var}" ]]; then
        echo "03-service-roles.sh: $file_var: cannot read ${!file_var}" >&2
        exit 1
    fi
    printf -v "$var" '%s' "$(<"${!file_var}")"
}

from_file THUIS_BACKUP_PASSWORD
export THUIS_DB_NAME="${THUIS_DB_NAME:-thuis}"

run_psql() {
    psql -v ON_ERROR_STOP=1 --no-psqlrc -q \
        --username "${POSTGRES_USER:-postgres}" --dbname postgres
}

if [[ -n "${THUIS_BACKUP_PASSWORD:-}" ]]; then
    export THUIS_BACKUP_PASSWORD
    run_psql <<'SQL'
\getenv pw THUIS_BACKUP_PASSWORD
\getenv thuis_db THUIS_DB_NAME
SELECT 'CREATE ROLE thuis_backup'
WHERE NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'thuis_backup') \gexec
-- Reads everything, writes nothing: no CREATE anywhere, no ownership.
ALTER ROLE thuis_backup NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION
    BYPASSRLS LOGIN PASSWORD :'pw';
GRANT pg_read_all_data TO thuis_backup;
SELECT format('GRANT CONNECT ON DATABASE %I TO thuis_backup', d.datname)
FROM pg_database d
WHERE d.datname = :'thuis_db' \gexec
SQL
    echo "03-service-roles.sh: thuis_backup role ready" >&2
fi
