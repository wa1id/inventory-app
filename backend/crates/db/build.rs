//! The integration tests embed the demo migrations with `sqlx::migrate!`;
//! rebuild when one is added (see `crates/kernel/build.rs`).

// Build scripts talk to cargo on stdout.
#![allow(clippy::print_stdout)]

fn main() {
    println!("cargo:rerun-if-changed=../testkit/migrations/demo");
}
