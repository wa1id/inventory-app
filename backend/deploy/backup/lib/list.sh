#!/usr/bin/env bash
# Shows what there is to restore from: the local dumps and predumps, and the
# off-site snapshots when the repository is configured.
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=common.sh
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

JOB=list
for dir in "$DUMP_DIR" "$PREDUMP_DIR"; do
    echo "== $dir"
    if [[ -d "$dir" ]]; then
        find "$dir" -maxdepth 1 -name '*.dump' -printf '%TY-%Tm-%Td %TH:%TM  %10s  %f\n' | sort
    fi
done
if [[ -n "${RESTIC_REPOSITORY:-}" ]]; then
    echo "== off-site ($RESTIC_REPOSITORY)"
    mkdir -p "$RESTIC_CACHE_DIR"
    restic snapshots --no-lock --host "$RESTIC_HOST" --tag "$RESTIC_TAG"
fi
