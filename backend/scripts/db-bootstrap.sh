#!/usr/bin/env bash
# Prepares any PostgreSQL 18 server for Thuis without docker exec: the roles
# (01-roles.sql), the database (02-database.sh) and every migration. For CI
# (a postgres:18 service) and servers where scripts/dev-db.sh does not apply.
#
#   PGHOST=127.0.0.1 PGPORT=5432 PGUSER=postgres PGPASSWORD=postgres scripts/db-bootstrap.sh
#   eval "$(PGHOST=... scripts/db-bootstrap.sh)"   # also export the URLs it prints
#
# Connects as the superuser given by the libpq variables (PGHOST, PGPORT,
# PGUSER, PGPASSWORD). Optional:
#   THUIS_DB_NAME          database to create and migrate (default thuis_dev)
#   THUIS_OWNER_PASSWORD   thuis_owner's password (default: the dev one)
#   THUIS_APP_PASSWORD     thuis_app's password (default: the dev one; tests
#                          use the dev passwords, so keep them in CI)
# Needs psql and sqlx-cli 0.9.1 on PATH:
#   cargo install sqlx-cli --version 0.9.1 --no-default-features --features postgres,rustls --locked
# Idempotent. Prints the export lines for the workspace on stdout; logs go to
# stderr.
set -euo pipefail

: "${PGHOST:?set PGHOST (and PGPORT, PGUSER, PGPASSWORD) to the superuser of the server}"
export PGHOST PGPORT="${PGPORT:-5432}" PGUSER="${PGUSER:-postgres}"
: "${PGPASSWORD:=}"
export PGPASSWORD
export THUIS_DB_NAME="${THUIS_DB_NAME:-thuis_dev}"
export THUIS_OWNER_PASSWORD="${THUIS_OWNER_PASSWORD:-thuis_owner_dev}"
export THUIS_APP_PASSWORD="${THUIS_APP_PASSWORD:-thuis_app_dev}"

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
INITDB="$ROOT/deploy/postgres/initdb"

log() { printf '[db-bootstrap] %s\n' "$*" >&2; }

# shellcheck source-path=SCRIPTDIR source=lib/migrations.sh
source "$ROOT/scripts/lib/migrations.sh"

for tool in psql sqlx; do
    if ! command -v "$tool" >/dev/null 2>&1; then
        log "$tool is not on PATH (see the header of this script)"
        exit 1
    fi
done

# URL-encode a password for the connection strings below.
urlencode() {
    local s="$1" out="" c i
    for ((i = 0; i < ${#s}; i++)); do
        c="${s:i:1}"
        case "$c" in
            [a-zA-Z0-9._~-]) out+="$c" ;;
            *) printf -v c '%%%02X' "'$c"; out+="$c" ;;
        esac
    done
    printf '%s' "$out"
}

SERVER="${PGHOST}:${PGPORT}"
SUPER_URL="postgres://$(urlencode "$PGUSER"):$(urlencode "$PGPASSWORD")@${SERVER}"
OWNER_URL="postgres://thuis_owner:$(urlencode "$THUIS_OWNER_PASSWORD")@${SERVER}/${THUIS_DB_NAME}"
APP_URL="postgres://thuis_app:$(urlencode "$THUIS_APP_PASSWORD")@${SERVER}/${THUIS_DB_NAME}"

log "ensuring roles thuis_owner / thuis_app on $SERVER"
psql -v ON_ERROR_STOP=1 --no-psqlrc -q -d postgres -f "$INITDB/01-roles.sql" >&2
log "ensuring database $THUIS_DB_NAME"
POSTGRES_USER="$PGUSER" bash "$INITDB/02-database.sh" >&2
migrate_all "$OWNER_URL" >&2

cat <<EOF
export DATABASE_URL=${SUPER_URL}/${THUIS_DB_NAME}
export THUIS_TEST_DATABASE_URL=${SUPER_URL}/postgres
export THUIS_DATABASE_URL=${APP_URL}
export THUIS_MIGRATION_DATABASE_URL=${OWNER_URL}
EOF
