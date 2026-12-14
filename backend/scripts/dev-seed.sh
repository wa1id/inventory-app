#!/usr/bin/env bash
# A small household in a database of its own, for looking at the admin
# console (and taking screenshots of it). Run it again for a fresh copy.
#
#   scripts/dev-db.sh start                    # the container must be running
#   scripts/dev-seed.sh                        # (re)creates thuis_dev_console and fills it
#   eval "$(THUIS_DEV_DB_NAME=thuis_dev_console scripts/dev-db.sh env)"
#   export THUIS_BIND=127.0.0.1:18100 THUIS_PUBLIC_ORIGIN=http://127.0.0.1:18100
#   export THUIS_FILES_DIR=$PWD/target/dev-files-thuis_dev_console
#   export THUIS_PDFIUM_LIBRARY="$(scripts/fetch-pdfium.sh)"
#   cargo run -p thuis -- serve &
#   cargo run -p thuis -- admin login-link     # open the link in a browser
#
# What is in it: Walid (admin), Alice (Partner) and Bob (Kid, plus
# printing), an open invite for Sam and one for Noor that ran out, House
# and Garage with members, a deleted space, devices, backup and storage
# checks (the backup check is failing), a failed background task, a label
# printer with its print computer, print jobs (two failed, with the print
# agent's own words), and activity.
#
# Returns: two label files (scripts/fixtures) uploaded through the console
# like a person would, one placed and remembered for its shop; a late
# refund, one partly paid, one paid, one cancelled, one to drop off
# tomorrow. The server renders the labels, so this part starts `thuis
# serve` for a moment on THUIS_SEED_PORT (default 18150, 127.0.0.1 only)
# with pdfium (scripts/fetch-pdfium.sh); without pdfium it is skipped.
#
# THUIS_SEED_DB picks another database name (thuis_dev_<something>). It
# never touches thuis_dev, your everyday development database.
set -euo pipefail
cd "$(dirname "$0")/.."

DB="${THUIS_SEED_DB:-thuis_dev_console}"
if [[ ! "$DB" =~ ^thuis_dev_[a-z0-9_]+$ ]]; then
  echo "dev-seed: THUIS_SEED_DB must look like thuis_dev_<name> (not thuis_dev itself)" >&2
  exit 1
fi
export THUIS_DEV_DB_NAME="$DB"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"

log() { echo "[dev-seed] $*" >&2; }

# Files of this database live apart from thuis_dev's (dev-db.sh env would
# point at target/dev-files).
files_dir="${THUIS_SEED_FILES_DIR:-$PWD/target/dev-files-$DB}"
scripts/dev-db.sh recreate
eval "$(scripts/dev-db.sh env)"
export THUIS_FILES_DIR="$files_dir"
mkdir -p "$THUIS_FILES_DIR"
export THUIS_LOG="${THUIS_LOG:-warn}"

log "building thuis"
cargo build -q -p thuis
thuis=target/debug/thuis

id_of() { sed -n 's/^user: *//p'; }
walid=$("$thuis" admin create-user --name Walid --admin --locale en | id_of)
alice=$("$thuis" admin create-user --name Alice --locale nl | id_of)
bob=$("$thuis" admin create-user --name Bob --locale nl | id_of)
log "people: Walid (admin), Alice, Bob"

# The print computer: an agent credential. Its token is not kept or shown.
agent=$("$thuis" admin agent-token --name "Desk computer" --scope printing.agent \
  | sed -n 's/^session: *//p')

psql() { scripts/dev-db.sh psql -v ON_ERROR_STOP=1 -q "$@"; }

psql -v walid="$walid" -v alice="$alice" -v bob="$bob" -v agent="$agent" <<'SQL'
SET app.system = 'on';
-- The last 03:15 in Brussels that has passed (the nightly off-site copy).
\set at3 '(date_trunc(''day'', (now() AT TIME ZONE ''Europe/Brussels'') - interval ''3 hours 30 minutes'') + interval ''3 hours 15 minutes'') AT TIME ZONE ''Europe/Brussels'''

