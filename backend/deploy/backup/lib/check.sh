#!/usr/bin/env bash
# Saturdays: restic check of the off-site repository, reading back a part of
# the data (THUIS_CHECK_SUBSET, default 5%) so damaged or missing pack files
# show up before a restore needs them. Reported as job "check".
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=common.sh
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

: "${THUIS_CHECK_SUBSET:=5%}"

job_begin check "The check of the off-site backup found a problem."
lock_or_fail restic 7200
require_restic_config

step "opening the off-site repository"
run restic unlock

step "checking the repository and reading back $THUIS_CHECK_SUBSET of its data"
run restic check --read-data-subset="$THUIS_CHECK_SUBSET"

snapshot="$(latest_snapshot_json)"
short_id="$(jq -r '.short_id // empty' <<<"$snapshot")"

STEP=""
job_ok "" "$short_id" "Read back $THUIS_CHECK_SUBSET of the off-site data: no errors."
