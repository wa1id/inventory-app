#!/usr/bin/env bash
# Runs the TrueNAS stack on this machine and proves it works, without the
# NAS, Cloudflare or R2:
#
#   deploy/local/run-local-test.sh [--keep]
#
# 1. Lays out temporary "datasets" (config, postgres, files, backups) and a
#    local restic repository, copies compose.yaml, thuis.env and the initdb
#    scripts into config/ as on the NAS, and runs make-secrets.sh on them.
# 2. Starts the stack through the same include stub TrueNAS uses
#    (truenas-app.yaml), plus compose.local.yaml, as project thuis-ops-test.
# 3. Checks: database init, the predump and migrate one-shots, /readyz,
#    Pocket ID, dump, offsite, check and restore-test against the local
#    repository, retention, the reports (contract checked by the report
#    sink), keeping reports while the API is away, and restoring both
#    databases from a local dump the way deploy/README.md says.
# 4. Takes everything down again (`down -v`, the network, the temp folder),
#    unless --keep.
#
# Needs the images built first (thuis-ops-test/thuis:local and
# thuis-ops-test/thuis-backup:local, see deploy/README.md), Docker Compose
# 2.24+, curl and jq. Uses 127.0.0.1:18180 (API) and :18181 (Pocket ID).
set -euo pipefail

KEEP=0
[[ "${1:-}" == "--keep" ]] && KEEP=1

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
DEPLOY="$(cd "$HERE/.." && pwd)"
PROJECT=thuis-ops-test
NETWORK=thuis-ops-test-tunnel
API_PORT="${THUIS_LOCAL_API_PORT:-18180}"
POCKET_ID_PORT="${THUIS_LOCAL_POCKET_ID_PORT:-18181}"
THUIS_IMAGE="${THUIS_IMAGE:-thuis-ops-test/thuis:local}"
THUIS_BACKUP_IMAGE="${THUIS_BACKUP_IMAGE:-thuis-ops-test/thuis-backup:local}"
ROOT="${THUIS_LOCAL_TEST_DIR:-$(mktemp -d "${TMPDIR:-/tmp}/thuis-ops-test.XXXXXX")}"
TOKEN="thuis_s_local-test-$(head -c 12 /dev/urandom | base64 -w0 | tr -dc 'A-Za-z0-9')"

say() { printf '\n== %s\n' "$*"; }
fail() {
    printf '\nFAILED: %s\n' "$*" >&2
    exit 1
}

compose() {
    # --env-file: the override file's own variables (the include stub
    # passes thuis.env to compose.yaml only).
    docker compose -p "$PROJECT" \
        --env-file "$ROOT/config/thuis.env" \
        -f "$ROOT/truenas-app.yaml" \
        -f "$HERE/compose.local.yaml" \
        --project-directory "$HERE" \
        "$@"
}

cleanup() {
    local rc=$?
    if ((KEEP)); then
        echo "kept running: docker compose -p $PROJECT ... (folder $ROOT)"
        return
    fi
    say "taking it down"
    compose down -v --remove-orphans >/dev/null 2>&1 || true
    docker network rm "$NETWORK" >/dev/null 2>&1 || true
    rm -rf "$ROOT"
    exit "$rc"
}
trap cleanup EXIT

say "laying out $ROOT"
mkdir -p "$ROOT"/{config/pocket-id,config/postgres-initdb,postgres,files,backups,restic,sink}
install -m 0644 "$DEPLOY/truenas/compose.yaml" "$ROOT/config/compose.yaml"
install -m 0644 "$DEPLOY/postgres/initdb/01-roles.sql" "$ROOT/config/postgres-initdb/"
install -m 0755 "$DEPLOY/postgres/initdb/02-database.sh" "$DEPLOY/postgres/initdb/03-service-roles.sh" \
    "$ROOT/config/postgres-initdb/"