-- Presets and an extra permission.
UPDATE core.users SET preset_id = (SELECT id FROM core.presets WHERE name = 'Partner') WHERE id = :'alice';
UPDATE core.users SET preset_id = (SELECT id FROM core.presets WHERE name = 'Kid') WHERE id = :'bob';
-- (Permissions are registered when the server starts; this one is needed now.)
INSERT INTO core.permissions (key, module, description)
VALUES ('printing.print', 'printing', 'Print labels on the household''s label printer')
ON CONFLICT (key) DO NOTHING;
INSERT INTO core.user_permissions (user_id, permission, granted_by) VALUES (:'bob', 'printing.print', :'walid');

-- Shared spaces with members; one deleted.
WITH house AS (
  INSERT INTO core.spaces (kind, name, created_by) VALUES ('shared', 'House', :'walid') RETURNING id
), garage AS (
  INSERT INTO core.spaces (kind, name, created_by) VALUES ('shared', 'Garage', :'walid') RETURNING id
), shed AS (
  INSERT INTO core.spaces (kind, name, created_by, deleted_at)
  VALUES ('shared', 'Old shed', :'walid', now() - interval '3 days') RETURNING id
)
INSERT INTO core.space_members (space_id, user_id, role, expires_at, created_by)
SELECT id, :'walid'::uuid, 'owner', NULL::timestamptz, :'walid'::uuid FROM house
UNION ALL SELECT id, :'alice'::uuid, 'editor', NULL, :'walid'::uuid FROM house
UNION ALL SELECT id, :'bob'::uuid, 'viewer', now() + interval '30 days', :'walid'::uuid FROM house
UNION ALL SELECT id, :'walid'::uuid, 'owner', NULL, :'walid'::uuid FROM garage
UNION ALL SELECT id, :'bob'::uuid, 'editor', NULL, :'walid'::uuid FROM garage
UNION ALL SELECT id, :'walid'::uuid, 'owner', NULL, :'walid'::uuid FROM shed;

-- Devices (sessions whose tokens nobody has).
INSERT INTO core.sessions (user_id, kind, token_hash, device_name, platform, created_at, last_seen_at, expires_at)
VALUES
  (:'alice', 'app', sha256(convert_to(gen_random_uuid()::text, 'UTF8')), 'Alice''s iPhone', 'iOS 26.1',
   now() - interval '20 days', now() - interval '4 minutes', now() + interval '60 days'),
  (:'bob', 'app', sha256(convert_to(gen_random_uuid()::text, 'UTF8')), 'Bob''s iPhone', 'iOS 26.0',
   now() - interval '9 days', now() - interval '26 hours', now() + interval '60 days'),
  (:'walid', 'app', sha256(convert_to(gen_random_uuid()::text, 'UTF8')), 'iPhone 17', 'iOS 26.1',
   now() - interval '30 days', now() - interval '1 hour', now() + interval '60 days');

-- Status checks: backups (the repository check is failing), storage.
INSERT INTO core.system_status (check_name, status, last_run_at, last_ok_at, last_error, last_error_at, incident_at, details)
VALUES
  ('backup.dump', 'ok', now() - interval '2 hours', now() - interval '2 hours', NULL, NULL, NULL, '{}'),
  ('backup.offsite', 'ok', :at3, :at3, 'The upload stopped halfway: the connection was reset.',
   :at3 - interval '2 days', NULL, '{}'),
  ('backup.check', 'failed', :at3 + interval '20 minutes', now() - interval '8 days',
   'The backup check found 2 damaged pieces in the off-site copy.', :at3 + interval '20 minutes',
   :at3 + interval '20 minutes', '{}'),
  ('backup.restore_test', 'ok', now() - interval '5 days', now() - interval '5 days', NULL, NULL, NULL, '{}'),
  ('storage.files', 'ok', now() - interval '6 minutes', now() - interval '6 minutes', NULL, NULL, NULL,
   '{"total_bytes": 3840000000000, "free_bytes": 1210000000000, "free_percent": 31.5}'),
  ('storage.database', 'ok', now() - interval '6 minutes', now() - interval '6 minutes', NULL, NULL, NULL,
   '{"bytes": 48300000}');

