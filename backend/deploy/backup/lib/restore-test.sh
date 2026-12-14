#!/usr/bin/env bash
# Sundays: proves the off-site copy can be restored. Takes the newest dump of
# each database FROM THE OFF-SITE REPOSITORY (not the local copy), checks it
# against the checksum written when it was made, restores it into a
# throwaway PostgreSQL 18 started in a temporary folder inside this
# container, runs `thuis verify` on the Thuis database, and removes it all
# again. Reported as job "restore_test".
#
# When the newest dump is older than this image's migrations (an update
# landed after the last off-site run), the test applies them with
# `thuis migrate` and verifies again, as a real restore would.
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=common.sh
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

: "${THUIS_RESTORE_TEST_PORT:=55432}"
ROLES_SQL=/usr/local/share/thuis-backup/01-roles.sql

job_begin restore_test "The weekly restore test failed: the newest off-site backup could not be restored and checked."
lock_or_fail restic 7200
require_restic_config

step "finding the newest off-site snapshot"
snapshot="$(latest_snapshot_json)"
if [[ -z "$snapshot" ]]; then
    echo "the off-site repository has no snapshot from $RESTIC_HOST yet" >"$ERR_FILE"
    false
fi
snap_id="$(jq -r '.id' <<<"$snapshot")"
short_id="$(jq -r '.short_id' <<<"$snapshot")"
snap_time="$(date -d "$(jq -r '.time' <<<"$snapshot")" '+%Y-%m-%d %H:%M')"
log "snapshot $short_id from $snap_time (Europe/Brussels)"

step "listing the dumps in snapshot $short_id"
listing="$(restic ls --no-lock --json "$snap_id" "$DUMP_DIR" "$PREDUMP_DIR" 2>"$ERR_FILE")"

# The newest dump of <db> in the snapshot, from dumps/ or predump/.
newest_dump() {
    jq -r --arg db "$1" '
        select(.struct_type == "node" and .type == "file")
        | select(.name | test("^" + $db + "-[0-9]{8}T[0-9]{6}Z\\.dump$"))
        | [.name, .path] | @tsv' <<<"$listing" | sort | tail -n 1 | cut -f2
}

work="$(mktemp -d "$STATE_DIR/restore-test.XXXXXX")"
on_cleanup "rm -rf '$work'"

total=0
declare -A fetched=()
for db in $THUIS_BACKUP_DATABASES; do
    path="$(newest_dump "$db")"
    if [[ -z "$path" ]]; then
        echo "snapshot $short_id holds no dump of $db" >"$ERR_FILE"
        false
    fi
    name="$(basename "$path")"
    step "fetching $name from the off-site copy"
    run restic dump --no-lock "$snap_id" "$path" >"$work/$name"
    run restic dump --no-lock "$snap_id" "$path.sha256" >"$work/$name.sha256"
    step "checking the checksum of $name"
    (cd "$work" && run sha256sum --check --quiet "$name.sha256")
    total=$((total + $(stat -c %s "$work/$name")))
    fetched[$db]="$name"
done

# initdb wants the current uid in /etc/passwd. The image has the apps user
# (568); for any other uid, fake the entry like the postgres image does.
if ! getent passwd "$(id -u)" >/dev/null; then
    wrapper="$(find /usr/lib /lib -name libnss_wrapper.so 2>/dev/null | head -n 1)"
    if [[ -n "$wrapper" ]]; then
        export NSS_WRAPPER_PASSWD="$work/passwd" NSS_WRAPPER_GROUP="$work/group"
        printf 'postgres:x:%s:%s:PostgreSQL:%s:/bin/false\n' "$(id -u)" "$(id -g)" "$work" >"$NSS_WRAPPER_PASSWD"
        printf 'postgres:x:%s:\n' "$(id -g)" >"$NSS_WRAPPER_GROUP"
        export LD_PRELOAD="$wrapper"
    fi
fi

step "starting a throwaway PostgreSQL"
pgdata="$work/pgdata"
run initdb --pgdata="$pgdata" --username=postgres --auth=trust --no-sync --no-instructions >/dev/null
# Durability is pointless here: the cluster is deleted at the end.
if ! run pg_ctl --pgdata="$pgdata" --log="$work/postgres.log" --wait --timeout=120 \
    -o "-c listen_addresses=127.0.0.1 -c port=$THUIS_RESTORE_TEST_PORT -c unix_socket_directories=$work -c fsync=off -c synchronous_commit=off -c full_page_writes=off -c shared_buffers=64MB -c max_connections=20 -c max_wal_size=2GB" \
    start >/dev/null; then
    tail -n 20 "$work/postgres.log" >&2 || true
    tail -n 1 "$work/postgres.log" >"$ERR_FILE" 2>/dev/null || true
    false
