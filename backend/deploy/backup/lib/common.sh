# Shared by every thuis-backup job (sourced, not run).
#
# A job script does:
#
#   source /usr/local/lib/thuis-backup/common.sh
#   job_begin dump "The database backup could not be made."
#   lock_or_skip dump            # or: lock_or_fail restic 3600
#   step "Dumping thuis"; run pg_dump ...
#   job_ok "$bytes" "$snapshot" "$message"
#
# job_begin installs an EXIT trap: a job that stops on an error (set -e) is
# reported as failed, with its plain-words summary plus the last error line
# of the step that failed. Every result goes to the API (contract: POST
# /api/v1/system/backup-reports with the agent token); a report the API
# cannot take is kept in $STATE_DIR/reports and sent before the next job.
# Logs go to stdout, one line each, for supercronic and `docker logs`.
#
# Environment (defaults in brackets):
#   BACKUP_DIR [/backups]            dumps, predumps and the state directory
#   THUIS_REPORT_URL [http://thuis-api:8080/api/v1/system/backup-reports]
#   THUIS_AGENT_TOKEN_FILE [/run/secrets/backup_agent_token]
#                                    agent token with system.backup_report
#   THUIS_BACKUP_PGPASSWORD_FILE [/run/secrets/thuis_backup_password]
#   PGHOST [thuis-db] PGPORT [5432] PGUSER [thuis_backup]
#   THUIS_DB_NAME [thuis]            the Thuis database (verified weekly)
#   THUIS_BACKUP_DATABASES [$THUIS_DB_NAME]  every database to dump
#   RESTIC_REPOSITORY, RESTIC_PASSWORD_FILE, AWS_* (restic jobs only)

# shellcheck shell=bash

: "${BACKUP_DIR:=/backups}"
: "${THUIS_REPORT_URL:=http://thuis-api:8080/api/v1/system/backup-reports}"
: "${THUIS_AGENT_TOKEN_FILE:=/run/secrets/backup_agent_token}"
: "${THUIS_BACKUP_PGPASSWORD_FILE:=/run/secrets/thuis_backup_password}"
: "${THUIS_DB_NAME:=thuis}"
: "${THUIS_BACKUP_DATABASES:=$THUIS_DB_NAME}"
: "${RESTIC_HOST:=thuis-backup}"
: "${RESTIC_TAG:=thuis}"
export PGHOST="${PGHOST:-thuis-db}" PGPORT="${PGPORT:-5432}" PGUSER="${PGUSER:-thuis_backup}"
export PGCONNECT_TIMEOUT="${PGCONNECT_TIMEOUT:-10}" PGAPPNAME="${PGAPPNAME:-thuis-backup}"
export TZ="${TZ:-Europe/Brussels}"

# Used by the job scripts that source this file.
# shellcheck disable=SC2034
DUMP_DIR="$BACKUP_DIR/dumps"
# shellcheck disable=SC2034
PREDUMP_DIR="$BACKUP_DIR/predump"
STATE_DIR="$BACKUP_DIR/.state"
SPOOL_DIR="$STATE_DIR/reports"
LOCK_DIR="$STATE_DIR/locks"
export RESTIC_CACHE_DIR="${RESTIC_CACHE_DIR:-$STATE_DIR/restic-cache}"
# Reports kept while the API is unreachable; older ones are dropped.
SPOOL_MAX=50

JOB=""
JOB_SUMMARY=""
JOB_STARTED_AT=""
JOB_REPORTED=0
STEP=""
ERR_FILE=""
CLEANUPS=()
DUMP_PATH=""
DUMP_BYTES=0

log() {
    printf '%s thuis-backup %s: %s\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "${JOB:-?}" "$*"
}

warn() {
    log "WARNING: $*"
}

now_rfc3339() {
    date -u +%Y-%m-%dT%H:%M:%SZ
}

# A UTC stamp for file names: 20261213T000500Z (sorts by time).
file_stamp() {
    date -u +%Y%m%dT%H%M%SZ
}

# Epoch seconds of a file-name stamp, or nothing when it is not one.
stamp_epoch() {
    local s="$1"
    [[ "$s" =~ ^([0-9]{4})([0-9]{2})([0-9]{2})T([0-9]{2})([0-9]{2})([0-9]{2})Z$ ]] || return 1
    date -u -d "${BASH_REMATCH[1]}-${BASH_REMATCH[2]}-${BASH_REMATCH[3]} ${BASH_REMATCH[4]}:${BASH_REMATCH[5]}:${BASH_REMATCH[6]}" +%s
}