-- A background task that gave up (the job runner's own words).
INSERT INTO core.jobs (kind, status, attempts, max_attempts, last_error, run_at, created_at, finished_at)
VALUES ('system.purge', 'failed', 5, 5,
        'database error: error returned from database: canceling statement due to statement timeout',
        now() - interval '3 hours', now() - interval '4 hours', now() - interval '2 hours 50 minutes');

-- The label printer on the desk computer, and some labels.
WITH printer AS (
  INSERT INTO printing.printers (name, model, queue, agent_session_id, queue_state, last_seen_at)
  VALUES ('Zebra', 'gk420d', 'ZTC-GK420d', :'agent', 'idle', now()) RETURNING id
), space AS (
  SELECT id FROM core.spaces WHERE owner_id = :'walid' AND kind = 'personal'
)
INSERT INTO printing.print_jobs (id, space_id, printer_id, status, source_type, copies, payload, idempotency_key,
                                 request_sha256, error, created_by, created_at, expires_at, sent_at, finished_at)
SELECT uuidv7(-j.ago), space.id, printer.id, j.status, j.source_type, j.copies, NULL, gen_random_uuid()::text,
       sha256(convert_to(gen_random_uuid()::text, 'UTF8')), j.error, :'walid',
       now() - j.ago, now() - j.ago + interval '2 minutes',
       CASE WHEN j.status IN ('printed', 'failed') THEN now() - j.ago + interval '3 seconds' END,
       now() - j.ago + interval '5 seconds'
FROM printer, space, (VALUES
  ('printed', 'test', 1, NULL, interval '12 minutes'),
  ('printed', 'image', 2, NULL, interval '1 day 2 hours'),
  ('failed', 'image', 1, 'the printer is stopped in CUPS (cupsenable starts it again)', interval '2 days'),
  ('failed', 'test', 1, 'lp: Error - The printer or class does not exist.', interval '2 days 1 hour'),
  ('expired', 'test', 1, NULL, interval '3 days')
) AS j(status, source_type, copies, error, ago);

-- Activity.
-- (Ids carry the time, so the log lists newest first like a real one.)
INSERT INTO core.audit_log (id, at, actor_id, action, space_id, entity, entity_id, via_admin, details)
SELECT uuidv7(-a.ago), now() - a.ago, CASE WHEN a.action <> 'system.purged' THEN :'walid'::uuid END,
       a.action, coalesce(s.id, p.id), a.entity,
       CASE a.entity WHEN 'person' THEN a.about WHEN 'space' THEN s.id END, a.action <> 'system.purged',
       jsonb_strip_nulls(jsonb_build_object('user_id', a.about, 'name', a.name))
FROM (VALUES
  ('space.created', 'House', false, 'space', NULL::uuid, NULL, interval '30 days'),
  ('space.member_added', 'House', false, 'space_member', :'alice'::uuid, NULL, interval '30 days'),
  ('space.member_added', 'House', false, 'space_member', :'bob'::uuid, NULL, interval '29 days'),
  ('identity.agent_token.created', NULL, false, 'session', :'walid'::uuid, 'Desk computer', interval '8 days'),
  ('person.updated', NULL, false, 'person', :'alice'::uuid, NULL, interval '6 days'),
  ('person.permission_granted', NULL, false, 'person', :'bob'::uuid, NULL, interval '5 days'),
  ('space.deleted', 'Old shed', false, 'space', NULL, NULL, interval '3 days'),
  ('preset.updated', NULL, false, 'preset', NULL, 'Kid', interval '2 days'),
  ('printing.job_created', NULL, true, 'print_job', NULL, NULL, interval '2 days'),
  ('identity.session.revoked', NULL, false, 'session', :'bob'::uuid, NULL, interval '26 hours'),
  ('system.purged', NULL, false, 'file', NULL, NULL, interval '20 hours')
) AS a(action, space_name, personal, entity, about, name, ago)
LEFT JOIN core.spaces s ON s.name = a.space_name
LEFT JOIN core.spaces p ON a.personal AND p.owner_id = :'walid' AND p.kind = 'personal';
SQL

# An open invite for someone new (its code is not kept or shown), and one
# for Noor that ran out before she scanned it.
"$thuis" admin invite --name Sam --locale en >/dev/null
"$thuis" admin invite --name Noor --locale nl >/dev/null
psql <<'SQL'
SET app.system = 'on';
UPDATE core.invites SET expires_at = now() - interval '1 day'
WHERE user_id = (SELECT id FROM core.users WHERE display_name = 'Noor');
SQL
# Returns, through the server itself (it renders the labels).
seed_returns() {
  local lib port origin dir pid jar csrf house mine
  if ! lib="${THUIS_PDFIUM_LIBRARY:-$(scripts/fetch-pdfium.sh 2>/dev/null)}"; then
    log "no pdfium (scripts/fetch-pdfium.sh): returns skipped"
    return 0
  fi
  port="${THUIS_SEED_PORT:-18150}"
  if ss -Htln "sport = :$port" | grep -q .; then
    log "port $port is taken (THUIS_SEED_PORT picks another): returns skipped"
    return 0
  fi
  origin="http://127.0.0.1:$port"
  dir=$(mktemp -d)
  jar="$dir/cookies"
  THUIS_BIND="127.0.0.1:$port" THUIS_PUBLIC_ORIGIN="$origin" THUIS_PDFIUM_LIBRARY="$lib" \
    "$thuis" serve >"$dir/server.log" 2>&1 &
  pid=$!
  # shellcheck disable=SC2064
  trap "kill $pid 2>/dev/null || true; rm -rf '$dir'" EXIT
  for _ in $(seq 1 100); do
    curl -sf "$origin/readyz" >/dev/null 2>&1 && break
    sleep 0.2
  done
  if ! curl -sf "$origin/readyz" >/dev/null; then
    log "the server did not start (see below): returns skipped"
    tail -n 20 "$dir/server.log" >&2
    return 0
  fi

  # Signed in as Walid with a one-time link (never printed).
  local link
  link=$("$thuis" admin login-link | grep -o 'http://[^ ]*auth/link/[^ ]*' | sed "s#^http://[^/]*#$origin#")
  curl -sf -o /dev/null -c "$jar" -b "$jar" "$link"
  curl -sf -o /dev/null -c "$jar" -b "$jar" -X POST -H "Origin: $origin" "$link"
  csrf=$(curl -sf -c "$jar" -b "$jar" "$origin/api/v1/auth/csrf" | jq -r .csrf_token)

  house=$(psql -At -c "SELECT id FROM core.spaces WHERE name = 'House' AND deleted_at IS NULL")
  mine=$(psql -At -c "SELECT id FROM core.spaces WHERE kind = 'personal' AND owner_id = '$walid'")

  # The browser's way in: cookie, our Origin, the CSRF token.
  web() { curl -sSf -b "$jar" -H "Origin: $origin" -H "X-CSRF-Token: $csrf" "$@"; }
  api() {
    local method=$1 path=$2 body=${3:-} version=${4:-}
    local args=(-X "$method" -H "Content-Type: application/json")
    [[ -n "$version" ]] && args+=(-H "If-Match: \"$version\"")
    [[ -n "$body" ]] && args+=(--data "$body")
    web "${args[@]}" "$origin/api/v1/returns$path"
  }
  upload() { # space file -> case id
    web -o /dev/null -D - -H "HX-Request: true" \
      -F "space_id=$1" -F "file=@$2;type=application/pdf" "$origin/admin/returns/upload" \
      | tr -d '\r' | sed -n 's#^hx-redirect: /admin/returns/\([^/?]*\).*#\1#Ip'
  }
  day() { date -d "$1" +%F; }
  create() { # title shop amount_cents requested [extra json] -> case json
    local body extra=${5:-}
    [[ -n "$extra" ]] || extra='{}'
    body=$(jq -nc --arg s "$house" --arg t "$1" --arg shop "$2" --argjson amount "$3" \
      --arg on "$4" --argjson extra "$extra" \
      '{space_id: $s, title: $t, shop_name: $shop, requested_on: $on}
       + (if $amount > 0 then {expected_amount_cents: $amount} else {} end) + $extra')
    api POST /cases "$body"
  }
  act() { # case-json action body -> case json
    local id version
    id=$(jq -r .case.id <<<"$1")
    version=$(jq -r .case.version <<<"$1")
    api POST "/cases/$id/$2" "$3" "$version"
  }

  # Zalando: an A4 page with the label in a corner, placed and remembered.
  local zalando label version
  zalando=$(upload "$house" scripts/fixtures/return-label-a4.pdf)
  label=$(api GET "/cases/$zalando" | jq -r .label.id)
  version=$(api GET "/labels/$label" | jq -r .version)
  web -o /dev/null --data-urlencode "_csrf=$csrf" --data "version=$version" \
    --data "page_index=0&x=24.3&y=14&width=288&height=432&rotation=0&remember=1" \
    "$origin/admin/returns/$zalando/label"
  # Bol.com: two pages (instructions, then a sideways label), not placed yet.
  upload "$mine" scripts/fixtures/return-label-2-pages.pdf >/dev/null

  # A late refund: dropped off five weeks ago.
  local c
  c=$(create "Winter coat" "Bol.com" 8995 "$(day '-40 days')" \
    '{"tracking_number":"JJD000390007735","carrier":"dhl","order_ref":"4012345678"}')
  act "$c" drop-off "{\"dropped_off_on\":\"$(day '-35 days')\"}" >/dev/null
  # Partly paid back.
  c=$(create "Headphones" "Coolblue" 12900 "$(day '-10 days')" '{"carrier":"postnl","tracking_number":"3SCBLU7654321"}')
  c=$(act "$c" drop-off "{\"dropped_off_on\":\"$(day '-8 days')\"}")
  act "$c" refund "{\"amount_cents\":5000,\"refunded_on\":\"$(day '-2 days')\"}" >/dev/null
  # Paid back in full.
  c=$(create "Running shoes" "Zalando" 5995 "$(day '-30 days')")
  c=$(act "$c" drop-off "{\"dropped_off_on\":\"$(day '-27 days')\"}")
  act "$c" refund "{\"amount_cents\":5995,\"refunded_on\":\"$(day '-12 days')\"}" >/dev/null
  # Kept after all.
  c=$(create "Desk lamp" "IKEA" 3499 "$(day '-3 days')")
  act "$c" cancel '{"note":"Kept it after all."}' >/dev/null
  # To drop off by tomorrow, amount not known yet.
  create "Phone case" "Amazon" 0 "$(day '-1 days')" "{\"drop_off_by\":\"$(day '+1 day')\"}" >/dev/null

  # Coolblue pays back within 30 days.
  local shop
  shop=$(api GET "/shops?scope=all" | jq -c '.items[] | select(.name == "Coolblue")')
  api PATCH "/shops/$(jq -r .id <<<"$shop")" '{"refund_days":30}' "$(jq -r .version <<<"$shop")" >/dev/null

  # The household's own words: Alice dropped the coat off, not Walid.
  psql -v alice="$alice" <<'SQL'
SET app.system = 'on';
UPDATE returns.timeline SET created_by = :'alice'
WHERE kind = 'dropped_off' AND case_id = (SELECT id FROM returns.cases WHERE title = 'Winter coat');
SQL
  kill "$pid" 2>/dev/null || true
  wait "$pid" 2>/dev/null || true
  rm -rf "$dir"
  trap - EXIT
  log "returns: 7 (one late, one placed and remembered for Zalando)"
}
seed_returns

log "ready: $DB (Walid, Alice, Bob; an open invite for Sam, Noor's ran out)"