fi
on_cleanup "pg_ctl --pgdata='$pgdata' --mode=immediate --wait stop >/dev/null 2>&1"

# Connections to the throwaway cluster, never to thuis-db.
unset PGPASSWORD PGDATABASE
export PGHOST=127.0.0.1 PGPORT="$THUIS_RESTORE_TEST_PORT" PGUSER=postgres
local_psql() {
    psql --no-psqlrc -v ON_ERROR_STOP=1 -q --dbname=postgres "$@"
}

step "creating the database roles"
run local_psql --file="$ROLES_SQL"
run local_psql <<'SQL'
ALTER ROLE thuis_owner LOGIN;
ALTER ROLE thuis_app LOGIN;
SQL

for db in $THUIS_BACKUP_DATABASES; do
    name="${fetched[$db]}"
    step "restoring $name"
    if [[ "$db" == "$THUIS_DB_NAME" ]]; then
        # As in production: owned by thuis_owner, with its grants, so verify
        # can check that thuis_app owns nothing and is bound by RLS.
        run local_psql -v db="$db" <<'SQL'
SELECT format('CREATE DATABASE %I OWNER thuis_owner', :'db') \gexec
SQL
        run pg_restore --exit-on-error --no-password --dbname="$db" "$work/$name"
    else
        # Other databases (Pocket ID) only prove that their dump restores.
        run local_psql -v db="$db" <<'SQL'
SELECT format('CREATE DATABASE %I', :'db') \gexec
SQL
        run pg_restore --exit-on-error --no-password --no-owner --no-acl --dbname="$db" "$work/$name"
    fi
done

if [[ -z "${fetched[$THUIS_DB_NAME]:-}" ]]; then
    echo "THUIS_BACKUP_DATABASES does not include $THUIS_DB_NAME, so nothing was verified" >"$ERR_FILE"
    false
fi

# thuis verify: as the superuser of the throwaway cluster (it reads every
# table), and checks the API role thuis_app.
verify() {
    env -u PGHOST -u PGPORT -u PGUSER \
        THUIS_DATABASE_URL="postgres://thuis_app@127.0.0.1:$THUIS_RESTORE_TEST_PORT/$THUIS_DB_NAME" \
        THUIS_MIGRATION_DATABASE_URL="postgres://postgres@127.0.0.1:$THUIS_RESTORE_TEST_PORT/$THUIS_DB_NAME" \
        THUIS_LOG="${THUIS_RESTORE_TEST_LOG:-warn}" THUIS_LOG_FORMAT=json \
        thuis "$@"
}

step "checking the restored database with thuis verify"
migrated=""
if ! run verify verify >"$work/verify.out"; then
    cat "$work/verify.out"
    if grep -Eq '^migrations pending: [0-9]' "$work/verify.out" &&
        grep -Eq '^migrations failed: +-$' "$work/verify.out" &&
        grep -Eq '^migrations unknown: +-$' "$work/verify.out" &&
        grep -q '^api role: ' "$work/verify.out" &&
        ! grep -q 'could bypass row-level security' "$work/verify.out"; then
        step "applying the migrations newer than the dump"
        run verify migrate
        migrated=" after applying the newer migrations"
        step "checking the restored database with thuis verify again"
        run verify verify >"$work/verify.out" || {
            cat "$work/verify.out"
            false
        }
    else
        grep -E '^(NOT OK|migrations|api role)' "$work/verify.out" | tail -n 1 >"$ERR_FILE" || true
        false
    fi
fi
cat "$work/verify.out"
read -r tables rows < <(awk '
    /^table +rows$/ { on = 1; next }
    on && NF == 2 { n++; s += $2 }
    on && NF == 0 { on = 0 }
    END { printf "%d %d\n", n, s }' "$work/verify.out")

STEP=""
job_ok "$total" "$short_id" "Restored ${fetched[*]} from the off-site snapshot of $snap_time into a test database; thuis verify passed$migrated ($tables tables, $rows rows)."