human_bytes() {
    numfmt --to=iec --suffix=B "$1" 2>/dev/null || printf '%sB' "$1"
}

# Runs at exit: cleanups (newest first), then the failure report.
on_exit() {
    local rc=$?
    local i
    set +e
    for ((i = ${#CLEANUPS[@]} - 1; i >= 0; i--)); do
        eval "${CLEANUPS[i]}"
    done
    if [[ $JOB_REPORTED -eq 0 && -n "$JOB" ]]; then
        if [[ $rc -eq 0 ]]; then
            # A job that ends without job_ok/job_skip is a bug in the job.
            rc=1
        fi
        local detail=""
        if [[ -n "$ERR_FILE" && -s "$ERR_FILE" ]]; then
            # The tool's own error line when there is one, else its last line.
            detail="$(grep -iE '(^|[^a-z])(fatal|error)' "$ERR_FILE" | head -n 1)"
            [[ -n "$detail" ]] || detail="$(grep -v '^[[:space:]]*$' "$ERR_FILE" | tail -n 1)"
            detail="$(printf '%s' "$detail" | tr -s '[:space:]' ' ' | sed 's/^ //; s/ $//')"
        fi
        local message="$JOB_SUMMARY"
        [[ -n "$STEP" ]] && message="$message Step: $STEP."
        [[ -n "$detail" ]] && message="$message Details: $detail"
        log "FAILED (exit $rc): $message"
        report failed "" "" "$message"
    fi
    [[ -n "$ERR_FILE" ]] && rm -f "$ERR_FILE"
    exit "$rc"
}

# Registers a shell command to run when the job exits (in reverse order).
on_cleanup() {
    CLEANUPS+=("$1")
}

# job_begin <job> <plain-words failure summary>
job_begin() {
    JOB="$1"
    JOB_SUMMARY="$2"
    JOB_STARTED_AT="$(now_rfc3339)"
    umask 077
    mkdir -p "$STATE_DIR" "$SPOOL_DIR" "$LOCK_DIR" "$RESTIC_CACHE_DIR"
    ERR_FILE="$(mktemp "${TMPDIR:-/tmp}/thuis-backup-err.XXXXXX")"
    trap on_exit EXIT
    trap 'log "stopping on a signal"; exit 143' TERM INT
    log "starting"
    flush_spool
}

step() {
    STEP="$1"
    log "$1"
}

# Runs a command; its stderr is logged and kept for the failure report.
run() {
    local rc=0
    "$@" 2>"$ERR_FILE" || rc=$?
    if [[ -s "$ERR_FILE" ]]; then
        sed 's/^/    /' "$ERR_FILE" >&2
    fi
    return "$rc"
}

# job_ok [bytes] [snapshot] [message]
job_ok() {
    log "ok${3:+: $3}"
    report ok "${1:-}" "${2:-}" "${3:-}"
    JOB_REPORTED=1
}

# A run that did nothing on purpose (another run holds the lock): no report,
# so the API's staleness watchdog still notices when this keeps happening.
job_skip() {
    log "skipped: $1"
    JOB_REPORTED=1
}

# lock_or_skip <name>: take the lock, or end this job quietly when another
# run (in this container or another one sharing /backups) holds it.
lock_or_skip() {
    exec {LOCK_FD}>"$LOCK_DIR/$1.lock"
    if ! flock -n "$LOCK_FD"; then
        job_skip "another $1 run is still going"
        exit 0
    fi
}

# lock_or_fail <name> <seconds>: wait for the lock, fail after <seconds>.
lock_or_fail() {
    exec {LOCK_FD}>"$LOCK_DIR/$1.lock"
    if ! flock -n "$LOCK_FD"; then
        log "waiting for the running $1 job to finish (up to $2s)"
        if ! flock -w "$2" "$LOCK_FD"; then
            STEP="waiting for another $1 job"
            printf 'another %s job held the lock for more than %ss\n' "$1" "$2" >"$ERR_FILE"
            return 1
        fi
    fi
}

# Exports PGPASSWORD for pg_dump from the secret file.
load_pg_password() {
    if [[ -z "${PGPASSWORD:-}" ]]; then
        if [[ ! -r "$THUIS_BACKUP_PGPASSWORD_FILE" ]]; then
            echo "cannot read the database password file $THUIS_BACKUP_PGPASSWORD_FILE" >"$ERR_FILE"
            return 1
        fi
        PGPASSWORD="$(<"$THUIS_BACKUP_PGPASSWORD_FILE")"
        export PGPASSWORD
    fi
}

# --- Reports ---------------------------------------------------------------

# report <ok|failed> [bytes] [snapshot] [message]
report() {
    local status="$1" bytes="${2:-}" snapshot="${3:-}" message="${4:-}"
    local body
    body="$(jq -cn \
        --arg job "$JOB" \
        --arg status "$status" \
        --arg started_at "$JOB_STARTED_AT" \
        --arg finished_at "$(now_rfc3339)" \
        --arg bytes "$bytes" \
        --arg snapshot "$snapshot" \
        --arg message "${message:0:1000}" \
        '{job: $job, status: $status, started_at: $started_at, finished_at: $finished_at,
          bytes: (if $bytes == "" then null else ($bytes | tonumber) end),
          snapshot: (if $snapshot == "" then null else $snapshot end),
          message: (if $message == "" then null else $message end)}')" || {
        warn "could not build the report"
        return 0
    }
    local code
    code="$(post_report "$body")"
    case "$code" in
        2??) log "reported $status to Thuis" ;;
        400 | 422) warn "Thuis rejected the report ($code); it cannot be sent again" ;;
        000)
            warn "Thuis did not answer; keeping the report to send later"
            spool_report "$body"
            ;;
        *)
            warn "Thuis did not take the report ($code); keeping it to send later"
            spool_report "$body"
            ;;
    esac
}

