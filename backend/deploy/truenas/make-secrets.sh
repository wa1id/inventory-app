#!/usr/bin/env bash
# Creates the secret files of the TrueNAS app thuis-app, once. Run it on the
# NAS as root (you approve this step; see deploy/README.md):
#
#   sudo bash make-secrets.sh [/mnt/apps/appdata/thuis-app/config]
#
# Makes <config>/secrets (0700) with one file per secret (0600), owned by the
# apps user THUIS_UID:THUIS_GID (568:568), because the containers run as that
# user and read their secrets themselves. Prints no secret.
#
# * Never overwrites a secret that exists, so running it again is safe. To
#   change one, delete its file first (and change it in Postgres, see the
#   README) and run this again.
# * Regenerates the three connection URL files from the password files
#   every time: thuis_database_url, thuis_migration_database_url,
#   pocket_id_database_url (mounted as Docker secrets, so no password is in
#   a container's environment). Removes the .env files older versions made.
# * When run as root, gives every file in the folder (also those it keeps,
#   and those you wrote yourself, such as the ones restored after a
#   disaster) to THUIS_UID:THUIS_GID with mode 0600, so the containers can
#   read them.
# * Leaves r2.env, backup_agent_token, oidc_client_secret, pocket_id_api_key,
#   apns_key.p8 and anthropic_api_key for you to fill in (it creates them
#   empty, because the app does not start while a secret file is missing;
#   an empty anthropic_api_key means photo suggestions are off).
#
# THUIS_DB_NAME, POCKET_ID_DB_NAME, THUIS_UID and THUIS_GID are read from
# <config>/thuis.env when it exists.
set -euo pipefail

CONFIG_DIR="${1:-/mnt/apps/appdata/thuis-app/config}"
SECRETS="$CONFIG_DIR/secrets"

setting() {
    local name="$1" default="$2" value=""
    if [[ -n "${!name:-}" ]]; then
        value="${!name}"
    elif [[ -r "$CONFIG_DIR/thuis.env" ]]; then
        value="$(sed -n "s/^${name}=//p" "$CONFIG_DIR/thuis.env" | tail -n 1)"
    fi
    printf '%s' "${value:-$default}"
}

DB_NAME="$(setting THUIS_DB_NAME thuis)"
POCKET_DB_NAME="$(setting POCKET_ID_DB_NAME pocketid)"
OWNER_UID="$(setting THUIS_UID 568)"
OWNER_GID="$(setting THUIS_GID 568)"

if [[ "$(id -u)" -ne 0 && "$(id -u)" -ne "$OWNER_UID" ]]; then
    echo "make-secrets.sh: run as root (sudo), so the files can belong to $OWNER_UID:$OWNER_GID" >&2
    exit 1
fi

umask 077
mkdir -p "$SECRETS"
chmod 0700 "$SECRETS"

# Writes stdin to <file> (0600, apps user), atomically.
put() {
    local file="$SECRETS/$1" tmp
    tmp="$(mktemp "$SECRETS/.tmp.XXXXXX")"
    cat >"$tmp"
    chmod 0600 "$tmp"
    if [[ "$(id -u)" -eq 0 ]]; then
        chown "$OWNER_UID:$OWNER_GID" "$tmp"
    fi
    mv -f "$tmp" "$file"
}

# A random password of URL-safe characters, no newline.
password() {
    local out=""
    while ((${#out} < $1)); do
        out+="$(head -c 96 /dev/urandom | base64 -w0 | tr -dc 'A-Za-z0-9')"
    done
    printf '%s' "${out:0:$1}"
}

new_secret() {
    local name="$1" kind="$2"
    if [[ -s "$SECRETS/$name" ]]; then
        echo "kept      $name"
        return 0
    fi
    case "$kind" in
        password) password 40 | put "$name" ;;
        # Pocket ID reads ENCRYPTION_KEY_FILE byte for byte: no newline.
        base64-32) head -c 32 /dev/urandom | base64 -w0 | put "$name" ;;
        # THUIS_MASTER_KEY_FILE (crates/kernel/src/secrets): one key per
        # line, 64 hex characters. Text, so it fits on the recovery sheet,
        # and a new key can go on a new first line later (rotation).
        hex-32) printf '%s\n' "$(head -c 32 /dev/urandom | od -An -v -tx1 | tr -d ' \n')" | put "$name" ;;
    esac
    echo "created   $name"
}

new_secret postgres_password password
new_secret thuis_owner_password password
new_secret thuis_app_password password
new_secret thuis_backup_password password
new_secret pocket_id_db_password password
new_secret pocket_id_encryption_key base64-32
new_secret master_key hex-32
new_secret restic_password password

# Connection URLs, derived from the password files above (no newline).
pw() { cat "$SECRETS/$1"; }
printf 'postgres://thuis_app:%s@thuis-db:5432/%s' \
    "$(pw thuis_app_password)" "$DB_NAME" | put thuis_database_url
printf 'postgres://thuis_owner:%s@thuis-db:5432/%s' \
    "$(pw thuis_owner_password)" "$DB_NAME" | put thuis_migration_database_url
printf 'postgres://pocketid:%s@thuis-db:5432/%s?sslmode=disable' \
    "$(pw pocket_id_db_password)" "$POCKET_DB_NAME" | put pocket_id_database_url
echo "refreshed thuis_database_url thuis_migration_database_url pocket_id_database_url"
for old in thuis-app-db.env thuis-owner-db.env pocket-id.env; do
    if [[ -e "$SECRETS/$old" ]]; then
        rm -f "$SECRETS/$old"
        echo "removed   $old (replaced by the URL files above)"
    fi
done

# Filled in by you; created empty so the app can start before they exist.
if [[ ! -e "$SECRETS/r2.env" ]]; then
    printf '# The R2 API token for the Thuis bucket only (see deploy/README.md):\n# AWS_ACCESS_KEY_ID=...\n# AWS_SECRET_ACCESS_KEY=...\n' | put r2.env
    echo "created   r2.env (empty: fill it in)"
fi
if [[ ! -e "$SECRETS/backup_agent_token" ]]; then
    : | put backup_agent_token
    echo "created   backup_agent_token (empty: fill it in after the first start)"
fi
# Sign-in (identity) and push (events): filled in from Pocket ID and Apple,
# used only once the matching thuis.env lines are set. Photo suggestions
# (recognize): on as soon as anthropic_api_key holds a key.
for name in oidc_client_secret pocket_id_api_key apns_key.p8 anthropic_api_key; do
    if [[ ! -e "$SECRETS/$name" ]]; then
        : | put "$name"
        echo "created   $name (empty: fill it in when you set it up)"
    fi
done

# Every file, kept or new, readable by the containers' user only. Files
# written by hand as root (after a disaster, step 4 of "C." in the README)
# would otherwise stay root's, and the app could not read them.
if [[ "$(id -u)" -eq 0 ]]; then
    chown "$OWNER_UID:$OWNER_GID" "$SECRETS"
    find "$SECRETS" -maxdepth 1 -type f -exec chown "$OWNER_UID:$OWNER_GID" {} + -exec chmod 0600 {} +
else
    find "$SECRETS" -maxdepth 1 -type f -exec chmod 0600 {} +
fi

echo
echo "Done: $SECRETS"
echo "Write the restic password, the master key and the Pocket ID key into your"
echo "password manager now (see the README); they are never backed up."
