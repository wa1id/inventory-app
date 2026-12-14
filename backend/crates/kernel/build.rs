//! `sqlx::migrate!` embeds the migration files that exist when the crate is
//! compiled, but does not tell cargo to watch the directory. Without this, a
//! new migration file is silently left out until some Rust source changes.

// Build scripts talk to cargo on stdout.
#![allow(clippy::print_stdout)]

fn main() {
    println!("cargo:rerun-if-changed=../../migrations/kernel");
}
