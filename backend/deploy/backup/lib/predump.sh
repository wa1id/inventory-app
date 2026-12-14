#!/usr/bin/env bash
# One-shot, before migrations: the compose service thuis-predump runs this,
# and thuis-migrate starts only when it succeeded. Dumps every database into
# /backups/predump (kept 30 days, always the newest 3). Reported as job
# "predump"; on a first install the API is not up yet, so the report is kept
# and sent by the next scheduled job.
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=common.sh
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

job_begin predump "The backup before the update could not be made, so the update did not start."
# A scheduled dump may be running; wait for it rather than skip.
lock_or_fail dump 900
load_pg_password

stamp="$(file_stamp)"
total=0
names=()
for db in $THUIS_BACKUP_DATABASES; do
    step "dumping $db before migrating"
    dump_database "$db" "$PREDUMP_DIR" "$stamp"
    log "wrote $(basename "$DUMP_PATH") ($(human_bytes "$DUMP_BYTES")), read back in full"
    total=$((total + DUMP_BYTES))
    names+=("$(basename "$DUMP_PATH")")
done

step "applying retention"
prune_predumps "$PREDUMP_DIR"

STEP=""
job_ok "$total" "${names[0]}" "Saved ${names[*]} before the update ($(human_bytes "$total"))."