sed -e "s|^THUIS_IMAGE=.*|THUIS_IMAGE=$THUIS_IMAGE|" \
    -e "s|^THUIS_BACKUP_IMAGE=.*|THUIS_BACKUP_IMAGE=$THUIS_BACKUP_IMAGE|" \
    -e "s|^RESTIC_REPOSITORY=.*|RESTIC_REPOSITORY=/restic-repo|" \
    -e "s|^THUIS_PUBLIC_ORIGIN=.*|THUIS_PUBLIC_ORIGIN=http://127.0.0.1:$API_PORT|" \
    -e "s|^POCKET_ID_APP_URL=.*|POCKET_ID_APP_URL=http://localhost:$POCKET_ID_PORT|" \
    -e "s|^THUIS_HOST_CONFIG_DIR=.*|THUIS_HOST_CONFIG_DIR=$ROOT/config|" \
    -e "s|^THUIS_HOST_POSTGRES_DIR=.*|THUIS_HOST_POSTGRES_DIR=$ROOT/postgres|" \
    -e "s|^THUIS_HOST_FILES_DIR=.*|THUIS_HOST_FILES_DIR=$ROOT/files|" \
    -e "s|^THUIS_HOST_BACKUPS_DIR=.*|THUIS_HOST_BACKUPS_DIR=$ROOT/backups|" \
    -e "s|^THUIS_UID=.*|THUIS_UID=$(id -u)|" \
    -e "s|^THUIS_GID=.*|THUIS_GID=$(id -g)|" \
    -e "s|^THUIS_TUNNEL_NETWORK=.*|THUIS_TUNNEL_NETWORK=$NETWORK|" \
    -e "s|^THUIS_REPORT_URL=.*|THUIS_REPORT_URL=http://report-sink:8080/api/v1/system/backup-reports|" \
    "$DEPLOY/truenas/.env.example" >"$ROOT/config/thuis.env"
cat >>"$ROOT/config/thuis.env" <<EOF
THUIS_LOCAL_RESTIC_DIR=$ROOT/restic
THUIS_LOCAL_SINK_DIR=$ROOT/sink
THUIS_LOCAL_AGENT_TOKEN=$TOKEN
THUIS_LOCAL_API_PORT=$API_PORT
THUIS_LOCAL_POCKET_ID_PORT=$POCKET_ID_PORT
EOF
# The TrueNAS stub, pointed at the temporary config folder.
sed "s|/mnt/apps/appdata/thuis-app/config|$ROOT/config|g" \
    "$DEPLOY/truenas/truenas-app.yaml" >"$ROOT/truenas-app.yaml"

say "secrets (make-secrets.sh)"
THUIS_UID="$(id -u)" THUIS_GID="$(id -g)" bash "$DEPLOY/truenas/make-secrets.sh" "$ROOT/config"
printf '%s' "$TOKEN" >"$ROOT/config/secrets/backup_agent_token"
find "$ROOT/config/secrets" -maxdepth 1 -type f -printf '    %M %u %f\n' | sort -k3

docker network inspect "$NETWORK" >/dev/null 2>&1 || docker network create "$NETWORK" >/dev/null

say "docker compose config"
compose config --quiet
compose config | grep -E '^\s+image:' | sort -u | sed 's/^/    /'

say "up (waits for healthy, one-shots completed)"
if ! compose up -d --wait --wait-timeout 300; then
    compose ps -a
    compose logs --no-color --tail 60
    fail "the stack did not come up"
fi
compose ps -a --format 'table {{.Service}}\t{{.State}}\t{{.Status}}'

say "database init: roles, databases, grants"
compose exec -T thuis-db psql -U postgres -d postgres -Atc \
    "SELECT rolname, rolcanlogin, rolbypassrls, rolsuper FROM pg_roles WHERE rolname IN ('thuis_owner','thuis_app','thuis_backup','pocketid') ORDER BY 1" |
    sed 's/^/    /'
compose exec -T thuis-db psql -U postgres -d postgres -Atc \
    "SELECT datname, pg_get_userbyid(datdba) FROM pg_database WHERE datname IN ('thuis','pocketid') ORDER BY 1" |
    sed 's/^/    /'

say "one-shots"
for svc in thuis-predump thuis-migrate; do
    state="$(docker inspect -f '{{.State.Status}} {{.State.ExitCode}}' "$(compose ps -a -q "$svc")")"
    echo "    $svc: $state"
    [[ "$state" == "exited 0" ]] || fail "$svc did not succeed"
done
compose logs --no-color thuis-migrate | grep -E 'applied|pending|failed' | sed 's/^/    /'

say "api"
curl -fsS "http://127.0.0.1:$API_PORT/healthz" | sed 's/^/    /'
echo
curl -fsS "http://127.0.0.1:$API_PORT/readyz" | sed 's/^/    /'
echo
health="$(docker inspect -f '{{.State.Health.Status}}' "$(compose ps -q thuis-api)")"
echo "    docker health: $health"
[[ "$health" == "healthy" ]] || fail "thuis-api is not healthy"
docker inspect -f '    user={{.Config.User}} readonly={{.HostConfig.ReadonlyRootfs}} capdrop={{.HostConfig.CapDrop}} secopt={{.HostConfig.SecurityOpt}} mem={{.HostConfig.Memory}}' \
    "$(compose ps -q thuis-api)"
