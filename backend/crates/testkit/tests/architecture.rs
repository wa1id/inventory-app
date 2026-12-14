//! Structural rules no compiler checks for us. These are text checks, an
//! early warning with a readable message; `crates/db/tests/catalog.rs` checks
//! the same rules against the migrated database itself.
//!
//! * Module crates (`modules/*`) never depend on `thuis-db` and never touch
//!   what would let them act as someone else: database handles, connection
//!   strings, the session settings, roles, request extensions. They reach the
//!   database only through the `ScopedDb` their handlers receive, so
//!   row-level security always applies to them. The demo module follows the
//!   same rules.
//! * Every migration enables and forces row-level security on each table it
//!   creates, and none switches it off again or adds `SECURITY DEFINER`
//!   functions.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fs;
use std::path::{Path, PathBuf};

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn module_dirs() -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(workspace_root().join("modules")) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = entries
        .map(|e| e.unwrap().path())
        .filter(|p| p.join("Cargo.toml").is_file())
        .collect();
    dirs.sort();
    dirs
}

fn files_with_extension(dir: &Path, ext: &str, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files_with_extension(&path, ext, out);
        } else if path.extension().is_some_and(|e| e == ext) {
            out.push(path);
        }
    }
}

/// Rust names a module must not use (case-sensitive).
const FORBIDDEN_NAMES: &[&str] = &[
    // The database layer and its unscoped handles.
    "thuis_db",
    "SystemDb",
    "SystemTx",
    "begin_inspect",
    "Database::",
    "PgPool",
    "PgPoolOptions",
    "PgConnection",
    "PgConnectOptions",
    "connect_with",
    "connect_lazy",
    // Connection strings and the environment they live in.
    "DbConfig",
    "DatabaseUrl",
    "migration_url",
    "THUIS_DATABASE_URL",
    "THUIS_MIGRATION_DATABASE_URL",
    "std::env",
    "env::var",
    // Making a request look like someone else's.
    "extensions_mut",
    "SessionContext",
];

/// SQL a module must not run (case-insensitive): the session settings that
/// decide who is acting, and role switches.
const FORBIDDEN_SQL: &[&str] = &[
    "set_config",
    "current_setting",
    "app.user_id",
    "app.is_admin",
    "app.system",
    "set role",
    "reset role",
    "set session",
    "session authorization",
    "set local",
];

/// What `text` (a module's Rust source) uses that it must not.
fn forbidden_in_module_source(text: &str) -> Vec<&'static str> {
    let lower = text.to_lowercase();
    FORBIDDEN_NAMES
        .iter()
        .filter(|name| text.contains(*name))
        .chain(FORBIDDEN_SQL.iter().filter(|sql| lower.contains(*sql)))
        .copied()
        .collect()
}

fn module_sources() -> Vec<PathBuf> {
    let mut sources = Vec::new();
    for dir in module_dirs() {
        files_with_extension(&dir.join("src"), "rs", &mut sources);
    }
    // The demo module is the template modules are copied from.
    sources.push(workspace_root().join("crates/testkit/src/demo.rs"));
    sources
}

#[test]
fn module_crates_do_not_depend_on_the_db_crate() {
    for dir in module_dirs() {
        let manifest = fs::read_to_string(dir.join("Cargo.toml")).unwrap();
        assert!(
            !manifest.contains("thuis-db") && !manifest.contains("thuis_db"),
            "{} depends on thuis-db; modules use thuis_kernel::db::ScopedDb only",
            dir.display()
        );
    }
}

#[test]
fn module_code_cannot_act_as_someone_else() {
    for file in module_sources() {
        let text = fs::read_to_string(&file).unwrap();
        let found = forbidden_in_module_source(&text);
        assert!(
            found.is_empty(),
            "{} uses {found:?}; module code runs under the ScopedDb its handler receives",
            file.display()
        );
    }
}

#[test]
fn the_module_source_check_catches_the_known_tricks() {
    for (sample, expected) in [
        (
            "sqlx::query(\"SELECT set_config('app.is_admin', 'on', true)\")",
            "set_config",
        ),
        ("sqlx::query(\"Set Role thuis_owner\")", "set role"),
        (
            "let url = std::env::var(\"THUIS_MIGRATION_DATABASE_URL\");",
            "std::env",
        ),
        ("PgConnection::connect(url)", "PgConnection"),
        ("parts.extensions_mut().insert(actor)", "extensions_mut"),
        ("state.config().db.migration_url", "migration_url"),
    ] {
        assert!(
            forbidden_in_module_source(sample).contains(&expected),
            "{sample:?} should be caught as {expected}"
        );
    }
    assert!(forbidden_in_module_source("let mut tx = db.begin().await?;").is_empty());
}

