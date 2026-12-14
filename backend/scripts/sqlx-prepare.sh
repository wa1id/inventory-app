#!/usr/bin/env bash
# Regenerates .sqlx/ (offline query metadata for the sqlx::query! macros) and
# checks that the workspace builds offline, as CI does.
#
# Run after adding or changing any query!/query_as!/query_scalar! call, or a
# migration that changes a queried table. Commit the .sqlx/ changes with it.
#
#   scripts/dev-db.sh start      # dev database up, migrations applied
#   scripts/sqlx-prepare.sh      # regenerate + offline check
#   scripts/sqlx-prepare.sh --check   # only verify .sqlx/ is current (CI)
#
# Run it once the whole workspace compiles: `cargo sqlx prepare` deletes every
# .sqlx/query-*.json before rebuilding. If it fails, this script puts the old
# .sqlx/ back, so offline builds keep working.
set -euo pipefail
cd "$(dirname "$0")/.."

# Same URL as .cargo/config.toml; cargo-sqlx reads it from the environment.
export DATABASE_URL="${DATABASE_URL:-postgres://postgres:postgres@127.0.0.1:55433/thuis_dev}"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-8}"

if ! command -v cargo-sqlx >/dev/null; then
  echo "sqlx-cli is missing: cargo install sqlx-cli --version 0.9.1 --no-default-features --features postgres,rustls" >&2
  exit 1
fi

if [[ "${1:-}" == "--check" ]]; then
  cargo sqlx prepare --workspace --check -- --all-targets
  exit 0
fi

scripts/dev-db.sh migrate
backup="$(mktemp -d)"
cp -a .sqlx/. "$backup/" 2>/dev/null || true
restore() {
  echo "cargo sqlx prepare failed: restoring the previous .sqlx/" >&2
  rm -rf .sqlx
  mkdir -p .sqlx
  cp -a "$backup/." .sqlx/
}
if ! cargo sqlx prepare --workspace -- --all-targets; then
  restore
  rm -rf "$backup"
  exit 1
fi
rm -rf "$backup"
# The macros do not tell cargo they read SQLX_OFFLINE, so force a recompile of
# the workspace crates (dependencies stay cached) to really build offline.
cargo clean $(cargo metadata --no-deps --format-version 1 \
  | python3 -c 'import json,sys; print(" ".join("-p "+p["name"] for p in json.load(sys.stdin)["packages"]))')
SQLX_OFFLINE=true DATABASE_URL=postgres://offline.invalid/none cargo check --workspace --all-targets
echo "ok: .sqlx/ is current and the workspace builds offline"
