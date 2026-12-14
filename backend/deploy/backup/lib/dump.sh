#!/usr/bin/env bash
# Every 6 hours: pg_dump -Fc of every database in THUIS_BACKUP_DATABASES into
# /backups/dumps, each checked by reading it back, then retention (30 daily,
# 12 monthly, everything from the last 48 hours). Reported as job "dump".
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=common.sh
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

job_begin dump "The database backup could not be made."
lock_or_skip dump
load_pg_password

stamp="$(file_stamp)"
total=0
names=()
for db in $THUIS_BACKUP_DATABASES; do
    step "dumping $db"
    dump_database "$db" "$DUMP_DIR" "$stamp"
    log "wrote $(basename "$DUMP_PATH") ($(human_bytes "$DUMP_BYTES")), read back in full"
    total=$((total + DUMP_BYTES))
    names+=("$(basename "$DUMP_PATH")")
done

step "applying retention"
prune_dumps "$DUMP_DIR"

STEP=""
job_ok "$total" "${names[0]}" "Saved ${names[*]} ($(human_bytes "$total"))."
