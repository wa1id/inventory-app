#!/usr/bin/env bash
# Nightly 03:15: restic backup of Thuis's own data to the off-site repository
# (Cloudflare R2): the dumps, the predumps, the stored files and the config
# folder without its secrets. Nothing else from the NAS is mounted here, so
# nothing else can go off-site. Then retention: 7 daily, 4 weekly, 12
# monthly snapshots, pruned. Reported as job "offsite".
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=common.sh
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

: "${FILES_DIR:=/files}"
: "${CONFIG_DIR:=/config}"

job_begin offsite "The off-site copy could not be made."
lock_or_fail restic 3600
require_restic_config

step "opening the off-site repository"
run restic cat config >/dev/null
# Locks left by a run that was killed; restic only removes stale ones.
run restic unlock

mkdir -p "$DUMP_DIR" "$PREDUMP_DIR"
paths=("$DUMP_DIR" "$PREDUMP_DIR")
for dir in "$FILES_DIR" "$CONFIG_DIR"; do
    if [[ -d "$dir" ]]; then
        paths+=("$dir")
    else
        warn "$dir is missing; not backed up"
    fi
done

step "uploading ${paths[*]}"
# Exit code 3 (some files could not be read) leaves an incomplete snapshot:
# a failure, like every other non-zero code.
run restic backup \
    --host "$RESTIC_HOST" --tag "$RESTIC_TAG" \
    --exclude "$CONFIG_DIR/secrets" \
    --exclude "$STATE_DIR" \
    --exclude '*.partial' \
    --exclude '*.partial.sha256' \
    --exclude-caches \
    "${paths[@]}"

step "reading the new snapshot"
snapshot="$(latest_snapshot_json)"
short_id="$(jq -r '.short_id // empty' <<<"$snapshot")"
bytes="$(jq -r '.summary.total_bytes_processed // empty' <<<"$snapshot")"
added="$(jq -r '.summary.data_added // empty' <<<"$snapshot")"

step "applying off-site retention (7 daily, 4 weekly, 12 monthly)"
run restic forget \
    --host "$RESTIC_HOST" --tag "$RESTIC_TAG" --group-by host,tags \
    --keep-daily 7 --keep-weekly 4 --keep-monthly 12 \
    --prune

STEP=""
message="Snapshot $short_id"
[[ -n "$bytes" ]] && message="$message: $(human_bytes "$bytes") of backups, files and settings"
[[ -n "$added" ]] && message="$message, $(human_bytes "$added") new"
job_ok "$bytes" "$short_id" "$message."
