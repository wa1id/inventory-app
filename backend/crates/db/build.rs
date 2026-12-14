//! The integration tests embed the demo and module migrations with
//! `sqlx::migrate!` (`tests/catalog.rs`); rebuild when one is added or
//! changed (see `crates/kernel/build.rs`).

// Build scripts talk to cargo on stdout.
#![allow(clippy::print_stdout)]

fn main() {
    println!("cargo:rerun-if-changed=../testkit/migrations/demo");
    println!("cargo:rerun-if-changed=../../modules/inventory/migrations");
    println!("cargo:rerun-if-changed=../../modules/returns/migrations");
}
