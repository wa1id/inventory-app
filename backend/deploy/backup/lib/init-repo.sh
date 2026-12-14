#!/usr/bin/env bash
# One-time: creates the restic repository (RESTIC_REPOSITORY, encrypted with
# the password in RESTIC_PASSWORD_FILE). Does nothing when it already exists.
# Run by hand, never by cron, so a typo in the repository address cannot
# quietly start a second repository.
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=common.sh
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

JOB=init-repo
: "${RESTIC_REPOSITORY:?RESTIC_REPOSITORY is not set}"
: "${RESTIC_PASSWORD_FILE:?RESTIC_PASSWORD_FILE is not set}"
mkdir -p "$RESTIC_CACHE_DIR"

if restic cat config >/dev/null 2>&1; then
    log "the repository already exists; nothing to do"
    exit 0
fi
log "creating the repository"
restic init
log "done. Keep the restic password in your password manager and on the recovery sheet: without it the off-site copy cannot be read."
