#!/usr/bin/env bash
# Static checks of everything under deploy/ (CI job "deploy", and locally):
#
#   deploy/ci/check-deploy.sh
#
# * shellcheck on every shell script ops owns, always with the pinned
#   koalaman/shellcheck image (a shellcheck on the PATH may be another
#   version with other findings: the CI runner's 0.9.0 is);
# * `docker compose config` on the TrueNAS compose file, through the same
#   include stub TrueNAS uses, with .env.example and placeholder secrets;
# * pins: no `latest`, every third-party image in compose.yaml and every
#   base image in the Dockerfiles pinned by digest, every GitHub Action in
#   the workflow (.github/workflows/backend.yml) pinned by commit SHA, and
#   the pdfium release pinned alike in the Dockerfile and
#   scripts/fetch-pdfium.sh.
#
# Needs bash and docker (with compose).
set -euo pipefail
cd "$(dirname "$0")/../.."

SHELLCHECK_IMAGE="koalaman/shellcheck:v0.12.0@sha256:58f379f5dc85dd049c9795f66706745f7cf9c8638f5149f4a5b87c0d42de4149"
failed=0
problem() {
    echo "  FAIL: $*" >&2
    failed=1
}

echo "== shellcheck"
scripts=(
    deploy/backup/bin/thuis-backup
    deploy/backup/lib/*.sh
    deploy/ci/check-deploy.sh
    deploy/local/run-local-test.sh
    deploy/postgres/initdb/*.sh
    deploy/truenas/make-secrets.sh
    scripts/ci.sh
    scripts/db-bootstrap.sh
    scripts/fetch-pdfium.sh
)
docker run --rm -v "$PWD:/mnt:ro" -w /mnt "$SHELLCHECK_IMAGE" -x -S style "${scripts[@]}" ||
    problem "shellcheck"

echo "== compose config"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/config/secrets"
for name in postgres_password thuis_owner_password thuis_app_password thuis_backup_password \
    pocket_id_db_password pocket_id_encryption_key master_key restic_password backup_agent_token \
    oidc_client_secret pocket_id_api_key apns_key.p8 anthropic_api_key \
    thuis_database_url thuis_migration_database_url pocket_id_database_url r2.env; do
    : >"$tmp/config/secrets/$name"
done
sed "s|^THUIS_HOST_CONFIG_DIR=.*|THUIS_HOST_CONFIG_DIR=$tmp/config|" deploy/truenas/.env.example >"$tmp/config/thuis.env"
cp deploy/truenas/compose.yaml "$tmp/config/compose.yaml"
sed "s|/mnt/apps/appdata/thuis-app/config|$tmp/config|g" deploy/truenas/truenas-app.yaml >"$tmp/app.yaml"
if docker compose -p thuis-app -f "$tmp/app.yaml" config --quiet; then
    services="$(docker compose -p thuis-app -f "$tmp/app.yaml" config --services | sort | tr '\n' ' ')"
    echo "  services: $services"
    [[ "$services" == "pocket-id thuis-api thuis-backup thuis-db thuis-migrate thuis-predump " ]] ||
        problem "unexpected services: $services"
else
    problem "docker compose config"
fi

echo "== pins"
if grep -nE '(:latest\b|image: [^$@]+$)' deploy/truenas/compose.yaml deploy/local/compose.local.yaml; then
    problem "an image without a digest (or latest) in a compose file"
fi
while IFS= read -r line; do
    case "$line" in
        *THUIS_IMAGE=*) ;; # our own image of the same commit, passed by CI
        *@sha256:*) ;;
        *) problem "base image without a digest: $line" ;;
    esac
done < <(grep -hE '^ARG [A-Z_]*IMAGE=' deploy/docker/Dockerfile deploy/backup/Dockerfile)
# A literal image (with a tag or a registry path), not an ${ARG} or a stage.
if grep -nE '^FROM [^$ ]*[:/]' deploy/docker/Dockerfile deploy/backup/Dockerfile | grep -v '@sha256:'; then
    problem "FROM without a digest"
fi
# pdfium: the image and the tests use the same build.
for pin in PDFIUM_VERSION PDFIUM_SHA256; do
    in_image="$(sed -n "s/^ARG $pin=//p" deploy/docker/Dockerfile)"
    in_script="$(sed -n "s/^$pin=//p" scripts/fetch-pdfium.sh)"
    if [[ -z "$in_image" || "$in_image" != "$in_script" ]]; then
        problem "$pin differs: Dockerfile '$in_image', scripts/fetch-pdfium.sh '$in_script'"
    fi
done
# The workflow lives at the repository root (.github/workflows/backend.yml).
workflow=../.github/workflows/backend.yml
if [[ ! -f "$workflow" ]]; then
    problem "missing $workflow"
elif grep -nE 'uses: ' "$workflow" | grep -vE 'uses: [^@]+@[0-9a-f]{40}( |$)'; then
    problem "a GitHub Action not pinned by commit SHA"
fi

if ((failed)); then
    echo "deploy checks FAILED" >&2
    exit 1
fi
echo "ok"