docker inspect -f '    migrate env has the owner URL file: {{range .Config.Env}}{{if eq (index (split . "=") 0) "THUIS_MIGRATION_DATABASE_URL_FILE"}}yes{{end}}{{end}}' \
    "$(compose ps -a -q thuis-migrate)"
api_env="$(docker inspect -f '{{range .Config.Env}}{{println .}}{{end}}' "$(compose ps -q thuis-api)")"
if grep -q '^THUIS_MIGRATION_DATABASE_URL' <<<"$api_env"; then
    fail "thuis-api holds the owner URL"
fi
echo "    thuis-api env has no owner URL: ok"
# Connection URLs (with passwords) are secret files, never variables.
for svc in thuis-migrate thuis-api pocket-id; do
    svc_env="$(docker inspect -f '{{range .Config.Env}}{{println .}}{{end}}' "$(compose ps -a -q "$svc")")"
    if grep -q 'postgres://' <<<"$svc_env"; then
        fail "$svc has a database URL in its environment"
    fi
done
echo "    no database URL in any environment: ok"

say "some data: an admin user"
compose exec -T thuis-api thuis admin create-user --name "Ops Test" --admin --locale en | sed 's/^/    /'

say "pocket id"
pid_health=""
for _ in $(seq 1 30); do
    pid_health="$(docker inspect -f '{{.State.Health.Status}}' "$(compose ps -q pocket-id)")"
    [[ "$pid_health" == "healthy" ]] && break
    sleep 2
done
echo "    docker health: $pid_health"
curl -fsS -o /dev/null -w '    /.well-known/openid-configuration: %{http_code}\n' \
    "http://127.0.0.1:$POCKET_ID_PORT/.well-known/openid-configuration" || fail "pocket id does not answer"
compose exec -T thuis-db psql -U postgres -d pocketid -Atc \
    "SELECT count(*) || ' tables in pocketid' FROM pg_tables WHERE schemaname = 'public'" | sed 's/^/    /'

backup() {
    say "thuis-backup $*"
    compose exec -T thuis-backup thuis-backup "$@"
}
backup init-repo
backup dump
backup offsite
backup check
backup restore-test
backup list

say "dump retention: old dumps are thinned out"
# One dump a day for 45 days, plus two very old ones; the next run keeps
# the last 30 days and the newest dump of each month.
# shellcheck disable=SC2016 # expanded by bash in the container
before="$(compose exec -T thuis-backup bash -euc '
    cd /backups/dumps
    src=$(ls -1 thuis-*.dump | tail -n 1)
    for d in $(seq 1 45) 400 800; do
        stamp=$(date -u -d "-$d days" +%Y%m%dT%H%M%SZ)
        cp "$src" ".thuis-$stamp.tmp"
        mv ".thuis-$stamp.tmp" "thuis-$stamp.dump"
    done
    ls -1 thuis-*.dump | wc -l
')"
echo "    dumps before: $before"
backup dump >/dev/null
after="$(compose exec -T thuis-backup bash -c 'ls -1 /backups/dumps/thuis-*.dump | wc -l')"
echo "    dumps after:  $after"
compose exec -T thuis-backup bash -c 'ls -1 /backups/dumps/thuis-*.dump | sed "s|.*/thuis-|    |" | tr "\n" " "'
echo
((after < before)) || fail "retention removed nothing"

say "restic by hand (docker exec) uses the image's cache folder"
compose exec -T thuis-backup restic snapshots --compact | sed 's/^/    /'

say "a failure is reported as failed"
compose exec -T -e RESTIC_REPOSITORY=/nonexistent-repo thuis-backup thuis-backup offsite &&
    fail "offsite against a missing repository succeeded"
echo "    offsite exited non-zero, as it should"

say "reports the sink accepted"
jq -c '{job, status, bytes, snapshot, message}' "$ROOT/sink/reports.jsonl" | sed 's/^/    /'
for job in predump dump offsite check restore_test; do
    jq -e --arg job "$job" 'select(.job == $job and .status == "ok")' "$ROOT/sink/reports.jsonl" >/dev/null ||
        fail "no ok report for $job"
done
jq -e 'select(.job == "offsite" and .status == "failed")' "$ROOT/sink/reports.jsonl" >/dev/null ||
    fail "no failed report for the broken offsite run"
jq -r 'select(.job == "offsite" and .status == "failed") | .message' "$ROOT/sink/reports.jsonl" |
    sed 's/^/    failure message: /'
jq -e 'select(.job == "offsite" and .status == "failed") | .message | test("(?i)fatal|error|not exist")' \
    "$ROOT/sink/reports.jsonl" >/dev/null || fail "the failure message does not say what went wrong"
