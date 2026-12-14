#!/usr/bin/env bash
# Everything CI checks, in order. Run it before handing work over.
#
#   scripts/ci.sh            format check, clippy, offline build, tests
#   scripts/ci.sh --fix      apply rustfmt first
#
# Locally: needs the dev database (scripts/dev-db.sh start).
# THUIS_TEST_THREADS=6 limits parallel tests (default: one per CPU).
# On CI (CI=true, as GitHub Actions sets it) cargo runs with --locked, so a
# Cargo.lock that does not match Cargo.toml fails the build.
# In CI: a postgres:18 service, its superuser in PGHOST/PGPORT/PGUSER/PGPASSWORD,
# and psql + sqlx-cli 0.9.1 installed. scripts/db-bootstrap.sh then creates the
# roles and the database, applies every migration, and points DATABASE_URL and
# THUIS_TEST_DATABASE_URL at it (the macros, `sqlx prepare --check` and the
# tests all need a migrated database).
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-8}"
locked=()
[[ "${CI:-}" == "true" ]] && locked=(--locked)
test_args=()
[[ -n "${THUIS_TEST_THREADS:-}" ]] && test_args=(-- "--test-threads=${THUIS_TEST_THREADS}")

if [[ -n "${PGHOST:-}" ]]; then
  echo "== database (${PGHOST}:${PGPORT:-5432})"
  eval "$(scripts/db-bootstrap.sh)"
fi

if [[ "${1:-}" == "--fix" ]]; then
  cargo fmt --all
fi

echo "== fmt";    cargo fmt --all --check
echo "== clippy"; cargo clippy "${locked[@]}" --workspace --all-targets -- -D warnings
echo "== sqlx";   scripts/sqlx-prepare.sh --check
echo "== test";   cargo test "${locked[@]}" --workspace "${test_args[@]}"
echo "ok"