# Prints the HTTP status (000 when there was no answer). Never fails.
post_report() {
    local body="$1" token headers code
    if [[ ! -r "$THUIS_AGENT_TOKEN_FILE" ]]; then
        echo "000"
        return 0
    fi
    token="$(tr -d '\r\n' <"$THUIS_AGENT_TOKEN_FILE")"
    # The token goes in a header file, never on a command line.
    headers="$(mktemp "${TMPDIR:-/tmp}/thuis-backup-h.XXXXXX")"
    printf 'Authorization: Bearer %s\nContent-Type: application/json\n' "$token" >"$headers"
    code="$(curl -sS -o /dev/null -w '%{http_code}' --max-time 15 --connect-timeout 5 \
        -X POST -H "@$headers" --data-binary @- "$THUIS_REPORT_URL" <<<"$body" 2>/dev/null)" || true
    rm -f "$headers"
    echo "${code:-000}"
}

spool_report() {
    local file
    file="$SPOOL_DIR/$(file_stamp)-$JOB-$$.json"
    printf '%s\n' "$1" >"$file" || warn "could not keep the report in $SPOOL_DIR"
    # Bounded: drop the oldest beyond SPOOL_MAX.
    find "$SPOOL_DIR" -maxdepth 1 -name '*.json' -printf '%f\n' 2>/dev/null |
        sort -r | tail -n +$((SPOOL_MAX + 1)) | while IFS= read -r old; do
        rm -f "$SPOOL_DIR/$old"
    done
}

# Sends kept reports, oldest first. Stops at the first one the API does not
# take, except a rejected payload (400/422), which would never be taken.
flush_spool() {
    local file code
    [[ -d "$SPOOL_DIR" ]] || return 0
    while IFS= read -r file; do
        [[ -n "$file" ]] || continue
        code="$(post_report "$(<"$SPOOL_DIR/$file")")"
        case "$code" in
            2??) rm -f "$SPOOL_DIR/$file"; log "sent kept report $file" ;;
            400 | 422) rm -f "$SPOOL_DIR/$file"; warn "Thuis rejected kept report $file ($code); dropped" ;;
            *) return 0 ;;
        esac
    done < <(find "$SPOOL_DIR" -maxdepth 1 -name '*.json' -printf '%f\n' 2>/dev/null | sort)
}

# --- Dumps -----------------------------------------------------------------

# dump_database <db> <dir> [<stamp>]: pg_dump -Fc into <dir>/<db>-<stamp>.dump,
# atomically: written to a hidden .partial file, read back completely with
# pg_restore (table of contents, then every byte), checksummed, fsynced, and
# only then renamed. Sets DUMP_PATH and DUMP_BYTES. (Not meant for $(...):
# the cleanup it registers must reach this shell's EXIT trap.)
#
# --compress=0: the custom format stays uncompressed so restic can
# deduplicate unchanged tables between dumps; the ZFS dataset compresses
# with lz4 and restic with zstd, so nothing is stored uncompressed.
dump_database() {
    local db="$1" dir="$2" stamp="${3:-$(file_stamp)}"
    local name="$db-$stamp.dump"
    local partial="$dir/.$name.partial"
    mkdir -p "$dir"
    on_cleanup "rm -f '$partial' '$partial.sha256'"
    run pg_dump --format=custom --compress=0 --no-password --dbname="$db" --file="$partial"
    run pg_restore --list "$partial" >/dev/null
    run pg_restore --file=/dev/null "$partial"
    printf '%s  %s\n' "$(sha256sum <"$partial" | cut -d' ' -f1)" "$name" >"$partial.sha256"
    sync "$partial" "$partial.sha256"
    mv -f "$partial" "$dir/$name"
    mv -f "$partial.sha256" "$dir/$name.sha256"
    sync "$dir"
    DUMP_PATH="$dir/$name"
    # shellcheck disable=SC2034 # read by the job scripts
    DUMP_BYTES="$(stat -c %s "$DUMP_PATH")"
}