if grep -q REJECTED <<<"$(compose logs --no-color report-sink)"; then
    fail "the sink rejected a report"
fi

say "reports are kept while the API cannot take them"
compose exec -T -e THUIS_REPORT_URL=http://thuis-api:8080/api/v1/system/backup-reports \
    thuis-backup thuis-backup dump | sed 's/^/    /'
kept="$(compose exec -T thuis-backup sh -c 'ls /backups/.state/reports | wc -l')"
echo "    kept reports: $kept"
[[ "$kept" -ge 1 ]] || fail "the report was not kept"
backup dump >/dev/null
kept="$(compose exec -T thuis-backup sh -c 'ls /backups/.state/reports | wc -l')"
echo "    kept reports after the next run: $kept"
[[ "$kept" -eq 0 ]] || fail "the kept report was not sent"

# Recipe B of deploy/README.md, as written there (docker cp, the init
# scripts, pg_restore), for both databases, then a normal start.
count_rows() {
    compose exec -T thuis-db psql -U postgres -d "$1" -Atc "
        SELECT coalesce(string_agg(format('%s=%s', tablename,
            (xpath('/row/c/text()', query_to_xml(format('SELECT count(*) AS c FROM %I.%I',
                schemaname, tablename), false, true, '')))[1]::text), ' ' ORDER BY tablename), '')
        FROM pg_tables WHERE schemaname = 'public'"
}
say "restore from a local dump (README recipe B)"
before_thuis="$(count_rows thuis)"
before_pocketid="$(count_rows pocketid)"
dump_thuis="$(cd "$ROOT/backups/dumps" && find . -maxdepth 1 -name 'thuis-*.dump' -printf '%f\n' | sort | tail -n 1)"
dump_pocketid="$(cd "$ROOT/backups/dumps" && find . -maxdepth 1 -name 'pocketid-*.dump' -printf '%f\n' | sort | tail -n 1)"
echo "    restoring $dump_thuis and $dump_pocketid"
compose stop thuis-api pocket-id 2>&1 | sed 's/^/    /'
db="$(compose ps -q thuis-db)"
docker cp "$ROOT/backups/dumps/$dump_thuis" "$db:/tmp/restore.dump"
compose exec -T thuis-db sh -c '
  psql -U postgres -c "DROP DATABASE thuis WITH (FORCE)" &&
  /docker-entrypoint-initdb.d/02-database.sh &&
  /docker-entrypoint-initdb.d/03-service-roles.sh &&
  pg_restore -U postgres --exit-on-error -d thuis /tmp/restore.dump &&
  rm /tmp/restore.dump' | sed 's/^/    /'
docker cp "$ROOT/backups/dumps/$dump_pocketid" "$db:/tmp/restore.dump"
compose exec -T thuis-db sh -c '
  psql -U postgres -c "DROP DATABASE pocketid WITH (FORCE)" &&
  /docker-entrypoint-initdb.d/03-service-roles.sh &&
  pg_restore -U postgres --exit-on-error -d pocketid /tmp/restore.dump &&
  rm /tmp/restore.dump' | sed 's/^/    /'
[[ "$(count_rows thuis)" == "$before_thuis" ]] || fail "thuis rows differ after the restore"
[[ "$(count_rows pocketid)" == "$before_pocketid" ]] || fail "pocketid rows differ after the restore"
echo "    rows match in both databases"
# A dump made while Pocket ID ran still names that instance; a restored
# Pocket ID waits (restarting) until that entry is about two minutes old.
compose up -d 2>&1 | tail -n 3 | sed 's/^/    /'
for name in thuis-api pocket-id; do
    health=""
    for _ in $(seq 1 60); do
        health="$(docker inspect -f '{{.State.Health.Status}}' "$(compose ps -q "$name")")"
        [[ "$health" == "healthy" ]] && break
        sleep 5
    done
    echo "    $name after the restore: $health"
    [[ "$health" == "healthy" ]] || fail "$name is not healthy after the restore"
done
curl -fsS "http://127.0.0.1:$API_PORT/readyz" | sed 's/^/    readyz after the restore: /'
echo
curl -fsS -o /dev/null -w '    pocket id after the restore: %{http_code}\n' \
    "http://127.0.0.1:$POCKET_ID_PORT/.well-known/openid-configuration" || fail "pocket id does not answer"
compose exec -T thuis-backup sh -c 'thuis-backup dump >/dev/null && echo "    a dump after the restore: ok"' ||
    fail "dump after the restore failed"

say "logs of the scheduler"
compose logs --no-color --tail 5 thuis-backup | sed 's/^/    /'

say "all checks passed"
