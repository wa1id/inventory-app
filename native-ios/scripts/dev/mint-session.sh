#!/usr/bin/env bash
# Mints an app session for the simulator dev loop and the UI tests (docs/thuis/dev-loop.md,
# "Signed in without a passkey"), straight into a LOCAL development database, until the backend
# has `thuis admin app-session` (docs/thuis/README.md, backend request 1). Prints the token once.
#
#   native-ios/scripts/dev/mint-session.sh --db thuis_dev_ios --user <user id | display name> [--device-name Simulator]
#   export THUIS_DEV_TOKEN=$(native-ios/scripts/dev/mint-session.sh --db thuis_dev_ios --user Walid)
#
# Only the dev database container on this machine (thuis-dev-db on 127.0.0.1, made by the
# backend's scripts/dev-db.sh, recognised by its org.thuis.dev-db label) and only databases named
# thuis_dev_<name>. It writes what `POST /api/v1/auth/token` would (an `app` session sliding 90
# days after its last use; the database keeps only the token's SHA-256), changes no file under
# backend/ and is never part of the app. Revoke it in the console or with DELETE /api/v1/sessions/{id}.
set -euo pipefail

CONTAINER="${THUIS_DEV_DB_CONTAINER:-thuis-dev-db}"
db="" user="" device="Simulator"
while [ $# -gt 0 ]; do
  case "$1" in
    --db) db="${2:?}"; shift 2 ;;
    --user) user="${2:?}"; shift 2 ;;
    --device-name) device="${2:?}"; shift 2 ;;
    *) sed -n '2,15p' "${BASH_SOURCE[0]}" >&2; exit 2 ;;
  esac
done
die() { echo "mint-session: $*" >&2; exit 1; }
[ -n "$user" ] || die "--user is required"
[[ "$db" =~ ^thuis_dev_[a-z0-9_]+$ ]] || die "--db must be a dev database named thuis_dev_<name>"
label="$(docker inspect -f '{{ index .Config.Labels "org.thuis.dev-db" }}' "$CONTAINER" 2>/dev/null || true)"
[ "$label" = "1" ] || die "$CONTAINER is not the Thuis dev database container (start it with the backend's scripts/dev-db.sh start)"

# What the kernel does (identity/token.rs): "thuis_s_" + base64url(32 random bytes), stored as SHA-256.
token="thuis_s_$(head -c 32 /dev/urandom | base64 | tr '+/' '-_' | tr -d '=\n')"
hash="$(printf '%s' "$token" | sha256sum | cut -d' ' -f1)"

id="$(docker exec -i "$CONTAINER" psql -v ON_ERROR_STOP=1 --no-psqlrc -qtA -U postgres -d "$db" \
  -v user="$user" -v device="$device" -v hash="$hash" <<'SQL'
SET app.system = 'on';
WITH person AS (
  SELECT id FROM core.users
   WHERE (id::text = :'user' OR display_name = :'user') AND status = 'active' AND kind = 'person'
)
INSERT INTO core.sessions (user_id, kind, token_hash, device_name, platform, idle_timeout_seconds, expires_at)
SELECT id, 'app', decode(:'hash', 'hex'), :'device', 'ios', 90 * 86400, now() + interval '90 days'
  FROM person
 WHERE (SELECT count(*) FROM person) = 1
RETURNING id;
SQL
)"
id="$(printf '%s' "$id" | grep -E '^[0-9a-f-]{36}$' | head -1 || true)"
[ -n "$id" ] || die "no single active person '$user' in $db"
echo "mint-session: session $id for '$user' in $db" >&2
printf '%s\n' "$token"