# prune_dumps <dir>: per database, keep every dump from the last
# KEEP_RECENT_HOURS, the newest of each of the last KEEP_DAILY days and the
# newest of each of the last KEEP_MONTHLY months (days and months in
# Europe/Brussels). The newest dump is always kept.
prune_dumps() {
    local dir="$1"
    local keep_recent=$((${THUIS_KEEP_RECENT_HOURS:-48} * 3600))
    local keep_daily="${THUIS_KEEP_DAILY:-30}" keep_monthly="${THUIS_KEEP_MONTHLY:-12}"
    local now db file stamp epoch day month keep
    now="$(date +%s)"
    while IFS= read -r db; do
        local -A days=() months=()
        local n_days=0 n_months=0 first=1
        while IFS= read -r file; do
            stamp="${file#"$db-"}"
            stamp="${stamp%.dump}"
            epoch="$(stamp_epoch "$stamp")" || continue
            day="$(date -d "@$epoch" +%F)"
            month="$(date -d "@$epoch" +%Y-%m)"
            keep=0
            ((first)) && keep=1
            first=0
            ((now - epoch < keep_recent)) && keep=1
            if [[ -z "${days[$day]:-}" ]]; then
                days[$day]=1
                n_days=$((n_days + 1))
                ((n_days <= keep_daily)) && keep=1
            fi
            if [[ -z "${months[$month]:-}" ]]; then
                months[$month]=1
                n_months=$((n_months + 1))
                ((n_months <= keep_monthly)) && keep=1
            fi
            if ((keep == 0)); then
                log "retention: removing $file"
                rm -f "$dir/$file" "$dir/$file.sha256"
            fi
        done < <(find "$dir" -maxdepth 1 -name "$db-*.dump" -printf '%f\n' | sort -r)
    done < <(list_dump_databases "$dir")
    return 0
}

# prune_predumps <dir>: keep predumps from the last THUIS_KEEP_PREDUMP_DAYS
# days, and always the newest 3 per database.
prune_predumps() {
    local dir="$1" max_age=$((${THUIS_KEEP_PREDUMP_DAYS:-30} * 86400))
    local now db file stamp epoch i
    now="$(date +%s)"
    while IFS= read -r db; do
        i=0
        while IFS= read -r file; do
            i=$((i + 1))
            ((i <= 3)) && continue
            stamp="${file#"$db-"}"
            stamp="${stamp%.dump}"
            epoch="$(stamp_epoch "$stamp")" || continue
            if ((now - epoch > max_age)); then
                log "retention: removing $file"
                rm -f "$dir/$file" "$dir/$file.sha256"
            fi
        done < <(find "$dir" -maxdepth 1 -name "$db-*.dump" -printf '%f\n' | sort -r)
    done < <(list_dump_databases "$dir")
    return 0
}

# The database names that have dumps in <dir> (from <db>-<stamp>.dump).
list_dump_databases() {
    [[ -d "$1" ]] || return 0
    find "$1" -maxdepth 1 -name '*.dump' -printf '%f\n' |
        sed -n 's/^\(.*\)-[0-9]\{8\}T[0-9]\{6\}Z\.dump$/\1/p' | sort -u
}

# --- restic ----------------------------------------------------------------

require_restic_config() {
    local missing=()
    [[ -n "${RESTIC_REPOSITORY:-}" ]] || missing+=(RESTIC_REPOSITORY)
    [[ -n "${RESTIC_PASSWORD_FILE:-}" && -r "${RESTIC_PASSWORD_FILE:-}" ]] || missing+=("RESTIC_PASSWORD_FILE (readable)")
    if ((${#missing[@]})); then
        echo "not configured: ${missing[*]}" >"$ERR_FILE"
        return 1
    fi
}

# The newest snapshot of ours, as JSON (empty when there is none).
latest_snapshot_json() {
    restic snapshots --no-lock --json --host "$RESTIC_HOST" --tag "$RESTIC_TAG" 2>"$ERR_FILE" |
        jq -c 'sort_by(.time) | last // empty'
}
