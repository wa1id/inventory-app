#!/usr/bin/env bash
# Gives thuis_owner and thuis_app LOGIN + a password and creates the Thuis
# database, owned by thuis_owner. Idempotent.
#
# In the thuis-db container this runs from /docker-entrypoint-initdb.d after
# 01-roles.sql, on a fresh data directory. Set in the container environment:
#   THUIS_DB_NAME          database name (default: thuis)
#   THUIS_OWNER_PASSWORD   password for thuis_owner (migrations)
#   THUIS_APP_PASSWORD     password for thuis_app (the API)
# Each password may come from a file instead, as compose secrets do (a
# trailing newline in the file is ignored):
#   THUIS_OWNER_PASSWORD_FILE=/run/secrets/thuis_owner_password
#   THUIS_APP_PASSWORD_FILE=/run/secrets/thuis_app_password
# scripts/dev-db.sh and scripts/db-bootstrap.sh pass the plain variables.
#
# Needs psql 15 or later: the passwords reach psql through its environment
# (\getenv), never its command line.
set -euo pipefail

# Sets VAR from the file named by VAR_FILE when that is set (not both).
from_file() {
    local var="$1" file_var="${1}_FILE"
    [[ -n "${!file_var:-}" ]] || return 0
    if [[ -n "${!var:-}" ]]; then
        echo "02-database.sh: set $var or $file_var, not both" >&2
        exit 1
    fi
    if [[ ! -r "${!file_var}" ]]; then
        echo "02-database.sh: $file_var: cannot read ${!file_var}" >&2
        exit 1
    fi
    printf -v "$var" '%s' "$(<"${!file_var}")"
}

from_file THUIS_OWNER_PASSWORD
from_file THUIS_APP_PASSWORD

: "${THUIS_DB_NAME:=thuis}"
: "${THUIS_OWNER_PASSWORD:?THUIS_OWNER_PASSWORD (or THUIS_OWNER_PASSWORD_FILE) must be set}"
: "${THUIS_APP_PASSWORD:?THUIS_APP_PASSWORD (or THUIS_APP_PASSWORD_FILE) must be set}"
export THUIS_DB_NAME THUIS_OWNER_PASSWORD THUIS_APP_PASSWORD

psql -v ON_ERROR_STOP=1 --no-psqlrc -q \
    --username "${POSTGRES_USER:-postgres}" --dbname postgres <<'SQL'
\getenv owner_pw THUIS_OWNER_PASSWORD
\getenv app_pw THUIS_APP_PASSWORD
\getenv dbname THUIS_DB_NAME
ALTER ROLE thuis_owner WITH LOGIN PASSWORD :'owner_pw';
ALTER ROLE thuis_app WITH LOGIN PASSWORD :'app_pw';
SELECT format('CREATE DATABASE %I OWNER thuis_owner', :'dbname')
WHERE NOT EXISTS (SELECT 1 FROM pg_database WHERE datname = :'dbname') \gexec
SELECT format('REVOKE ALL ON DATABASE %I FROM PUBLIC', :'dbname') \gexec
SELECT format('GRANT CONNECT, TEMPORARY ON DATABASE %I TO thuis_app', :'dbname') \gexec
SQL
