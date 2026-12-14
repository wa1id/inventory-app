# Shared by scripts/dev-db.sh and scripts/db-bootstrap.sh (sourced, not run).
# Needs ROOT (the backend/ directory) and log().

# Migration sources in apply order: kernel first, then every module, ordered by
# their lowest version (the version ranges are disjoint and ascending, see
# CONVENTIONS.md). Mirrors thuis_db::migrate::MigrationPlan.
migration_sources() {
    local dir min
    for dir in "$ROOT/migrations/kernel" "$ROOT"/modules/*/migrations; do
        [ -d "$dir" ] || continue
        min="$(find "$dir" -maxdepth 1 -name '*.sql' -printf '%f\n' | sed 's/_.*//' | sort -n | head -1)"
        [ -n "$min" ] || continue
        printf '%s %s\n' "$min" "$dir"
    done | sort -n | cut -d' ' -f2-
}

# Applies every migration source with sqlx-cli, logged in as thuis_owner (so
# every object is owned by it; the Rust runner gets the same result with
# SET ROLE thuis_owner). $1: the owner's database URL.
migrate_all() {
    local url="$1" src
    if ! command -v sqlx >/dev/null 2>&1; then
        log "sqlx-cli missing: cargo install sqlx-cli --version 0.9.1 --no-default-features --features postgres,rustls --locked"
        exit 1
    fi
    while IFS= read -r src; do
        log "migrating ${src#"$ROOT"/}"
        sqlx migrate run --no-dotenv --ignore-missing --source "$src" --database-url "$url"
    done < <(migration_sources)
}
