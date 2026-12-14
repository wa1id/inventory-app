#!/usr/bin/env bash
# Thuis development database: one postgres:18 container on 127.0.0.1:55433.
#
#   scripts/dev-db.sh start           start (or create) the container, ensure roles + thuis_dev, migrate
#   scripts/dev-db.sh stop            stop the container (data is kept in the volume)
#   scripts/dev-db.sh reset           delete container + volume, then start from scratch
#   scripts/dev-db.sh recreate        drop and re-create only the database, then migrate
#                                     (after editing a migration that was already applied)
#   scripts/dev-db.sh migrate         apply all migrations to thuis_dev (sqlx-cli, no workspace build)
#   scripts/dev-db.sh psql [args]     psql into thuis_dev as the superuser
#   scripts/dev-db.sh psql-app [args] psql into thuis_dev as thuis_app (RLS applies)
#   scripts/dev-db.sh status          show container state and applied migrations
#   scripts/dev-db.sh clean-test-dbs  drop leftover per-test databases (only when no tests run)
#   scripts/dev-db.sh env             print the env vars the workspace uses
#
# THUIS_DEV_DB_NAME (default thuis_dev) selects the database inside the
# container, so parallel work can use private databases:
#   THUIS_DEV_DB_NAME=thuis_dev_identity scripts/dev-db.sh start
#   export DATABASE_URL=$(THUIS_DEV_DB_NAME=thuis_dev_identity scripts/dev-db.sh env | sed -n 's/^export DATABASE_URL=//p')
#
# Only ever touches the container named below. Other projects' databases on
# this machine (5432, 5433, 54321-54434) are never touched. reset refuses to
# delete a container this script did not create (label org.thuis.dev-db).
#
# Shared by everyone on this machine: `reset`, `clean-test-dbs`, and `recreate`
# of the default thuis_dev affect every agent and every running test.
set -euo pipefail

CONTAINER="${THUIS_DEV_DB_CONTAINER:-thuis-dev-db}"
IMAGE="${THUIS_DEV_DB_IMAGE:-postgres:18}"
PORT="${THUIS_DEV_DB_PORT:-55433}"
VOLUME="${CONTAINER}-data"
DB="${THUIS_DEV_DB_NAME:-thuis_dev}"

# Development-only credentials. The container listens on 127.0.0.1 only.
SUPER_PASSWORD="postgres"
OWNER_PASSWORD="thuis_owner_dev"
APP_PASSWORD="thuis_app_dev"

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
INITDB="$ROOT/deploy/postgres/initdb"
LABEL_KEY="org.thuis.dev-db"

SUPER_URL="postgres://postgres:${SUPER_PASSWORD}@127.0.0.1:${PORT}/${DB}"
OWNER_URL="postgres://thuis_owner:${OWNER_PASSWORD}@127.0.0.1:${PORT}/${DB}"
APP_URL="postgres://thuis_app:${APP_PASSWORD}@127.0.0.1:${PORT}/${DB}"
TEST_ADMIN_URL="postgres://postgres:${SUPER_PASSWORD}@127.0.0.1:${PORT}/postgres"

log() { printf '[dev-db] %s\n' "$*" >&2; }

# shellcheck source=lib/migrations.sh
source "$ROOT/scripts/lib/migrations.sh"

# -t only with a terminal on both ends: agents and CI have none, and
# `docker exec -t` then fails ("the input device is not a TTY").
exec_flags() {
    if [ -t 0 ] && [ -t 1 ]; then echo "-it"; else echo "-i"; fi
}