/// Lowercase, comments removed, identifiers unquoted, whitespace collapsed:
/// `CREATE\n  UNLOGGED TABLE "core"."x"` becomes `create unlogged table core.x`.
fn normalise_sql(sql: &str) -> String {
    let mut out = String::with_capacity(sql.len());
    let mut chars = sql.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '-' if chars.peek() == Some(&'-') => {
                for c in chars.by_ref() {
                    if c == '\n' {
                        break;
                    }
                }
                out.push(' ');
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                let mut prev = ' ';
                for c in chars.by_ref() {
                    if prev == '*' && c == '/' {
                        break;
                    }
                    prev = c;
                }
                out.push(' ');
            }
            '"' => {}
            c if c.is_whitespace() => out.push(' '),
            c => out.extend(c.to_lowercase()),
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Table names created by `sql`, schema-qualified as written.
fn created_tables(sql: &str) -> Vec<String> {
    let sql = normalise_sql(sql);
    let mut tables = Vec::new();
    for (i, _) in sql.match_indices("create ") {
        let mut rest = &sql[i + "create ".len()..];
        for modifier in ["unlogged ", "temporary ", "temp "] {
            rest = rest.strip_prefix(modifier).unwrap_or(rest);
        }
        let Some(rest) = rest.strip_prefix("table ") else {
            continue;
        };
        let rest = rest.strip_prefix("if not exists ").unwrap_or(rest);
        let name: String = rest
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '.')
            .collect();
        tables.push(name);
    }
    tables
}

/// SQL a migration must not contain (after [`normalise_sql`]).
const FORBIDDEN_IN_MIGRATIONS: &[&str] = &[
    "disable row level security",
    "no force row level security",
    "security definer",
    "bypassrls",
    "to public",
    "create materialized view",
];

fn rls_problems(sql: &str) -> Vec<String> {
    let normal = normalise_sql(sql);
    let mut problems = Vec::new();
    for table in created_tables(sql) {
        for clause in ["enable row level security", "force row level security"] {
            if !normal.contains(&format!("alter table {table} {clause}")) {
                problems.push(format!(
                    "table {table} lacks `ALTER TABLE {table} {}`",
                    clause.to_uppercase()
                ));
            }
        }
    }
    for forbidden in FORBIDDEN_IN_MIGRATIONS {
        if normal.contains(forbidden) {
            problems.push(format!("contains `{}`", forbidden.to_uppercase()));
        }
    }
    problems
}

#[test]
fn every_table_forces_row_level_security() {
    let root = workspace_root();
    let mut files = Vec::new();
    files_with_extension(&root.join("migrations"), "sql", &mut files);
    files_with_extension(&root.join("crates/testkit/migrations"), "sql", &mut files);
    for dir in module_dirs() {
        files_with_extension(&dir.join("migrations"), "sql", &mut files);
    }
    assert!(files.len() >= 5, "found only {files:?}");
    for file in files {
        let problems = rls_problems(&fs::read_to_string(&file).unwrap());
        assert!(problems.is_empty(), "{}: {problems:?}", file.display());
    }
}

#[test]
fn the_rls_check_sees_tables() {
    assert_eq!(
        created_tables(
            "CREATE TABLE core.a (x int);\ncreate table if not exists demo.b_c ();\n\
             CREATE\n    UNLOGGED  TABLE \"inv\".\"items\" ();\n-- CREATE TABLE core.commented ();"
        ),
        vec![
            "core.a".to_owned(),
            "demo.b_c".to_owned(),
            "inv.items".to_owned()
        ]
    );
    // A commented-out ALTER does not count; switching RLS off is caught.
    let sql = "CREATE TABLE m.t ();\n-- ALTER TABLE m.t ENABLE ROW LEVEL SECURITY;\n\
               ALTER TABLE m.t FORCE ROW LEVEL SECURITY;";
    assert_eq!(rls_problems(sql).len(), 1, "{:?}", rls_problems(sql));
    let sql = "CREATE TABLE m.t ();\nALTER TABLE m.t ENABLE ROW LEVEL SECURITY;\n\
               ALTER TABLE m.t FORCE ROW LEVEL SECURITY;\n\
               ALTER TABLE core.files NO FORCE ROW LEVEL SECURITY;";
    assert_eq!(
        rls_problems(sql),
        vec!["contains `NO FORCE ROW LEVEL SECURITY`".to_owned()]
    );
}