# Whether $CONTAINER is the dev database this script created: it carries our
# label, or (created before the label existed) it has the default name and a
# postgres image.
is_ours() {
    local label image
    label="$(docker inspect -f "{{ index .Config.Labels \"$LABEL_KEY\" }}" "$CONTAINER" 2>/dev/null || true)"
    [ "$label" = "1" ] && return 0
    image="$(docker inspect -f '{{.Config.Image}}' "$CONTAINER" 2>/dev/null || true)"
    [ "$CONTAINER" = "thuis-dev-db" ] && [[ "$image" == postgres:* ]]
}

container_state() {
    local state
    if state="$(docker inspect -f '{{.State.Status}}' "$CONTAINER" 2>/dev/null)" && [ -n "$state" ]; then
        printf '%s\n' "$state"
    else
        echo "missing"
    fi
}

psql_super() {
    docker exec -i "$CONTAINER" psql -v ON_ERROR_STOP=1 --no-psqlrc -q -U postgres "$@"
}

wait_ready() {
    # TCP inside the container: the entrypoint's temporary init server only
    # listens on the unix socket, so this succeeds once the real server is up.
    for _ in $(seq 1 120); do
        if docker exec "$CONTAINER" pg_isready -h 127.0.0.1 -U postgres -q 2>/dev/null; then
            return 0
        fi
        sleep 0.5
    done
    log "postgres did not become ready in 60s"
    docker logs --tail 30 "$CONTAINER" >&2 || true
    exit 1
}

ensure_roles_and_db() {
    log "ensuring roles thuis_owner / thuis_app"
    psql_super -d postgres <"$INITDB/01-roles.sql"
    log "ensuring database $DB"
    docker exec -i \
        -e THUIS_DB_NAME="$DB" \
        -e THUIS_OWNER_PASSWORD="$OWNER_PASSWORD" \
        -e THUIS_APP_PASSWORD="$APP_PASSWORD" \
        "$CONTAINER" bash -s <"$INITDB/02-database.sh"
}

migrate() {
    migrate_all "$OWNER_URL"
}

start() {
    case "$(container_state)" in
        running) log "$CONTAINER already running" ;;
        missing)
            log "creating $CONTAINER ($IMAGE) on 127.0.0.1:$PORT"
            docker run -d --name "$CONTAINER" \
                --label "${LABEL_KEY}=1" \
                -p "127.0.0.1:${PORT}:5432" \
                -e POSTGRES_PASSWORD="$SUPER_PASSWORD" \
                -v "${VOLUME}:/var/lib/postgresql" \
                -v "$INITDB/01-roles.sql:/docker-entrypoint-initdb.d/01-roles.sql:ro" \
                --shm-size=256m \
                --memory=3g \
                "$IMAGE" \
                postgres -c max_connections=600 -c shared_buffers=128MB -c fsync=off \
                -c synchronous_commit=off -c full_page_writes=off >/dev/null
            ;;
        *)
            log "starting $CONTAINER"
            docker start "$CONTAINER" >/dev/null
            ;;
    esac
    wait_ready
    ensure_roles_and_db
    migrate
    log "ready: $SUPER_URL"
}

stop() {
    if [ "$(container_state)" = "running" ]; then
        docker stop "$CONTAINER" >/dev/null
        log "stopped $CONTAINER"
    else
        log "$CONTAINER is not running"
    fi
}

reset() {
    if [ "$(container_state)" != "missing" ]; then
        if ! is_ours; then
            log "refusing to delete $CONTAINER: it was not created by this script (no $LABEL_KEY label)"
            exit 1
        fi
        docker rm -f "$CONTAINER" >/dev/null
        log "removed $CONTAINER"
    elif [ "$CONTAINER" != "thuis-dev-db" ]; then
        log "refusing to delete volume $VOLUME of a container that does not exist (only the default thuis-dev-db-data)"
        exit 1
    fi
    if docker volume inspect "$VOLUME" >/dev/null 2>&1; then
        docker volume rm "$VOLUME" >/dev/null
        log "removed volume $VOLUME"
    fi
    start
}

recreate() {
    if [ "$(container_state)" != "running" ]; then
        log "$CONTAINER is not running; use: $0 start"
        exit 1
    fi
    psql_super -d postgres -c "DROP DATABASE IF EXISTS \"$DB\" WITH (FORCE)"
    log "dropped $DB"
    ensure_roles_and_db
    migrate
    log "ready: $SUPER_URL"
}

clean_test_dbs() {
    psql_super -d postgres -tA <<'SQL'
SELECT format('DROP DATABASE IF EXISTS %I WITH (FORCE)', datname)
FROM pg_database
WHERE datname LIKE 'thuis\_test\_%' OR datname LIKE 'thuis\_tpl\_%' \gexec
SQL
    log "dropped leftover test databases"
}

status() {
    log "container: $(container_state)"
    if [ "$(container_state)" = "running" ]; then
        psql_super -d "$DB" -c 'SELECT version, description, success FROM _sqlx_migrations ORDER BY version' || true
    fi
}

print_env() {
    cat <<EOF
# compile-time query checking (also set in .cargo/config.toml)
export DATABASE_URL=$SUPER_URL
# per-test databases (also set in .cargo/config.toml)
export THUIS_TEST_DATABASE_URL=$TEST_ADMIN_URL
# running the server against the dev database
export THUIS_DATABASE_URL=$APP_URL
export THUIS_MIGRATION_DATABASE_URL=$OWNER_URL
export THUIS_PUBLIC_ORIGIN=http://127.0.0.1:8080
export THUIS_BIND=127.0.0.1:8080
export THUIS_FILES_DIR=$ROOT/target/dev-files
EOF
}

cmd="${1:-}"
shift || true
case "$cmd" in
    start) start ;;
    stop) stop ;;
    reset) reset ;;
    recreate) recreate ;;
    migrate) migrate ;;
    psql) docker exec "$(exec_flags)" "$CONTAINER" psql -U postgres -d "$DB" "$@" ;;
    psql-app) docker exec "$(exec_flags)" -e PGPASSWORD="$APP_PASSWORD" "$CONTAINER" psql -h 127.0.0.1 -U thuis_app -d "$DB" "$@" ;;
    status) status ;;
    clean-test-dbs) clean_test_dbs ;;
    env) print_env ;;
    *)
        sed -n '2,27p' "$0" | sed 's/^# \{0,1\}//'
        exit 2
        ;;
esac
